use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::engine::general_purpose::STANDARD;
use base64::engine::DecodePaddingMode;
use base64::{Engine as _, engine::GeneralPurpose};
use reqwest::Url;
use rquickjs::{Ctx, Function, Result as QjsResult, TypedArray};
use serde_json::json;

pub const MAX_PENDING_TIMERS: usize = 1_000;

const ATOB_ENGINE: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    base64::engine::general_purpose::GeneralPurposeConfig::new()
        .with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

#[derive(Debug, Eq, PartialEq)]
struct TimerEntry {
    fire_at: Instant,
    id: u64,
}

impl Ord for TimerEntry {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.fire_at.cmp(&other.fire_at).then_with(|| self.id.cmp(&other.id))
    }
}

impl PartialOrd for TimerEntry {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

#[derive(Debug)]
pub struct SandboxTimerState {
    heap: Mutex<BinaryHeap<Reverse<TimerEntry>>>,
    active: Mutex<HashSet<u64>>,
    aborted: Arc<std::sync::atomic::AtomicBool>,
}

impl SandboxTimerState {
    pub fn new(aborted: Arc<std::sync::atomic::AtomicBool>) -> Self {
        Self {
            heap: Mutex::new(BinaryHeap::new()),
            active: Mutex::new(HashSet::new()),
            aborted,
        }
    }

    pub fn schedule(&self, id: u64, delay_ms: f64) -> Result<(), String> {
        let mut active = self.active.lock().expect("timer active mutex");
        if active.len() >= MAX_PENDING_TIMERS && !active.contains(&id) {
            return Err(format!(
                "RangeError: maximum concurrent timer limit ({MAX_PENDING_TIMERS}) exceeded"
            ));
        }
        active.insert(id);
        drop(active);

        let clamped_ms = if delay_ms.is_finite() && delay_ms > 0.0 {
            delay_ms.min(86_400_000.0) as u64
        } else {
            0
        };
        let fire_at = Instant::now() + Duration::from_millis(clamped_ms);
        self.heap
            .lock()
            .expect("timer heap mutex")
            .push(Reverse(TimerEntry { fire_at, id }));
        Ok(())
    }

    pub fn cancel(&self, id: u64) {
        let mut active = self.active.lock().expect("timer active mutex");
        active.remove(&id);
        let active_len = active.len();
        drop(active);

        let mut heap = self.heap.lock().expect("timer heap mutex");
        if heap.len() > active_len.saturating_mul(2).saturating_add(64) {
            let active = self.active.lock().expect("timer active mutex");
            let retained: Vec<Reverse<TimerEntry>> = heap
                .drain()
                .filter(|entry| active.contains(&entry.0.id))
                .collect();
            *heap = BinaryHeap::from(retained);
        }
    }

    pub fn take_due(&self, now: Instant) -> Vec<u64> {
        let mut due = Vec::new();
        let mut heap = self.heap.lock().expect("timer heap mutex");
        let mut active = self.active.lock().expect("timer active mutex");
        while let Some(Reverse(top)) = heap.peek() {
            if top.fire_at > now {
                break;
            }
            let entry = heap.pop().expect("peeked entry").0;
            if active.remove(&entry.id) {
                due.push(entry.id);
            }
        }
        due
    }

    pub fn next_wakeup(&self) -> Option<Instant> {
        let mut heap = self.heap.lock().expect("timer heap mutex");
        let active = self.active.lock().expect("timer active mutex");
        while let Some(Reverse(top)) = heap.peek() {
            if active.contains(&top.id) {
                return Some(top.fire_at);
            }
            heap.pop();
        }
        None
    }
}

fn serialize_url(url: &Url) -> String {
    let origin = if matches!(url.scheme(), "http" | "https" | "ws" | "wss" | "ftp") {
        url.origin().ascii_serialization()
    } else {
        "null".to_string()
    };
    let protocol = format!("{}:", url.scheme());
    let hostname = url.host_str().unwrap_or("").to_string();
    let port = url.port().map(|p| p.to_string()).unwrap_or_default();
    let host = if port.is_empty() {
        hostname.clone()
    } else {
        format!("{hostname}:{port}")
    };
    let search = url
        .query()
        .filter(|q| !q.is_empty())
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let hash = url
        .fragment()
        .filter(|f| !f.is_empty())
        .map(|f| format!("#{f}"))
        .unwrap_or_default();

    json!({
        "ok": true,
        "href": url.as_str(),
        "origin": origin,
        "protocol": protocol,
        "username": url.username(),
        "password": url.password().unwrap_or(""),
        "host": host,
        "hostname": hostname,
        "port": port,
        "pathname": url.path(),
        "search": search,
        "hash": hash,
    })
    .to_string()
}

fn native_url_parse(raw: String, base: Option<String>) -> String {
    let parsed = match base.as_deref() {
        Some(b) if !b.is_empty() => Url::parse(b).and_then(|bu| bu.join(&raw)),
        _ => Url::parse(&raw),
    };
    match parsed {
        Ok(u) => serialize_url(&u),
        Err(e) => json!({ "ok": false, "error": format!("Invalid URL: {e}") }).to_string(),
    }
}

fn native_url_update(href: String, field: String, value: String) -> String {
    let Ok(mut url) = Url::parse(&href) else {
        return json!({ "ok": false, "error": "Invalid URL" }).to_string();
    };
    let res: Result<(), ()> = match field.as_str() {
        "protocol" => {
            let trimmed = value.trim_end_matches(':');
            url.set_scheme(trimmed)
        }
        "username" => url.set_username(&value),
        "password" => url.set_password(if value.is_empty() { None } else { Some(&value) }),
        "hostname" => url.set_host(if value.is_empty() { None } else { Some(&value) }).map_err(|_| ()),
        "port" => {
            let port = if value.is_empty() {
                None
            } else {
                match value.parse::<u16>() {
                    Ok(p) => Some(p),
                    Err(_) => return json!({ "ok": true, "href": url.as_str() }).to_string(),
                }
            };
            url.set_port(port)
        }
        "host" => {
            if let Some((hn, prt)) = value.rsplit_once(':')
                && !hn.ends_with(']')
                && !prt.is_empty()
            {
                let _ = url.set_host(Some(hn));
                if let Ok(p) = prt.parse::<u16>() {
                    let _ = url.set_port(Some(p));
                }
                Ok(())
            } else {
                let _ = url.set_host(if value.is_empty() { None } else { Some(&value) });
                let _ = url.set_port(None);
                Ok(())
            }
        }
        "pathname" => {
            let path = if value.starts_with('/') {
                value
            } else {
                format!("/{value}")
            };
            url.set_path(&path);
            Ok(())
        }
        "search" => {
            let q = value.strip_prefix('?').unwrap_or(&value);
            url.set_query(if q.is_empty() { None } else { Some(q) });
            Ok(())
        }
        "hash" => {
            let h = value.strip_prefix('#').unwrap_or(&value);
            url.set_fragment(if h.is_empty() { None } else { Some(h) });
            Ok(())
        }
        _ => Ok(()),
    };
    if res.is_err() {
        return json!({ "ok": false, "error": format!("Failed to set URL.{field}") }).to_string();
    }
    serialize_url(&url)
}

fn native_btoa(input: String) -> String {
    let mut bytes = Vec::with_capacity(input.len());
    for ch in input.chars() {
        let code = ch as u32;
        if code > 0xFF {
            return format!(
                "ERR:DOMException: The string to be encoded contains characters outside the Latin1 range"
            );
        }
        bytes.push(code as u8);
    }
    format!("OK:{}", STANDARD.encode(&bytes))
}

fn native_atob(input: String) -> String {
    let cleaned: String = input
        .chars()
        .filter(|c| !matches!(c, ' ' | '\t' | '\n' | '\r' | '\x0C'))
        .collect();
    if cleaned.len() % 4 == 1 {
        return "ERR:DOMException: The string to be decoded is not correctly encoded".to_string();
    }
    match ATOB_ENGINE.decode(cleaned.as_bytes()) {
        Ok(bytes) => {
            let text: String = bytes.into_iter().map(|b| b as char).collect();
            format!("OK:{text}")
        }
        Err(_) => "ERR:DOMException: The string to be decoded is not correctly encoded".to_string(),
    }
}

fn native_utf8_decode(bytes: TypedArray<'_, u8>, fatal: bool) -> String {
    let raw = unsafe { bytes.as_bytes() }.unwrap_or(&[]);
    if fatal {
        match std::str::from_utf8(raw) {
            Ok(s) => format!("OK:{s}"),
            Err(e) => format!("ERR:TypeError: The encoded data was not valid UTF-8: {e}"),
        }
    } else {
        let s = String::from_utf8_lossy(raw);
        format!("OK:{s}")
    }
}

/// Register native Rust backing functions for Web Standard Globals in QuickJS.
pub fn register_web_globals_natives<'js>(
    ctx: &Ctx<'js>,
    timers: Arc<SandboxTimerState>,
) -> QjsResult<()> {
    let g = ctx.globals();

    g.set(
        "__marklet_url_parse",
        Function::new(ctx.clone(), native_url_parse)?,
    )?;
    g.set(
        "__marklet_url_update",
        Function::new(ctx.clone(), native_url_update)?,
    )?;
    g.set(
        "__marklet_utf8_encode",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, text: String| {
            TypedArray::new_copy(ctx, text.as_bytes())
        })?,
    )?;
    g.set(
        "__marklet_utf8_decode",
        Function::new(ctx.clone(), native_utf8_decode)?,
    )?;
    g.set("__marklet_btoa", Function::new(ctx.clone(), native_btoa)?)?;
    g.set("__marklet_atob", Function::new(ctx.clone(), native_atob)?)?;
    g.set(
        "__marklet_uuid_v4",
        Function::new(ctx.clone(), || uuid::Uuid::new_v4().to_string())?,
    )?;
    g.set(
        "__marklet_random_bytes",
        Function::new(ctx.clone(), |ctx: Ctx<'js>, len: usize| {
            let mut buf = vec![0u8; len];
            getrandom::fill(&mut buf).map_err(|_| rquickjs::Error::Unknown)?;
            TypedArray::new(ctx, buf)
        })?,
    )?;

    let timers_sched = timers.clone();
    g.set(
        "__marklet_timer_schedule",
        Function::new(ctx.clone(), move |id: u64, delay_ms: f64| -> String {
            match timers_sched.schedule(id, delay_ms) {
                Ok(()) => "OK".to_string(),
                Err(e) => e,
            }
        })?,
    )?;

    let timers_cancel = timers.clone();
    g.set(
        "__marklet_timer_cancel",
        Function::new(ctx.clone(), move |id: u64| {
            timers_cancel.cancel(id);
        })?,
    )?;

    let aborted_ref = timers.aborted.clone();
    g.set(
        "__marklet_is_aborted",
        Function::new(ctx.clone(), move || {
            aborted_ref.load(std::sync::atomic::Ordering::SeqCst)
        })?,
    )?;

    Ok(())
}
