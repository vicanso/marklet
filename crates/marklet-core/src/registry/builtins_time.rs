use jiff::civil::{date, Date, Weekday};
use jiff::tz::TimeZone;
use jiff::{ToSpan, ZonedDateTime};
use serde_json::{json, Value};

use crate::config::workspace::WeekStart;

pub(crate) fn days_since_week_start(w: Weekday, week_start: WeekStart) -> i64 {
    let mon_zero = match w {
        Weekday::Monday => 0,
        Weekday::Tuesday => 1,
        Weekday::Wednesday => 2,
        Weekday::Thursday => 3,
        Weekday::Friday => 4,
        Weekday::Saturday => 5,
        Weekday::Sunday => 6,
    };
    match week_start {
        WeekStart::Monday => mon_zero,
        WeekStart::Sunday => (mon_zero + 1) % 7,
    }
}

pub(crate) fn midnight_zdt(d: Date, tz: &TimeZone) -> Result<ZonedDateTime, String> {
    d.to_zoned_datetime(tz.clone())
        .map_err(|e| format!("invalid date boundary in timezone: {e}"))
}

fn date_bounds(start: Date, end: Date, tz: &TimeZone) -> Result<(ZonedDateTime, ZonedDateTime), String> {
    Ok((midnight_zdt(start, tz)?, midnight_zdt(end, tz)?))
}

pub(crate) fn quarter_start_month(month: i8) -> i8 {
    ((month - 1) / 3) * 3 + 1
}

/// Compute half-open `[start, end)` zoned bounds and label for spec §4.7.3 range keywords.
pub(crate) fn compute_time_range_bounds(
    raw_keyword: &str,
    zdt: &ZonedDateTime,
    week_start: WeekStart,
) -> Result<(ZonedDateTime, ZonedDateTime, String), String> {
    let label = raw_keyword.trim();
    if label.is_empty() {
        return Err("range cannot be empty".to_string());
    }
    let tz = zdt.time_zone();
    let today = zdt.date();
    let map_err = |e: jiff::Error| format!("failed to compute time range '{label}': {e}");

    let (start, end) = match label {
        "today" => date_bounds(today, today.tomorrow().map_err(map_err)?, tz)?,
        "yesterday" => date_bounds(today.yesterday().map_err(map_err)?, today, tz)?,
        "this_week" => {
            let offset = days_since_week_start(today.weekday(), week_start);
            let start_d = today.checked_sub(offset.days()).map_err(map_err)?;
            let end_d = start_d.checked_add(7.days()).map_err(map_err)?;
            date_bounds(start_d, end_d, tz)?
        }
        "last_week" => {
            let offset = days_since_week_start(today.weekday(), week_start);
            let end_d = today.checked_sub(offset.days()).map_err(map_err)?;
            let start_d = end_d.checked_sub(7.days()).map_err(map_err)?;
            date_bounds(start_d, end_d, tz)?
        }
        "this_month" => {
            let start_d = today.first_of_month();
            let end_d = today.last_of_month().tomorrow().map_err(map_err)?;
            date_bounds(start_d, end_d, tz)?
        }
        "last_month" => {
            let end_d = today.first_of_month();
            let start_d = end_d.yesterday().map_err(map_err)?.first_of_month();
            date_bounds(start_d, end_d, tz)?
        }
        "this_quarter" => {
            let qm = quarter_start_month(today.month());
            let start_d = date(today.year(), qm, 1);
            let end_d = if qm == 10 {
                date(today.year() + 1, 1, 1)
            } else {
                date(today.year(), qm + 3, 1)
            };
            date_bounds(start_d, end_d, tz)?
        }
        "last_quarter" => {
            let qm = quarter_start_month(today.month());
            let end_d = date(today.year(), qm, 1);
            let start_d = if qm == 1 {
                date(today.year() - 1, 10, 1)
            } else {
                date(today.year(), qm - 3, 1)
            };
            date_bounds(start_d, end_d, tz)?
        }
        "this_year" => {
            let start_d = today.first_of_year();
            let end_d = today.last_of_year().tomorrow().map_err(map_err)?;
            date_bounds(start_d, end_d, tz)?
        }
        "last_year" => {
            let end_d = today.first_of_year();
            let start_d = end_d.yesterday().map_err(map_err)?.first_of_year();
            date_bounds(start_d, end_d, tz)?
        }
        _ => {
            if let Some(num) = label
                .strip_prefix("last_")
                .and_then(|s| s.strip_suffix("_days"))
            {
                let n: i64 = num
                    .parse()
                    .map_err(|_| format!("invalid day count in range '{label}'"))?;
                if !(1..=366).contains(&n) {
                    return Err(format!(
                        "range '{label}' day count must be between 1 and 366"
                    ));
                }
                let start = zdt.checked_sub(n.days()).map_err(map_err)?;
                (start, zdt.clone())
            } else if let Some(num) = label
                .strip_prefix("last_")
                .and_then(|s| s.strip_suffix("_hours"))
            {
                let n: i64 = num
                    .parse()
                    .map_err(|_| format!("invalid hour count in range '{label}'"))?;
                if !(1..=720).contains(&n) {
                    return Err(format!(
                        "range '{label}' hour count must be between 1 and 720"
                    ));
                }
                let start = zdt.checked_sub(n.hours()).map_err(map_err)?;
                (start, zdt.clone())
            } else {
                return Err(format!("unsupported range keyword '{label}'"));
            }
        }
    };

    Ok((start, end, label.to_string()))
}

/// Compute a half-open `[start, end)` zoned range for spec §4.7.3 keywords.
pub(super) fn compute_time_range(
    raw_keyword: &str,
    zdt: &ZonedDateTime,
    week_start: WeekStart,
) -> Result<Value, String> {
    let (start, end, label) = compute_time_range_bounds(raw_keyword, zdt, week_start)?;
    Ok(json!({
        "start": start.to_string(),
        "end": end.to_string(),
        "label": label,
    }))
}
