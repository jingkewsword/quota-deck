//! Draw data for the native rate plot; no storage, network, or UI in the predictor.
use rquickjs::{Context, Function, Runtime};
use serde::Deserialize;
use serde_json::Value;
use std::time::{Duration, Instant};

#[derive(Copy, Clone, Debug, Default, PartialEq, Eq, Deserialize, serde::Serialize)]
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

    #[cfg(windows)]
    pub fn label(self) -> &'static str {
        match self {
            Self::Off => "关闭预测",
            Self::Simple => "简单预测",
            Self::Daily => "均分预测",
            Self::Complex => "复杂预测",
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RatePlot {
    pub id: String,
    pub max: f64,
    pub rates: Vec<Vec<[f32; 2]>>,
    pub guide: Vec<[f32; 2]>,
    #[cfg(test)]
    pub total: f64,
}

pub fn calculate(snapshot: &Value, mode: Mode, now: u64) -> Option<Vec<RatePlot>> {
    let input = serde_json::to_string(snapshot).ok()?;
    if input.len() > 20 * 1024 * 1024 {
        return None;
    }
    let runtime = Runtime::new().ok()?;
    runtime.set_memory_limit(160 * 1024 * 1024);
    runtime.set_max_stack_size(512 * 1024);
    let deadline = Instant::now() + Duration::from_secs(2);
    runtime.set_interrupt_handler(Some(Box::new(move || Instant::now() >= deadline)));
    let context = Context::full(&runtime).ok()?;
    context.with(|ctx| {
        ctx.eval::<(), _>(include_str!("../forecast/format.js"))
            .ok()?;
        ctx.eval::<(), _>(include_str!("../forecast/history.js"))
            .ok()?;
        ctx.eval::<(), _>(include_str!("../forecast/adapter.js"))
            .ok()?;
        let f: Function = ctx.globals().get("computeForecast").ok()?;
        // Pass JSON as data in function arguments; never concatenate it into code.
        let output: rquickjs::Value = f.call((input, mode.key(), now as f64)).ok()?;
        let json = ctx.json_stringify(output).ok()??.to_string().ok()?;
        serde_json::from_str(&json).ok()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model;
    const NOW: u64 = 1_800_000_000_000;

    #[test]
    fn four_modes_preserve_the_scope_of_prediction() {
        assert_eq!(Mode::default(), Mode::Simple);
        let demo = model::demo(NOW);
        for mode in Mode::ALL {
            let plots = calculate(&demo, mode, NOW).expect("synthetic model");
            let week = plots.iter().find(|p| p.id == "secondary_window").unwrap();
            assert!(!week.rates.is_empty());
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
        let p = calculate(&demo, Mode::Complex, NOW + 25 * 3_600_000).unwrap();
        assert!(p.iter().all(|p| p.guide.is_empty()));
        demo["history"] = serde_json::json!([]);
        let p = calculate(&demo, Mode::Simple, NOW).unwrap();
        assert!(p.iter().all(|p| p.guide.is_empty()));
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
        for mode in [Mode::Daily, Mode::Complex] {
            let plots = calculate(&demo, mode, NOW).unwrap();
            let week = plots.iter().find(|p| p.id == "secondary_window").unwrap();
            assert!(week.guide.len() > 2);
            assert!(week.guide.iter().any(|p| p[1] > week.guide[0][1] * 2.));
            assert!((week.total - (100. - used)).abs() < 1e-8);
        }
        // Plan changes must not learn the earlier plan's peak.
        demo["providers"]["codex"]["data"]["planType"] = json!("pro");
        let plots = calculate(&demo, Mode::Complex, NOW).unwrap();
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
