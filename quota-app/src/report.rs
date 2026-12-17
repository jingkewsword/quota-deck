//! Local Codex report access. No forecast, refresh or profile reads.
use super::Dataset;
use quota_model::{
    Meter,
    history::{Span, WEEK},
    observation::Source,
    report::{UsageReport, usage_report},
};
use std::collections::BTreeMap;

impl Dataset {
    /// Retain past slot layouts when the plan changes. A previous slot of
    /// the same duration shares the active slot's calendar anchor, not data.
    pub fn report_meters(&self) -> Vec<Meter> {
        if self.source != Source::Codex {
            return Vec::new();
        }
        let mut meters = Vec::<Meter>::new();
        let mut latest = BTreeMap::new();
        for p in self
            .input
            .iter()
            .filter(|p| (1..=WEEK).contains(&p.period) && p.reset >= p.period)
        {
            let point = latest.entry((p.id.as_str(), p.period)).or_insert(p);
            if p.time >= point.time {
                *point = p;
            }
        }
        for meter in &self.meters {
            if !self.source.capabilities(meter).previous {
                continue;
            }
            let key = (meter.id.as_deref().unwrap(), meter.period_ms.unwrap());
            latest.remove(&key);
            meters.push(meter.clone());
        }
        let active = meters.len();
        for ((id, period), p) in latest {
            let reset = meters[..active]
                .iter()
                .find(|m| m.period_ms == Some(period))
                .and_then(|m| m.reset_at)
                .unwrap_or(p.reset);
            let label = match id {
                "primary_window" => "历史主窗口",
                "secondary_window" => "历史次窗口",
                _ => "历史窗口",
            };
            meters.push(Meter {
                id: Some(id.to_owned()),
                label: label.into(),
                period_ms: Some(period),
                reset_at: Some(reset),
                remaining: 100. - p.used,
            });
        }
        meters
    }

    pub fn usage_report(&self, meter: &Meter, span: Span, gap_factor: f64) -> UsageReport {
        if self.source != Source::Codex {
            return UsageReport::default();
        }
        usage_report(&self.input, meter, span, gap_factor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn previous_weekly_slot_stays_separate_on_the_same_axis() {
        let active = json!({"id":"primary_window","label":"每周","usedPercent":10,"periodMs":WEEK,"resetAt":WEEK+1_000_000});
        let old = json!({"id":"secondary_window","usedPercent":70,"periodMs":WEEK,"resetAt":WEEK});
        let dataset = Dataset::codex(&json!({
            "providers":{"codex":{"data":{"windows":[active]}}},
            "history":[
                {"provider":"codex","timestampMs":500_000,"data":{"windows":[old]}},
                {"provider":"codex","timestampMs":1_300_000,"data":{"windows":[active]}}
            ]
        }));
        let meters = dataset.report_meters();
        assert_eq!(meters.len(), 2);
        assert_eq!(meters[0].label, "每周");
        assert_eq!(meters[1].id.as_deref(), Some("secondary_window"));
        assert_eq!(meters[0].reset_at, meters[1].reset_at);
        let span = Span {
            start: 1,
            end: 1_300_000,
            previous: false,
        };
        let a = dataset.usage_report(&meters[0], span, 1.5);
        let b = dataset.usage_report(&meters[1], span, 1.5);
        assert_eq!(a.runs[0][0].remaining, 90.);
        assert_eq!(b.runs[0][0].remaining, 30.);
        assert!(!a.cycles[0].reset && !b.cycles[0].reset);
    }
}
