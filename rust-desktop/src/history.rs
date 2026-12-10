//! Quota Deck's own profile: preserve Electron's JSONL and account-scope contract.
#[cfg(any(windows, test))]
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
    const HISTORY_MS: u64 = 28 * 24 * 3600 * 1000;
    const WEEK_MS: u64 = HISTORY_MS / 4;
    // Original sample budget: at most two windows per record.
    const ROW_LIMIT: usize = 80_640 / 2;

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

    // One bounded scan of the existing file; never compact, truncate, or rewrite
    // mixed-account history. Preserve other providers and anonymous rows on disk.
    pub fn append(
        file: &mut File,
        scope: &str,
        data: &Value,
        now: u64,
        interval: u64,
        same_account: impl FnOnce() -> bool,
    ) -> io::Result<Vec<Value>> {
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
        if !same_account() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        // Preserve the previous Rust throttle for rapid refreshes. The file on disk
        // uses the same document shape as Electron, not the chart-only IPC shape.
        let record = json!({"timestampMs":now,"sampleIntervalMs":interval,
            "provider":"codex","data":data,"historyScope":scope});
        if newest.is_none_or(|t| now - t >= 30_000) {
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
            if let Some(row) = chart_row(&record, scope, now) {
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
        fn hmac_matches_node() {
            assert_eq!(
                scope(&[0x42; 32], "工作区", "user-1"),
                "v2:6a826eb43e15e6b78510459ae908f0e0c59c7064d91696b2a402e42377328166"
            );
        }

        #[test]
        fn chart_rows_keep_only_sanitized_forecast_metadata() {
            let row = json!({"timestampMs":NOW,"provider":"codex","historyScope":"expected",
            "data":{"planType":"plus","accountId":"do-not-emit","windows":[
              {"id":"primary_window","periodMs":18_000_000,"usedPercent":100,"resetAt":null},
              {"id":"secondary_window","periodMs":604_800_000,"usedPercent":12,"resetAt":NOW+3600000}
            ]}});
            let out = chart_row(&row, "expected", NOW).unwrap();
            assert_eq!(out["data"]["planType"], "plus");
            assert_eq!(out["data"]["shortCapped"], true);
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
                json!({"timestampMs":NOW - 31 * 24 * 3600 * 1000,"provider":"codex","data":data(),"historyScope":"expected"}),
            ].map(|v| v.to_string()).join("\n") + "\n{incomplete";
            file.write_all(prefix.as_bytes()).unwrap();
            assert!(append(&mut file, "expected", &data(), NOW, 60_000, || false).is_err());
            assert_eq!(fs::read(&path).unwrap(), prefix.as_bytes());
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
            drop(file);
            fs::remove_file(&path).unwrap();
        }
    }
}

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use windows::record;
