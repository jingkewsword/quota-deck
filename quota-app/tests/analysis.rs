use quota_app::{Dataset, Options, supplier::Suppliers};
use quota_deck_forecast::Mode;
use quota_model::observation::Guidance;
use serde_json::json;
use std::sync::Arc;

const NOW: u64 = 1_800_000_000_000;
fn data(i: u64) -> serde_json::Value {
    json!({"windows":[{"id":"primary_window","label":"Test","periodMs":18000000.0,
        "resetAt":(NOW+3_600_000) as f64,"usedPercent":10+i}]})
}

#[test]
fn changing_forecast_reuses_measured_data_and_preserves_the_past() {
    let history: Vec<_> = (0..=24)
        .map(|i| json!({"provider":"codex","timestampMs":NOW-(24-i)*300_000,"data":data(i)}))
        .collect();
    let snapshot = json!({"providers":{"codex":{"dataAt":NOW,"data":data(24)}},"history":history});
    let input = Dataset::codex(&snapshot);
    let opt = Options {
        interval_minutes: 5,
        smooth_minutes: 20,
        ..Default::default()
    };
    let a = input.analyze(NOW, opt);
    let b = input.analyze(
        NOW,
        Options {
            mode: Mode::Off,
            ..opt
        },
    );
    assert!(Arc::ptr_eq(&a[0].facts, &b[0].facts));
    assert!(Arc::ptr_eq(&a[0].rates, &b[0].rates));
    assert!(!a[0].rates.is_empty() && a[0].gold.is_some() && b[0].gold.is_none());
    assert!(a[0].green.is_some());
    assert_eq!(a[0].green, b[0].green);
    assert!(a[0].facts.backfill.is_some());
    assert_eq!(a[0].facts.history.runs[0].len(), 25);
    let c = input.analyze(
        NOW,
        Options {
            smooth_minutes: 0,
            ..opt
        },
    );
    assert!(Arc::ptr_eq(&a[0].facts, &c[0].facts));
    assert!(!Arc::ptr_eq(&a[0].rates, &c[0].rates));
    let past = input.analyze(
        NOW,
        Options {
            previous: true,
            ..opt
        },
    );
    assert!(past[0].green.is_none() && past[0].gold.is_none() && past[0].facts.backfill.is_none());
    let stale = input.analyze(NOW + 500_000, opt);
    assert!(stale[0].green.is_none() && stale[0].gold.is_none());
}

#[test]
fn supplier_window_id_does_not_grant_codex_algorithms() {
    let mut session = Suppliers::default();
    let mut source = json!({"id":"sample","revision":"a","display":{"rate":true}});
    let mut last = None;
    for i in 0..=12 {
        last = session.record(
            &source,
            &json!({"dataAt":NOW-(12-i)*300_000,"data":data(i)}),
            5,
        );
    }
    let results = last.unwrap().analyze(NOW, Options::default());
    let r = &results[0];
    assert_eq!(r.facts.capabilities.guidance, Guidance::Recommended);
    assert!(!r.rates.is_empty() && r.recommended.is_some());
    assert!(r.gold.is_none() && r.green.is_none());
    source["revision"] = json!("b");
    let next = session
        .record(&source, &json!({"dataAt":NOW,"data":data(12)}), 5)
        .unwrap();
    assert!(next.analyze(NOW, Options::default())[0].rates.is_empty());
    session.remove("sample");
    assert!(session.datasets().is_empty());
}

#[test]
fn hidden_supplier_lines_keep_samples_but_not_another_sessions_data() {
    let mut session = Suppliers::default();
    let mut source = json!({"id":"sample","revision":"a","display":{"rate":false,"balance":false}});
    for i in 0..=12 {
        session.record(
            &source,
            &json!({"dataAt":NOW-(12-i)*300_000,"data":data(i)}),
            5,
        );
    }
    let samples = session.datasets();
    assert!(
        !samples["sample"].analyze(NOW, Options::default())[0]
            .rates
            .is_empty()
    );
    source["followSession"] = json!("new lease");
    let fresh = session
        .record(&source, &json!({"dataAt":NOW,"data":data(12)}), 5)
        .unwrap();
    assert!(fresh.analyze(NOW, Options::default())[0].rates.is_empty());
    session.record(&source, &json!({"error":"offline"}), 5);
    assert!(session.datasets().is_empty());
}
