//! Native UI adapter for the shared Rust predictor.
pub use quota_deck_forecast::{Mode, RatePlot, calculate};

#[cfg(windows)]
pub trait ModeLabel {
    fn label(self) -> &'static str;
}
#[cfg(windows)]
impl ModeLabel for Mode {
    fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭预测",
            Self::Advanced => "高级预测",
            Self::Daily => "均分预测",
            Self::Adaptive => "自适应预测",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;
    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn four_modes_preserve_the_scope_of_prediction() {
        assert_eq!(Mode::default(), Mode::Advanced);
        let demo = model::demo(NOW);
        for mode in Mode::ALL {
            let plots = calculate(&demo, mode, NOW).expect("synthetic model");
            let week = plots.iter().find(|p| p.id == "secondary_window").unwrap();
            assert!(week.max >= 1.0);
            assert_eq!(week.guide.is_empty(), mode == Mode::Off);
            if mode != Mode::Off {
                assert!(week.guide.len() >= 2);
                assert!((week.total - 44.).abs() < 1e-8);
            }
        }
    }

    #[test]
    fn no_projected_guide_past_reset_and_no_history_no_prediction() {
        let mut demo = model::demo(NOW);
        let p = calculate(&demo, Mode::Adaptive, NOW + 25 * 3_600_000).unwrap();
        assert!(p.iter().all(|p| p.guide.is_empty()));
        demo["history"] = serde_json::json!([]);
        let p = calculate(&demo, Mode::Advanced, NOW).unwrap();
        assert!(p.iter().all(|p| p.guide.is_empty()));
    }

    #[test]
    fn fresh_live_balance_can_draw_before_current_window_history() {
        use serde_json::json;
        const H: u64 = 3_600_000;
        let mut demo = model::demo(NOW);
        demo["providers"]["codex"]["dataAt"] = json!(NOW);
        demo["history"] = json!([]);
        for mode in [Mode::Advanced, Mode::Daily, Mode::Adaptive] {
            let plots = calculate(&demo, mode, NOW).unwrap();
            for (id, remaining) in [("primary_window", 71.), ("secondary_window", 44.)] {
                let plot = plots.iter().find(|p| p.id == id).unwrap();
                if mode == Mode::Adaptive { assert!(plot.guide.len() > 2); } else { assert_eq!(plot.guide.len(), 2); }
                assert!((plot.total - remaining).abs() < 1e-8);
            }
        }
        let off = calculate(&demo, Mode::Off, NOW).unwrap();
        assert!(off.iter().all(|p| p.guide.is_empty()));

        demo["history"] = model::demo(NOW)["history"].clone();
        demo["providers"]["codex"]["stale"] = json!(true);
        let stale = calculate(&demo, Mode::Advanced, NOW).unwrap();
        assert!(stale.iter().all(|p| p.guide.is_empty()));

        demo["providers"]["codex"]["stale"] = json!(false);
        demo["history"] = json!([]);
        demo["providers"]["codex"]["dataAt"] = json!(NOW - 5 * H);
        let old_cycle = calculate(&demo, Mode::Advanced, NOW).unwrap();
        assert!(
            old_cycle
                .iter()
                .find(|p| p.id == "primary_window")
                .unwrap()
                .guide
                .is_empty()
        );
    }

    #[test]
    fn daily_peaks_track_local_time_and_preserve_remaining_mass() {
        use serde_json::json;
        const H: u64 = 3_600_000;
        let mut demo = model::demo(NOW);
        let mut used = 10.0;
        // Three completed quiet days with a single consumption burst every 24h.
        let rows: Vec<_> = (0..96u64)
            .map(|i| {
                if i % 24 == 5 {
                    used += 5.;
                }
                json!({"provider":"codex","timestampMs":NOW-(96-i)*H, "sampleIntervalMs":H,
                "data":{"planType":"plus","windows":[{"id":"secondary_window","periodMs":168*H,
                "resetAt":NOW+24*H,"usedPercent":used}]}})
            })
            .collect();
        demo["history"] = json!(rows);
        for mode in [Mode::Daily, Mode::Advanced] {
            let plots = calculate(&demo, mode, NOW).unwrap();
            let week = plots.iter().find(|p| p.id == "secondary_window").unwrap();
            assert!(week.guide.len() > 2);
            assert!(week.guide.iter().any(|p| p[1] > week.guide[0][1] * 2.));
            assert!((week.total - (100. - used)).abs() < 1e-8);
        }
        // Plan changes must not learn the earlier plan's peak.
        demo["providers"]["codex"]["data"]["planType"] = json!("pro");
        let plots = calculate(&demo, Mode::Advanced, NOW).unwrap();
        assert_eq!(
            plots
                .iter()
                .find(|p| p.id == "secondary_window")
                .unwrap()
                .guide
                .len(),
            2
        );
    }
}
