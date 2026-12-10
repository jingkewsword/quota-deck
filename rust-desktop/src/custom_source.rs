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
fn path(p: &Value) -> bool {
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
    object(v, &["path", "unit"])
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
pub fn parse(v: &Value) -> Result<Source<'_>, &'static str> {
    if !object(
        v,
        &[
            "id", "name", "visible", "auth", "request", "success", "slots",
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
    let req = &v["request"];
    let url = string(&req["url"], 2048).ok_or(INVALID)?;
    // Additional URL, DNS and TLS checks remain mandatory at the request boundary.
    let authority = url
        .strip_prefix("https://")
        .ok_or(INVALID)?
        .split('/')
        .next()
        .ok_or(INVALID)?;
    if !object(req, &["url", "allowPrivate"])
        || req.get("allowPrivate").is_some_and(|v| !v.is_boolean())
        || url.contains(['?', '#', '\\'])
        || !authority.contains('.')
        || authority.ends_with('.')
        || !authority
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
    {
        return Err(INVALID);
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
        if !object(s, &["path", "equals"])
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
            || !object(s, &["id", "label", "used", "limit", "reset", "period"])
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
        config: v,
    })
}

impl Source<'_> {
    pub fn map(&self, data: &Value, now: u64) -> Result<Value, &'static str> {
        if let Some(s) = self.config.get("success") {
            if read(data, &s["path"]) != s.get("equals") {
                return Err(RESPONSE);
            }
        }
        let mut rows = Vec::new();
        for s in self.config["slots"].as_array().ok_or(RESPONSE)? {
            let field = |k: &str| read(data, &s[k]["path"]).and_then(amount).ok_or(RESPONSE);
            let mut used = field("used")?;
            if let Some(l) = s.get("limit") {
                let n = field("limit")?;
                if n == 0. {
                    return Err(RESPONSE);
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
                let n = field("reset")?;
                let t = match r["unit"].as_str() {
                    Some("in-ms") => now as f64 + n,
                    Some("in-seconds") => now as f64 + n * 1e3,
                    Some("unix-seconds") => n * 1e3,
                    Some("unix-auto") if n <= 1e12 => n * 1e3,
                    _ => n,
                };
                if !(0. < t && t <= 8.64e15) {
                    return Err(RESPONSE);
                }
                reset = Some(t);
            }
            rows.push(
                json!({"id":s["id"],"label":s["label"],"usedPercent":used.clamp(0.,100.),
                "resetAt":reset,"periodMs":s.get("period").and_then(period)}),
            );
        }
        Ok(json!({"windows":rows}))
    }
    pub fn meta(&self) -> Value {
        json!({"id":self.id,"name":self.name,"url":self.url,"revision":self.revision})
    }
}

pub fn visible(config: &Value) -> Result<Vec<Source<'_>>, &'static str> {
    let a = config
        .as_array()
        .or_else(|| config["providers"].as_array())
        .filter(|a| a.len() <= 24)
        .ok_or(INVALID)?;
    let mut ids = HashSet::new();
    for v in a {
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
