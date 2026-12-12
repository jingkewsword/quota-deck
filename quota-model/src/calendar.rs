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
    let start = reset_at.checked_sub(period_ms)?;
    if !(1..=WEEK).contains(&period_ms) {
        return None;
    }
    let x = |t| ((t - start) as f64 / period_ms as f64) as f32;
    let mut cursor = start;
    let mut out = Vec::new();
    while cursor < reset_at && out.len() < 16 {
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
