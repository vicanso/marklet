use chrono::{DateTime, Datelike, Local, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WorkflowScheduleInput {
    Shorthand(String),
    Detailed(WorkflowScheduleSpec),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowScheduleSpec {
    #[serde(default)]
    pub cron: Option<String>,
    #[serde(default)]
    pub every: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_input")]
    pub input: Value,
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NormalizedSchedule {
    pub expression: String,
    pub enabled: bool,
    pub kind: ScheduleKind,
    pub input: Value,
}

pub fn parse_schedule(input: &WorkflowScheduleInput) -> Result<NormalizedSchedule, String> {
    match input {
        WorkflowScheduleInput::Shorthand(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err("schedule cannot be empty".to_string());
            }
            if let Some(secs) = parse_interval_expr(trimmed)? {
                return Ok(NormalizedSchedule {
                    expression: trimmed.to_string(),
                    enabled: true,
                    kind: ScheduleKind::IntervalSecs(secs),
                    input: default_input(),
                });
            }
            validate_cron(trimmed)?;
            Ok(NormalizedSchedule {
                expression: trimmed.to_string(),
                enabled: true,
                kind: ScheduleKind::Cron(trimmed.to_string()),
                input: default_input(),
            })
        }
        WorkflowScheduleInput::Detailed(spec) => {
            let cron = spec.cron.as_deref().map(str::trim).filter(|s| !s.is_empty());
            let every = spec.every.as_deref().map(str::trim).filter(|s| !s.is_empty());
            match (cron, every) {
                (Some(_), Some(_)) => {
                    Err("schedule cannot specify both `cron` and `every`".to_string())
                }
                (None, None) => {
                    Err("schedule must specify either `cron` or `every`".to_string())
                }
                (Some(c), None) => {
                    validate_cron(c)?;
                    Ok(NormalizedSchedule {
                        expression: c.to_string(),
                        enabled: spec.enabled,
                        kind: ScheduleKind::Cron(c.to_string()),
                        input: spec.input.clone(),
                    })
                }
                (None, Some(e)) => {
                    let secs = parse_interval_expr(e)?
                        .ok_or_else(|| format!("invalid interval `{e}` (use e.g. `every 5m` or `30s`)"))?;
                    Ok(NormalizedSchedule {
                        expression: e.to_string(),
                        enabled: spec.enabled,
                        kind: ScheduleKind::IntervalSecs(secs),
                        input: spec.input.clone(),
                    })
                }
            }
        }
    }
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
    if secs < 10 {
        return Err(format!(
            "schedule interval `{raw}` is too short (minimum is 10s)"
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
