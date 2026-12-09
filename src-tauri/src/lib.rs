use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Quota {
    plan_type: String,
    windows: Vec<QuotaWindow>,
    credits: Option<u64>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
struct QuotaWindow {
    id: &'static str,
    label: String,
    used_percent: f64,
    reset_at: Option<u64>,
    period_ms: Option<u64>,
}

pub fn parse_quota(payload: &Value) -> Result<Quota, &'static str> {
    let limits = payload["rate_limit"]
        .as_object()
        .ok_or("未获取到额度数据")?;
    let plan = payload["plan_type"].as_str().unwrap_or("");
    let windows = ["primary_window", "secondary_window"]
        .into_iter()
        .filter_map(|id| {
            let data = limits.get(id)?.as_object()?;
            let used_percent = data.get("used_percent")?.as_f64()?.clamp(0., 100.);
            let secs = match data.get("limit_window_seconds") {
                None | Some(Value::Null) => {
                    Some(if id == "secondary_window" || plan == "prolite" {
                        604800
                    } else {
                        18000
                    })
                }
                Some(value) => value.as_u64().filter(|s| (1..=604800).contains(s)),
            };
            let label = match secs {
                None => "配额窗口".into(),
                Some(604800) => "周窗口".into(),
                Some(s) if s % 86400 == 0 => format!("{}天窗口", s / 86400),
                Some(s) if s % 3600 == 0 => format!("{}h 窗口", s / 3600),
                Some(s) if s % 60 == 0 => format!("{}分钟窗口", s / 60),
                Some(s) => format!("{s}秒窗口"),
            };
            let reset_at = data
                .get("reset_at")
                .and_then(Value::as_u64)
                .and_then(|s| s.checked_mul(1000))
                .filter(|s| (1..=8_640_000_000_000_000).contains(s));
            Some(QuotaWindow {
                id,
                label,
                used_percent,
                reset_at,
                period_ms: secs.map(|s| s * 1000),
            })
        })
        .collect::<Vec<_>>();
    if windows.is_empty() {
        return Err("没有可显示的额度窗口");
    }
    Ok(Quota {
        plan_type: plan.into(),
        windows,
        credits: payload["rate_limit_reset_credits"]["available_count"]
            .as_u64()
            .filter(|n| *n <= 9_007_199_254_740_991),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn preserves_reported_duration_and_epoch() {
        let quota = parse_quota(&json!({"plan_type":"plus","rate_limit":{
            "primary_window":{"used_percent":23.5,"reset_at":10000,"limit_window_seconds":604800},
            "secondary_window":{"used_percent":40,"limit_window_seconds":18000}
        }}))
        .unwrap();
        let value = serde_json::to_value(quota).unwrap();
        assert_eq!(value["windows"][0]["periodMs"], 604800000);
        assert_eq!(value["windows"][0]["resetAt"], 10000000);
        assert_eq!(value["windows"][1]["label"], "5h 窗口");
    }
    #[test]
    fn does_not_invent_usage() {
        assert!(parse_quota(&json!({"rate_limit":{"primary_window":{"reset_at":10}}})).is_err());
    }
    #[test]
    fn distinguishes_missing_and_invalid_duration() {
        let quota = parse_quota(&json!({"plan_type":"prolite","rate_limit":{
            "primary_window":{"used_percent":37},
            "secondary_window":{"used_percent":92,"limit_window_seconds":-1}
        }}))
        .unwrap();
        assert_eq!(quota.windows[0].period_ms, Some(604800000));
        assert_eq!(quota.windows[1].period_ms, None);
        assert_eq!(quota.credits, None);
    }
}
