use std::str::FromStr;
use std::sync::OnceLock;

use jiff::civil::{date, Date, DateTime};
use jiff::{Span, Timestamp, ToSpan, Unit, ZonedDateTime};
use rquickjs::{module::Declared, Ctx, Error as QjsError, Function, Module, Result as QjsResult};
use serde_json::{json, Value};

use crate::config::workspace::{parse_iana_timezone, WeekStart};
use crate::registry::builtins_time::{
    compute_time_range_bounds, days_since_week_start, midnight_zdt, quarter_start_month,
};

use super::ts_std_crypto::register_crypto_text_schema_natives;
use super::ts_std_crypto_js::{STD_CRYPTO_JS, STD_SCHEMA_JS, STD_TEXT_JS};
use super::ts_std_data_js::{STD_CSV_JS, STD_TABLE_JS};
use super::ts_std_time_js::STD_TIME_JS;

#[derive(Clone)]
struct StdTimeDefaults {
    timezone: String,
    week_start: WeekStart,
}

fn serialize_zdt(zdt: &ZonedDateTime) -> Value {
    let tz = zdt
        .time_zone()
        .iana_name()
        .unwrap_or("UTC")
        .to_string();
    let weekday = days_since_week_start(zdt.weekday(), WeekStart::Monday) + 1;
    json!({
        "str": zdt.to_string(),
        "iso": zdt.timestamp().to_string(),
        "epochMs": zdt.timestamp().as_millisecond() as f64,
        "year": zdt.year(),
        "month": zdt.month(),
        "day": zdt.day(),
        "hour": zdt.hour(),
        "minute": zdt.minute(),
        "second": zdt.second(),
        "weekday": weekday,
        "timezone": tz,
    })
}

fn resolve_tz(requested: Option<&str>, fallback: &str) -> Result<jiff::tz::TimeZone, String> {
    let name = requested
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback);
    parse_iana_timezone(name)
        .ok_or_else(|| format!("ERR:unknown IANA timezone '{name}'"))
}

fn parse_zoned_input(text: &str, tz_opt: Option<&str>, default_tz: &str) -> Result<ZonedDateTime, String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err("ERR:time string cannot be empty".to_string());
    }
    let has_explicit_tz = tz_opt.is_some_and(|s| !s.trim().is_empty());

    if trimmed.contains('[')
        && let Ok(zdt) = trimmed.parse::<ZonedDateTime>()
    {
        if has_explicit_tz {
            let tz = resolve_tz(tz_opt, default_tz)?;
            return Ok(zdt.with_time_zone(tz));
        }
        return Ok(zdt);
    }

    let target_tz = resolve_tz(tz_opt, default_tz)?;

    if let Ok(ts) = trimmed.parse::<Timestamp>() {
        return Ok(ts.to_zoned_datetime(target_tz));
    }
    if let Ok(dt) = trimmed.parse::<DateTime>() {
        return dt
            .to_zoned_datetime(target_tz)
            .map_err(|e| format!("ERR:failed to interpret datetime '{trimmed}': {e}"));
    }
    if let Ok(d) = trimmed.parse::<Date>() {
        return midnight_zdt(d, &target_tz).map_err(|e| format!("ERR:{e}"));
    }

    Err(format!(
        "ERR:invalid date/time string '{trimmed}'; expected RFC 9557, RFC 3339, YYYY-MM-DD, or YYYY-MM-DD HH:mm"
    ))
}

fn parse_span_input(raw_json: &str) -> Result<Span, String> {
    let val: Value = serde_json::from_str(raw_json)
        .map_err(|e| format!("ERR:invalid span argument: {e}"))?;
    if let Some(s) = val.as_str() {
        return Span::from_str(s.trim()).map_err(|e| format!("ERR:invalid ISO span '{s}': {e}"));
    }
    let Some(obj) = val.as_object() else {
        return Err("ERR:span must be an ISO duration string or duration object".to_string());
    };
    let mut span = Span::new();
    let get_i64 = |k: &str| -> Result<Option<i64>, String> {
        let Some(v) = obj.get(k) else {
            return Ok(None);
        };
        if v.is_null() {
            return Ok(None);
        }
        v.as_i64()
            .or_else(|| v.as_f64().map(|f| f as i64))
            .map(Some)
            .ok_or_else(|| format!("ERR:duration field '{k}' must be an integer"))
    };
    if let Some(n) = get_i64("years")? {
        span = span.try_years(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("months")? {
        span = span.try_months(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("weeks")? {
        span = span.try_weeks(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("days")? {
        span = span.try_days(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("hours")? {
        span = span.try_hours(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("minutes")? {
        span = span.try_minutes(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("seconds")? {
        span = span.try_seconds(n).map_err(|e| format!("ERR:{e}"))?;
    }
    if let Some(n) = get_i64("milliseconds")? {
        span = span.try_milliseconds(n).map_err(|e| format!("ERR:{e}"))?;
    }
    Ok(span)
}

fn parse_largest_unit(raw: Option<&str>) -> Result<Unit, String> {
    match raw.map(str::trim).filter(|s| !s.is_empty()).unwrap_or("hour") {
        "year" | "years" => Ok(Unit::Year),
        "month" | "months" => Ok(Unit::Month),
        "week" | "weeks" => Ok(Unit::Week),
        "day" | "days" => Ok(Unit::Day),
        "hour" | "hours" => Ok(Unit::Hour),
        "minute" | "minutes" => Ok(Unit::Minute),
        "second" | "seconds" => Ok(Unit::Second),
        "millisecond" | "milliseconds" => Ok(Unit::Millisecond),
        other => Err(format!("ERR:unsupported unit '{other}'")),
    }
}

fn ok_json(val: Value) -> String {
    json!({ "ok": true, "data": val }).to_string()
}

fn err_json(msg: &str) -> String {
    let cleaned = msg.strip_prefix("ERR:").unwrap_or(msg);
    json!({ "ok": false, "error": cleaned }).to_string()
}

fn register_time_natives<'js>(ctx: &Ctx<'js>, defaults: StdTimeDefaults) -> QjsResult<()> {
    let g = ctx.globals();

    let d_now = defaults.clone();
    g.set(
        "__marklet_std_time_now",
        Function::new(ctx.clone(), move |tz: Option<String>| -> String {
            match resolve_tz(tz.as_deref(), &d_now.timezone) {
                Ok(zone) => ok_json(serialize_zdt(&Timestamp::now().to_zoned_datetime(zone))),
                Err(e) => err_json(&e),
            }
        })?,
    )?;

    let d_parse = defaults.clone();
    g.set(
        "__marklet_std_time_parse",
        Function::new(ctx.clone(), move |text: String, tz: Option<String>| -> String {
            match parse_zoned_input(&text, tz.as_deref(), &d_parse.timezone) {
                Ok(zdt) => ok_json(serialize_zdt(&zdt)),
                Err(e) => err_json(&e),
            }
        })?,
    )?;

    let d_range = defaults.clone();
    g.set(
        "__marklet_std_time_range",
        Function::new(
            ctx.clone(),
            move |keyword: String, opts_json: String| -> String {
                let opts: Value = serde_json::from_str(&opts_json).unwrap_or(Value::Null);
                let req_tz = opts.get("tz").and_then(|v| v.as_str());
                let ws = match opts.get("weekStart").and_then(|v| v.as_str()) {
                    Some("monday") => WeekStart::Monday,
                    Some("sunday") => WeekStart::Sunday,
                    Some(other) => {
                        return err_json(&format!(
                            "weekStart must be 'monday' or 'sunday', got '{other}'"
                        ));
                    }
                    None => d_range.week_start,
                };
                let zdt = if let Some(now_str) = opts.get("nowStr").and_then(|v| v.as_str()) {
                    match parse_zoned_input(now_str, req_tz, &d_range.timezone) {
                        Ok(z) => z,
                        Err(e) => return err_json(&e),
                    }
                } else {
                    match resolve_tz(req_tz, &d_range.timezone) {
                        Ok(zone) => Timestamp::now().to_zoned_datetime(zone),
                        Err(e) => return err_json(&e),
                    }
                };
                match compute_time_range_bounds(&keyword, &zdt, ws) {
                    Ok((start, end, label)) => ok_json(json!({
                        "start": serialize_zdt(&start),
                        "end": serialize_zdt(&end),
                        "label": label,
                    })),
                    Err(e) => err_json(&e),
                }
            },
        )?,
    )?;

    g.set(
        "__marklet_std_time_arith",
        Function::new(
            ctx.clone(),
            |zdt_str: String, subtract: bool, span_json: String| -> String {
                let zdt = match zdt_str.parse::<ZonedDateTime>() {
                    Ok(z) => z,
                    Err(e) => return err_json(&format!("invalid Zoned state: {e}")),
                };
                let span = match parse_span_input(&span_json) {
                    Ok(s) => s,
                    Err(e) => return err_json(&e),
                };
                let res = if subtract {
                    zdt.checked_sub(span)
                } else {
                    zdt.checked_add(span)
                };
                match res {
                    Ok(next) => ok_json(serialize_zdt(&next)),
                    Err(e) => err_json(&format!("time arithmetic overflow: {e}")),
                }
            },
        )?,
    )?;

    let d_start = defaults;
    g.set(
        "__marklet_std_time_start_of",
        Function::new(ctx.clone(), move |zdt_str: String, unit: String| -> String {
            let zdt = match zdt_str.parse::<ZonedDateTime>() {
                Ok(z) => z,
                Err(e) => return err_json(&format!("invalid Zoned state: {e}")),
            };
            let tz = zdt.time_zone();
            let d = zdt.date();
            let next = match unit.trim() {
                "day" => midnight_zdt(d, tz),
                "week" => {
                    let offset = days_since_week_start(d.weekday(), d_start.week_start);
                    d.checked_sub(offset.days())
                        .map_err(|e| e.to_string())
                        .and_then(|start_d| midnight_zdt(start_d, tz))
                }
                "month" => midnight_zdt(d.first_of_month(), tz),
                "quarter" => {
                    let qm = quarter_start_month(d.month());
                    midnight_zdt(date(d.year(), qm, 1), tz)
                }
                "year" => midnight_zdt(d.first_of_year(), tz),
                other => Err(format!("unsupported startOf unit '{other}'")),
            };
            match next {
                Ok(res) => ok_json(serialize_zdt(&res)),
                Err(e) => err_json(&e),
            }
        })?,
    )?;

    g.set(
        "__marklet_std_time_format",
        Function::new(ctx.clone(), |zdt_str: String, fmt: String| -> String {
            let zdt = match zdt_str.parse::<ZonedDateTime>() {
                Ok(z) => z,
                Err(e) => return err_json(&format!("invalid Zoned state: {e}")),
            };
            match jiff::fmt::strtime::format(&fmt, &zdt) {
                Ok(s) => ok_json(Value::String(s)),
                Err(e) => err_json(&format!("invalid strftime format '{fmt}': {e}")),
            }
        })?,
    )?;

    g.set(
        "__marklet_std_time_with_tz",
        Function::new(ctx.clone(), |zdt_str: String, tz: String| -> String {
            let zdt = match zdt_str.parse::<ZonedDateTime>() {
                Ok(z) => z,
                Err(e) => return err_json(&format!("invalid Zoned state: {e}")),
            };
            let Some(zone) = parse_iana_timezone(tz.trim()) else {
                return err_json(&format!("unknown IANA timezone '{tz}'"));
            };
            ok_json(serialize_zdt(&zdt.with_time_zone(zone)))
        })?,
    )?;

    g.set(
        "__marklet_std_time_until",
        Function::new(
            ctx.clone(),
            |zdt_a: String, zdt_b: String, largest: Option<String>| -> String {
                let a = match zdt_a.parse::<ZonedDateTime>() {
                    Ok(z) => z,
                    Err(e) => return err_json(&format!("invalid Zoned state: {e}")),
                };
                let b = match zdt_b.parse::<ZonedDateTime>() {
                    Ok(z) => z,
                    Err(e) => return err_json(&format!("invalid other Zoned: {e}")),
                };
                let unit = match parse_largest_unit(largest.as_deref()) {
                    Ok(u) => u,
                    Err(e) => return err_json(&e),
                };
                match a.until((unit, &b)) {
                    Ok(span) => {
                        let total_ms = b.timestamp().as_millisecond() - a.timestamp().as_millisecond();
                        ok_json(json!({
                            "years": span.get_years(),
                            "months": span.get_months(),
                            "weeks": span.get_weeks(),
                            "days": span.get_days(),
                            "hours": span.get_hours(),
                            "minutes": span.get_minutes(),
                            "seconds": span.get_seconds(),
                            "milliseconds": span.get_milliseconds(),
                            "totalMs": total_ms as f64,
                            "str": span.to_string(),
                        }))
                    }
                    Err(e) => err_json(&format!("until failed: {e}")),
                }
            },
        )?,
    )?;

    Ok(())
}

/// Register native Rust backing functions for `marklet:std/*` modules.
pub fn register_std_natives<'js>(
    ctx: &Ctx<'js>,
    default_tz: &str,
    default_week_start: WeekStart,
) -> QjsResult<()> {
    let defaults = StdTimeDefaults {
        timezone: default_tz.to_string(),
        week_start: default_week_start,
    };
    register_time_natives(ctx, defaults)?;
    register_crypto_text_schema_natives(ctx)?;
    Ok(())
}

/// Compile a requested `marklet:std/*` module in QuickJS (loaded from pre-compiled bytecode).
pub fn load_std_module<'js>(ctx: &Ctx<'js>, name: &str) -> QjsResult<Module<'js, Declared>> {
    use crate::registry::ts_sandbox::compile_module_bytecode;

    let bytes: &[u8] = match name {
        "marklet:std/time" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/time", STD_TIME_JS))
        }
        "marklet:std/table" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/table", STD_TABLE_JS))
        }
        "marklet:std/csv" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/csv", STD_CSV_JS))
        }
        "marklet:std/text" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/text", STD_TEXT_JS))
        }
        "marklet:std/crypto" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/crypto", STD_CRYPTO_JS))
        }
        "marklet:std/schema" => {
            static BC: OnceLock<Vec<u8>> = OnceLock::new();
            BC.get_or_init(|| compile_module_bytecode("marklet:std/schema", STD_SCHEMA_JS))
        }
        _ => {
            return Err(QjsError::new_loading_message(
                name,
                "unknown marklet:std module",
            ));
        }
    };
    // SAFETY: `bytes` are compiled in-process by `compile_module_bytecode`.
    unsafe { Module::load(ctx.clone(), bytes) }
}
