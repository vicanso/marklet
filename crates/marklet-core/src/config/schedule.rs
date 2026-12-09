use chrono::{DateTime, Datelike, Duration as ChronoDuration, Local, TimeZone, Timelike, Utc};
use serde::{Deserialize, Deserializer, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkflowScheduleInput {
    Shorthand(String),
    Detailed(WorkflowScheduleSpec),
}

fn deserialize_days_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum DaysInput {
        One(String),
        Many(Vec<String>),
    }
    let opt = Option::<DaysInput>::deserialize(deserializer)?;
    Ok(match opt {
        None => Vec::new(),
        Some(DaysInput::One(s)) => {
            let trimmed = s.trim();
            if trimmed.is_empty() {
                Vec::new()
            } else {
                vec![trimmed.to_string()]
            }
        }
        Some(DaysInput::Many(v)) => v,
    })
}

fn normalize_network_list(items: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for raw in items {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        if seen.insert(trimmed.to_string()) {
            out.push(trimmed.to_string());
        }
    }
    out
}

fn deserialize_network_vec<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum NetworkInput {
        One(String),
        Many(Vec<String>),
    }
    let opt = Option::<NetworkInput>::deserialize(deserializer)?;
    Ok(match opt {
        None => Vec::new(),
        Some(NetworkInput::One(s)) => normalize_network_list(&[s]),
        Some(NetworkInput::Many(v)) => normalize_network_list(&v),
    })
}

fn serialize_network_vec<S>(networks: &[String], serializer: S) -> Result<S::Ok, S::Error>
where
    S: serde::Serializer,
{
    if networks.len() == 1 {
        serializer.serialize_str(&networks[0])
    } else {
        networks.serialize(serializer)
    }
}

fn is_empty_object(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Object(m) => m.is_empty(),
        _ => false,
    }
}

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ScheduleRuleSpec {
    #[serde(
        default,
        deserialize_with = "deserialize_days_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub days: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowScheduleSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_input", skip_serializing_if = "is_empty_object")]
    pub input: Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rules: Option<Vec<ScheduleRuleSpec>>,
    #[serde(
        default,
        alias = "networks",
        deserialize_with = "deserialize_network_vec",
        serialize_with = "serialize_network_vec",
        skip_serializing_if = "Vec::is_empty"
    )]
    pub network: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub catch_up: bool,
}

impl Default for WorkflowScheduleSpec {
    fn default() -> Self {
        Self {
            cron: None,
            every: None,
            enabled: true,
            input: default_input(),
            rules: None,
            network: Vec::new(),
            catch_up: false,
        }
    }
}

fn default_enabled() -> bool {
    true
}

fn default_input() -> Value {
    Value::Object(serde_json::Map::new())
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScheduleKind {
    IntervalSecs(u64),
    Cron(String),
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NormalizedScheduleRule {
    pub expression: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub every: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    #[serde(default)]
    pub days: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    pub kind: ScheduleKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    #[serde(skip)]
    pub days_mask: u8,
    #[serde(skip)]
    pub window_mins: Option<(u16, u16)>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedSchedule {
    pub expression: String,
    pub enabled: bool,
    pub kind: ScheduleKind,
    pub input: Value,
    #[serde(default)]
    pub rules: Vec<NormalizedScheduleRule>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub network: Vec<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub catch_up: bool,
}

/// Deterministic persistence key for a single Schedule Rule inside `schedule_rule_state`.
pub fn schedule_rule_key(rule_index: usize, rule: &NormalizedScheduleRule) -> String {
    match &rule.kind {
        ScheduleKind::IntervalSecs(secs) => format!("r{rule_index}:every:{secs}s"),
        ScheduleKind::Cron(expr) => {
            let norm = expr.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("r{rule_index}:cron:{norm}")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleEvaluation {
    pub rule_index: Option<usize>,
    pub rule_label: Option<String>,
    pub in_silent_window: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScheduleFirePreview {
    pub fire_at: String,
    pub rule_index: usize,
    pub rule_label: String,
}

const ALL_DAYS_MASK: u8 = 0b0111_1111;

pub fn format_rule_label(rule: &NormalizedScheduleRule) -> String {
    let mut parts: Vec<String> = Vec::new();
    if !rule.days.is_empty() {
        parts.push(rule.days.join(","));
    }
    if let Some(w) = &rule.window {
        parts.push(w.clone());
    }
    parts.push(rule.expression.clone());
    parts.join(" ")
}

fn summarize_rules_expression(rules: &[NormalizedScheduleRule]) -> String {
    let Some(first) = rules.first() else {
        return String::new();
    };
    if rules.len() == 1 && first.days.is_empty() && first.window.is_none() {
        return first.expression.clone();
    }
    let first_label = format_rule_label(first);
    if rules.len() == 1 {
        first_label
    } else {
        format!("{first_label}; +{}", rules.len() - 1)
    }
}

fn parse_rule_spec(spec: &ScheduleRuleSpec) -> Result<NormalizedScheduleRule, String> {
    let cron = spec
        .cron
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let every = spec
        .every
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let (expression, every_opt, cron_opt, kind) = match (cron, every) {
        (Some(_), Some(_)) => {
            return Err("schedule rule cannot specify both `cron` and `every`".to_string())
        }
        (None, None) => {
            return Err("schedule rule must specify either `cron` or `every`".to_string())
        }
        (Some(c), None) => {
            validate_cron(c)?;
            (
                c.to_string(),
                None,
                Some(c.to_string()),
                ScheduleKind::Cron(c.to_string()),
            )
        }
        (None, Some(e)) => {
            let secs = parse_interval_expr(e)?.ok_or_else(|| {
                format!("invalid interval `{e}` (use e.g. `every 5m` or `30s`)")
            })?;
            (
                e.to_string(),
                Some(e.to_string()),
                None,
                ScheduleKind::IntervalSecs(secs),
            )
        }
    };

    let (days, days_mask) = parse_days_mask(&spec.days)?;
    let (window, window_mins) = match spec
        .window
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        None => (None, None),
        Some(raw_w) => {
            let (norm, bounds) = parse_window_mins(raw_w)?;
            (Some(norm), Some(bounds))
        }
    };

    let input = match &spec.input {
        None | Some(Value::Null) => None,
        Some(Value::Object(m)) if m.is_empty() => None,
        Some(v @ Value::Object(_)) => Some(v.clone()),
        Some(_) => return Err("schedule rule `input` must be a JSON object".to_string()),
    };

    Ok(NormalizedScheduleRule {
        expression,
        every: every_opt,
        cron: cron_opt,
        days,
        window,
        kind,
        input,
        days_mask,
        window_mins,
    })
}

pub fn parse_schedule(input: &WorkflowScheduleInput) -> Result<NormalizedSchedule, String> {
    match input {
        WorkflowScheduleInput::Shorthand(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err("schedule cannot be empty".to_string());
            }
            let rule = if let Some(secs) = parse_interval_expr(trimmed)? {
                NormalizedScheduleRule {
                    expression: trimmed.to_string(),
                    every: Some(trimmed.to_string()),
                    cron: None,
                    days: Vec::new(),
                    window: None,
                    kind: ScheduleKind::IntervalSecs(secs),
                    input: None,
                    days_mask: ALL_DAYS_MASK,
                    window_mins: None,
                }
            } else {
                validate_cron(trimmed)?;
                NormalizedScheduleRule {
                    expression: trimmed.to_string(),
                    every: None,
                    cron: Some(trimmed.to_string()),
                    days: Vec::new(),
                    window: None,
                    kind: ScheduleKind::Cron(trimmed.to_string()),
                    input: None,
                    days_mask: ALL_DAYS_MASK,
                    window_mins: None,
                }
            };
            let kind = rule.kind.clone();
            Ok(NormalizedSchedule {
                expression: trimmed.to_string(),
                enabled: true,
                kind,
                input: default_input(),
                rules: vec![rule],
                network: Vec::new(),
                catch_up: false,
            })
        }
        WorkflowScheduleInput::Detailed(spec) => {
            let network = normalize_network_list(&spec.network);
            for net_name in &network {
                if !crate::config::networks::is_valid_network_name(net_name) {
                    return Err(format!(
                        "invalid schedule network `{net_name}` (use 1-64 chars of `[a-z0-9_-]`, starting with a letter or digit)"
                    ));
                }
            }
            let cron = spec
                .cron
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let every = spec
                .every
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let base_input = match &spec.input {
                Value::Null => default_input(),
                Value::Object(_) => spec.input.clone(),
                _ => return Err("schedule `input` must be a JSON object".to_string()),
            };

            if let Some(rule_specs) = &spec.rules {
                if cron.is_some() || every.is_some() {
                    return Err(
                        "schedule cannot specify `rules` together with top-level `cron` or `every`"
                            .to_string(),
                    );
                }
                if rule_specs.is_empty() {
                    return Err("schedule `rules` must contain at least one rule".to_string());
                }
                let mut rules = Vec::with_capacity(rule_specs.len());
                for (idx, r) in rule_specs.iter().enumerate() {
                    let parsed = parse_rule_spec(r)
                        .map_err(|e| format!("rule #{}: {e}", idx + 1))?;
                    rules.push(parsed);
                }
                let primary_kind = rules[0].kind.clone();
                let expression = summarize_rules_expression(&rules);
                return Ok(NormalizedSchedule {
                    expression,
                    enabled: spec.enabled,
                    kind: primary_kind,
                    input: base_input,
                    rules,
                    network,
                    catch_up: spec.catch_up,
                });
            }

            let single_rule = parse_rule_spec(&ScheduleRuleSpec {
                days: Vec::new(),
                window: None,
                every: every.map(ToString::to_string),
                cron: cron.map(ToString::to_string),
                input: None,
            })?;
            let kind = single_rule.kind.clone();
            let expression = single_rule.expression.clone();
            Ok(NormalizedSchedule {
                expression,
                enabled: spec.enabled,
                kind,
                input: base_input,
                rules: vec![single_rule],
                network,
                catch_up: spec.catch_up,
            })
        }
    }
}

pub fn parse_days_mask(days: &[String]) -> Result<(Vec<String>, u8), String> {
    let mut normalized: Vec<String> = Vec::new();
    let mut mask = 0u8;

    for raw_entry in days {
        for segment in raw_entry.split(',') {
            let trimmed = segment.trim();
            if trimmed.is_empty() {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if let Some((start_s, end_s)) = lower.split_once('-') {
                let start = parse_weekday_token(start_s.trim())?;
                let end = parse_weekday_token(end_s.trim())?;
                let mut d = start;
                loop {
                    mask |= 1u8 << d;
                    if d == end {
                        break;
                    }
                    d = (d + 1) % 7;
                }
                normalized.push(format!(
                    "{}-{}",
                    weekday_short_name(start),
                    weekday_short_name(end)
                ));
            } else {
                let day = parse_weekday_token(&lower)?;
                mask |= 1u8 << day;
                normalized.push(weekday_short_name(day).to_string());
            }
        }
    }

    if normalized.is_empty() {
        Ok((Vec::new(), ALL_DAYS_MASK))
    } else {
        Ok((normalized, mask))
    }
}

fn parse_weekday_token(tok: &str) -> Result<u8, String> {
    match tok {
        "sun" | "sunday" | "0" | "7" => Ok(0),
        "mon" | "monday" | "1" => Ok(1),
        "tue" | "tuesday" | "2" => Ok(2),
        "wed" | "wednesday" | "3" => Ok(3),
        "thu" | "thursday" | "4" => Ok(4),
        "fri" | "friday" | "5" => Ok(5),
        "sat" | "saturday" | "6" => Ok(6),
        _ => Err(format!(
            "invalid weekday `{tok}` in schedule rule `days` (expected mon..sun or 0..7)"
        )),
    }
}

fn weekday_short_name(dow: u8) -> &'static str {
    match dow {
        0 => "sun",
        1 => "mon",
        2 => "tue",
        3 => "wed",
        4 => "thu",
        5 => "fri",
        6 => "sat",
        _ => "sun",
    }
}

pub fn parse_window_mins(raw: &str) -> Result<(String, (u16, u16)), String> {
    let trimmed = raw.trim();
    let Some((start_s, end_s)) = trimmed.split_once('-') else {
        return Err(format!(
            "invalid schedule window `{raw}` (expected `HH:MM-HH:MM`, e.g. `08:00-18:00`)"
        ));
    };
    let (sh, sm) = parse_hh_mm(start_s.trim(), false, raw)?;
    let (eh, em) = parse_hh_mm(end_s.trim(), true, raw)?;
    let start_mins = sh * 60 + sm;
    let end_mins = eh * 60 + em;
    if start_mins == end_mins {
        return Err(format!(
            "invalid schedule window `{raw}`: start and end times cannot be equal"
        ));
    }
    Ok((
        format!("{sh:02}:{sm:02}-{eh:02}:{em:02}"),
        (start_mins, end_mins),
    ))
}

fn parse_hh_mm(part: &str, allow_2400: bool, full: &str) -> Result<(u16, u16), String> {
    let Some((h_str, m_str)) = part.split_once(':') else {
        return Err(format!(
            "invalid time `{part}` in schedule window `{full}` (expected `HH:MM`)"
        ));
    };
    if h_str.len() != 2 || m_str.len() != 2 {
        return Err(format!(
            "invalid time `{part}` in schedule window `{full}` (expected 2-digit `HH:MM`)"
        ));
    }
    let h: u16 = h_str
        .parse()
        .map_err(|_| format!("invalid hour `{h_str}` in schedule window `{full}`"))?;
    let m: u16 = m_str
        .parse()
        .map_err(|_| format!("invalid minute `{m_str}` in schedule window `{full}`"))?;
    if allow_2400 && h == 24 && m == 0 {
        return Ok((24, 0));
    }
    if h > 23 || m > 59 {
        return Err(format!(
            "time `{part}` out of bounds in schedule window `{full}`"
        ));
    }
    Ok((h, m))
}

pub fn rule_matches_dt(rule: &NormalizedScheduleRule, dt: &DateTime<Local>) -> bool {
    let mask = if rule.days_mask == 0 && rule.days.is_empty() {
        ALL_DAYS_MASK
    } else if rule.days_mask == 0 {
        parse_days_mask(&rule.days).map(|(_, m)| m).unwrap_or(ALL_DAYS_MASK)
    } else {
        rule.days_mask
    };
    let dow = dt.weekday().num_days_from_sunday() as u8;
    if (mask & (1u8 << dow)) == 0 {
        return false;
    }

    let bounds = rule.window_mins.or_else(|| {
        rule.window
            .as_deref()
            .and_then(|w| parse_window_mins(w).ok().map(|(_, b)| b))
    });
    match bounds {
        None => true,
        Some((start, end)) => {
            let now_mins = (dt.hour() * 60 + dt.minute()) as u16;
            if start < end {
                now_mins >= start && now_mins < end
            } else {
                // Cross-midnight half-open window: e.g. 22:00-06:00 matches >=22:00 or <06:00.
                now_mins >= start || now_mins < end
            }
        }
    }
}

/// Evaluates which ordered Schedule Rule governs `dt` in local machine time (first-match wins).
pub fn evaluate_schedule_at(
    sched: &NormalizedSchedule,
    dt: &DateTime<Local>,
) -> ScheduleEvaluation {
    if !sched.enabled {
        return ScheduleEvaluation {
            rule_index: None,
            rule_label: None,
            in_silent_window: false,
        };
    }
    for (idx, rule) in sched.rules.iter().enumerate() {
        if rule_matches_dt(rule, dt) {
            return ScheduleEvaluation {
                rule_index: Some(idx),
                rule_label: Some(format_rule_label(rule)),
                in_silent_window: false,
            };
        }
    }
    ScheduleEvaluation {
        rule_index: None,
        rule_label: None,
        in_silent_window: true,
    }
}

/// Shallow-merges the active rule's optional `input` object onto the schedule's base `input`.
pub fn effective_rule_input(sched: &NormalizedSchedule, rule_idx: usize) -> Value {
    let mut base = match &sched.input {
        Value::Object(map) => map.clone(),
        _ => serde_json::Map::new(),
    };
    if let Some(rule) = sched.rules.get(rule_idx) {
        if let Some(Value::Object(overrides)) = &rule.input {
            for (k, v) in overrides {
                base.insert(k.clone(), v.clone());
            }
        }
    }
    Value::Object(base)
}

fn collect_boundary_minutes(sched: &NormalizedSchedule) -> Vec<u16> {
    let mut mins: Vec<u16> = vec![0];
    for rule in &sched.rules {
        let bounds = rule.window_mins.or_else(|| {
            rule.window
                .as_deref()
                .and_then(|w| parse_window_mins(w).ok().map(|(_, b)| b))
        });
        if let Some((start, end)) = bounds {
            if start < 1440 {
                mins.push(start);
            }
            if end < 1440 {
                mins.push(end);
            }
        }
    }
    mins.sort_unstable();
    mins.dedup();
    mins
}

fn next_rule_boundary_after(dt: &DateTime<Local>, boundaries: &[u16]) -> DateTime<Local> {
    let cur_secs_in_day = dt.hour() * 3600 + dt.minute() * 60 + dt.second();
    let date = dt.date_naive();
    for &b_min in boundaries {
        let b_secs = (b_min as u32) * 60;
        if b_secs > cur_secs_in_day {
            if let Some(naive) = date.and_hms_opt((b_min / 60) as u32, (b_min % 60) as u32, 0) {
                if let Some(local_dt) = resolve_local_datetime(naive) {
                    if local_dt > *dt {
                        return local_dt;
                    }
                }
            }
        }
    }
    if let Some(next_day) = date.succ_opt() {
        if let Some(naive) = next_day.and_hms_opt(0, 0, 0) {
            if let Some(local_dt) = resolve_local_datetime(naive) {
                if local_dt > *dt {
                    return local_dt;
                }
            }
        }
    }
    *dt + ChronoDuration::hours(1)
}

fn resolve_local_datetime(naive: chrono::NaiveDateTime) -> Option<DateTime<Local>> {
    match Local.from_local_datetime(&naive) {
        chrono::LocalResult::Single(dt) => Some(dt),
        chrono::LocalResult::Ambiguous(a, _) => Some(a),
        chrono::LocalResult::None => {
            // Spring-forward DST gap: step forward 1 hour to the next valid local instant.
            let shifted = naive + ChronoDuration::hours(1);
            Local.from_local_datetime(&shifted).earliest()
        }
    }
}

/// Predicts the next `count` (capped at 10) fire timestamps across rule windows/days
/// using half-open `[start, end)` semantics and a shared `last_fire` clock.
pub fn preview_next_fires(
    sched: &NormalizedSchedule,
    from: &DateTime<Local>,
    count: usize,
) -> Vec<ScheduleFirePreview> {
    preview_next_fires_with_last_fire(sched, from, None, count)
}

/// Predicts the next `count` (capped at 10) fire timestamps starting from `from`,
/// optionally anchored to an observed `last_fire` timestamp for the shared clock.
pub fn preview_next_fires_with_last_fire(
    sched: &NormalizedSchedule,
    from: &DateTime<Local>,
    last_fire_opt: Option<&DateTime<Local>>,
    count: usize,
) -> Vec<ScheduleFirePreview> {
    let target_count = count.min(10);
    if target_count == 0 || !sched.enabled || sched.rules.is_empty() {
        return Vec::new();
    }

    let boundaries = collect_boundary_minutes(sched);
    let horizon = *from + ChronoDuration::days(14);
    let mut cursor = *from;
    let mut last_fire = last_fire_opt
        .copied()
        .filter(|dt| dt <= from)
        .unwrap_or(*from);
    let mut last_cron_minute: Option<i64> = last_fire_opt
        .filter(|dt| *dt <= from)
        .map(|dt| dt.timestamp().div_euclid(60));
    let mut results = Vec::with_capacity(target_count);

    for _ in 0..2048 {
        if results.len() >= target_count || cursor > horizon {
            break;
        }
        let next_boundary = next_rule_boundary_after(&cursor, &boundaries);
        let eval = evaluate_schedule_at(sched, &cursor);
        let Some(rule_idx) = eval.rule_index else {
            cursor = next_boundary;
            continue;
        };
        let rule = &sched.rules[rule_idx];
        let rule_label = eval
            .rule_label
            .unwrap_or_else(|| format_rule_label(rule));

        match &rule.kind {
            ScheduleKind::IntervalSecs(secs) => {
                let due_at = last_fire + ChronoDuration::seconds(*secs as i64);
                let candidate = if due_at <= cursor { cursor } else { due_at };
                if candidate < next_boundary {
                    if candidate > horizon {
                        break;
                    }
                    results.push(ScheduleFirePreview {
                        fire_at: candidate.with_timezone(&Utc).to_rfc3339(),
                        rule_index: rule_idx,
                        rule_label,
                    });
                    last_fire = candidate;
                    cursor = candidate + ChronoDuration::seconds(1);
                } else {
                    cursor = next_boundary;
                }
            }
            ScheduleKind::Cron(expr) => {
                let mut scan_ts = cursor.timestamp();
                if cursor.second() > 0 || cursor.nanosecond() > 0 {
                    scan_ts = (scan_ts / 60 + 1) * 60;
                } else {
                    scan_ts = (scan_ts / 60) * 60;
                }
                if let Some(prev_min) = last_cron_minute {
                    let min_allowed_ts = (prev_min + 1) * 60;
                    if scan_ts < min_allowed_ts {
                        scan_ts = min_allowed_ts;
                    }
                }
                let stop_ts = next_boundary.timestamp().min(horizon.timestamp() + 1);
                let mut matched_dt: Option<DateTime<Local>> = None;
                while scan_ts < stop_ts {
                    if let Some(utc_dt) = DateTime::from_timestamp(scan_ts, 0) {
                        let local_dt = utc_dt.with_timezone(&Local);
                        if local_dt >= next_boundary || local_dt > horizon {
                            break;
                        }
                        if cron_matches(expr, &local_dt) {
                            matched_dt = Some(local_dt);
                            break;
                        }
                    }
                    scan_ts += 60;
                }
                if let Some(m_dt) = matched_dt {
                    results.push(ScheduleFirePreview {
                        fire_at: m_dt.with_timezone(&Utc).to_rfc3339(),
                        rule_index: rule_idx,
                        rule_label,
                    });
                    last_fire = m_dt;
                    last_cron_minute = Some(m_dt.timestamp().div_euclid(60));
                    cursor = m_dt + ChronoDuration::seconds(60);
                } else {
                    cursor = next_boundary;
                }
            }
        }
    }

    results
}

fn parse_interval_expr(raw: &str) -> Result<Option<u64>, String> {
    let lower = raw.trim().to_ascii_lowercase();
    let had_every = lower.starts_with("every ");
    let body = lower.strip_prefix("every ").unwrap_or(&lower).trim();
    if body.is_empty() {
        return if had_every {
            Err("interval after `every` cannot be empty".to_string())
        } else {
            Ok(None)
        };
    }

    let (num_str, mult) = if let Some(s) = body.strip_suffix('s') {
        (s.trim(), 1u64)
    } else if let Some(s) = body.strip_suffix('m') {
        (s.trim(), 60u64)
    } else if let Some(s) = body.strip_suffix('h') {
        (s.trim(), 3600u64)
    } else if let Some(s) = body.strip_suffix('d') {
        (s.trim(), 86_400u64)
    } else if had_every {
        return Err(format!(
            "invalid interval `{raw}` (expected suffix `s`, `m`, `h`, or `d`)"
        ));
    } else {
        return Ok(None);
    };

    let Ok(val) = num_str.parse::<u64>() else {
        return if had_every {
            Err(format!("invalid interval number in `{raw}`"))
        } else {
            Ok(None)
        };
    };
    let secs = val.saturating_mul(mult);
    if secs < 5 {
        return Err(format!(
            "schedule interval `{raw}` is too short (minimum is 5s)"
        ));
    }
    Ok(Some(secs))
}

pub fn validate_cron(expr: &str) -> Result<(), String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err(format!(
            "cron expression `{expr}` must have 5 fields (min hour dom mon dow), or use `every 5m`"
        ));
    }
    validate_cron_field(parts[0], 0, 59, false)?;
    validate_cron_field(parts[1], 0, 23, false)?;
    validate_cron_field(parts[2], 1, 31, false)?;
    validate_cron_field(parts[3], 1, 12, false)?;
    validate_cron_field(parts[4], 0, 7, true)?;
    Ok(())
}

pub fn cron_matches(expr: &str, dt: &DateTime<Local>) -> bool {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return false;
    }
    let min = dt.minute() as u32;
    let hour = dt.hour() as u32;
    let dom = dt.day();
    let month = dt.month();
    let dow = dt.weekday().num_days_from_sunday();

    field_matches(parts[0], min, 0, 59, false)
        && field_matches(parts[1], hour, 0, 23, false)
        && field_matches(parts[2], dom, 1, 31, false)
        && field_matches(parts[3], month, 1, 12, false)
        && field_matches(parts[4], dow, 0, 7, true)
}

fn validate_cron_field(field: &str, min: u32, max: u32, is_dow: bool) -> Result<(), String> {
    for item in field.split(',') {
        let item = item.trim();
        if item.is_empty() {
            return Err(format!("empty segment in cron field `{field}`"));
        }
        let (range_part, step_part) = match item.split_once('/') {
            Some((a, b)) => (a, Some(b)),
            None => (item, None),
        };
        if let Some(step_s) = step_part {
            let step: u32 = step_s
                .parse()
                .map_err(|_| format!("invalid step `{step_s}` in cron field `{field}`"))?;
            if step == 0 {
                return Err(format!("cron step cannot be 0 in `{field}`"));
            }
        }
        if range_part == "*" {
            continue;
        }
        if let Some((start_s, end_s)) = range_part.split_once('-') {
            let start = parse_bound(start_s, min, max, is_dow, field)?;
            let end = parse_bound(end_s, min, max, is_dow, field)?;
            if start > end {
                return Err(format!("descending range `{item}` in cron field `{field}`"));
            }
        } else {
            let _ = parse_bound(range_part, min, max, is_dow, field)?;
        }
    }
    Ok(())
}

fn parse_bound(s: &str, min: u32, max: u32, is_dow: bool, full: &str) -> Result<u32, String> {
    let val: u32 = s
        .trim()
        .parse()
        .map_err(|_| format!("invalid value `{s}` in cron field `{full}`"))?;
    if val < min || val > max {
        return Err(format!(
            "value `{val}` out of bounds ({min}..={max}) in cron field `{full}`"
        ));
    }
    if is_dow && val == 7 {
        Ok(7)
    } else {
        Ok(val)
    }
}

fn field_matches(field: &str, value: u32, min: u32, max: u32, is_dow: bool) -> bool {
    for item in field.split(',') {
        let item = item.trim();
        let (range_part, step) = match item.split_once('/') {
            Some((a, b)) => match b.trim().parse::<u32>() {
                Ok(s) if s > 0 => (a.trim(), s),
                _ => return false,
            },
            None => (item, 1),
        };

        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let Ok(s) = a.trim().parse::<u32>() else { return false };
            let Ok(e) = b.trim().parse::<u32>() else { return false };
            (s, e)
        } else {
            let Ok(v) = range_part.trim().parse::<u32>() else { return false };
            (v, v)
        };

        let matches_value = |candidate: u32| -> bool {
            if candidate < start || candidate > end {
                return false;
            }
            (candidate - start) % step == 0
        };

        if matches_value(value) || (is_dow && value == 0 && matches_value(7)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_schedule_catch_up_and_rule_keys() {
        let shorthand = parse_schedule(&WorkflowScheduleInput::Shorthand("0 9 * * *".to_string()))
            .expect("shorthand cron");
        assert!(!shorthand.catch_up);
        assert_eq!(
            schedule_rule_key(0, &shorthand.rules[0]),
            "r0:cron:0 9 * * *"
        );

        let detailed: WorkflowScheduleInput = serde_yaml::from_str(
            r#"
cron: "0  9  * * *"
enabled: true
catch_up: true
"#,
        )
        .expect("detailed yaml");
        let parsed = parse_schedule(&detailed).expect("parse detailed");
        assert!(parsed.catch_up);
        assert_eq!(schedule_rule_key(0, &parsed.rules[0]), "r0:cron:0 9 * * *");

        let multi: WorkflowScheduleInput = serde_yaml::from_str(
            r#"
enabled: true
catch_up: true
rules:
  - window: "09:00-18:00"
    cron: "0 9 * * *"
  - every: "1h"
"#,
        )
        .expect("multi yaml");
        let parsed_multi = parse_schedule(&multi).expect("parse multi");
        assert!(parsed_multi.catch_up);
        assert_eq!(
            schedule_rule_key(0, &parsed_multi.rules[0]),
            "r0:cron:0 9 * * *"
        );
        assert_eq!(
            schedule_rule_key(1, &parsed_multi.rules[1]),
            "r1:every:3600s"
        );
    }
}
