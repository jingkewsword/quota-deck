//! Quota Deck's own profile: preserve Electron's JSONL and account-scope contract.
#[cfg(any(windows, target_os = "macos", test))]
mod format {
    use ring::hmac;
    use serde_json::{json, Value};
    use std::{
        collections::VecDeque,
        fs::File,
        io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    };

    const MAX_TAIL_BYTES: u64 = 64 * 1024 * 1024;
    const MAX_LINE_BYTES: usize = 1024 * 1024;
    const WEEK_MS: u64 = crate::WEEK;
    const HISTORY_MS: u64 = 8 * WEEK_MS;
    // One scoped row per minute for eight weeks, still bounded by MAX_TAIL_BYTES.
    const ROW_LIMIT: usize = 56 * 24 * 60 + 1;

    pub fn scope(key: &[u8; 32], workspace: &str, member: &str) -> String {
        let message = json!(["quota-deck-history-v2", workspace, member]).to_string();
        let mac = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), message.as_bytes());
        format!("v2:{}", hex(mac.as_ref()))
    }

    pub fn hex(bytes: &[u8]) -> String {
        use std::fmt::Write;
        let mut text = String::with_capacity(2 * bytes.len());
        for b in bytes {
            write!(text, "{b:02x}").expect("writing to String");
        }
        text
    }

    pub fn chart_row(record: &Value, scope: &str, now: u64) -> Option<Value> {
        if record["provider"] != "codex" || record["historyScope"].as_str() != Some(scope) {
            return None;
        }
        let ts = record["timestampMs"].as_u64()?;
        if ts > now || ts < now.saturating_sub(HISTORY_MS) {
            return None;
        }
        let interval = if record["sampleIntervalMs"].is_null() {
            300_000
        } else {
            record["sampleIntervalMs"].as_u64()?
        };
        if !(1..=3_600_000).contains(&interval) {
            return None;
        }
        let mut windows: Vec<Value> = Vec::with_capacity(2);
        for w in record["data"]["windows"].as_array()? {
            let Some(id @ ("primary_window" | "secondary_window")) = w["id"].as_str() else {
                continue;
            };
            if windows.iter().any(|w| w["id"] == id) {
                continue;
            }
            let (Some(used), Some(reset), Some(period)) = (
                w["usedPercent"].as_f64(),
                w["resetAt"].as_u64(),
                w["periodMs"].as_u64(),
            ) else {
                continue;
            };
            if !(0.0..=100.0).contains(&used)
                || !(1..=WEEK_MS).contains(&period)
                || ts < reset.saturating_sub(period + 1000)
                || ts > reset.saturating_add(1000)
            {
                continue;
            }
            windows.push(json!({"id":id,"usedPercent":used,"resetAt":reset,"periodMs":period}));
        }
        if windows.is_empty() {
            return None;
        }
        let mut data = json!({"windows":windows});
        if let Some(plan) = record["data"]["planType"].as_str().filter(|v| {
            (1..=32).contains(&v.len())
                && v.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        }) {
            data["planType"] = json!(plan);
        }
        // Preserve display fields already in the scoped record, never the raw row.
        if let Some(n) = record["data"]["credits"].as_f64().filter(|v| v.fract() == 0. && (0.0..=1_000_000.).contains(v)) {
            data["credits"] = json!(n as u64);
            let dates: Vec<_> = record["data"]["creditExpiries"].as_array().into_iter().flatten()
                .filter(|v| v.as_u64().is_some_and(|t| t <= 8_640_000_000_000_000)
                    || v.as_str().is_some_and(|s| s.len() <= 35 && chrono::DateTime::parse_from_rfc3339(s).is_ok()))
                .take(100).collect();
            data["creditExpiries"] = json!(dates);
        }
        if record["data"]["windows"].as_array().is_some_and(|items| {
            items.iter().any(|w| {
                w["periodMs"].as_u64() == Some(18_000_000)
                    && w["usedPercent"].as_f64() == Some(100.)
            })
        }) {
            data["shortCapped"] = json!(true);
        }
        Some(json!({"provider":"codex","timestampMs":ts,"sampleIntervalMs":interval,"data":data}))
    }

    // Accept the fixed GLM parser's display shape only; do not write raw provider
    // responses, credential material, error values, or arbitrary response strings.
    pub fn glm_record(provider: &Value, interval: u64) -> Option<Value> {
        if !provider["error"].is_null() || !(1..=3_600_000).contains(&interval) {
            return None;
        }
        let timestamp = provider["dataAt"].as_u64().filter(|t| *t > 0)?;
        let data = provider["data"].as_object()?;
        let level = data
            .get("level")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let level = [
            "lite",
            "pro",
            "max",
            "plus",
            "basic",
            "standard",
            "enterprise",
            "free",
        ]
        .into_iter()
        .find(|name| name.eq_ignore_ascii_case(level))
        .unwrap_or_default();
        let quota_window = |w: &Value, period: u64| {
            json!({
                "usedPercent": w["usedPercent"].as_f64().filter(|v| (0.0..=100.0).contains(v)),
                "resetAt": w["resetAt"].as_u64(),
                "periodMs": period
            })
        };
        let token_window = data.get("tokenWindow").filter(|w| w.is_object())
            .map(|w| quota_window(w, 5 * 3_600_000));
        let other: Vec<_> = data
            .get("others")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .take(64)
            .filter_map(|w| {
                if !w.is_object() {
                    return None;
                }
                let (ty, label) = match w["type"].as_str() {
                    Some("TIME_LIMIT") => ("TIME_LIMIT", "MCP 余额"),
                    Some("MCP_LIMIT") => ("MCP_LIMIT", "MCP 调用配额"),
                    _ => ("", "其他配额"),
                };
                Some(json!({
                    "type":ty, "label":label, "total":w["total"].as_f64(),
                    "current":w["current"].as_f64(), "remaining":w["remaining"].as_f64()
                }))
            })
            .collect();
        let mut display = json!({"level":level,"tokenWindow":token_window,"others":other});
        if let Some(weekly) = data.get("weeklyWindow").filter(|w| w.is_object()) {
            display["weeklyWindow"] = quota_window(weekly, 168 * 3_600_000);
        }
        Some(json!({
            "timestampMs":timestamp, "sampleIntervalMs":interval, "provider":"glm",
            "data":display
        }))
    }

    // A missing Codex scope key is expected on profiles that have only used GLM.
    // Inspect the *entire* history (not the chart's tail) under the caller's
    // append lock. Anything we cannot prove is basic unscoped GLM stays closed.
    #[cfg(any(windows, target_os = "macos"))]
    pub fn only_unscoped_glm(file: &mut File) -> io::Result<bool> {
        let meta = file.metadata()?;
        if !meta.is_file() || meta.len() > MAX_TAIL_BYTES {
            return Ok(false);
        }
        file.seek(SeekFrom::Start(0))?;
        let mut reader = BufReader::new((&mut *file).take(meta.len()));
        let mut line = Vec::new();
        loop {
            line.clear();
            let mut limited = (&mut reader).take(MAX_LINE_BYTES as u64 + 1);
            if limited.read_until(b'\n', &mut line)? == 0 {
                return Ok(true);
            }
            if line.len() > MAX_LINE_BYTES || !line.ends_with(b"\n") {
                return Ok(false);
            }
            let Ok(Value::Object(row)) = serde_json::from_slice::<Value>(&line) else {
                return Ok(false);
            };
            if row.len() != 4
                || row.get("provider").and_then(Value::as_str) != Some("glm")
                || !row.get("timestampMs").and_then(Value::as_u64).is_some_and(|t| t > 0)
                || !row.get("sampleIntervalMs").and_then(Value::as_u64)
                    .is_some_and(|i| (1..=3_600_000).contains(&i))
                || !row.get("data").and_then(Value::as_object).is_some_and(|data| {
                    data.get("level").is_some_and(Value::is_string)
                        && data.get("tokenWindow").is_some_and(|w| w.is_object() || w.is_null())
                        && data.get("others").is_some_and(Value::is_array)
                })
            {
                return Ok(false);
            }
        }
    }

    pub fn append_glm(
        file: &mut File,
        record: &Value,
        still_current: impl FnOnce() -> bool,
    ) -> io::Result<()> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut encoded = Vec::new();
        if meta.len() > 0 {
            file.seek(SeekFrom::End(-1))?;
            let mut b = [0];
            file.read_exact(&mut b)?;
            if b[0] != b'\n' {
                encoded.push(b'\n');
            }
        }
        serde_json::to_writer(&mut encoded, record)?;
        encoded.push(b'\n');
        if encoded.len() > MAX_LINE_BYTES {
            return Err(io::ErrorKind::InvalidData.into());
        }
        if !still_current() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        file.write_all(&encoded)?;
        file.sync_data()
    }

    // One bounded scan of the existing file; never compact, truncate, or rewrite
    // mixed-account history. Preserve other providers and anonymous rows on disk.
    fn scan(
        file: &mut File,
        scope: &str,
        now: u64,
    ) -> io::Result<(VecDeque<Value>, Option<u64>, bool)> {
        let meta = file.metadata()?;
        if !meta.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let size = meta.len();
        let start = size.saturating_sub(MAX_TAIL_BYTES);
        let newline_at = |f: &mut File, pos: u64| -> io::Result<bool> {
            f.seek(SeekFrom::Start(pos))?;
            let mut b = [0];
            f.read_exact(&mut b)?;
            Ok(b[0] == b'\n')
        };
        let incomplete_tail = size > 0 && !newline_at(file, size - 1)?;
        let skip_first = start > 0 && !newline_at(file, start - 1)?;
        file.seek(SeekFrom::Start(start))?;
        let mut reader = BufReader::new((&mut *file).take(size - start));
        let mut rows = VecDeque::new();
        let mut line = Vec::new();
        let mut skip = skip_first;
        let mut newest = None::<u64>;
        loop {
            line.clear();
            let mut limited = (&mut reader).take(MAX_LINE_BYTES as u64 + 1);
            if limited.read_until(b'\n', &mut line)? == 0 {
                break;
            }
            if line.len() > MAX_LINE_BYTES {
                if !line.ends_with(b"\n") {
                    reader.skip_until(b'\n')?;
                }
            } else if !skip {
                if let Some(row) = serde_json::from_slice::<Value>(&line)
                    .ok()
                    .and_then(|record| chart_row(&record, scope, now))
                {
                    let ts = row["timestampMs"].as_u64().unwrap();
                    newest = Some(newest.map_or(ts, |value| value.max(ts)));
                    if rows.len() == ROW_LIMIT {
                        rows.pop_front();
                    }
                    rows.push_back(row);
                }
            }
            skip = false;
        }
        Ok((rows, newest, incomplete_tail))
    }

    pub fn read_only(file: &mut File, scope: &str, now: u64) -> io::Result<Vec<Value>> {
        let (rows, _, _) = scan(file, scope, now)?;
        let mut rows: Vec<_> = rows.into();
        rows.sort_by_key(|r| r["timestampMs"].as_u64());
        Ok(rows)
    }

    pub fn append(
        file: &mut File,
        scope: &str,
        data: &Value,
        now: u64,
        interval: u64,
        same_account: impl FnOnce() -> bool,
    ) -> io::Result<Vec<Value>> {
        let (mut rows, newest, incomplete_tail) = scan(file, scope, now)?;
        if !same_account() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Compare validated data for this scope. Preserve the full Electron shape on disk.
        let record = json!({"timestampMs":now,"sampleIntervalMs":interval,
            "provider":"codex","data":data,"historyScope":scope});
        let next = chart_row(&record, scope, now);
        let duplicate = newest.is_some_and(|t| {
            now - t < 30_000 && rows.iter().rev()
                .find(|row| row["timestampMs"] == t)
                .zip(next.as_ref())
                .is_some_and(|(last, next)| last["data"] == next["data"])
        });
        if !duplicate {
            let mut encoded = Vec::new();
            if incomplete_tail {
                encoded.push(b'\n');
            }
            serde_json::to_writer(&mut encoded, &record)?;
            encoded.push(b'\n');
            if encoded.len() > MAX_LINE_BYTES {
                return Err(io::ErrorKind::InvalidData.into());
            }
            file.write_all(&encoded)?;
            file.sync_data()?;
            if let Some(row) = next {
                if rows.len() == ROW_LIMIT {
                    rows.pop_front();
                }
                rows.push_back(row);
            }
        }
        let mut rows: Vec<_> = rows.into();
        rows.sort_by_key(|r| r["timestampMs"].as_u64());
        Ok(rows)
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::fs::{self, OpenOptions};
        const NOW: u64 = 1_800_000_000_000;
        fn data() -> Value {
            json!({"planType":"plus","credits":10,
                "windows":[{"id":"primary_window","label":"5h 窗口","usedPercent":45,
                    "resetAt": NOW + 60_000,"periodMs":18_000_000}]})
        }

        #[test]
        fn glm_success_record_matches_original_and_excludes_secrets_or_failed_samples() {
            let provider = json!({
                "dataAt":NOW, "error":null,
                "data":{"level":"pro","tokenWindow":{"usedPercent":42,"resetAt":NOW+60_000},
                        "others":[{"type":"TIME_LIMIT","label":"API_KEY_NOT_DATA","total":500,
                                   "current":75,"remaining":425}],
                        "apiKey":"DO_NOT_PERSIST"}
            });
            let record = glm_record(&provider, 60_000).unwrap();
            assert_eq!(
                record,
                json!({"timestampMs":NOW,"sampleIntervalMs":60_000,"provider":"glm",
                "data":{"level":"pro","tokenWindow":{"usedPercent":42.0,"resetAt":NOW+60_000,
                        "periodMs":18_000_000},"others":[{"type":"TIME_LIMIT","label":"MCP 余额",
                        "total":500.0,"current":75.0,"remaining":425.0}]}})
            );
            assert_eq!(chart_row(&record, "expected", NOW), None);
            let mut stale = provider;
            stale["data"]["weeklyWindow"] = json!({"usedPercent":32,"key":"DO_NOT_PERSIST"});
            let weekly = glm_record(&stale, 60_000).unwrap();
            assert_eq!(weekly["data"]["weeklyWindow"],
                json!({"usedPercent":32.0,"resetAt":null,"periodMs":604800000}));
            stale["error"] = json!("failed");
            assert!(glm_record(&stale, 60_000).is_none());
            assert!(glm_record(&json!({"error":"failed"}), 60_000).is_none());
            stale["error"] = Value::Null;
            stale["data"]["level"] = json!("API_KEY_NOT_DATA");
            stale["data"]["others"][0]["type"] = json!("API_KEY_NOT_DATA");
            let encoded = glm_record(&stale, 60_000).unwrap().to_string();
            assert!(!encoded.contains("API_KEY_NOT_DATA"));
            assert!(!encoded.contains("DO_NOT_PERSIST"));
        }

        #[test]
        fn glm_append_preserves_mixed_history_and_rejects_changed_credential() {
            let path = std::env::temp_dir().join(format!("qd-glm-format-{}", std::process::id()));
            let mut file = OpenOptions::new()
                .read(true)
                .append(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let prefix = format!(
                "{}\n{{partial",
                json!({"provider":"codex",
                "historyScope":"old-account","data":data()})
            );
            file.write_all(prefix.as_bytes()).unwrap();
            let record = glm_record(
                &json!({"dataAt":NOW,"data":{
                "level":"lite","tokenWindow":null,"others":[]
            },"error":null}),
                60_000,
            )
            .unwrap();
            assert!(append_glm(&mut file, &record, || false).is_err());
            assert_eq!(fs::read_to_string(&path).unwrap(), prefix);
            append_glm(&mut file, &record, || true).unwrap();
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.starts_with(&(prefix + "\n")));
            assert_eq!(
                serde_json::from_str::<Value>(text.lines().last().unwrap()).unwrap(),
                record
            );
            assert_eq!(text.lines().count(), 3);
            drop(file);
            fs::remove_file(path).unwrap();
        }

        #[test]
        fn hmac_matches_node() {
            assert_eq!(
                scope(&[0x42; 32], "工作区", "user-1"),
                "v2:6a826eb43e15e6b78510459ae908f0e0c59c7064d91696b2a402e42377328166"
            );
        }

        #[test]
        fn eight_week_history_does_not_expand_the_quota_period() {
            let row = |age: u64, period: u64| {
                let t = NOW - age;
                json!({"timestampMs":t,"provider":"codex","historyScope":"a",
                    "data":{"windows":[{"id":"primary_window","periodMs":period,
                    "usedPercent":10,"resetAt":t+60_000}]}})
            };
            let oldest = row(8 * WEEK_MS, WEEK_MS);
            assert!(chart_row(&oldest, "a", NOW).is_some());
            assert!(chart_row(&oldest, "b", NOW).is_none());
            assert!(chart_row(&row(8 * WEEK_MS + 1, WEEK_MS), "a", NOW).is_none());
            assert!(chart_row(&row(WEEK_MS, WEEK_MS + 1), "a", NOW).is_none());
        }

        #[test]
        fn chart_rows_keep_only_sanitized_forecast_metadata() {
            let row = json!({"timestampMs":NOW,"provider":"codex","historyScope":"expected",
            "data":{"planType":"plus","accountId":"do-not-emit","credits":2.0,"creditExpiries":[NOW+1000,"private"],"windows":[
              {"id":"primary_window","periodMs":18_000_000,"usedPercent":100,"resetAt":null},
              {"id":"secondary_window","periodMs":604_800_000,"usedPercent":12,"resetAt":NOW+3600000}
            ]}});
            let out = chart_row(&row, "expected", NOW).unwrap();
            assert_eq!(out["data"]["planType"], "plus");
            assert_eq!(out["data"]["shortCapped"], true);
            assert_eq!(out["data"]["creditExpiries"],json!([NOW+1000]));
            assert_eq!(out["data"]["windows"].as_array().unwrap().len(), 1);
            assert!(out["data"].get("accountId").is_none());
            let mut bad = row;
            bad["data"]["planType"] = json!("invalid plan");
            assert!(chart_row(&bad, "expected", NOW).unwrap()["data"]
                .get("planType")
                .is_none());
        }

        #[test]
        fn appends_without_rewriting_and_filters_exact_scope() {
            let path =
                std::env::temp_dir().join(format!("qd-history-format-{}", std::process::id()));
            let mut file = OpenOptions::new()
                .read(true)
                .append(true)
                .create_new(true)
                .open(&path)
                .unwrap();
            let prefix = [
                json!({"timestampMs":NOW - 90_000,"provider":"codex","data":data(),"historyScope":"expected"}),
                json!({"timestampMs":NOW - 85_000,"provider":"codex","data":data(),"historyScope":"different"}),
                json!({"timestampMs":NOW - 80_000,"provider":"codex","data":data()}),
                json!({"timestampMs":NOW - 75_000,"provider":"glm","data":data(),"historyScope":"expected"}),
                json!({"timestampMs":NOW - HISTORY_MS - 1,"provider":"codex","data":data(),"historyScope":"expected"}),
            ].map(|v| v.to_string()).join("\n") + "\n{incomplete";
            file.write_all(prefix.as_bytes()).unwrap();
            assert!(append(&mut file, "expected", &data(), NOW, 60_000, || false).is_err());
            assert_eq!(fs::read(&path).unwrap(), prefix.as_bytes());
            let mut readonly = File::open(&path).unwrap();
            assert_eq!(read_only(&mut readonly, "expected", NOW).unwrap().len(), 1);
            assert!(read_only(&mut readonly, "unknown", NOW).unwrap().is_empty());
            assert_eq!(fs::read(&path).unwrap(), prefix.as_bytes());
            drop(readonly);
            let rows = append(&mut file, "expected", &data(), NOW, 60_000, || true).unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[0]["sampleIntervalMs"], 300_000);
            assert_eq!(rows[1]["sampleIntervalMs"], 60_000);
            assert!(rows[1].get("historyScope").is_none());
            let text = fs::read_to_string(&path).unwrap();
            assert!(text.starts_with(&(prefix + "\n")));
            let record: Value = serde_json::from_str(text.lines().last().unwrap()).unwrap();
            assert_eq!(record["historyScope"], "expected");
            assert_eq!(record["data"], data());
            assert_eq!(
                append(&mut file, "expected", &data(), NOW + 500, 60_000, || true)
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
            let mut changed = data();
            changed["windows"][0]["usedPercent"] = json!(46);
            for (delta, count) in [(600, 3), (700, 3), (30_600, 4)] {
                let rows = append(&mut file, "expected", &changed, NOW + delta, 60_000, || true)
                    .unwrap();
                assert_eq!(rows.len(), count);
                assert_eq!(rows.last().unwrap()["data"]["windows"][0]["usedPercent"], 46.);
            }
            drop(file);
            fs::remove_file(&path).unwrap();
        }
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::record_glm;
#[cfg(windows)]
pub use windows::{read_only, record};

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{read_only, record};
#[cfg(target_os = "macos")]
pub(crate) use macos::record_glm;

// Separate display preferences from history-row identities (upstream display-v1 contract).
#[cfg(windows)]
pub(crate) fn display_key(profile: &std::path::Path, workspace: &str, member: &str) -> Option<String> {
    use ring::hmac;
    let key = windows::history_key(profile, None).ok()?;
    let msg = serde_json::json!(["quota-deck-display-v1", workspace, member]).to_string();
    let mac = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &*key), msg.as_bytes());
    Some(format::hex(mac.as_ref()))
}
