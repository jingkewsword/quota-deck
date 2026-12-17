// Compatibility subset for the original declarative config. Rendering sees
// labels and normalized windows only, never the arbitrary provider response.
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashSet, net::Ipv4Addr};

const INVALID: &str = "供应商配置无效或含此预览尚未支持的字段";
const RESPONSE: &str = "供应商响应与额度映射不符";

pub struct Source<'a> {
    pub id: &'a str,
    pub name: &'a str,
    pub url: &'a str,
    pub header: &'a str,
    pub prefix: &'a str,
    pub revision: String,
    pub allow_private: bool,
    pub loopback: bool,
    config: &'a Value,
}

fn object(v: &Value, keys: &[&str]) -> bool {
    v.as_object()
        .is_some_and(|o| o.keys().all(|k| keys.contains(&k.as_str())))
}
fn string(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.is_empty() && s.len() <= max && s.trim() == *s && !s.chars().any(char::is_control)
    })
}
fn valid_field(s: &str) -> bool {
    s.len() <= 80
        && !s.is_empty()
        && s.bytes()
            .next()
            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        && !matches!(s, "__proto__" | "constructor" | "prototype")
}
pub(crate) fn path(p: &Value) -> bool {
    p.as_array().is_some_and(|a| {
        (1..=16).contains(&a.len())
            && a.iter().all(|x| {
                x.as_str().is_some_and(valid_field)
                    || x.as_u64().is_some_and(|i| i <= 1000)
                    || (object(x, &["field", "equals", "first"])
                        && x["field"].as_str().is_some_and(valid_field)
                        && string(&x["equals"], 80).is_some()
                        && (x.get("first").is_none() || x["first"].is_boolean()))
            })
    })
}
fn read<'a>(v: &'a Value, p: &Value) -> Option<&'a Value> {
    let mut v = v;
    for segment in p.as_array()? {
        v = if let Some(s) = segment.as_str() {
            v.as_object()?.get(s)?
        } else if let Some(i) = segment.as_u64() {
            v.as_array()?.get(i as usize)?
        } else {
            let mut matches = v.as_array()?.iter().filter(|r| {
                r.get(segment["field"].as_str().unwrap_or_default()) == segment.get("equals")
            });
            let first = matches.next()?;
            if segment["first"].as_bool() != Some(true) && matches.next().is_some() {
                return None;
            }
            first
        };
    }
    Some(v)
}
fn amount(v: &Value) -> Option<f64> {
    v.as_f64().filter(|x| x.is_finite() && *x >= 0.)
}
fn typed(v: &Value, units: &[&str]) -> bool {
    object(v, &["path", "unit", "legacyNumber", "optional"])
        && ["optional", "legacyNumber"]
            .iter()
            .all(|k| v.get(*k).is_none_or(Value::is_boolean))
        && path(&v["path"])
        && v["unit"].as_str().is_some_and(|u| units.contains(&u))
}
fn bytes(u: &Value) -> Option<f64> {
    Some(match u.as_str()? {
        "count" | "bytes" => 1.,
        "kilobytes" => 1e3,
        "megabytes" => 1e6,
        "gigabytes" => 1e9,
        _ => return None,
    })
}
fn period(v: &Value) -> Option<f64> {
    let m = match v["unit"].as_str()? {
        "ms" => 1.,
        "seconds" => 1e3,
        "minutes" => 60e3,
        "hours" => 3600e3,
        "days" => 86400e3,
        _ => return None,
    };
    let p = amount(&v["value"])? * m;
    (0. < p && p <= 366. * 86400e3 && object(v, &["unit", "value"])).then_some(p)
}
// Check the literal authority before URL normalization. No DNS, shorthand IP,
// userinfo, arbitrary hosts or implicit port in local mode.
pub(crate) fn checked_local(v: &Value) -> Option<&str> {
    let url = string(v, 2048)?;
    if url.contains(['?', '#', '\\']) || url.chars().any(char::is_whitespace) {
        return None;
    }
    let authority = url.strip_prefix("http://")?.split('/').next()?;
    let (host, port) = authority.split_once(':')?;
    if !matches!(host, "127.0.0.1" | "localhost")
        || port.starts_with('0')
        || !port.bytes().all(|b| b.is_ascii_digit())
        || port.parse::<u16>().ok()? == 0
    {
        return None;
    }
    Some(url)
}
pub(crate) fn checked_https(v: &Value) -> Option<&str> {
    let url = string(v, 2048)?;
    let authority = url.strip_prefix("https://")?.split('/').next()?;
    (!url.contains(['?', '#', '\\'])
        && authority.contains('.')
        && !authority.ends_with('.')
        && authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-'))
    .then_some(url)
}
fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(x) => *x,
        Value::Number(x) => x.as_f64().is_some_and(|x| x != 0.),
        Value::String(x) => !x.is_empty(),
        _ => true,
    }
}
fn old_number(v: &Value) -> Option<f64> {
    match v {
        Value::Number(x) => x.as_f64(),
        Value::String(s) if s.trim().is_empty() => Some(0.),
        Value::String(s) => s.trim().parse().ok().filter(|x: &f64| x.is_finite()),
        Value::Bool(v) => Some(if *v { 1. } else { 0. }),
        Value::Null => Some(0.),
        _ => None,
    }
}
pub fn parse(v: &Value) -> Result<Source<'_>, &'static str> {
    if !object(
        v,
        &[
            "id", "name", "visible", "auth", "request", "success", "slots", "display", "plan",
            "details", "website",
        ],
    ) {
        return Err(INVALID);
    }
    let id = string(&v["id"], 40)
        .filter(|s| {
            s.as_bytes()[0].is_ascii_lowercase()
                && s.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
                && !matches!(*s, "glm" | "codex" | "constructor")
        })
        .ok_or(INVALID)?;
    let name = string(&v["name"], 180).ok_or(INVALID)?;
    if v.get("visible").is_some_and(|b| !b.is_boolean()) {
        return Err(INVALID);
    }
    if let Some(display) = v.get("display") {
        if !object(display, &["daily", "balance", "rate"])
            || display
                .as_object()
                .unwrap()
                .values()
                .any(|v| !v.is_boolean())
        {
            return Err(INVALID);
        }
    }
    let req = &v["request"];
    let loopback = req["allowLocal"] == true;
    let url = if loopback {
        checked_local(&req["url"])
    } else {
        checked_https(&req["url"])
    }
    .ok_or(INVALID)?;
    if !object(req, &["url", "allowPrivate", "allowLocal"])
        || req.get("allowLocal").is_some_and(|x| !x.is_boolean())
        || req.get("allowPrivate").is_some_and(|x| !x.is_boolean())
    {
        return Err(INVALID);
    }
    if v.get("website").is_some_and(|x| checked_https(x).is_none()) {
        return Err(INVALID);
    }
    if v.get("plan")
        .is_some_and(|x| !object(x, &["path"]) || !path(&x["path"]))
    {
        return Err(INVALID);
    }
    if let Some(details) = v.get("details") {
        if !object(
            details,
            &[
                "path",
                "typeField",
                "exclude",
                "labels",
                "currentField",
                "totalField",
                "remainingField",
            ],
        ) || !path(&details["path"])
            || ["typeField", "currentField", "totalField", "remainingField"]
                .iter()
                .any(|field| !details[*field].as_str().is_some_and(valid_field))
            || !details["exclude"].as_array().is_some_and(|a| {
                a.len() <= 20 && a.iter().all(|x| x.as_str().is_some_and(|x| x.len() <= 80))
            })
            || !details["labels"].as_object().is_some_and(|m| {
                m.len() <= 20
                    && m.iter()
                        .all(|(k, v)| valid_field(k) && string(v, 60).is_some())
            })
        {
            return Err(INVALID);
        }
    }
    let auth = &v["auth"];
    let header = auth["header"]
        .as_str()
        .filter(|s| matches!(*s, "Authorization" | "X-API-Key"))
        .ok_or(INVALID)?;
    let prefix = auth
        .get("prefix")
        .map(|x| {
            x.as_str()
                .filter(|s| matches!(*s, "" | "Bearer "))
                .ok_or(INVALID)
        })
        .transpose()?
        .unwrap_or("");
    if !object(auth, &["env", "header", "prefix"])
        || !auth["env"].as_str().is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 128
                && s.as_bytes()[0].is_ascii_uppercase()
                && s.bytes()
                    .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
    {
        return Err(INVALID);
    }
    if let Some(s) = v.get("success") {
        if !object(s, &["path", "equals", "truthy"])
            || s.get("truthy").is_some_and(|b| !b.is_boolean())
            || !path(&s["path"])
            || !(s["equals"].is_string() || s["equals"].is_number() || s["equals"].is_boolean())
        {
            return Err(INVALID);
        }
    }
    let slots = v["slots"]
        .as_array()
        .filter(|a| (1..=3).contains(&a.len()))
        .ok_or(INVALID)?;
    let mut seen = HashSet::new();
    const ABS: &[&str] = &["count", "bytes", "kilobytes", "megabytes", "gigabytes"];
    const ALL: &[&str] = &[
        "percent",
        "count",
        "bytes",
        "kilobytes",
        "megabytes",
        "gigabytes",
    ];
    for (i, s) in slots.iter().enumerate() {
        let id = s["id"].as_str().ok_or(INVALID)?;
        if (i == 0 && id != "primary")
            || (i > 0 && !matches!(id, "weekly" | "monthly"))
            || !seen.insert(id)
            || !object(
                s,
                &[
                    "id", "label", "used", "limit", "reset", "period", "optional",
                ],
            )
            || s.get("optional").is_some_and(|v| !v.is_boolean())
            || string(&s["label"], 120).is_none()
            || !typed(&s["used"], ALL)
        {
            return Err(INVALID);
        }
        if s["used"]["unit"] == "percent" {
            if s.get("limit").is_some() {
                return Err(INVALID);
            }
        } else if !typed(&s["limit"], ABS)
            || (s["used"]["unit"] == "count") != (s["limit"]["unit"] == "count")
        {
            return Err(INVALID);
        }
        if s.get("reset").is_some_and(|r| {
            !typed(
                r,
                &[
                    "unix-seconds",
                    "unix-ms",
                    "unix-auto",
                    "in-seconds",
                    "in-ms",
                    "iso",
                ],
            )
        }) || s.get("period").is_some_and(|p| period(p).is_none())
        {
            return Err(INVALID);
        }
    }
    Ok(Source {
        id,
        name,
        url,
        header,
        prefix,
        revision: format!("{:x}", Sha256::digest(v.to_string())),
        allow_private: !loopback && req["allowPrivate"] != false,
        loopback,
        config: v,
    })
}

impl Source<'_> {
    pub fn map(&self, data: &Value, now: u64) -> Result<Value, &'static str> {
        if let Some(s) = self.config.get("success") {
            let value = read(data, &s["path"]).ok_or(RESPONSE)?;
            let success = if s["truthy"] == true {
                truthy(value)
            } else {
                Some(value) == s.get("equals")
            };
            if !success {
                return Err(RESPONSE);
            }
        }
        let mut rows = Vec::new();
        for s in self.config["slots"].as_array().ok_or(RESPONSE)? {
            let field = |k: &str| read(data, &s[k]["path"]);
            let used_field = field("used");
            if used_field.is_none() && s["optional"] == true {
                continue;
            }
            let mut used = if s["used"]["legacyNumber"] == true {
                used_field.and_then(old_number).unwrap_or_default()
            } else {
                used_field.and_then(amount).ok_or(RESPONSE)?
            };
            let mut label = s["label"].clone();
            if let Some(l) = s.get("limit") {
                let n = field("limit")
                    .and_then(amount)
                    .filter(|&x| x > 0.)
                    .ok_or(RESPONSE)?;
                if self.loopback && s["used"]["unit"] == "count" && used < 1e12 && n < 1e12 {
                    label = json!(format!(
                        "{}  {used:.2} / {n}",
                        label.as_str().ok_or(RESPONSE)?
                    ));
                }
                used = used * bytes(&s["used"]["unit"]).ok_or(RESPONSE)?
                    / (n * bytes(&l["unit"]).ok_or(RESPONSE)?)
                    * 100.;
            }
            if !used.is_finite() {
                return Err(RESPONSE);
            }
            let mut reset = None;
            if let Some(r) = s.get("reset") {
                let raw = field("reset");
                let unit = r["unit"].as_str().ok_or(RESPONSE)?;
                if r["legacyNumber"] == true {
                    reset = raw.and_then(old_number).filter(|&n| n > 0.).map(|n| {
                        if n <= 1e12 {
                            n * 1e3
                        } else {
                            n
                        }
                    });
                } else if raw.is_some() || r["optional"] != true {
                    let raw = raw.ok_or(RESPONSE)?;
                    let t = if unit == "iso" {
                        let v = raw
                            .as_str()
                            .filter(|s| (20..=29).contains(&s.len()))
                            .ok_or(RESPONSE)?;
                        chrono::DateTime::parse_from_rfc3339(v)
                            .map_err(|_| RESPONSE)?
                            .timestamp_millis() as f64
                    } else {
                        let n = amount(raw).ok_or(RESPONSE)?;
                        match unit {
                            "in-ms" => now as f64 + n,
                            "in-seconds" => now as f64 + n * 1e3,
                            "unix-seconds" => n * 1e3,
                            "unix-auto" if n <= 1e12 => n * 1e3,
                            _ => n,
                        }
                    };
                    if !(0. < t && t <= 8.64e15) {
                        return Err(RESPONSE);
                    }
                    reset = Some(t);
                }
            }
            let mut duration = s.get("period").and_then(period);
            if self.loopback && s["id"] == "primary" && reset.is_some() && duration.is_none() {
                if let Some(p) = data.get("periodMs") {
                    duration = Some(p.as_u64().filter(|v| (1..=31 * 86_400_000).contains(v)).ok_or(RESPONSE)? as f64);
                }
            }
            rows.push(
                json!({"id":s["id"],"label":label,"usedPercent":used.clamp(0.,100.),
                "resetAt":reset,"periodMs":duration}),
            );
        }
        let mut result = json!({"windows":rows});
        if let Some(plan) = read(data, &self.config["plan"]["path"]).and_then(|x| string(x, 120)) {
            result["planType"] = json!(plan);
        }
        if let Some(items) = read(data, &self.config["details"]["path"]).and_then(Value::as_array) {
            let spec = &self.config["details"];
            let rows: Vec<_> = items
                .iter()
                .take(100)
                .filter_map(|row| {
                    let r = row.as_object()?;
                    let ty = r
                        .get(spec["typeField"].as_str()?)
                        .and_then(|x| string(x, 80))
                        .unwrap_or("");
                    if spec["exclude"].as_array()?.iter().any(|x| x == ty) {
                        return None;
                    }
                    let label = spec["labels"][ty].as_str().unwrap_or(if ty.is_empty() {
                        "其他配额"
                    } else {
                        ty
                    });
                    let n = |k| {
                        spec[k]
                            .as_str()
                            .and_then(|f| r.get(f))
                            .and_then(old_number)
                            .unwrap_or_default()
                    };
                    Some(json!({"type":ty,"label":label,"current":n("currentField"),
                    "total":n("totalField"),"remaining":n("remainingField")}))
                })
                .collect();
            result["details"] = json!(rows);
        }
        Ok(result)
    }
    pub fn request_identity(&self) -> [u8; 32] {
        let fields = json!([
            self.id,
            "GET",
            self.url,
            self.config["request"]["allowPrivate"],
            self.config["auth"]["env"],
            self.header,
            self.prefix
        ]);
        Sha256::digest(fields.to_string()).into()
    }
    pub fn website(&self) -> Option<&str> {
        checked_https(&self.config["website"])
    }
    pub fn meta(&self) -> Value {
        // WebView builds may enable serde_json/preserve_order. Use the same
        // sorted, compact JSON as Electron for the display-only identity.
        let mut canonical = self.config.clone();
        canonical.sort_all_objects();
        let view = format!("{:x}", Sha256::digest(canonical.to_string()));
        let slots: Vec<_> = self.config["slots"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|slot| json!({"id":slot["id"],"label":slot["label"]}))
            .collect();
        json!({"id":self.id,"name":self.name,"url":self.url,"loopback":self.loopback,"viewSlots":slots,"viewRevision":view,"revision":self.revision,"hasWebsite":self.website().is_some(),
        "display":{
            "daily":self.config["display"]["daily"]==true,
            "balance":self.config["display"]["balance"]==true,
            "rate":self.config["display"]["rate"]==true
        }})
    }
}

pub(crate) const MAX_SOURCES: usize = 20;
pub(crate) const SOURCE_BYTES: usize = 128 * 1024;

pub fn visible(config: &Value) -> Result<Vec<Source<'_>>, &'static str> {
    let a = config
        .as_array()
        .or_else(|| config["providers"].as_array())
        .filter(|a| a.len() <= MAX_SOURCES)
        .ok_or(INVALID)?;
    let mut ids = HashSet::new();
    for v in a {
        if serde_json::to_vec(v).map_err(|_| INVALID)?.len() > SOURCE_BYTES {
            return Err("单个供应商配置超过 128 KiB");
        }
        if let Some(id) = v["id"].as_str() {
            if !ids.insert(id) {
                return Err("供应商 ID 重复");
            }
        }
    }
    a.iter()
        .filter(|v| v["visible"] != false)
        .map(parse)
        .collect()
}
pub fn public_ipv4(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !(matches!(a, 0 | 10 | 127)
        || a >= 224
        || a == 100 && (64..=127).contains(&b)
        || a == 169 && b == 254
        || a == 172 && (16..=31).contains(&b)
        || a == 192 && (matches!(b, 0 | 168) || b == 88 && c == 99 || b == 2 && c == 0)
        || a == 198 && (matches!(b, 18 | 19) || b == 51 && c == 100)
        || a == 203 && b == 0 && c == 113)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn config() -> Value {
        json!({"id":"example","name":"Example","auth":{"env":"EXAMPLE_KEY","header":"X-API-Key"},
        "request":{"url":"https://quota.example.org/usage"},"success":{"path":["ok"],"equals":true},
        "slots":[{"id":"primary","label":"调用","used":{"path":["used"],"unit":"count"},
            "limit":{"path":["limit"],"unit":"count"},"reset":{"path":["reset"],"unit":"in-seconds"}}]})
    }
    #[test]
    fn loopback_calendar_period_tracks_month_length() {
        let mut c = config();
        c["request"] = json!({"url":"http://localhost:8080/q","allowLocal":true});
        c["slots"][0]["reset"] = json!({"path":["resetAt"],"unit":"unix-auto"});
        let source = parse(&c).unwrap();
        for days in 28..=32u64 {
            let ms = days * 86_400_000;
            let result = source.map(&json!({"ok":true,"used":2.25,"limit":9,
                "periodMs":ms,"resetAt":1_800_000_000_000u64}), 10);
            if days > 31 {
                assert!(result.is_err());
            } else {
                assert_eq!(result.unwrap()["windows"][0]["periodMs"], ms as f64);
            }
        }
    }

    #[test]
    fn loopback_requires_literal_endpoint_and_explicit_opt_in() {
        let mut c = config();
        c["request"]["url"] = json!("http://127.0.0.1:7777/usage");
        assert!(parse(&c).is_err());
        c["request"]["allowLocal"] = json!(true);
        let ip = parse(&c).unwrap();
        assert!(ip.loopback && !ip.allow_private);
        let identity = ip.request_identity();
        let card = ip
            .map(&json!({"ok":true,"used":2.25,"limit":9,"reset":60}), 10)
            .unwrap();
        assert_eq!(card["windows"][0]["usedPercent"], 25.0);
        assert_eq!(card["windows"][0]["label"], "调用  2.25 / 9");
        c["request"]["url"] = json!("http://localhost:8888/usage");
        assert_ne!(identity, parse(&c).unwrap().request_identity());
        for url in [
            "http://127.1:80",
            "http://127.0.0.2:80",
            "http://localhost:0",
            "http://localhost",
            "http://localhost:65536",
            "http://localhost:80@evil.org",
            "http://localhost.evil.org:80",
            "http://user@localhost:80",
            "http://10.0.0.1:80",
            "http://example.org:80",
            "http://localhost:80/?secret",
            "http://localhost:80/#x",
            "http://2130706433:8080",
            "http://localhost:80\\@evil.org",
            "https://example.org",
        ] {
            c["request"]["url"] = json!(url);
            assert!(parse(&c).is_err(), "{url}");
        }
    }
    #[test]
    fn config_limits_include_hidden_sources_and_count_utf8_bytes() {
        let mut source = json!({"visible":false,"padding":""});
        let available = SOURCE_BYTES - source.to_string().len();
        source["padding"] = json!("x".repeat(available));
        let mut list = vec![source; MAX_SOURCES];
        assert!(visible(&json!(list)).is_ok());
        list.push(json!({"visible":false}));
        assert!(visible(&json!(list)).is_err());
        list.pop();
        list[0]["padding"] = json!("文".repeat(available / 3 + 1));
        assert!(visible(&json!(list)).is_err());
    }

    #[test]
    fn maps_only_display_data() {
        let c = config();
        let s = parse(&c).unwrap();
        let v = s
            .map(
                &json!({"ok":true,"used":1,"limit":4,"reset":10,"do_not_echo":"secret"}),
                100,
            )
            .unwrap();
        assert_eq!(v["windows"][0]["usedPercent"], 25.0);
        assert_eq!(v["windows"][0]["resetAt"], 10_100.0);
        assert!(!v.to_string().contains("secret"));
        assert!(s.map(&json!({"ok":false}), 100).is_err());
    }
    #[test]
    fn replacement_keeps_existing_views_and_mapping() {
        let mut cfg = config();
        cfg["website"] = json!("https://quota.example.org/dashboard");
        cfg["display"] = json!({"daily":true,"balance":true,"rate":true});
        cfg["success"] = json!({"path":["ok"],"equals":true,"truthy":true});
        cfg["plan"] = json!({"path":["plan"]});
        cfg["details"] = json!({"path":["details"],"typeField":"type","exclude":[],
            "labels":{"mcp":"MCP"},"currentField":"used","totalField":"total","remainingField":"left"});
        cfg["slots"][0]["used"]["legacyNumber"] = json!(true);
        cfg["slots"][0]["reset"] = json!({"path":["reset"],"unit":"iso"});
        cfg["slots"]
            .as_array_mut()
            .unwrap()
            .push(json!({"id":"weekly","label":"周","optional":true,
            "used":{"path":["missing","weekly"],"unit":"percent"}}));
        let source = parse(&cfg).unwrap();
        let r = source
            .map(
                &json!({"used":"1","limit":4,"ok":1,"reset":"2026-12-10T12:00:00Z",
            "plan":"Pro","details":[{"type":"mcp","used":2,"total":"8","left":6}]}),
                100,
            )
            .unwrap();
        assert_eq!(r["windows"][0]["usedPercent"], 25.);
        assert_eq!(r["windows"].as_array().unwrap().len(), 1);
        assert_eq!(r["planType"], "Pro");
        assert_eq!(r["details"][0]["label"], "MCP");
        assert_eq!(r["details"][0]["total"], 8.);
        assert_eq!(source.meta()["hasWebsite"], true);
        assert_eq!(source.meta()["display"]["rate"], true);
        let mut display_only = cfg.clone();
        display_only["display"]["daily"] = json!(false);
        assert_eq!(
            source.request_identity(),
            parse(&display_only).unwrap().request_identity()
        );
        display_only["auth"]["header"] = json!("Authorization");
        assert_ne!(
            source.request_identity(),
            parse(&display_only).unwrap().request_identity()
        );
    }

    #[test]
    fn validates_credentials_targets_and_duplicate_sources() {
        assert!(visible(&json!([config(), config()])).is_err());
        for url in [
            "https://api.example.org:443/a",
            "https://user@api.example.org/a",
            "https://api.example.org/a?q=1",
            "http://api.example.org/a",
        ] {
            let mut c = config();
            c["request"]["url"] = json!(url);
            assert!(parse(&c).is_err());
        }
        for ip in [
            "127.0.0.1",
            "10.0.0.1",
            "169.254.169.254",
            "100.64.0.1",
            "192.0.2.1",
            "233.0.0.1",
        ] {
            assert!(!public_ipv4(ip.parse().unwrap()));
        }
        assert!(public_ipv4("8.8.8.8".parse().unwrap()));
        let mut updated = config();
        updated["request"]["url"] = json!("https://example.org/new");
        assert_ne!(
            parse(&updated).unwrap().revision,
            parse(&config()).unwrap().revision
        );
    }
}
