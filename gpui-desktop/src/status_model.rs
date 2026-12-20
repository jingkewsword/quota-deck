//! Pure display status calculations shared by the widget and tests.
use serde_json::Value;
use std::collections::BTreeMap;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

pub fn refresh_countdown(next: u64, now: u64) -> String {
    let left = next.saturating_sub(now);
    if left == 0 { return "即将刷新".into() }
    let minutes = left.saturating_add(30_000) / 60_000;
    if minutes >= 1 { format!("{minutes} 分钟后刷新") } else { "1 分钟内刷新".into() }
}

pub fn reset_countdown(end: u64, now: u64) -> String {
    if end <= now { return "即将重置".into(); }
    let minutes = (end - now) / 60_000;
    let days = minutes / 1440;
    let hours = (minutes % 1440) / 60;
    let minutes = minutes % 60;
    if days > 0 { format!("{days}天{hours:02}小时{minutes:02}分后重置") }
    else { format!("{hours}小时{minutes:02}分后重置") }
}

/// The shared core returns epoch milliseconds, RFC 3339 strings, or null.
fn expiry_values(expiries: &Value) -> impl Iterator<Item = u64> + '_ {
    expiries.as_array().into_iter().flatten().filter_map(|value| {
        value.as_u64().or_else(|| {
            let date = chrono::DateTime::parse_from_rfc3339(value.as_str()?).ok()?;
            u64::try_from(date.timestamp_millis()).ok()
        })
    })
}

pub fn credit_expiring_soon(expiries: &Value, now: u64) -> bool {
    expiry_values(expiries).any(|time| time > now && time.saturating_sub(now) <= DAY)
}

pub fn credit_expiry_label(expiries: &Value, now: u64) -> String {
    let next = expiry_values(expiries).min();
    let Some(next) = next else { return "重置券到期时间未知".into() };
    let left = next.saturating_sub(now);
    if left == 0 { "重置券即将到期".into() }
    else if left >= DAY { format!("重置券到期 · {} 天后", left / DAY) }
    else if left >= HOUR { format!("重置券到期 · {} 小时后", left / HOUR) }
    else { "重置券 1 小时内到期".into() }
}

/// Match the original: one future expiry per period-relative day, before reset.
pub fn credit_markers(expiries: &Value, now: u64, start: u64, end: u64) -> Vec<(f32, u64)> {
    if end <= start { return Vec::new(); }
    let mut values: Vec<_> = expiry_values(expiries)
        .filter(|&time| time > now && time >= start && time < end).collect();
    values.sort_unstable();
    values.dedup_by_key(|time| (*time - start) / DAY);
    values.into_iter().map(|time| (((time - start) as f64 / (end - start) as f64) as f32, time)).collect()
}

pub fn credit_details(expiries: &Value, count: usize, local_date: impl Fn(u64) -> Option<String>) -> String {
    let mut times: Vec<_> = expiry_values(expiries).collect();
    times.sort_unstable();
    let mut groups = BTreeMap::<String, usize>::new();
    let mut known = 0;
    for time in times.into_iter().take(count) {
        if let Some(date) = local_date(time) {
            *groups.entry(date).or_default() += 1;
            known += 1;
        }
    }
    if known == 0 { return "到期日期未知".into(); }
    let mut lines: Vec<_> = groups.into_iter().map(|(date, total)| format!("{date} · {total} 张")).collect();
    if known < count { lines.push(format!("{} 张到期日期未知", count - known)); }
    format!("重置券到期日期\n{}", lines.join("\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refresh_countdown_tracks_deadline() {
        assert_eq!(refresh_countdown(300_000, 0), "5 分钟后刷新");
        assert_eq!(refresh_countdown(300_000, 60_000), "4 分钟后刷新");
        assert_eq!(refresh_countdown(300_000, 285_000), "1 分钟内刷新");
        assert_eq!(refresh_countdown(300_000, 300_000), "即将刷新");
    }

    #[test]
    fn reset_countdown_preserves_days_hours_and_minutes() {
        assert_eq!(reset_countdown(98_820_000, 0), "1天03小时27分后重置");
        assert_eq!(reset_countdown(13_620_000, 0), "3小时47分后重置");
        assert_eq!(reset_countdown(0, 0), "即将重置");
    }

    #[test]
    fn credit_summary_matches_original_and_handles_core_date_formats() {
        let now = 1_893_456_000_000;
        assert_eq!(credit_expiry_label(&serde_json::json!([null, "bad"]), now), "重置券到期时间未知");
        assert_eq!(credit_expiry_label(&serde_json::json!(["2030-01-03T00:00:00Z"]), now), "重置券到期 · 2 天后");
        assert_eq!(credit_expiry_label(&serde_json::json!([now + 2 * HOUR, now + 3 * DAY]), now), "重置券到期 · 2 小时后");
        assert_eq!(credit_expiry_label(&serde_json::json!([now + 5_000]), now), "重置券 1 小时内到期");
        assert_eq!(credit_expiry_label(&serde_json::json!([now]), now), "重置券即将到期");
    }

    #[test]
    fn markers_keep_only_future_expiries_within_window_and_one_per_day() {
        let start = 10 * DAY;
        let now = start + HOUR;
        let end = start + 3 * DAY;
        let expiries = serde_json::json!([now, start + 2 * HOUR, start + 3 * HOUR,
            start + DAY + HOUR, end, null]);
        let markers = credit_markers(&expiries, now, start, end);
        assert_eq!(markers.len(), 2);
        assert_eq!(markers[0].1, start + 2 * HOUR);
        assert_eq!(markers[1].1, start + DAY + HOUR);
    }
}
