// A child can briefly inherit open descriptors between process creation and
// exec, delaying release of a file lock even after the parent drops its file.
// Isolate only subprocess tests and fixtures that immediately reacquire locks.
#[cfg(all(test, feature = "providers"))]
fn isolate_test_file_locks() -> std::sync::MutexGuard<'static, ()> {
    static GATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    GATE.lock().unwrap_or_else(|err| err.into_inner())
}

pub mod credentials;
pub mod custom_source;
#[cfg(feature = "providers")]
pub mod extra_service;
pub mod history;
#[cfg(feature = "providers")]
pub mod providers;

use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};

const HOUR: u64 = 3_600_000;
const WEEK: u64 = 168 * HOUR;
const MAX_DATE: f64 = 8.64e15;
const CLAIM: &str = "https://api.openai.com/auth";

fn number(v: &Value) -> Option<f64> {
    v.as_f64()
        .or_else(|| v.as_str()?.trim().parse().ok())
        .filter(|x| x.is_finite())
}
fn epoch(v: &Value) -> Option<u64> {
    let n = number(v)?;
    let ms = if n > 1e12 { n } else { n * 1000.0 };
    (ms >= 1.0 && ms <= MAX_DATE).then_some(ms as u64)
}
fn usage(v: &Value) -> f64 {
    number(v).unwrap_or_default().clamp(0., 100.)
}
fn label(id: &str, plan: &str, ms: Option<u64>) -> String {
    match ms {
        None => "配额窗口".into(),
        Some(WEEK) if id == "primary_window" && plan == "prolite" => "每周".into(),
        Some(WEEK) => "周窗口".into(),
        Some(ms) if ms % (24 * HOUR) == 0 => format!("{}天窗口", ms / (24 * HOUR)),
        Some(ms) if ms % HOUR == 0 => format!("{}h 窗口", ms / HOUR),
        Some(ms) if ms % 60_000 == 0 => format!("{}分钟窗口", ms / 60_000),
        Some(ms) => format!("{}秒窗口", ms / 1000),
    }
}
pub fn parse_codex(body: &Value) -> Result<Value, &'static str> {
    let limits = body["rate_limit"].as_object().ok_or("未获取到配额数据")?;
    let plan = body["plan_type"].as_str().unwrap_or("");
    let windows: Vec<_> = ["primary_window", "secondary_window"].into_iter().filter_map(|id| {
        let window = limits.get(id)?.as_object()?;
        let duration = match window.get("limit_window_seconds") {
            Some(v) if !v.is_null() => v.as_u64().filter(|s| (1..=604_800).contains(s)).map(|s| s * 1000),
            _ if id == "secondary_window" || plan == "prolite" => Some(WEEK),
            _ => Some(5 * HOUR),
        };
        Some(json!({"id":id,"label":label(id,plan,duration),"periodMs":duration,
            "usedPercent":usage(window.get("used_percent")?),"resetAt":epoch(window.get("reset_at").unwrap_or(&Value::Null))}))
    }).collect();
    if windows.is_empty() {
        return Err("没有可显示的额度窗口");
    }
    Ok(
        json!({"planType":plan,"windows":windows,"credits":number(&body["rate_limit_reset_credits"]["available_count"])}),
    )
}
fn glm_period(limit: &Value) -> Option<u64> {
    let ty = limit["type"].as_str()?;
    if !matches!(ty, "TOKENS_LIMIT" | "CREDIT_LIMIT") {
        return None;
    }
    // 旧版单窗口 TOKENS_LIMIT 没有周期字段。
    if limit["unit"].is_null() && ty == "TOKENS_LIMIT" {
        return Some(5 * HOUR);
    }
    let count = &limit["number"];
    match number(&limit["unit"])? {
        3.0 if count.is_null() || number(count) == Some(5.0) => Some(5 * HOUR),
        6.0 if count.is_null() || number(count) == Some(1.0) => Some(WEEK),
        _ => None,
    }
}

fn glm_usage(limit: &Value) -> Option<f64> {
    if limit["type"] == "TOKENS_LIMIT" {
        return Some(usage(&limit["percentage"]));
    }
    number(&limit["percentage"])
        .or_else(|| {
            let current = number(&limit["currentValue"])?;
            let total = number(&limit["usage"])?;
            (current >= 0. && total > 0.).then(|| current / total * 100.)
        })
        .map(|used| used.clamp(0., 100.))
}

pub fn parse_glm(body: &Value) -> Result<Value, &'static str> {
    if body["success"].as_bool() != Some(true) {
        return Err("GLM 接口拒绝了查询");
    }
    let data = &body["data"];
    let limits = data["limits"].as_array().map(Vec::as_slice).unwrap_or(&[]);
    let mut result = json!({"level":data["level"].as_str().unwrap_or(""),"tokenWindow":null});
    let mut others = Vec::new();
    for v in limits.iter().filter(|v| v.is_object()) {
        if let Some(period) = glm_period(v) {
            if let Some(used) = glm_usage(v) {
                let slot = if period == WEEK { "weeklyWindow" } else { "tokenWindow" };
                if result[slot].is_null() {
                    result[slot] = json!({
                        "usedPercent":used,"resetAt":epoch(&v["nextResetTime"]),"periodMs":period
                    });
                }
                continue;
            }
        }
        let ty = v["type"].as_str().unwrap_or("");
        let title = match ty {
            "TIME_LIMIT" => "MCP 余额",
            "MCP_LIMIT" => "MCP 调用配额",
            "" => "其他配额",
            _ => ty,
        };
        others.push(json!({"type":ty,"label":title,"total":number(&v["usage"]).unwrap_or_default(),
            "current":number(&v["currentValue"]).unwrap_or_default(),"remaining":number(&v["remaining"]).unwrap_or_default()}));
    }
    result["others"] = Value::Array(others);
    Ok(result)
}
pub fn credit_details(body: &Value) -> Option<Vec<Value>> {
    Some(
        body["credits"]
            .as_array()?
            .iter()
            .filter(|c| c["status"] == "available")
            .map(|c| match &c["expires_at"] {
                Value::String(s) if s.len() <= 35 && s.contains('T') => json!(s),
                v => json!(epoch(v)),
            })
            .collect(),
    )
}
fn claims(token: &str) -> Option<Value> {
    let slices: Vec<_> = token.split('.').collect();
    if token.len() > 65_536
        || slices.len() != 3
        || slices.iter().any(|s| {
            s.is_empty()
                || !s
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-' || c == b'_')
        })
    {
        return None;
    }
    let bytes = URL_SAFE_NO_PAD.decode(slices[1]).ok()?;
    serde_json::from_slice(&bytes).ok()
}
fn identity(v: &Value) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty()
            && s.encode_utf16().count() <= 256
            && !s.chars().any(|c| {
                matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | '\u{feff}')
                    || (c != '\u{85}' && c.is_whitespace())
            })
    })
}
// Unsigned claims only separate local history; server performs authentication.
pub fn history_member(tokens: &Value, workspace: &str) -> Option<String> {
    identity(&json!(workspace))?;
    let id_claims = claims(tokens["id_token"].as_str()?)?;
    let id = id_claims.get(CLAIM)?.as_object()?;
    let user = identity(
        id.get("chatgpt_user_id")
            .filter(|v| !v.is_null())
            .or_else(|| id.get("user_id"))?,
    )?;
    let access_token = tokens["access_token"].as_str()?;
    let mut matching_access = false;
    if access_token.split('.').count() == 3 {
        let access = claims(access_token)?;
        if let Some(auth) = access.get(CLAIM) {
            let auth = auth.as_object()?;
            for field in ["chatgpt_user_id", "user_id"] {
                if let Some(p) = auth.get(field).filter(|x| !x.is_null()) {
                    let p = identity(p)?;
                    if id
                        .get(field)
                        .is_some_and(|v| !v.is_null() && v.as_str() != Some(p))
                    {
                        return None;
                    }
                }
            }
            let access_user = auth
                .get("chatgpt_user_id")
                .filter(|v| !v.is_null())
                .or_else(|| auth.get("user_id"))
                .filter(|v| !v.is_null());
            if let Some(u) = access_user {
                if identity(u)? != user {
                    return None;
                }
            }
            let access_workspace = auth.get("chatgpt_account_id").filter(|v| !v.is_null());
            if access_workspace.is_some_and(|v| v.as_str() != Some(workspace)) {
                return None;
            }
            matching_access = access_workspace.is_some() && access_user.is_some();
        }
    }
    if id
        .get("chatgpt_account_id")
        .is_some_and(|v| !v.is_null() && identity(v).is_none())
    {
        return None;
    }
    if id.get("chatgpt_account_id").and_then(Value::as_str) != Some(workspace) && !matching_access {
        return None;
    }
    Some(user.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn token(workspace: &str, user: &str) -> String {
        format!(
            "a.{}.b",
            URL_SAFE_NO_PAD.encode(
                json!({(CLAIM):{"chatgpt_account_id":workspace,"chatgpt_user_id":user}})
                    .to_string()
            )
        )
    }
    #[test]
    fn codex_windows_and_no_invented_usage() {
        let v = parse_codex(
            &json!({"plan_type":"prolite","rate_limit":{"primary_window":{"used_percent":17,
            "reset_at":10000},"secondary_window":{"used_percent":37,"limit_window_seconds":-2}}}),
        )
        .unwrap();
        assert_eq!(v["windows"][0]["label"], "每周");
        assert_eq!(v["windows"][0]["resetAt"], 10000000);
        assert!(v["windows"][1]["periodMs"].is_null());
        assert!(parse_codex(&json!({"rate_limit":{"primary_window":{"reset_at":1}}})).is_err());
    }
    #[test]
    fn glm_preserves_mcp_and_token_window() {
        let v=parse_glm(&json!({"success":true,"data":{"level":"pro","limits":[{"type":"TOKENS_LIMIT","percentage":"29"},
            {"type":"TIME_LIMIT","usage":40,"remaining":22}]}})).unwrap();
        assert_eq!(v["tokenWindow"]["usedPercent"].as_f64(), Some(29.));
        assert_eq!(v["others"][0]["label"], "MCP 余额");
        assert!(parse_glm(&json!({"success":false})).is_err());
    }
    #[test]
    fn glm_legacy_lite_keeps_a_single_zero_percent_session() {
        let data = parse_glm(&json!({"success":true,"data":{"level":"lite","limits":[
            {"type":"TOKENS_LIMIT","unit":3,"number":5,"usage":500,"currentValue":15},
            {"type":"TIME_LIMIT","usage":80,"currentValue":10,"remaining":70}
        ]}})).unwrap();
        assert_eq!(data, json!({
            "level":"lite",
            "tokenWindow":{"usedPercent":0.0,"periodMs":5*HOUR,"resetAt":null},
            "others":[{"type":"TIME_LIMIT","label":"MCP 余额","total":80.0,"current":10.0,"remaining":70.0}]
        }));
    }
    #[test]
    fn glm_credit_windows_use_period_not_position() {
        let data = parse_glm(&json!({"success":true,"data":{"limits":[
            {"type":"CREDIT_LIMIT","unit":6,"number":1,"currentValue":42,"usage":200,"nextResetTime":1900000000},
            {"type":"CREDIT_LIMIT","unit":"3","number":"5","percentage":0},
            {"type":"MCP_LIMIT","usage":80,"remaining":80}
        ]}})).unwrap();
        assert_eq!(data["tokenWindow"], json!({"usedPercent":0.0,"periodMs":5*HOUR,"resetAt":null}));
        assert_eq!(data["weeklyWindow"], json!({"usedPercent":21.0,"periodMs":WEEK,"resetAt":1900000000000u64}));
        assert_eq!(data["others"].as_array().unwrap().len(), 1);
        assert_eq!(data["others"][0]["type"], "MCP_LIMIT");
    }
    #[test]
    fn glm_weekly_only_does_not_fabricate_a_session() {
        let data = parse_glm(&json!({"success":true,"data":{"limits":[
            {"type":"TOKENS_LIMIT","unit":6,"number":1,"percentage":"65"},
            {"type":"CREDIT_LIMIT","unit":3,"number":5,"usage":0,"currentValue":2},
            {"type":"CREDIT_LIMIT","unit":3,"number":8,"percentage":90}
        ]}})).unwrap();
        assert!(data["tokenWindow"].is_null());
        assert_eq!(data["weeklyWindow"]["usedPercent"], 65.0);
        assert_eq!(data["others"].as_array().unwrap().len(), 2);
    }
    #[test]
    fn credits_keep_available_only() {
        let d=credit_details(&json!({"credits":[{"status":"used"},{"status":"available","expires_at":"2030-01-01T00:00:00Z"},
            {"status":"available","expires_at":1900000000}]})).unwrap();
        assert_eq!(
            d,
            vec![json!("2030-01-01T00:00:00Z"), json!(1900000000000u64)]
        );
    }
    #[test]
    fn history_isolates_workspace_and_user() {
        let t = json!({"id_token":token("work","user"),"access_token":token("work","user")});
        assert_eq!(history_member(&t, "work"), Some("user".into()));
        assert!(history_member(&t, "other").is_none());
        let other = json!({"id_token":token("work","user2"),"access_token":token("work","user2")});
        assert_ne!(history_member(&t, "work"), history_member(&other, "work"));
        let mismatch =
            json!({"id_token":token("work","user"),"access_token":token("work","user2")});
        assert!(history_member(&mismatch, "work").is_none());
        let switched =
            json!({"id_token":token("work","user"),"access_token":token("other","user")});
        assert!(history_member(&switched, "other").is_some());
    }
}
