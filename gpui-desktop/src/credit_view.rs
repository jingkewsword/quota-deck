//! Viewport only. History, rates and projections are computed on the original week.
use crate::{chart_parity::BalanceForecast, history_model::{Span, WEEK}, status_model};
use serde_json::Value;

const MINUTE: u64 = 60_000;
const HOUR: u64 = 60 * MINUTE;
type Point = (f32, f32);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Zoom {
    #[default]
    Week,
    UntilExpiry,
}

#[derive(Clone, Copy, Debug)]
pub struct CreditView {
    pub week: Span,
    pub visible: Span,
    pub early: bool,
}

impl CreditView {
    pub fn available(week: Span, data: &Value, now: u64, early_at: Option<u64>) -> Option<Self> {
        if week.previous || week.duration() != WEEK || !(week.start..week.end).contains(&now) {
            return None;
        }
        let credit = data["credits"].as_f64().filter(|n| *n > 0.).and_then(|_| {
            status_model::credit_markers(&data["creditExpiries"], now, week.start, week.end)
                .into_iter().next().map(|(_, end)| end)
        });
        let early_at = early_at.filter(|at| *at > now && *at < week.end);
        let end = credit.into_iter().chain(early_at).min()?;
        Some(Self { week, visible: Span { end, ..week }, early: early_at == Some(end) })
    }

    pub fn label(self) -> &'static str {
        if self.early { "提前重置" } else { "券到期" }
    }

    pub fn countdown(self, now: u64) -> String {
        status_model::reset_countdown(self.visible.end, now)
            .replace("重置", if self.early { "提前重置" } else { "到期" })
    }

    pub fn focus(self, zoom: Zoom) -> Option<Self> {
        (zoom == Zoom::UntilExpiry).then_some(self)
    }

    fn x(self, x: f32) -> f32 {
        let left = self.week.x(self.visible.start);
        let right = self.week.x(self.visible.end);
        (x - left) / (right - left)
    }

    pub fn runs(self, runs: &mut Vec<Vec<Point>>) {
        // Never manufacture a measured point at the viewport boundary.
        for run in runs.iter_mut() {
            run.retain_mut(|p| {
                p.0 = self.x(p.0);
                (0.0..=1.0).contains(&p.0)
            });
        }
        runs.retain(|run| !run.is_empty());
    }

    pub fn point(self, (x, y): Point) -> Point {
        (self.x(x), y)
    }

    pub fn segment(self, a: Point, b: Point) -> Option<(Point, Point)> {
        let (x, y) = self.point(a);
        let (u, v) = self.point(b);
        if x > 1. || u < 0. || u < x { return None; }
        let at = |t: f32| (t, y + (v-y) * ((t-x)/(u-x)));
        Some((if x < 0. { at(0.) } else { (x, y) }, if u > 1. { at(1.) } else { (u, v) }))
    }

    pub fn balance(self, mut f: BalanceForecast) -> Option<BalanceForecast> {
        f.depleted &= f.to.0 <= self.week.x(self.visible.end);
        (f.from, f.to) = self.segment(f.from, f.to)?;
        Some(f)
    }

    pub fn guide(self, points: &mut Vec<Point>) {
        // A reset-based guide may continue beyond the coupon. Interpolate
        // the edge once, without redistributing its unseen budget.
        let end = self.week.x(self.visible.end);
        let count = points.partition_point(|p| p.0 <= end);
        let edge = if count > 0 && count < points.len() && points[count-1].0 < end {
            self.segment(points[count-1], points[count]).map(|(_, b)| b)
        } else { None };
        points.truncate(count);
        points.retain_mut(|p| {
            p.0 = self.x(p.0);
            p.0 >= 0.
        });
        points.extend(edge);
    }

    #[cfg(windows)]
    pub fn ticks(self, now: u64) -> Vec<crate::chart_parity::DaySegment> {
        use crate::chart_parity::{DaySegment, day_segments, local_reset_label};
        let span = self.visible;
        if span.duration() > 36 * HOUR {
            return day_segments(span.end, span.duration(), now);
        }
        let step = [5, 10, 15, 30, 60, 120, 180, 240, 360].into_iter()
            .map(|m| m * MINUTE).find(|s| s * 8 >= span.duration()).unwrap_or(6 * HOUR);
        let mut start = span.start;
        let mut ticks = Vec::new();
        while start < span.end {
            let end = (start + step - start % step).min(span.end);
            if let Some(label) = local_reset_label(start) {
                ticks.push(DaySegment {
                    label: label[6..].to_owned(), start: span.x(start), end: span.x(end),
                    start_ms: start, end_ms: end, today: (start..end).contains(&now),
                });
            }
            start = end;
        }
        ticks
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn closest_usable_expiry_only_for_current_week() {
        let week = Span { start: 0, end: WEEK, previous: false };
        let data = json!({"credits":2,"creditExpiries":[WEEK, 10*HOUR, 16*HOUR, 14*HOUR]});
        let now = 10*HOUR;
        let v = CreditView::available(week, &data, now, None).unwrap();
        assert!(v.focus(Zoom::Week).is_none());
        assert_eq!(v.focus(Zoom::UntilExpiry).unwrap().visible.start, 0);
        assert_eq!(v.visible.end, 14*HOUR);
        assert_eq!(CreditView::available(week, &data, 14*HOUR, None).unwrap().visible.end, 16*HOUR);
        assert!(CreditView::available(week, &data, 16*HOUR, None).is_none());
        let used = json!({"credits":0,"creditExpiries":[14*HOUR]});
        assert!(CreditView::available(week, &used, now, None).is_none());
        assert!(CreditView::available(Span { previous:true, ..week }, &data, now, None).is_none());
        assert!(CreditView::available(Span { end:5*HOUR, ..week }, &data, HOUR, None).is_none());
    }

    #[test]
    fn announcement_and_credit_share_one_endpoint() {
        let week = Span { start:0, end:WEEK, previous:false };
        let data = json!({"credits":1,"creditExpiries":[14*HOUR]});
        let first = CreditView::available(week, &data, 10*HOUR, Some(16*HOUR)).unwrap();
        assert_eq!(first.visible.end, 14*HOUR);
        assert!(!first.early);
        assert_eq!(first.countdown(10*HOUR), "4小时00分后到期");
        let next = CreditView::available(week, &data, 14*HOUR, Some(16*HOUR)).unwrap();
        assert!(next.early);
        assert_eq!(next.visible.end, 16*HOUR);
        assert!(CreditView::available(week, &data, 16*HOUR, Some(16*HOUR)).is_none());
        assert!(CreditView::available(week, &Value::Null, 10*HOUR, Some(WEEK+HOUR)).is_none());
        let following = Span {start:WEEK, end:2*WEEK, previous:false};
        assert!(CreditView::available(following, &Value::Null, WEEK, Some(WEEK+HOUR)).unwrap().early);
    }

    #[test]
    fn same_axis_for_real_samples_guides_and_clipped_balance() {
        let week = Span { start: 0, end: WEEK, previous:false };
        let v = CreditView { week, early:false, visible: Span { start: 0, end: 14*HOUR, previous:false }};
        let now = week.x(10*HOUR);
        let mut runs = vec![vec![(1., 1.)], vec![(now, 0.4)]];
        v.runs(&mut runs);
        assert_eq!(runs.len(), 1);
        assert!((runs[0][0].0 - 10./14.).abs() < 1e-6);
        let mut guide = vec![(now, 0.2), (week.x(18*HOUR), 0.6)];
        v.guide(&mut guide);
        assert_eq!(guide[0].0, runs[0][0].0);
        assert_eq!(guide[1].0, 1.);
        assert!((guide[1].1 - 0.4).abs() < 1e-6);
        let f = BalanceForecast { from: (now, 0.4), to: (week.x(18*HOUR), 0.), depleted:true,
            preliminary:false, lookback_ms: HOUR, rate_per_hour:5. };
        let clipped = v.balance(f).unwrap();
        assert!(!clipped.depleted);
        assert!((clipped.to.1 - 0.2).abs() < 1e-6);
        assert!(v.balance(BalanceForecast { to:(week.x(12*HOUR), 0.), ..f }).unwrap().depleted);
    }
}
