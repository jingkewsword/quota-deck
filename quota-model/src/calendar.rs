//! Calendar segmentation with caller-provided local dates.
const HOUR: u64 = 3_600_000;
const WEEK: u64 = 168 * HOUR;
type Date = (u16, u16, u16);

pub struct DaySegment {
    pub label: String,
    pub start: f32,
    pub end: f32,
    pub today: bool,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub fn day_segments_with(
    reset_at: u64,
    period_ms: u64,
    now: u64,
    date_at: impl Fn(u64) -> Option<Date>,
) -> Option<Vec<DaySegment>> {
    if !(1..=WEEK).contains(&period_ms) {
        return None;
    }
    split_days(reset_at, period_ms, now, date_at, 16)
}

/// History reports may include up to eight weeks of local dates.
/// The independent single-window chart limit remains one week.
pub fn report_day_segments_with(
    end: u64,
    period_ms: u64,
    now: u64,
    date_at: impl Fn(u64) -> Option<Date>,
) -> Option<Vec<DaySegment>> {
    if !(1..=8 * WEEK).contains(&period_ms) {
        return None;
    }
    split_days(end, period_ms, now, date_at, 58)
}

fn split_days(
    reset_at: u64,
    period_ms: u64,
    now: u64,
    date_at: impl Fn(u64) -> Option<Date>,
    limit: usize,
) -> Option<Vec<DaySegment>> {
    let start = reset_at.checked_sub(period_ms)?;
    let x = |t| ((t - start) as f64 / period_ms as f64) as f32;
    let mut cursor = start;
    let mut out = Vec::new();
    while cursor < reset_at && out.len() < limit {
        let date = date_at(cursor)?;
        let mut last_same = cursor;
        let mut end = reset_at;
        let last_inside = reset_at - 1;
        // Find the local date transition, including 23- and 25-hour DST days.
        while last_same < last_inside {
            let probe = last_same.saturating_add(6 * HOUR).min(last_inside);
            if date_at(probe)? == date {
                last_same = probe;
                continue;
            }
            let mut hi = probe;
            while hi - last_same > 1 {
                let mid = last_same + (hi - last_same) / 2;
                if date_at(mid)? == date {
                    last_same = mid;
                } else {
                    hi = mid;
                }
            }
            end = hi;
            break;
        }
        let (_, month, day) = date;
        out.push(DaySegment {
            label: format!("{month:02}-{day:02}"),
            start: x(cursor),
            end: x(end),
            today: cursor <= now && now < end,
            start_ms: cursor,
            end_ms: end,
        });
        cursor = end;
    }
    (cursor == reset_at).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn month_keeps_partial_days_and_dst_without_extending_widget_windows() {
        let day = 24 * HOUR;
        let start = day / 2;
        let span = 31 * day + HOUR;
        let end = start + span;
        let date = |t: u64| {
            let local = if t >= 2 * day { t - HOUR } else { t };
            Some((
                2026,
                1 + (local / day / 31) as u16,
                1 + (local / day % 31) as u16,
            ))
        };
        let days = report_day_segments_with(end, span, end - 1, date).unwrap();
        assert_eq!(days.len(), 32);
        assert_eq!(days[0].start_ms, start);
        assert_eq!(days[1].end_ms - days[1].start_ms, day + HOUR);
        assert_eq!(days[31].end_ms, end);
        assert!(days[31].today);
        assert!(days.windows(2).all(|d| d[0].end_ms == d[1].start_ms));
        assert!(day_segments_with(end, WEEK + 1, start, date).is_none());
        assert!(report_day_segments_with(9 * WEEK, 8 * WEEK, end, date).is_some());
        assert!(report_day_segments_with(9 * WEEK, 8 * WEEK + 1, end, date).is_none());
    }
}
