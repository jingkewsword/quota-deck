//! Read-only projections: no I/O, Windows API, GUI or scripting runtime.
//! Ported from the four-mode Quota Deck prototype (see the repository license).
mod adaptive;
pub mod balance;
mod pace;
mod sparse;
mod weekly;
mod weighted;
use quota_model::observation::{LiveQuota, Observations};

/// Flat recommendation, in percentage points per hour.
pub fn recommended(
    remaining: f64,
    span: quota_model::history::Span,
    now: u64,
) -> Option<(f64, u64)> {
    (!span.previous && (span.start..span.end).contains(&now)).then(|| {
        (
            remaining.max(0.) * HOUR as f64 / (span.end - now) as f64,
            now,
        )
    })
}
pub use adaptive::WeeklyEvidence;
use chrono::{Datelike, Local, LocalResult, NaiveDate, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use std::f64::consts::PI;
pub use weighted::WeightedOptions;

const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;
const WEEK: i64 = 7 * DAY;
// Codex reports whole seconds. A single query can move two ticks and back.
// Allow one more tick for rounding, only in the adaptive weekly model.
pub const WEEKLY_JITTER_MS: u64 = 3_000;
const BIN: i64 = HOUR / 4;
// Also covers two windows per minute for the adaptive eight-week horizon.
const MAX_SAMPLES: usize = 2 * 28 * 24 * 60 * 4;
type Point = (f64, f64); // epoch milliseconds, percentage points per hour

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Off,
    Daily,
    #[default]
    #[serde(alias = "simple")]
    Advanced,
    #[serde(alias = "complex")]
    Adaptive,
}
impl Mode {
    pub const ALL: [Self; 4] = [Self::Off, Self::Daily, Self::Advanced, Self::Adaptive];
    pub fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Daily => "daily",
            Self::Advanced => "advanced",
            Self::Adaptive => "adaptive",
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    /// Early end of the fitted guidance curve, not an independent demand estimate.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub depletion_at: Option<u64>,
    pub duration_ms: u64,
    pub remaining: f64,
    pub mean_per_hour: f64,
    pub pressure: f64,
    /// Unnormalized demand model; not part of the chart payload.
    #[serde(skip)]
    pub evidence: Option<WeeklyEvidence>,
}

#[derive(Debug, Serialize)]
pub struct RatePlot {
    pub id: String,
    pub max: f64,
    pub reset_at: u64,
    pub credit_target: Option<u64>,
    pub budget: Option<Budget>,
    pub guide: Vec<[f32; 2]>,
    pub total: f64,
}

/// Retain only the last early decision for the same owner's weekly meter.
/// The caller discards this in-memory state when the account changes.
#[derive(Clone, Debug, PartialEq)]
pub struct EarlyDepletion {
    id: String,
    plan: Option<String>,
    reset: u64,
    credit: Option<u64>,
    at: i64,
    remaining: f64,
    credits: Option<u64>,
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
}

#[derive(Clone, Copy)]
struct Sample<'a> {
    window: Window<'a>,
    t: i64,
    remaining: f64,
    interval: i64,
    plan: Option<&'a str>,
    capped: bool,
    credit_deadline: Option<i64>,
    credits: Option<u64>,
    boundary: bool,
}

impl EarlyDepletion {
    fn continues(&self, previous: &Self, rows: &[Sample]) -> bool {
        self.id == previous.id
            && self.plan == previous.plan
            && self.credit == previous.credit
            && self.reset.abs_diff(previous.reset) <= WEEKLY_JITTER_MS
            && (self.at == previous.at
                || (self.at > previous.at
                    && self.remaining <= previous.remaining
                    && !weekly::spent_credit(previous.credits, self.credits)
                    && !rows
                        .iter()
                        .rev()
                        .take_while(|s| s.t > previous.at)
                        .any(|s| s.boundary || s.capped)))
    }
}

fn samples(input: &Observations, use_credits: bool, now: i64) -> Vec<Sample<'_>> {
    let mut out: Vec<_> = input
        .with_credits()
        .rev()
        .filter(|(p, _)| {
            p.time <= now as u64
                && p.valid_interval
                && p.period <= WEEK as u64
                && matches!(p.id.as_str(), "primary_window" | "secondary_window")
        })
        .take(MAX_SAMPLES)
        .map(|(p, dates)| Sample {
            credits: p.credits,
            boundary: false,
            credit_deadline: if use_credits {
                adaptive::next_credit(dates, p.time as i64, p.reset as i64)
            } else {
                None
            },
            window: Window {
                id: &p.id,
                reset: p.reset as i64,
                period: p.period as i64,
            },
            t: p.time as i64,
            remaining: 100. - p.used,
            interval: p.interval as i64,
            plan: p.plan.as_deref(),
            capped: p.short_capped && p.period == WEEK as u64,
        })
        .collect();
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
    gap_factor: f64,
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
        if (p.remaining <= 0. || p.capped || s.capped)
            || dt <= 0
            || dt as f64 > s.interval as f64 * gap_factor.clamp(1., 5.)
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

#[derive(Default)]
struct Day {
    slots: [f64; 24],
    hours: f64,
    used: f64,
    parts: Vec<(f64, f64)>,
}

fn distance(a: f64, b: f64) -> f64 {
    let d = (a - b).abs();
    d.min(24. - d)
}

fn peak(days: &[&Day]) -> Option<f64> {
    let active: Vec<_> = days.iter().filter(|d| d.used > 0.).collect();
    if active.is_empty() {
        return None;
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
        return None;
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
    Some(center(primary))
}

enum Profile {
    Weighted(weighted::DailyProfile),
    Daily { hour: u32, width: f64 },
}

fn daily_profile<T: TimeZone>(
    tz: &T,
    rows: &[Sample<'_>],
    win: Window<'_>,
    now: i64,
    options: WeightedOptions,
) -> Option<Profile> {
    let today = ord(date(tz, now as f64)?);
    let lower = now - i64::from(options.history_days.clamp(1, 28)) * DAY;
    let bins = consumption(
        rows.iter().copied().filter(|s| s.t >= lower && s.t <= now),
        win,
        options.gap_factor,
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
        let day = by_day.entry(id).or_default();
        let h = local_hour(tz, b.h).rem_euclid(24.);
        day.slots[h.floor() as usize] += b.used;
        day.hours += b.ms as f64 / HOUR as f64;
        day.used += b.used;
        if b.used > 0. {
            day.parts.push((h, b.used));
        }
    }
    let days: Vec<_> = by_day.values().filter(|d| d.hours >= 4.).collect();
    let h = peak(&days)?;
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
    // A narrow burst and an extended session should not have the same width.
    Some(Profile::Daily {
        hour: (h.round() as u32) % 24,
        width: (3.5 * total / mass).clamp(0.75, 6.),
    })
}

fn area(points: &[Point]) -> f64 {
    points
        .windows(2)
        .map(|p| (p[0].1 + p[1].1) * (p[1].0 - p[0].0) / (2. * HOUR as f64))
        .sum()
}

fn flat(now: i64, end: i64, left: f64) -> Vec<Point> {
    let rate = left * HOUR as f64 / (end - now) as f64;
    vec![(now as f64, rate), (end as f64, rate)]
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
        return flat(now, end, left);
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
            let from = now.max(day_start).max(peak - half_width);
            let until = end.min(next).min(peak + half_width);
            // Keep the falling half alive. After the whole support has passed,
            // redistribute today's share over the remaining local dates.
            if from < until {
                let mut times = vec![from, until];
                if (from..until).contains(&peak) {
                    times.push(peak);
                }
                let mut t = from + BIN;
                while t < until {
                    times.push(t);
                    t += BIN;
                }
                times.sort_unstable();
                times.dedup();
                let points: Vec<_> = times
                    .into_iter()
                    .map(|t| {
                        let x = (t - peak).abs() as f64 / half_width as f64;
                        (t as f64, (1. + (PI * x).cos()) / 2.)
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
        return flat(now, end, left);
    }
    let share = left / shapes.len() as f64;
    let mut out = Vec::new();
    for (points, a) in shapes {
        let from = points[0].0;
        let prev = out.last().map_or(now as f64, |p: &Point| p.0);
        if from > prev {
            out.extend([(prev, 0.), (from, 0.)]);
        }
        out.extend(points.into_iter().map(|(t, v)| (t, v * share / a)));
    }
    let last = out.last().unwrap().0;
    if last < end as f64 {
        out.extend([(last, 0.), (end as f64, 0.)]);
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
    let flat = || flat(now, end, left);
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
    calculate_observed(
        &Observations::codex(snapshot),
        &LiveQuota::parse(&snapshot["providers"]["codex"]),
        mode,
        now,
        tz,
        options,
    )
}

pub fn calculate_observed<T: TimeZone>(
    input: &Observations,
    provider: &LiveQuota,
    mode: Mode,
    now: u64,
    tz: &T,
    options: WeightedOptions,
) -> Option<Vec<RatePlot>> {
    calculate_with_state(input, provider, mode, now, tz, options, &mut None)
}

pub fn calculate_with_state<T: TimeZone>(
    input: &Observations,
    provider: &LiveQuota,
    mode: Mode,
    now: u64,
    tz: &T,
    options: WeightedOptions,
    early: &mut Option<EarlyDepletion>,
) -> Option<Vec<RatePlot>> {
    let previous = early.take();
    let now = i64::try_from(now).ok()?;
    let rows = if mode == Mode::Off {
        vec![]
    } else {
        samples(
            input,
            mode == Mode::Adaptive && options.credit_deadline,
            now,
        )
    };
    let mut result = vec![];
    for value in &provider.windows {
        let win = Window {
            id: &value.id,
            reset: value.reset as i64,
            period: value.period as i64,
        };
        let start = win.start();
        let mut guide = vec![];
        let mut credit_target = None;
        let mut budget = None;
        if mode != Mode::Off && !provider.stale && (start..win.reset).contains(&now) {
            let weekly = mode == Mode::Adaptive && win.period == WEEK;
            let history = weekly.then(|| weekly::scope(&rows, win, provider.plan.as_deref()));
            let recent = if let Some(history) = &history {
                history.last().filter(|p| {
                    p.t >= start && p.window.reset.abs_diff(win.reset) <= WEEKLY_JITTER_MS
                })
            } else {
                rows.iter().rev().find(|s| {
                    s.window.id == win.id
                        && s.window.period == win.period
                        && s.window.reset == win.reset
                        && (start..=now).contains(&s.t)
                })
            };
            // Successful live replies are sufficient for a flat budget guide
            // at rollover or when scoped history cannot be written. History
            // still supplies the learned shape, never another cycle's balance.
            let live = provider
                .at
                .map(|at| at as i64)
                .filter(|t| (start..=now).contains(t) && recent.is_none_or(|s| *t >= s.t))
                .and(value.remaining);
            if let Some(remaining) = live.or_else(|| recent.map(|s| s.remaining)) {
                let mut scoped: Vec<_> = history.unwrap_or_else(|| {
                    rows.iter()
                        .copied()
                        .filter(|s| {
                            s.t <= now
                                && (mode == Mode::Adaptive || s.t >= now - 4 * WEEK)
                                && s.window.id == win.id
                                && s.window.period == win.period
                                && (provider.plan.is_none()
                                    || s.plan.is_none()
                                    || s.plan == provider.plan.as_deref())
                        })
                        .collect()
                });
                if weekly
                    && (provider.short_capped
                        || scoped.last().is_some_and(|s| {
                            s.t >= start
                                && (remaining > s.remaining
                                    || weekly::spent_credit(s.credits, provider.credits))
                        }))
                {
                    // The live response can be newer than the last persisted query.
                    scoped.clear();
                }
                guide = match mode {
                    Mode::Off => vec![],
                    Mode::Daily => project(
                        tz,
                        daily_profile(tz, &scoped, win, now, options),
                        now,
                        win.reset,
                        remaining,
                    ),
                    Mode::Advanced => project(
                        tz,
                        weighted::fit(tz, &scoped, win, now, options).map(Profile::Weighted),
                        now,
                        win.reset,
                        remaining,
                    ),
                    Mode::Adaptive => {
                        credit_target = adaptive::target(provider, win, now, options);
                        let end = credit_target.map_or(win.reset, |t| t as i64);
                        let key = (win.period == WEEK).then(|| EarlyDepletion {
                            id: value.id.clone(),
                            plan: provider.plan.clone(),
                            reset: value.reset,
                            credit: credit_target,
                            at: now,
                            remaining,
                            credits: provider.credits,
                        });
                        let anchor =
                            key.as_ref()
                                .zip(previous.as_ref())
                                .and_then(|(current, prior)| {
                                    current.continues(prior, &scoped).then_some(prior.reset)
                                });
                        let continuing = anchor.is_some();
                        let (points, evidence) = adaptive::project(
                            tz, &scoped, win, now, end, remaining, options, continuing,
                        );
                        if remaining > 0. {
                            let until = points.last()?.0.round() as i64;
                            if until < end {
                                *early = key.map(|mut state| {
                                    state.reset = anchor.unwrap_or(state.reset);
                                    state
                                });
                            }
                            let duration = (until - now).max(1);
                            budget = Some(Budget {
                                evidence,
                                depletion_at: (until < end).then_some(until as u64),
                                duration_ms: duration as u64,
                                remaining,
                                mean_per_hour: remaining * HOUR as f64 / duration as f64,
                                pressure: if until < end {
                                    0.
                                } else {
                                    adaptive::pressure(win.period, end - now, options)
                                },
                            });
                        }
                        points
                    }
                };
            }
        }
        let total = area(&guide);
        let max = guide.iter().fold(1.0_f64, |m, p| m.max(p.1.ceil()));
        result.push(RatePlot {
            id: win.id.into(),
            reset_at: win.reset as u64,
            credit_target,
            budget,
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
        let falling = daily_rates(&tz, 17, 2.5, at(&tz, 12, 18, 0), end, 30.);
        assert!(falling[0].1 > 0.);
        assert!((area(&falling) - 30.).abs() < 1e-9);
        let expired = daily_rates(&tz, 17, 2.5, late, at(&tz, 13, 10, 0), 30.);
        assert_eq!(expired.len(), 2);
        assert!((area(&expired) - 30.).abs() < 1e-9);
        let clipped = daily_rates(&tz, 17, 2.5, now, at(&tz, 12, 17, 5), 30.);
        assert!((area(&clipped) - 30.).abs() < 1e-9);
    }

    #[test]
    fn off_no_history_and_after_reset_are_empty() {
        let now = 1_800_000_000_000_u64;
        let end = now + HOUR as u64;
        let mut s = json!({"history":[],"providers":{"codex":{"data":{"windows":[
            {"id":"primary_window","periodMs":5*HOUR,"resetAt":end}]}}}});
        assert!(
            calculate(&s, Mode::Advanced, now).unwrap()[0]
                .guide
                .is_empty()
        );
        s["history"] = json!([{"provider":"codex","timestampMs":now,"data":{"windows":[
            {"id":"primary_window","periodMs":5*HOUR,"resetAt":end,"usedPercent":40}]}}]);
        assert!(calculate(&s, Mode::Off, now).unwrap()[0].guide.is_empty());
        assert!(
            calculate(&s, Mode::Advanced, end).unwrap()[0]
                .guide
                .is_empty()
        );
        let plots = calculate(&s, Mode::Advanced, now).unwrap();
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
            credit_deadline: None,
            credits: None,
            boundary: false,
        };
        let rows = [
            sample(WEEK, 80., WEEK, false),
            sample(WEEK + BIN, 75., WEEK * 2, false), // different quota window
            sample(WEEK + 2 * BIN, 72., WEEK * 2, true), // 5h cap in new window
            sample(WEEK + 3 * BIN, 69., WEEK * 2, false), // previous point capped
            sample(WEEK + 4 * BIN, 67., WEEK * 2, false),
            sample(WEEK + 8 * BIN, 60., WEEK * 2, false), // missing observations
        ];
        let bins = consumption(rows.into_iter(), w, 1.5);
        assert_eq!(bins.len(), 1);
        assert_eq!(bins[0].used, 2.);
    }
}
