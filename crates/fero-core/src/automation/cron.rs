//! Lightweight 5-field (or 6-field) UTC cron matcher for deterministic scheduling.

use chrono::{DateTime, Datelike, Timelike, Utc};

/// Evaluate whether `expr` (standard 5-field `min hour dom month dow` or 6-field `sec min hour dom month dow`)
/// matches `dt` at minute granularity.
pub fn cron_matches(expr: &str, dt: DateTime<Utc>) -> bool {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    let (min_f, hour_f, dom_f, month_f, dow_f) = match fields.len() {
        5 => (fields[0], fields[1], fields[2], fields[3], fields[4]),
        6 => (fields[1], fields[2], fields[3], fields[4], fields[5]),
        _ => return false,
    };

    field_matches(min_f, dt.minute(), 0, 59)
        && field_matches(hour_f, dt.hour(), 0, 23)
        && field_matches(dom_f, dt.day(), 1, 31)
        && field_matches(month_f, dt.month(), 1, 12)
        && field_matches(dow_f, dt.weekday().num_days_from_sunday(), 0, 6)
}

fn field_matches(field: &str, value: u32, min: u32, max: u32) -> bool {
    for part in field.split(',') {
        let part = part.trim();
        if part == "*" {
            return true;
        }
        let (range_part, step) = if let Some((r, s)) = part.split_once('/') {
            let Ok(step_val) = s.parse::<u32>() else {
                continue;
            };
            if step_val == 0 {
                continue;
            }
            (r, step_val)
        } else {
            (part, 1)
        };

        if range_part == "*" {
            if (value - min) % step == 0 {
                return true;
            }
            continue;
        }

        if let Some((a, b)) = range_part.split_once('-') {
            let (Ok(start), Ok(end)) = (a.parse::<u32>(), b.parse::<u32>()) else {
                continue;
            };
            if value >= start && value <= end && (value - start) % step == 0 {
                return true;
            }
        } else if let Ok(exact) = range_part.parse::<u32>() {
            if exact >= min && exact <= max && value == exact {
                return true;
            }
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeZone;

    #[test]
    fn matches_standard_cron_expressions() {
        let dt = Utc.with_ymd_and_hms(2026, 12, 24, 14, 30, 0).unwrap();
        assert!(cron_matches("*/5 * * * *", dt));
        assert!(cron_matches("30 14 * * *", dt));
        assert!(!cron_matches("31 14 * * *", dt));
        assert!(cron_matches("0,30 12-16 * 12 *", dt));
    }
}
