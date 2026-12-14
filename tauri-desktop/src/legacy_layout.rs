use serde_json::{json, Map, Value};

/// Read-only compatibility with the display choices in Electron layout.json.
/// Do not copy its bounds (DIP vs physical), identities, or unknown fields.
pub fn for_display(bytes: &[u8]) -> Option<Value> {
    let value: Value = serde_json::from_slice(bytes).ok()?;
    let input = value["preferences"].as_object()?;
    let mut prefs = Map::new();
    for (key, options) in [
        ("dailyUsageMode", &["off", "percent", "rate"][..]),
        ("theme", &["dark", "light", "system"][..]),
        ("fontSize", &["small", "medium", "large"]),
        (
            "cardOpacity",
            &["faint", "light", "medium", "high", "solid"],
        ),
        ("balanceChart", &["off", "low", "medium", "high"]),
        ("rateChart", &["off", "low", "medium", "high"]),
    ] {
        if let Some(v) = input
            .get(key)
            .and_then(Value::as_str)
            .filter(|v| options.contains(v))
        {
            prefs.insert(key.into(), json!(v));
        }
    }
    for key in [
        "showLastWeek",
        "showRemaining",
        "showMcp",
        "codexDaily",
        "showForecast",
        "showRecommended",
        "predictRate",
        "rateLogScale",
    ] {
        if let Some(v) = input.get(key).and_then(Value::as_bool) {
            prefs.insert(key.into(), json!(v));
        }
    }
    for (name, min, max) in [("fontSize", 10, 28), ("cardOpacity", 0, 100)] {
        if let Some(v) = input
            .get(name)
            .and_then(Value::as_u64)
            .filter(|v| (min..=max).contains(v))
        {
            prefs.insert(name.into(), v.into());
        }
    }
    if let Some(tuning) = input.get("tuning").and_then(Value::as_object) {
        let mut safe = Map::new();
        for name in [
            "gapFactor",
            "rateRadius",
            "smoothMinutes",
            "forecastHours",
            "historyDays",
            "sigmaMinutes",
            "halfLifeDays",
        ] {
            if let Some(v) = tuning.get(name).filter(|v| v.is_number()) {
                safe.insert(name.to_owned(), v.clone());
            }
        }
        prefs.insert("tuning".into(), safe.into());
    }
    fn supports(id: &str) -> bool {
        matches!(id, "codex" | "glm")
    }
    for key in ["visible", "order"] {
        if let Some(ids) = input.get(key).and_then(Value::as_array) {
            let mut out = Vec::new();
            for id in ids
                .iter()
                .filter_map(Value::as_str)
                .filter(|id| supports(id))
            {
                if !out.contains(&id) {
                    out.push(id);
                }
            }
            if !out.is_empty() {
                prefs.insert(key.into(), json!(out));
            }
        }
    }
    let collapsed: Map<String, Value> = ["codex", "glm"]
        .into_iter()
        .filter_map(|id| {
            input
                .get("collapsed")?
                .get(id)?
                .as_bool()
                .map(|b| (id.to_owned(), json!(b)))
        })
        .collect();
    if !collapsed.is_empty() {
        prefs.insert("collapsed".into(), json!(collapsed));
    }
    let mut out = json!({"preferences": prefs});
    if let Some(length) = value["edgeLength"]
        .as_u64()
        .filter(|n| (80..=9_007_199_254_740_991).contains(n))
    {
        out["edgeLength"] = json!(length);
    }
    for key in ["alwaysOnTop", "locked", "edgeAutoHide"] {
        if let Some(v) = value[key].as_bool() {
            out[key] = json!(v);
        }
    }
    if let Some(n) = value["intervalMinutes"]
        .as_u64()
        .filter(|n| [1, 2, 5, 10, 15, 30, 60].contains(n))
    {
        out["intervalMinutes"] = json!(n);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_only_allowlisted_display_values() {
        let source = br#"{"bounds":{"x":1},"apiKey":"DO NOT RETURN","intervalMinutes":10,"locked":true,"edgeLength":980,"edgeAutoHide":true,
        "preferences":{"visible":["untrusted","codex","codex"],"order":["codex","glm"],"theme":"dark",
        "fontSize":"private string","rateChart":"high","collapsed":{"codex":true,"unknown":true},
        "showRemaining":true,"showForecast":false,"history":"never"}}"#;
        assert_eq!(
            for_display(source).unwrap(),
            json!({
                "preferences":{"visible":["codex"],"order":["codex","glm"],"theme":"dark",
                    "rateChart":"high","collapsed":{"codex":true},"showRemaining":true,"showForecast":false},
                "intervalMinutes":10, "locked":true,"edgeLength":980,"edgeAutoHide":true
            })
        );
        assert!(for_display(b"{").is_none());
        assert!(for_display(br#"{"preferences":null}"#).is_none());
    }
}
