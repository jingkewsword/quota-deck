//! Configuration only. A draft has no credentials and cannot issue requests.
use super::{custom_source, providers, ExtraService, CONFIG_LIMIT};
use serde_json::{json, Value};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Clone, Copy, Default, PartialEq)]
pub enum AuthHeader {
    #[default]
    Bearer,
    Authorization,
    ApiKey,
}

#[derive(Clone, Default)]
pub struct SupplierDraft {
    pub name: String,
    pub url: String,
    pub allow_local: bool,
    pub header: AuthHeader,
    pub primary: SlotDraft,
    pub weekly: Option<SlotDraft>,
    pub monthly: Option<SlotDraft>,
}

#[derive(Clone, Default)]
pub struct SlotDraft {
    pub used: String,
    pub limit: String,
    pub reset: String,
    pub hours: String,
}

fn fields(path: &str) -> Result<Value, &'static str> {
    let parts: Vec<_> = path
        .trim()
        .split('.')
        .map(|s| {
            s.parse::<u32>()
                .map(Value::from)
                .unwrap_or_else(|_| Value::from(s))
        })
        .collect();
    let path = Value::Array(parts);
    if !custom_source::path(&path) {
        return Err("字段路径无效，请使用 data.used 或 data.items.0.used 这样的格式");
    }
    Ok(path)
}

const ADVANCED: &str = "此配置包含高级映射，请在 extra-providers.json 中编辑，原配置已保留";
const STALE: &str = "配置已变化，请重新打开设置";

impl SlotDraft {
    fn slot(&self, id: &str, label: &str) -> Result<Value, &'static str> {
        if self.used.trim().is_empty() {
            return Err("请填写响应中的已用字段路径");
        }
        let count = !self.limit.trim().is_empty();
        let mut slot = json!({"id":id,"label":label,"used":{"path":fields(&self.used)?,"unit":if count {"count"}else{"percent"}}});
        if count {
            slot["limit"] = json!({"path":fields(&self.limit)?,"unit":"count"});
        }
        let chart = !self.hours.trim().is_empty();
        if chart && self.reset.trim().is_empty() {
            return Err("绘制周期图需要重置时间字段");
        }
        if !self.reset.trim().is_empty() {
            slot["reset"] = json!({"path":fields(&self.reset)?,"unit":"unix-auto"});
        }
        if chart {
            let hours = self
                .hours
                .trim()
                .parse::<u32>()
                .ok()
                .filter(|h| (1..=8784).contains(h))
                .ok_or("周期请填 1 到 8784 的整数小时")?;
            slot["period"] = json!({"value":hours,"unit":"hours"});
            if id == "primary" {
                slot["label"] = format!("{hours}h 窗口").into();
            }
        }

        Ok(slot)
    }
    fn decode(slot: &Value) -> Self {
        let path = |key: &str| {
            slot[key]["path"]
                .as_array()
                .map(|parts| {
                    parts
                        .iter()
                        .map(|p| match p.as_str() {
                            Some(s) => s.to_owned(),
                            None => p.to_string(),
                        })
                        .collect::<Vec<_>>()
                        .join(".")
                })
                .unwrap_or_default()
        };
        Self {
            used: path("used"),
            limit: path("limit"),
            reset: path("reset"),
            hours: slot["period"]["value"]
                .as_u64()
                .map(|h| h.to_string())
                .unwrap_or_default(),
        }
    }
}

impl SupplierDraft {
    fn decode(entry: &Value) -> Result<Self, &'static str> {
        let source = custom_source::parse(entry)?;
        let mut draft = Self {
            name: source.name.into(),
            url: source.url.into(),
            allow_local: source.loopback,
            header: match (source.header, source.prefix) {
                ("Authorization", "Bearer ") => AuthHeader::Bearer,
                ("Authorization", "") => AuthHeader::Authorization,
                ("X-API-Key", "") => AuthHeader::ApiKey,
                _ => return Err(ADVANCED),
            },
            ..Default::default()
        };
        for slot in entry["slots"].as_array().ok_or(ADVANCED)? {
            let window = SlotDraft::decode(slot);
            match slot["id"].as_str() {
                Some("primary") => draft.primary = window,
                Some("weekly") => draft.weekly = Some(window),
                Some("monthly") => draft.monthly = Some(window),
                _ => return Err(ADVANCED),
            }
        }
        // Require a lossless round trip even for numeric-looking object keys and legacy flags.
        let mut round_trip = draft.declaration().map_err(|_| ADVANCED)?;
        if draft.allow_local {
            round_trip["slots"][0]["label"] = entry["slots"][0]["label"].clone();
        }
        if round_trip["slots"] != entry["slots"] {
            return Err(ADVANCED);
        }
        Ok(draft)
    }

    fn apply(&self, entry: &mut Value) -> Result<(), &'static str> {
        let original = Self::decode(entry)?.declaration()?;
        let new = self.declaration()?;
        entry["name"] = new["name"].clone();
        entry["request"]["url"] = new["request"]["url"].clone();
        if self.allow_local {
            entry["request"]["allowLocal"] = json!(true);
        } else if original["request"]["allowLocal"] == true {
            entry["request"]
                .as_object_mut()
                .ok_or(ADVANCED)?
                .remove("allowLocal");
        }
        if original["auth"]["header"] != new["auth"]["header"]
            || original["auth"]["prefix"] != new["auth"]["prefix"]
        {
            entry["auth"]["header"] = new["auth"]["header"].clone();
            entry["auth"]["prefix"] = new["auth"]["prefix"].clone();
        }
        let label = entry["slots"][0]["label"].clone();
        entry["slots"] = new["slots"].clone();
        if self.allow_local && original["request"]["allowLocal"] == true
            && label != original["slots"][0]["label"]
        {
            entry["slots"][0]["label"] = label;
        }
        if entry["display"] == original["display"] {
            entry["display"] = new["display"].clone();
        }
        Ok(())
    }

    fn declaration(&self) -> Result<Value, &'static str> {
        let name = self.name.trim();
        let url = self.url.trim();
        if name.is_empty() || name.len() > 180 {
            return Err("请填写供应商名称，最长 180 字节");
        }
        if self.allow_local {
            if custom_source::checked_local(&json!(url)).is_none() {
                return Err("请填写 http://127.0.0.1:端口/路径 或 http://localhost:端口/路径");
            }
        } else if custom_source::checked_https(&json!(url)).is_none()
            || url.chars().any(char::is_whitespace)
            || reqwest::Url::parse(url)
                .ok()
                .and_then(|u| u.domain().map(str::to_owned))
                .is_none()
        {
            return Err("请使用 HTTPS 域名接口，不带账号、端口、查询参数或密钥");
        }
        let mut slots = vec![self.primary.slot("primary", "额度")?];
        if let Some(w) = &self.weekly {
            slots.push(w.slot("weekly", "周额度")?);
        }
        if let Some(w) = &self.monthly {
            slots.push(w.slot("monthly", "月额度")?);
        }
        let chart = slots
            .iter()
            .any(|s| s["period"]["value"].as_u64().is_some_and(|h| h <= 168));
        let (header, prefix) = match self.header {
            AuthHeader::Bearer => ("Authorization", "Bearer "),
            AuthHeader::Authorization => ("Authorization", ""),
            AuthHeader::ApiKey => ("X-API-Key", ""),
        };
        // A newly created entry must not silently inherit an old ID's vault binding.
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "系统时间无效")?
            .as_nanos();
        let mut entry = json!({"id":format!("custom-{nonce:x}"),"name":name,"visible":true,
            "request":{"url":url,"allowPrivate":false},
            "auth":{"env":format!("QUOTA_DECK_{nonce:X}_KEY"),"header":header,"prefix":prefix},
            "slots":slots,"display":{"balance":chart,"rate":chart}});
        if self.allow_local {
            entry["request"]["allowLocal"] = json!(true);
        }
        custom_source::parse(&entry)?;
        Ok(entry)
    }

    pub fn preview(&self) -> Result<Value, &'static str> {
        let mut meta = custom_source::parse(&self.declaration()?)?.meta();
        meta["saved"] = false.into();
        Ok(meta)
    }
}

impl ExtraService {
    /// Append a single source, preserving root metadata, hidden sources and legacy arrays.
    pub fn add_source(&self, profile: &Path, draft: &SupplierDraft) -> Result<Value, &'static str> {
        let entry = draft.declaration()?;
        let mut meta = custom_source::parse(&entry)?.meta();
        modify(profile, |list| {
            if list.iter().any(|s| s["name"] == entry["name"]) {
                return Err("该名称已存在，请选择已有供应商或更换名称");
            }
            if list.len() >= custom_source::MAX_SOURCES {
                return Err("最多可保存 20 个供应商");
            }
            list.push(entry);
            Ok(None)
        })?;
        meta["saved"] = false.into();
        Ok(meta)
    }

    pub fn source_draft(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<SupplierDraft, &'static str> {
        let root = super::config(profile)?;
        let list = root
            .as_array()
            .or_else(|| root["providers"].as_array())
            .ok_or(STALE)?;
        custom_source::visible(&root)?;
        SupplierDraft::decode(&list[position(list, id, revision)?])
    }

    pub fn edit_source(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        draft: &SupplierDraft,
    ) -> Result<(), &'static str> {
        self.change_source(profile, id, revision, Some(draft))
    }
    pub fn delete_source(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
    ) -> Result<(), &'static str> {
        self.change_source(profile, id, revision, None)
    }
    fn change_source(
        &self,
        profile: &Path,
        id: &str,
        revision: &str,
        draft: Option<&SupplierDraft>,
    ) -> Result<(), &'static str> {
        let name = super::target(id)?;
        let lock = self.lock(id)?;
        let _guard = lock.try_lock().map_err(|_| "供应商正在查询，请稍后重试")?;
        modify(profile, |list| {
            let i = position(list, id, revision)?;
            if let Some(draft) = draft {
                if list
                    .iter()
                    .enumerate()
                    .any(|(j, s)| j != i && s["name"] == draft.name.trim())
                {
                    return Err("该名称已存在，请更换名称");
                }
                let before = custom_source::parse(&list[i])?.request_identity();
                draft.apply(&mut list[i])?;
                if custom_source::parse(&list[i])?.request_identity() == before {
                    return Ok(None);
                }
            } else {
                list.remove(i);
            }
            Ok(Some(name))
        })
    }
}

fn position(list: &[Value], id: &str, revision: &str) -> Result<usize, &'static str> {
    list.iter()
        .position(|s| {
            s["id"] == id
                && s["visible"] != false
                && custom_source::parse(s).is_ok_and(|s| s.revision == revision)
        })
        .ok_or(STALE)
}

fn modify(
    profile: &Path,
    change: impl FnOnce(&mut Vec<Value>) -> Result<Option<String>, &'static str>,
) -> Result<(), &'static str> {
    let file = profile.join("extra-providers.json");
    fs::create_dir_all(profile).map_err(|_| "无法创建配置目录")?;
    // The lock path may outlive a crash. Only the open handle owns the lock.
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(profile.join("extra-providers.json.lock"))
        .map_err(|_| "无法打开配置锁，请检查目录权限")?;
    lock.try_lock().map_err(|_| "无法锁定配置，请稍后重试")?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "系统时间无效")?
        .as_nanos();
    let tmp = profile.join(format!(
        "extra-providers.json.{}.{nonce}.tmp",
        std::process::id()
    ));
    let mut writer = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|_| "无法创建临时配置，请检查目录权限或稍后重试")?;
    let read = || match providers::read_bounded(&file, CONFIG_LIMIT) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
        _ => Err("旧配置不可读或过大，已保留原文件"),
    };
    let result = (|| {
        let old = read()?;
        let mut root: Value = match old.as_ref() {
            None => json!({"providers":[]}),
            Some(bytes) => serde_json::from_slice(bytes).map_err(|_| "旧配置 JSON 无效，未覆盖")?,
        };
        custom_source::visible(&root)?;
        let list = if root.is_array() {
            root.as_array_mut()
        } else {
            root.get_mut("providers").and_then(Value::as_array_mut)
        }
        .ok_or("配置缺少 providers 数组")?;
        let revoke = change(list)?;
        custom_source::visible(&root)?;
        let mut data = serde_json::to_vec_pretty(&root).map_err(|_| "无法编码供应商配置")?;
        if data.len() > CONFIG_LIMIT {
            data = serde_json::to_vec(&root).map_err(|_| "无法编码供应商配置")?;
            if data.len() > CONFIG_LIMIT {
                return Err("配置文件超过 2560 KiB，未保存");
            }
        }
        writer
            .write_all(&data)
            .and_then(|_| writer.sync_all())
            .map_err(|_| "写入失败，已保留原配置")?;
        drop(writer);
        if read()? != old {
            return Err("配置已被其他程序修改，请重新打开设置");
        }
        // Revoke before publishing a target change. Reverting the URL must not revive a Key.
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(name) = &revoke {
            super::credentials::clear(name).map_err(|_| "无法清除原授权，配置未更改")?;
        }
        fs::rename(&tmp, &file).map_err(|_| {
            if revoke.is_some() {
                "未能替换配置，原配置已保留，请重新核对授权"
            } else {
                "无法替换配置，已保留原文件"
            }
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn loopback_editor_requires_opt_in_and_round_trips() {
        let mut draft = SupplierDraft {
            name: "Local".into(),
            url: "http://localhost:9000/usage".into(),
            primary: SlotDraft {
                used: "used".into(),
                limit: "total".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(draft.declaration().is_err());
        draft.allow_local = true;
        let mut entry = draft.declaration().unwrap();
        entry["slots"][0]["label"] = json!("Units");
        assert!(SupplierDraft::decode(&entry).unwrap().allow_local);
        draft.apply(&mut entry).unwrap();
        assert_eq!(entry["slots"][0]["label"], "Units");
        draft.allow_local = false;
        draft.url = "https://example.org/quota".into();
        draft.apply(&mut entry).unwrap();
        assert!(!custom_source::parse(&entry).unwrap().loopback);
    }

    #[test]
    fn draft_creates_and_appends_without_overwriting_invalid_config() {
        let _isolation = crate::isolate_test_file_locks();
        let draft = SupplierDraft {
            name: "Example".into(),
            url: "https://quota.example.org/usage".into(),
            primary: SlotDraft {
                used: "data.0.used".into(),
                limit: "data.0.total".into(),
                reset: "reset".into(),
                hours: "5".into(),
            },
            ..Default::default()
        };
        let service = ExtraService::default();
        let root = std::env::temp_dir().join(format!(
            "quota-deck-add-{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let file = root.join("extra-providers.json");
        let orphan = root.join("extra-providers.json.adding");
        fs::write(&orphan, b"partial").unwrap();
        let lock_path = root.join("extra-providers.json.lock");
        let lock = fs::File::create(&lock_path).unwrap();
        lock.try_lock().unwrap();
        assert!(service.add_source(&root, &draft).is_err());
        assert!(!file.exists());
        drop(lock);
        let result = service.add_source(&root, &draft).unwrap();
        assert_eq!(fs::read(&orphan).unwrap(), b"partial");
        assert_eq!(result["saved"], false);
        let mut config = super::super::config(&root).unwrap();
        let mapped = custom_source::visible(&config).unwrap()[0]
            .map(
                &json!({"data":[{"used":10,"total":40}],"reset":1800000000}),
                0,
            )
            .unwrap();
        assert_eq!(mapped["windows"][0]["usedPercent"], 25.);
        assert_eq!(mapped["windows"][0]["resetAt"], 1800000000000.);
        config["examples"] = json!({"other":"x".repeat(custom_source::SOURCE_BYTES)});
        fs::write(&file, config.to_string()).unwrap();
        assert!(service.add_source(&root, &draft).is_err());
        let second = SupplierDraft {
            name: "Other".into(),
            primary: SlotDraft {
                used: "used".into(),
                ..Default::default()
            },
            url: draft.url.clone(),
            ..Default::default()
        };
        service.add_source(&root, &second).unwrap();
        let appended = super::super::config(&root).unwrap();
        assert_eq!(appended["examples"], config["examples"]);
        assert_eq!(appended["providers"][0], config["providers"][0]);
        assert_eq!(
            appended["providers"][1]["slots"][0]["used"]["unit"],
            "percent"
        );
        let id = result["id"].as_str().unwrap();
        let rev = result["revision"].as_str().unwrap();
        let mut edit = service.source_draft(&root, id, rev).unwrap();
        edit.name = "Updated".into();
        edit.weekly = Some(SlotDraft {
            used: "week".into(),
            ..Default::default()
        });
        edit.monthly = Some(SlotDraft {
            used: "month".into(),
            limit: "cap".into(),
            ..Default::default()
        });
        service.edit_source(&root, id, rev, &edit).unwrap();
        assert!(service.delete_source(&root, id, rev).is_err());
        let mut changed = super::super::config(&root).unwrap();
        let entry = &mut changed["providers"][0];
        assert_eq!(
            custom_source::parse(entry).unwrap().request_identity(),
            custom_source::parse(&config["providers"][0])
                .unwrap()
                .request_identity()
        );
        let windows=custom_source::parse(entry).unwrap().map(&json!({"data":[{"used":10,"total":40}],"reset":1800000000,"week":32,"month":1,"cap":2}),0).unwrap();
        assert_eq!(windows["windows"][1]["usedPercent"], 32.);
        assert_eq!(windows["windows"][2]["usedPercent"], 50.);
        let current = custom_source::parse(entry).unwrap().revision;
        #[cfg(any(windows, target_os = "macos"))]
        let vault = super::super::target(id).unwrap();
        #[cfg(any(windows, target_os = "macos"))]
        super::super::credentials::set_blob(&vault, b"synthetic-only").unwrap();
        edit.url = "https://changed.invalid/quota".into();
        service.edit_source(&root, id, &current, &edit).unwrap();
        #[cfg(any(windows, target_os = "macos"))]
        assert!(super::super::credentials::get_blob(&vault)
            .unwrap()
            .is_none());
        let mut changed = super::super::config(&root).unwrap();
        let entry = &mut changed["providers"][0];
        assert_eq!(entry["request"]["url"], edit.url);
        entry["slots"][1]["optional"] = true.into();
        let advanced = custom_source::parse(entry).unwrap().revision;
        fs::write(&file, changed.to_string()).unwrap();
        assert!(service.edit_source(&root, id, &advanced, &edit).is_err());
        assert_eq!(super::super::config(&root).unwrap(), changed);
        service.delete_source(&root, id, &advanced).unwrap();
        let remaining = super::super::config(&root).unwrap();
        assert_eq!(remaining["examples"], changed["examples"]);
        assert_eq!(remaining["providers"], json!([changed["providers"][1]]));
        fs::write(&file, b"broken").unwrap();
        assert!(service.add_source(&root, &second).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"broken");
        let over_limit = vec![b' '; CONFIG_LIMIT + 1];
        fs::write(&file, &over_limit).unwrap();
        assert!(service.add_source(&root, &second).is_err());
        assert_eq!(fs::read(&file).unwrap(), over_limit);
        fs::remove_file(&orphan).unwrap();
        fs::remove_file(&lock_path).unwrap();
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&root).unwrap();
    }
}
