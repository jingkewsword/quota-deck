//! Consumption guidance only: no I/O, Windows API, GUI or scripting runtime.
//! Ported from the four-mode Quota Deck prototype (see the repository license).
mod weighted;
use chrono::{Datelike, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, TAU};
pub use weighted::WeightedOptions;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
const BIN: i64 = HOUR / 4;
const MAX_SAMPLES: usize = 2 * 28 * 24 * 60 * 4;
const JS_SAFE: i64 = 9_007_199_254_740_991;
type Point = (f64, f64); // epoch milliseconds, percentage points per hour

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Off,
    #[default]
    Simple,
    Daily,
    Complex,
}

impl Mode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Simple, Self::Daily, Self::Complex];

    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Simple => "simple",
            Self::Daily => "daily",
            Self::Complex => "complex",
        }
    }
}

#[derive(Debug, Serialize)]
pub struct RatePlot {
    pub id: String,
    pub max: f64,
    pub reset_at: u64,
    pub guide: Vec<[f32; 2]>,
    pub total: f64,
}

#[derive(Clone, Copy)]
struct Window<'a> {
    id: &'a str,
    reset: i64,
    period: i64,
}
impl Window<'_> {
    fn start(self) -> i64 {
        self.reset - self.period
    }
    fn contains(self, t: i64) -> bool {
        self.start() - 1000 <= t && t <= self.reset + 1000
    }
}

#[derive(Clone, Copy)]
struct Sample<'a> {
    window: Window<'a>,
    t: i64,
    remaining: f64,
    interval: i64,
    plan: Option<&'a str>,
    capped: bool,
}

fn epoch(v: &Value) -> Option<i64> {
    // JSON number 1 and 1.0 are both integers in the source JS contract.
    let n = v.as_f64()?;
    (n.fract() == 0. && n.abs() <= JS_SAFE as f64).then_some(n as i64)
}

fn plan(v: &Value) -> Option<&str> {
    v.as_str().filter(|p| {
        (1..=32).contains(&p.len())
            && p.bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
    })
}

fn window(v: &Value) -> Option<Window<'_>> {
    let id = v["id"].as_str().filter(|s| !s.is_empty())?;
    let reset = epoch(&v["resetAt"])?;
    let period = epoch(&v["periodMs"]).filter(|p| (1..=WEEK).contains(p))?;
    Some(Window { id, reset, period })
}

fn samples(snapshot: &Value) -> Vec<Sample<'_>> {
    let Some(history) = snapshot["history"].as_array() else {
        return vec![];
    };
    let mut out = Vec::new();
    // Collect backwards to bound allocation, then restore stable input ordering
    // before sorting (an equal-time duplicate must keep its original order).
    'rows: for row in history.iter().rev() {
        if row["provider"] != "codex" {
            continue;
        }
        let Some(t) = epoch(&row["timestampMs"]) else {
            continue;
        };
        let Some(windows) = row["data"]["windows"].as_array() else {
            continue;
        };
        let interval = if row["sampleIntervalMs"].is_null() {
            300_000
        } else {
            let Some(i) = epoch(&row["sampleIntervalMs"]).filter(|i| (1..=HOUR).contains(i)) else {
                continue;
            };
            i
        };
        let capped = row["data"]["shortCapped"] == true
            || windows.iter().any(|w| {
                w["periodMs"].as_f64() == Some((5 * HOUR) as f64)
                    && w["usedPercent"].as_f64() == Some(100.)
            });
        let mut accepted = [None, None];
        let mut count = 0;
        for v in windows {
            let Some(w) = window(v) else { continue };
            if !matches!(w.id, "primary_window" | "secondary_window")
                || !w.contains(t)
                || accepted
                    .iter()
                    .flatten()
                    .any(|s: &Sample<'_>| s.window.id == w.id)
            {
                continue;
            }
            let Some(used) = v["usedPercent"]
                .as_f64()
                .filter(|x| (0. ..=100.).contains(x))
            else {
                continue;
            };
            accepted[count] = Some(Sample {
                window: w,
                t,
                remaining: 100. - used,
                interval,
                plan: plan(&row["data"]["planType"]),
                capped: capped && w.period == WEEK,
            });
            count += 1;
            if count == 2 {
                break;
            }
        }
        for s in accepted.into_iter().rev().flatten() {
            if out.len() == MAX_SAMPLES {
                break 'rows;
            }
            out.push(s);
        }
    }
    out.reverse();
    out.sort_by_key(|p| p.t);
    out
}

#[derive(Default)]
struct Bin {
    h: f64,
    ms: i64,
    used: f64,
}

fn consumption<'a>(
    samples: impl Iterator<Item = Sample<'a>>,
    win: Window<'_>,
    exclude_cap: bool,
) -> Vec<Bin> {
    let mut bins = BTreeMap::<i64, Bin>::new();
    let mut previous: Option<Sample<'_>> = None;
    for s in samples {
        if s.window.id != win.id || s.window.period != win.period {
            continue;
        }
        let Some(p) = previous.replace(s) else {
            continue;
        };
        let dt = s.t - p.t;
        if (exclude_cap && (p.remaining <= 0. || p.capped || s.capped))
            || dt <= 0
            || dt * 2 > s.interval * 3
            || s.remaining > p.remaining
            || (s.window.reset - p.window.reset).abs() > 1000
        {
            continue;
        }
        let mut t = p.t;
        while t < s.t {
            let k = t.div_euclid(BIN);
            let to = s.t.min((k + 1) * BIN);
            let b = bins.entry(k).or_insert_with(|| Bin {
                h: (k as f64 + 0.5) / 4.,
                ..Bin::default()
            });
            b.ms += to - t;
            b.used += (p.remaining - s.remaining) * (to - t) as f64 / dt as f64;
            t = to;
        }
    }
    bins.into_values().collect()
}

fn date<T: TimeZone>(tz: &T, t: f64) -> Option<NaiveDate> {
    tz.timestamp_millis_opt(t.trunc() as i64)
        .single()
        .map(|d| d.date_naive())
}
fn ord(d: NaiveDate) -> i32 {
    d.num_days_from_ce()
}
fn local_hour<T: TimeZone>(tz: &T, hour: f64) -> f64 {
    use chrono::Offset;
    hour + tz
        .timestamp_millis_opt((hour * HOUR as f64).trunc() as i64)
        .single()
        .map_or(0., |d| d.offset().fix().local_minus_utc() as f64 / 3600.)
}

// Same disambiguation as the browser Date: earlier side of a fall-back
// fold, and advance by the offset gap for a nonexistent spring-forward time.
fn wall<T: TimeZone>(tz: &T, wall: NaiveDateTime) -> Option<i64> {
    use chrono::{Duration, Offset};
    let local = |d| match tz.from_local_datetime(&d) {
        LocalResult::Single(t) => Some(t),
        LocalResult::Ambiguous(a, b) => Some(if a.timestamp_millis() <= b.timestamp_millis() {
            a
        } else {
            b
        }),
        LocalResult::None => None,
    };
    if let Some(t) = local(wall) {
        return Some(t.timestamp_millis());
    }
    let prev = local(wall.checked_sub_signed(Duration::days(1))?)?;
    let next = local(wall.checked_add_signed(Duration::days(1))?)?;
    let gap = next.offset().fix().local_minus_utc() - prev.offset().fix().local_minus_utc();
    if gap <= 0 {
        return None;
    }
    local(wall.checked_add_signed(Duration::seconds(gap.into()))?).map(|t| t.timestamp_millis())
}
fn at_hour<T: TimeZone>(tz: &T, day: NaiveDate, h: u32) -> Option<i64> {
    wall(tz, day.and_hms_opt(h, 0, 0)?)
}
fn weekend(ordinal: i32) -> bool {
    matches!(ordinal.rem_euclid(7), 0 | 6)
}

#[derive(Clone, Copy)]
struct Term {
    period: f64,
    cos: f64,
    sin: f64,
}
struct Harmonic {
    base: f64,
    terms: Vec<Term>,
}
impl Harmonic {
    fn rate<T: TimeZone>(&self, tz: &T, h: f64) -> f64 {
        self.terms.iter().fold(self.base, |v, t| {
            let phase = if t.period <= 24. {
                local_hour(tz, h)
            } else {
                h
            };
            let angle = TAU * (phase % t.period) / t.period;
            v + t.cos * angle.cos() + t.sin * angle.sin()
        })
    }
}
fn daily_fit<T: TimeZone>(tz: &T, bins: &[Bin]) -> Option<Harmonic> {
    let (mut ms, mut used) = ([0; 24], [0.; 24]);
    for b in bins {
        let h = local_hour(tz, b.h).floor().rem_euclid(24.) as usize;
        ms[h] += b.ms;
        used[h] += b.used;
    }
    let coverage = ms.into_iter().sum::<i64>();
    if coverage < DAY {
        return None;
    }
    let mean = used.into_iter().sum::<f64>() * HOUR as f64 / coverage as f64;
    if mean == 0. {
        return None;
    }
    let rates: [f64; 24] = std::array::from_fn(|h| {
        if ms[h] == 0 {
            mean
        } else {
            used[h] * HOUR as f64 / ms[h] as f64
        }
    });
    let terms = (1..=3)
        .map(|k| {
            let (mut cos, mut sin) = (0., 0.);
            for (h, v) in rates.iter().enumerate() {
                let phase = TAU * k as f64 * (h as f64 + 0.5) / 24.;
                cos += v * phase.cos();
                sin += v * phase.sin();
            }
            let weight = (1. - k as f64 / 4.) / 12.;
            Term {
                period: 24. / k as f64,
                cos: cos * weight,
                sin: sin * weight,
            }
        })
        .collect();
    Some(Harmonic {
        base: rates.into_iter().sum::<f64>() / 24.,
        terms,
    })
}
struct Residual {
    h: f64,
    hours: f64,
    value: f64,
}
fn residuals<T: TimeZone>(tz: &T, bins: &[Bin], p: &Harmonic) -> Vec<Residual> {
    bins.iter()
        .map(|b| {
            let hours = b.ms as f64 / HOUR as f64;
            Residual {
                h: b.h,
                hours,
                value: b.used / hours - p.rate(tz, b.h),
            }
        })
        .collect()
}
fn fit(rows: &[Residual], period: f64) -> Option<Term> {
    let (mut cc, mut ss, mut cs, mut yc, mut ys) = (0., 0., 0., 0., 0.);
    for r in rows {
        let a = TAU * (r.h % period) / period;
        let (c, s) = (a.cos(), a.sin());
        cc += r.hours * c * c;
        ss += r.hours * s * s;
        cs += r.hours * c * s;
        yc += r.hours * r.value * c;
        ys += r.hours * r.value * s;
    }
    let det = cc * ss - cs * cs;
    (det > 1e-9).then(|| Term {
        period,
        cos: (ss * yc - cs * ys) / det,
        sin: (cc * ys - cs * yc) / det,
    })
}
fn simple<T: TimeZone>(tz: &T, bins: &[Bin]) -> Option<Harmonic> {
    let mut profile = daily_fit(tz, bins)?;
    let start = bins.first()?.h;
    let split = start + (bins.last()?.h + 0.25 - start) * 2. / 3.;
    let (training, validation) = bins.split_at(bins.partition_point(|b| b.h < split));
    let Some(base) = daily_fit(tz, training) else {
        return Some(profile);
    };
    let (train, valid) = (
        residuals(tz, training, &base),
        residuals(tz, validation, &base),
    );
    let (train_ms, valid_ms) = (
        training.iter().map(|b| b.ms).sum::<i64>(),
        validation.iter().map(|b| b.ms).sum::<i64>(),
    );
    let mut best_error = valid.iter().map(|r| r.hours * r.value.powi(2)).sum::<f64>() * 0.9;
    let mut best = None;
    for p in (30..=168).step_by(6) {
        if p * 2 * HOUR > train_ms || p * HOUR > valid_ms {
            break;
        }
        let Some(t) = fit(&train, p as f64) else {
            continue;
        };
        let candidate = Harmonic {
            base: 0.,
            terms: vec![t],
        };
        let error = valid
            .iter()
            .map(|r| r.hours * (r.value - candidate.rate(tz, r.h)).powi(2))
            .sum::<f64>();
        if error < best_error {
            best_error = error;
            best = Some(p);
        }
    }
    if let Some(p) = best {
        if let Some(t) = fit(&residuals(tz, bins, &profile), p as f64) {
            profile.terms.push(t);
        }
    }
    Some(profile)
}

#[derive(Default)]
struct Day {
    id: i32,
    slots: [f64; 24],
    hours: f64,
    used: f64,
    parts: Vec<(f64, f64)>,
}
type Peak = (f64, f64); // local hour and relative weight
fn distance(a: f64, b: f64) -> f64 {
    let d = (a - b).abs();
    d.min(24. - d)
}

fn peaks(days: &[&Day], complex: bool) -> Vec<Peak> {
    let active: Vec<_> = days.iter().filter(|d| d.used > 0.).collect();
    if active.is_empty() {
        return vec![];
    }
    let mut slots = [0.; 24];
    for d in &active {
        for (slot, v) in slots.iter_mut().zip(d.slots) {
            *slot += v / d.used;
        }
    }
    let mut ranked: Vec<_> = (0..24)
        .map(|h| {
            (
                h,
                0.6 * slots[h] + 0.2 * (slots[(h + 23) % 24] + slots[(h + 1) % 24]),
            )
        })
        .collect();
    ranked.sort_by(|a, b| b.1.total_cmp(&a.1));
    let (primary, score) = ranked[0];
    if score < active.len() as f64 / 12. {
        return vec![];
    }
    let center = |h: usize| {
        let (mut offset, mut mass) = (0., 0.);
        for d in &active {
            for &(local, used) in &d.parts {
                let delta = (local - (h as f64 + 0.5) + 36.) % 24. - 12.;
                if delta.abs() <= 1.5 {
                    offset += delta * used / d.used;
                    mass += used / d.used;
                }
            }
        }
        (h as f64 + 0.5 + if mass > 0. { offset / mass } else { 0. }).rem_euclid(24.)
    };
    let supports = |h: usize| {
        active
            .iter()
            .filter(|d| {
                [23, 0, 1]
                    .into_iter()
                    .map(|o| d.slots[(h + o) % 24])
                    .sum::<f64>()
                    / d.used
                    >= 0.16
            })
            .count()
    };
    if complex && active.len() >= 3 && supports(primary) >= 3 {
        if let Some(&(h, v)) = ranked.iter().find(|&&(h, v)| {
            distance(h as f64, primary as f64) >= 4.
                && v >= score * 0.35
                && supports(h) >= 3.max(active.len().div_ceil(2))
        }) {
            return vec![(center(primary), score), (center(h), v)];
        }
    }
    vec![(center(primary), 1.)]
}

struct Preference {
    peaks: Vec<Peak>,
    scale: f64,
}
struct Cadence {
    last: i32,
    period: i32,
    peaks: Vec<Peak>,
}
struct Calendar {
    peaks: Vec<Peak>,
    preferences: Option<[Preference; 2]>,
    cadence: Option<Cadence>,
}
enum Profile {
    Weighted(weighted::DailyProfile),
    Harmonic(Harmonic),
    Daily { hour: u32, width: f64 },
    Calendar(Calendar),
}

fn calendar<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    mode: Mode,
    plan: Option<&str>,
) -> Option<Profile> {
    if win.period != WEEK {
        return None;
    }
    let start = win.start();
    let lower = start - if mode == Mode::Complex { WEEK } else { 0 };
    let today = ord(date(tz, rows.last()?.t as f64)?);
    let bins = consumption(
        rows.iter().copied().filter(|s| {
            s.t >= lower
                && s.t <= win.reset
                && if plan.is_some() {
                    s.plan == plan
                } else {
                    s.t >= start && s.plan.is_none()
                }
        }),
        win,
        true,
    );
    let mut by_day = BTreeMap::<i32, Day>::new();
    for b in bins {
        let Some(d) = date(tz, b.h * HOUR as f64) else {
            continue;
        };
        let id = ord(d);
        if id >= today {
            continue;
        }
        let day = by_day.entry(id).or_insert_with(|| Day {
            id,
            ..Day::default()
        });
        let h = local_hour(tz, b.h).rem_euclid(24.);
        day.slots[h.floor() as usize] += b.used;
        day.hours += b.ms as f64 / HOUR as f64;
        day.used += b.used;
        if b.used > 0. {
            day.parts.push((h, b.used));
        }
    }
    let days: Vec<_> = by_day
        .values()
        .filter(|d| d.hours >= if mode == Mode::Daily { 4. } else { 8. })
        .collect();
    let template = peaks(&days, mode == Mode::Complex);
    let &(h, _) = template.first()?;
    if mode == Mode::Daily {
        let recurring: Vec<_> = days
            .iter()
            .filter(|d| {
                d.used > 0.
                    && d.parts
                        .iter()
                        .filter(|p| distance(p.0, h) <= 2.)
                        .map(|p| p.1)
                        .sum::<f64>()
                        >= d.used * 0.25
            })
            .collect();
        let active = days.iter().filter(|d| d.used > 0.).count();
        if recurring.len() < 3.max((active * 3).div_ceil(5)) {
            return None;
        }
        let (mut total, mut mass) = (0., 0.);
        for d in recurring {
            for &(time, used) in &d.parts {
                let dt = distance(time, h);
                if dt <= 2. {
                    total += dt * (used / d.used);
                    mass += used / d.used;
                }
            }
        }
        return Some(Profile::Daily {
            hour: (h.round() as u32) % 24,
            width: if total / mass >= 0.75 { 3.5 } else { 2.5 },
        });
    }
    let regular: Vec<_> = days.into_iter().filter(|d| d.hours >= 14.).collect();
    let (weekends, weekdays): (Vec<_>, Vec<_>) =
        regular.iter().copied().partition(|d| weekend(d.id));
    let avg = |d: &[&Day]| d.iter().map(|d| d.used).sum::<f64>() / d.len() as f64;
    let (wd, we) = (avg(&weekdays), avg(&weekends));
    let weeks: BTreeSet<_> = weekends
        .iter()
        .map(|d| {
            if d.id.rem_euclid(7) == 0 {
                d.id - 1
            } else {
                d.id
            }
        })
        .collect();
    let preferences = if weekdays.len() >= 3 && weeks.len() >= 2 && wd.max(we) > 1.4 * wd.min(we) {
        Some([
            Preference {
                peaks: peaks(&weekdays, true),
                scale: wd,
            },
            Preference {
                peaks: peaks(&weekends, true),
                scale: we,
            },
        ])
    } else {
        None
    };
    let active: Vec<_> = regular.into_iter().filter(|d| d.used > 0.).collect();
    let mut amounts: Vec<_> = active.iter().map(|d| d.used).collect();
    amounts.sort_by(f64::total_cmp);
    let cadence = amounts.get(amounts.len() / 2).and_then(|&middle| {
        let heavy: Vec<_> = active
            .into_iter()
            .filter(|d| d.used > 1.6 * middle)
            .collect();
        let last = &heavy[heavy.len().saturating_sub(4)..];
        let mut gaps: Vec<_> = last.windows(2).map(|p| p[1].id - p[0].id).collect();
        let last_day = last.last()?.id;
        if gaps.len() < 2 || gaps.iter().any(|g| !matches!(g, 2 | 3)) || today - last_day > 3 {
            return None;
        }
        gaps.sort_unstable();
        Some(Cadence {
            last: last_day,
            period: gaps[gaps.len() / 2],
            peaks: peaks(last, true),
        })
    });
    Some(Profile::Calendar(Calendar {
        peaks: template,
        preferences,
        cadence,
    }))
}

fn area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|p| (p[0].1 + p[1].1) * (p[1].0 - p[0].0) / (2. * HOUR as f64))
        .sum()
}

fn calendar_rates<T: TimeZone>(
    tz: &T,
    p: &Calendar,
    now: i64,
    end: i64,
    left: f64,
) -> Option<Vec<Point>> {
    if end - now > WEEK + 1000 {
        return None;
    }
    let mut pieces = vec![];
    let mut total = 0.;
    let mut t = now;
    while t < end {
        let day = date(tz, t as f64)?;
        let id = ord(day);
        let to = end.min(at_hour(tz, day.succ_opt()?, 0)?);
        if to <= t {
            return None;
        }
        let hours = (to - t) as f64 / HOUR as f64;
        let cadence = p
            .cadence
            .as_ref()
            .filter(|c| id > c.last && (id - c.last) % c.period == 0);
        let (shape, scale) = if let Some(prefs) = &p.preferences {
            let d = &prefs[usize::from(weekend(id))];
            (&d.peaks, d.scale)
        } else {
            (
                cadence
                    .filter(|c| !c.peaks.is_empty())
                    .map_or(&p.peaks, |c| &c.peaks),
                if cadence.is_some() { 1.8 } else { 1. },
            )
        };
        let weight = hours * scale.max(0.);
        let n = ((to - t + BIN - 1) / BIN).max(2);
        let mut best = 0.0_f64;
        let points: Vec<_> = (0..=n)
            .map(|i| {
                let time = if i == n {
                    to as f64
                } else {
                    t as f64 + (to - t) as f64 * i as f64 / n as f64
                };
                let h = local_hour(tz, time / HOUR as f64).rem_euclid(24.);
                let bump = shape
                    .iter()
                    .map(|&(hour, w)| {
                        let d = distance(h, hour);
                        if d < 2.5 {
                            w * (1. + (PI * d / 2.5).cos()) / 2.
                        } else {
                            0.
                        }
                    })
                    .sum::<f64>();
                best = best.max(bump);
                (time, 0.06 + bump)
            })
            .collect();
        let flat = best < 0.02;
        let a = if flat { hours } else { area(&points) };
        pieces.push((points, a, weight, flat));
        total += weight;
        t = to;
    }
    if total == 0. {
        return None;
    }
    Some(
        pieces
            .into_iter()
            .flat_map(|(points, a, w, flat)| {
                let factor = left * w / total / a;
                points
                    .into_iter()
                    .map(move |(t, v)| (t, if flat { factor } else { v * factor }))
            })
            .collect(),
    )
}

fn daily_rates<T: TimeZone>(
    tz: &T,
    hour: u32,
    width: f64,
    now: i64,
    end: i64,
    left: f64,
) -> Vec<Point> {
    let Some(mut day) = date(tz, now as f64) else {
        return vec![];
    };
    let mut shapes = vec![];
    let half_width = (width * HOUR as f64) as i64;
    // The input windows are bounded to one week; a hard loop ceiling also
    // covers offset jumps and prevents malformed date data from spinning.
    for _ in 0..10 {
        let Some(day_start) = at_hour(tz, day, 0) else {
            break;
        };
        if day_start >= end {
            break;
        }
        let Some(next_day) = day.succ_opt() else {
            break;
        };
        let Some(next) = at_hour(tz, next_day, 0) else {
            break;
        };
        if let Some(peak) = at_hour(tz, day, hour) {
            use chrono::Timelike;
            let l = day_start.max(peak - half_width);
            let r = next.min(end).min(peak + half_width);
            let from = now.max(l);
            let expected_hour = tz
                .timestamp_millis_opt(peak)
                .single()
                .is_some_and(|d| d.hour() == hour);
            if peak >= now
                && peak < r
                && expected_hour
                && end - peak >= HOUR / 2
                && r - from >= 3 * BIN
            {
                let mut times = vec![from, peak, r];
                let mut t = from + BIN;
                while t < r {
                    times.push(t);
                    t += BIN;
                }
                times.sort_unstable();
                times.dedup();
                let points: Vec<_> = times
                    .into_iter()
                    .map(|t| {
                        let span = if t < peak { peak - l } else { r - peak };
                        (
                            t as f64,
                            (1. + (PI * (t - peak).abs() as f64 / span as f64).cos()) / 2.,
                        )
                    })
                    .collect();
                let a = area(&points);
                if a > 0. {
                    shapes.push((points, a));
                }
            }
        }
        day = next_day;
    }
    if shapes.is_empty() {
        return vec![];
    }
    let share = left / shapes.len() as f64;
    let mut out = vec![(now as f64, 0.)];
    for (points, a) in shapes {
        if points[0].1 > 0. {
            out.push((points[0].0, 0.));
        }
        out.extend(points.into_iter().map(|(t, v)| (t, v * share / a)));
    }
    if out.last().is_some_and(|p| p.0 < end as f64) {
        out.push((end as f64, 0.));
    }
    out.dedup();
    out
}

fn project<T: TimeZone>(
    tz: &T,
    profile: Option<Profile>,
    now: i64,
    end: i64,
    left: f64,
) -> Vec<Point> {
    let flat = || {
        let v = left * HOUR as f64 / (end - now) as f64;
        vec![(now as f64, v), (end as f64, v)]
    };
    if left == 0. {
        return flat();
    }
    let sampled = |rate: &dyn Fn(f64) -> f64| {
        let n = (end - now + BIN - 1) / BIN;
        let mut points: Vec<_> = (0..=n)
            .map(|i| {
                let t = now as f64 + (end - now) as f64 * i as f64 / n as f64;
                (t, rate(t / HOUR as f64).max(0.))
            })
            .collect();
        let a = area(&points);
        if a <= 0. || !a.is_finite() {
            return flat();
        }
        for (_, v) in &mut points {
            *v *= left / a;
        }
        points
    };
    match profile {
        None => flat(),
        Some(Profile::Daily { hour, width }) => daily_rates(tz, hour, width, now, end, left),
        Some(Profile::Calendar(p)) => calendar_rates(tz, &p, now, end, left).unwrap_or_else(flat),
        Some(Profile::Harmonic(p)) => sampled(&|hour| p.rate(tz, hour)),
        Some(Profile::Weighted(p)) => sampled(&|hour| p.at(local_hour(tz, hour))),
    }
}

/// Computes only the future gold guidance. The caller owns the actual blue
/// rates, green balance, and any combined scaling. Input must already contain
/// only authorized scoped rows; neither raw credentials nor files are read here.
pub fn calculate(snapshot: &Value, mode: Mode, now: u64) -> Option<Vec<RatePlot>> {
    calculate_in(snapshot, mode, now, &Local)
}

pub fn calculate_in<T: TimeZone>(
    snapshot: &Value,
    mode: Mode,
    now: u64,
    tz: &T,
) -> Option<Vec<RatePlot>> {
    calculate_with_options_in(snapshot, mode, now, tz, WeightedOptions::default())
}

pub fn calculate_with_options(
    snapshot: &Value,
    mode: Mode,
    now: u64,
    options: WeightedOptions,
) -> Option<Vec<RatePlot>> {
    calculate_with_options_in(snapshot, mode, now, &Local, options)
}

pub fn calculate_with_options_in<T: TimeZone>(
    snapshot: &Value,
    mode: Mode,
    now: u64,
    tz: &T,
    options: WeightedOptions,
) -> Option<Vec<RatePlot>> {
    let now = i64::try_from(now).ok()?;
    let provider = &snapshot["providers"]["codex"];
    let data = &provider["data"];
    let Some(windows) = data["windows"].as_array() else {
        return Some(vec![]);
    };
    let rows = if mode == Mode::Off {
        vec![]
    } else {
        samples(snapshot)
    };
    let mut result = vec![];
    for (value, win) in windows.iter().filter_map(|v| Some((v, window(v)?))) {
        if win.reset < 0 {
            continue;
        }
        let start = win.start();
        let mut guide = vec![];
        if mode != Mode::Off && provider["stale"] != true && (start..win.reset).contains(&now) {
            let recent = rows.iter().rev().find(|s| {
                s.window.id == win.id
                    && s.window.period == win.period
                    && s.window.reset == win.reset
                    && (start..=now).contains(&s.t)
            });
            // Successful live replies are sufficient for a flat budget guide
            // at rollover or when scoped history cannot be written. History
            // still supplies the learned shape, never another cycle's balance.
            let live = epoch(&provider["dataAt"])
                .filter(|t| (start..=now).contains(t) && recent.is_none_or(|s| *t >= s.t))
                .and_then(|_| value["usedPercent"].as_f64())
                .filter(|used| (0. ..=100.).contains(used))
                .map(|used| 100. - used);
            if let Some(remaining) = live.or_else(|| recent.map(|s| s.remaining)) {
                let profile = match mode {
                    Mode::Simple => simple(tz, &consumption(rows.iter().copied(), win, false))
                        .map(Profile::Harmonic),
                    Mode::Complex if options.enabled => {
                        weighted::fit(tz, &rows, win, now, options).map(Profile::Weighted)
                    }
                    Mode::Daily | Mode::Complex => {
                        calendar(tz, &rows, win, mode, plan(&data["planType"]))
                    }
                    Mode::Off => None,
                };
                guide = project(tz, profile, now, win.reset, remaining);
            }
        }
        let total = area(&guide);
        let max = guide.iter().fold(1.0_f64, |m, p| m.max(p.1.ceil()));
        result.push(RatePlot {
            id: win.id.into(),
            reset_at: win.reset as u64,
            max,
            total,
            guide: guide
                .into_iter()
                .map(|(t, v)| {
                    [
                        ((t - start as f64) / win.period as f64) as f32,
                        (v / max) as f32,
                    ]
                })
                .collect(),
        });
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;
    use serde_json::json;

    fn at(tz: &FixedOffset, day: u32, hour: u32, minute: u32) -> i64 {
        tz.with_ymd_and_hms(2027, 1, day, hour, minute, 0)
            .unwrap()
            .timestamp_millis()
    }

    #[test]
    fn daily_skips_missed_peaks_and_splits_the_remaining_budget() {
        let tz = FixedOffset::east_opt(8 * 3600).unwrap();
        let now = at(&tz, 12, 15, 0);
        let late = at(&tz, 12, 20, 0);
        let end = at(&tz, 15, 10, 0);
        let before = daily_rates(&tz, 17, 2.5, now, end, 30.);
        let after = daily_rates(&tz, 17, 2.5, late, end, 30.);
        let peaks = |rows: &[Point]| {
            rows.windows(3)
                .filter(|p| p[1].1 > p[0].1 && p[1].1 > p[2].1)
                .map(|p| p[1].0 as i64)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            peaks(&before),
            (12..=14).map(|d| at(&tz, d, 17, 0)).collect::<Vec<_>>()
        );
        assert_eq!(
            peaks(&after),
            (13..=14).map(|d| at(&tz, d, 17, 0)).collect::<Vec<_>>()
        );
        assert!((area(&after) - 30.).abs() < 1e-9);
        let first: Vec<_> = after
            .iter()
            .copied()
            .take_while(|p| p.0 < at(&tz, 14, 0, 0) as f64)
            .collect();
        assert!((area(&first) - 15.).abs() < 1e-9);
        assert!(daily_rates(&tz, 17, 2.5, late, at(&tz, 13, 10, 0), 30.).is_empty());
        assert!(daily_rates(&tz, 17, 2.5, now, at(&tz, 12, 17, 5), 30.).is_empty());
    }

    #[test]
    fn off_no_history_and_after_reset_are_empty() {
        let now = 1_800_000_000_000_u64;
        let end = now + HOUR as u64;
        let mut s = json!({"history":[],"providers":{"codex":{"data":{"windows":[
            {"id":"primary_window","periodMs":5*HOUR,"resetAt":end}]}}}});
        assert!(
            calculate(&s, Mode::Simple, now).unwrap()[0]
                .guide
                .is_empty()
        );
        s["history"] = json!([{"provider":"codex","timestampMs":now,"data":{"windows":[
            {"id":"primary_window","periodMs":5*HOUR,"resetAt":end,"usedPercent":40}]}}]);
        assert!(calculate(&s, Mode::Off, now).unwrap()[0].guide.is_empty());
        assert!(
            calculate(&s, Mode::Simple, end).unwrap()[0]
                .guide
                .is_empty()
        );
        let plots = calculate(&s, Mode::Simple, now).unwrap();
        assert_eq!(plots[0].guide.len(), 2);
        assert!((plots[0].total - 60.).abs() < 1e-9);
    }

    #[test]
    fn capped_or_reset_intervals_do_not_teach_calendar_usage() {
        let w = Window {
            id: "secondary_window",
            reset: WEEK * 2,
            period: WEEK,
        };
        let sample = |t, x, reset, capped| Sample {
            window: Window { reset, ..w },
            t,
            remaining: x,
            interval: BIN,
            plan: Some("plus"),
            capped,
        };
        let rows = [
            sample(WEEK, 80., WEEK, false),
            sample(WEEK + BIN, 75., WEEK * 2, false), // different quota window
            sample(WEEK + 2 * BIN, 72., WEEK * 2, true), // 5h cap in new window
            sample(WEEK + 3 * BIN, 69., WEEK * 2, false), // previous point capped
            sample(WEEK + 4 * BIN, 67., WEEK * 2, false),
            sample(WEEK + 8 * BIN, 60., WEEK * 2, false), // missing observations
        ];
        let bins = consumption(rows.into_iter(), w, true);
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0].used, 2.);
    }
}
