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

#[derive(Default)]
pub struct SupplierDraft {
    pub name: String,
    pub url: String,
    pub header: AuthHeader,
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

impl SupplierDraft {
    fn declaration(&self) -> Result<Value, &'static str> {
        let name = self.name.trim();
        let url = self.url.trim();
        if name.is_empty() || name.len() > 180 {
            return Err("请填写供应商名称，最长 180 字节");
        }
        if custom_source::checked_https(&json!(url)).is_none()
            || url.chars().any(char::is_whitespace)
            || reqwest::Url::parse(url)
                .ok()
                .and_then(|u| u.domain().map(str::to_owned))
                .is_none()
        {
            return Err("请使用 HTTPS 域名接口，不带账号、端口、查询参数或密钥");
        }
        if self.used.trim().is_empty() {
            return Err("请填写响应中的已用字段路径");
        }
        let count = !self.limit.trim().is_empty();
        let mut slot = json!({"id":"primary","label":"额度","used":{"path":fields(&self.used)?,"unit":if count {"count"}else{"percent"}}});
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
                .filter(|h| (1..=168).contains(h))
                .ok_or("图表周期请填 1 到 168 的整数小时")?;
            slot["period"] = json!({"value":hours,"unit":"hours"});
            slot["label"] = format!("{hours}h 窗口").into();
        }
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
        let entry = json!({"id":format!("custom-{nonce:x}"),"name":name,"visible":true,
            "request":{"url":url,"allowPrivate":false},
            "auth":{"env":format!("QUOTA_DECK_{nonce:X}_KEY"),"header":header,"prefix":prefix},
            "slots":[slot],"display":{"balance":chart,"rate":chart}});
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
        let file = profile.join("extra-providers.json");
        let tmp = profile.join("extra-providers.json.adding");
        fs::create_dir_all(profile).map_err(|_| "无法创建配置目录")?;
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
        let result = (move || {
            let old = read()?;
            let mut root: Value = match old.as_ref() {
                None => json!({"providers":[]}),
                Some(bytes) => {
                    serde_json::from_slice(bytes).map_err(|_| "旧配置 JSON 无效，未覆盖")?
                }
            };
            custom_source::visible(&root)?;
            let list = if root.is_array() {
                root.as_array_mut()
            } else {
                root.get_mut("providers").and_then(Value::as_array_mut)
            }
            .ok_or("配置缺少 providers 数组")?;
            if list.iter().any(|s| s["name"] == entry["name"]) {
                return Err("该名称已存在，请选择已有供应商或更换名称");
            }
            if list.len() >= 24 {
                return Err("最多可保存 24 个供应商");
            }
            list.push(entry);
            custom_source::visible(&root)?;
            let data = serde_json::to_vec_pretty(&root).map_err(|_| "无法编码供应商配置")?;
            if data.len() > CONFIG_LIMIT {
                return Err("配置超过 128 KiB，未保存");
            }
            writer
                .write_all(&data)
                .and_then(|_| writer.sync_all())
                .map_err(|_| "写入失败，已保留原配置")?;
            drop(writer);
            if read()? != old {
                return Err("配置已被其他程序修改，请重新添加");
            }
            Ok(())
        })();
        let result =
            result.and_then(|_| fs::rename(&tmp, &file).map_err(|_| "无法替换配置，已保留原文件"));
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result?;
        meta["saved"] = false.into();
        Ok(meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn draft_creates_and_appends_without_overwriting_invalid_config() {
        let draft = SupplierDraft {
            name: "Example".into(),
            url: "https://quota.example.org/usage".into(),
            used: "data.0.used".into(),
            limit: "data.0.total".into(),
            reset: "reset".into(),
            hours: "5".into(),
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
        let result = service.add_source(&root, &draft).unwrap();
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
        config["examples"] = json!({"other":true});
        fs::write(&file, config.to_string()).unwrap();
        assert!(service.add_source(&root, &draft).is_err());
        let second = SupplierDraft {
            name: "Other".into(),
            used: "used".into(),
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
        fs::write(&file, b"broken").unwrap();
        assert!(service.add_source(&root, &second).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"broken");
        fs::remove_file(&file).unwrap();
        fs::remove_dir(&root).unwrap();
    }
}
