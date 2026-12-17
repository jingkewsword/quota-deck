//! Version 1: local, memory-only display samples. No raw responses, history,
//! credentials, errors, account IDs or provider URLs cross this channel.
use crate::collector::Lease;
use serde_json::{Value, json};
use std::{
    path::Path,
    sync::{Arc, Mutex},
};

#[cfg(windows)]
const LIMIT: usize = 256 * 1024;

fn number(v: &Value) -> Value {
    if v.is_number() {
        v.clone()
    } else {
        Value::Null
    }
}

fn window(w: &Value) -> Option<Value> {
    let used = w["usedPercent"].as_f64()?;
    if !(0.0..=100.).contains(&used) {
        return None;
    }
    Some(
        json!({"usedPercent":used, "periodMs":number(&w["periodMs"]), "resetAt":number(&w["resetAt"])}),
    )
}

// Apply the same allow-list on both sides. Window labels come from the local
// configuration. Never forward free-form plan/detail strings from a custom API.
fn display(p: &Value, glm: bool, now: u64) -> Option<Value> {
    let at = p["dataAt"].as_u64()?;
    if at == 0 || at > now || now - at > 2 * 3_600_000 || !p["error"].is_null() {
        return None;
    }
    let data = &p["data"];
    let data = if glm {
        let level = data["level"]
            .as_str()
            .filter(|s| {
                matches!(
                    s.to_ascii_lowercase().as_str(),
                    "lite" | "pro" | "max" | "ultra" | "free" | "plus" | "standard"
                )
            })
            .unwrap_or("");
        let others: Vec<_> = data["others"]
            .as_array()
            .into_iter()
            .flatten()
            .take(32)
            .map(|row| {
                let (ty, label) = match row["type"].as_str() {
                    Some("MCP_LIMIT") => ("MCP_LIMIT", "MCP 调用配额"),
                    Some("TIME_LIMIT") => ("TIME_LIMIT", "MCP 余额"),
                    _ => ("OTHER", "其他配额"),
                };
                json!({"type":ty,"label":label,"current":number(&row["current"]),
                "total":number(&row["total"]),"remaining":number(&row["remaining"])})
            })
            .collect();
        let token = window(&data["tokenWindow"]);
        let weekly = window(&data["weeklyWindow"]);
        if token.is_none() && weekly.is_none() {
            return None;
        }
        let mut result = json!({"level":level,"tokenWindow":token,"others":others});
        if let Some(weekly) = weekly {
            result["weeklyWindow"] = weekly;
        }
        result
    } else {
        let windows: Vec<_> = data["windows"]
            .as_array()?
            .iter()
            .take(32)
            .filter_map(|w| {
                let id = w["id"].as_str().filter(|s| s.len() <= 80)?;
                let mut value = window(w)?;
                value["id"] = json!(id);
                Some(value)
            })
            .collect();
        if windows.is_empty() {
            return None;
        }
        json!({"windows":windows})
    };
    Some(json!({"dataAt":at,"data":data,"error":null}))
}

#[derive(Default)]
pub(crate) struct Relay {
    state: Arc<Mutex<Value>>,
    #[cfg(windows)]
    task: Mutex<Option<tokio::task::JoinHandle<()>>>,
}

#[cfg(windows)]
impl Drop for Relay {
    fn drop(&mut self) {
        if let Ok(Some(task)) = self.task.get_mut().map(Option::take) {
            task.abort();
        }
    }
}

impl Lease {
    pub fn publish_builtin(&self, profile: &Path, providers: &Value, minutes: u64) {
        let now = quota_deck_core::providers::clock();
        if let Ok(mut frame) = self.relay.state.lock() {
            // Tauri refreshes extra sources after the built-ins. Do not wipe a
            // follower's chart just because it polled between these stages.
            let mut extra = frame
                .get_mut("extra")
                .map(Value::take)
                .unwrap_or_else(|| json!({}));
            if let Some(rows) = extra.as_object_mut().filter(|rows| !rows.is_empty()) {
                let sources =
                    quota_deck_core::extra_service::display_sources(profile).unwrap_or_default();
                rows.retain(|id, row| {
                    sources
                        .iter()
                        .any(|s| s["id"] == *id && s["viewRevision"] == row["revision"])
                });
            }
            *frame = json!({"v":1,"minutes":minutes.clamp(1,60),
                "glm":display(&providers["glm"],true,now),"extra":extra});
        }
        if let Some(at) = ["codex", "glm"]
            .iter()
            .map(|id| &providers[*id])
            .filter(|p| p["data"].is_object() && p["error"].is_null() && p["stale"] != true)
            .filter_map(|p| p["dataAt"].as_u64())
            .max()
        {
            self.remember_poll(at, minutes);
        }
        #[cfg(windows)]
        if let Ok(mut task) = self.relay.task.lock() {
            if task.as_ref().is_none_or(|h| h.is_finished()) {
                *task = pipe::serve(profile, self.relay.state.clone()).ok();
            }
        }
        #[cfg(not(windows))]
        let _ = profile;
    }

    pub fn publish_extra(&self, source: &Value, provider: &Value) {
        let (Some(id), Some(rev)) = (source["id"].as_str(), source["viewRevision"].as_str()) else {
            return;
        };
        if let Ok(mut frame) = self.relay.state.lock() {
            let minutes = frame["minutes"].as_u64().unwrap_or(5);
            if let Some(extra) = frame["extra"].as_object_mut() {
                if let Some(row) = display(provider, false, quota_deck_core::providers::clock()) {
                    if let Some(at) = row["dataAt"].as_u64() {
                        self.remember_poll(at, minutes);
                    }
                    extra.insert(id.into(), json!({"revision":rev,"provider":row}));
                } else {
                    extra.remove(id);
                }
            }
        }
    }

    pub fn forget(&self, id: &str) {
        if let Ok(mut frame) = self.relay.state.lock() {
            if id == "glm" {
                frame["glm"] = Value::Null;
            } else if let Some(extra) = frame["extra"].as_object_mut() {
                extra.remove(id);
            }
        }
    }
}

pub(crate) async fn receive(profile: &Path) -> Value {
    #[cfg(windows)]
    if let Ok(frame) = pipe::read(profile).await {
        if frame["v"] == 1 {
            return frame;
        }
    }
    let _ = profile;
    Value::Null
}

pub(crate) fn glm(frame: &Value, now: u64) -> Option<Value> {
    display(&frame["glm"], true, now)
}

pub(crate) fn extra(frame: &Value, meta: &Value, now: u64) -> Option<Value> {
    let row = &frame["extra"][meta["id"].as_str()?];
    if row["revision"].as_str()? != meta["viewRevision"].as_str()? {
        return None;
    }
    let mut p = display(&row["provider"], false, now)?;
    for w in p["data"]["windows"].as_array_mut()? {
        let slot = meta["viewSlots"]
            .as_array()?
            .iter()
            .find(|slot| slot["id"] == w["id"])?;
        w["label"] = slot["label"].clone();
    }
    Some(p)
}

#[cfg(windows)]
mod pipe {
    use super::*;
    use std::{fs, io, time::Duration};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::windows::named_pipe::{ClientOptions, ServerOptions},
        time::timeout,
    };

    const FILE: &str = "quota-follow-v1";
    fn name(session: &str) -> String {
        format!(r"\\.\pipe\quota-deck-v1-{}", &session[..32])
    }

    pub(super) fn serve(
        dir: &Path,
        state: Arc<Mutex<Value>>,
    ) -> io::Result<tokio::task::JoinHandle<()>> {
        let session = quota_deck_core::providers::follow_session().ok_or(io::ErrorKind::Other)?;
        let path = name(&session);
        let mut current = ServerOptions::new()
            .first_pipe_instance(true)
            .reject_remote_clients(true)
            .create(&path)?;
        // Publish only the rendezvous token. A stale file neither grants the
        // collector lease nor contains any readings. A new owner rotates it.
        let temp = dir.join(format!(".quota-follow-{}", &session[..32]));
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(&temp)
            .and_then(|mut f| std::io::Write::write_all(&mut f, session.as_bytes()))?;
        fs::rename(temp, dir.join(FILE))?;
        Ok(tokio::spawn(async move {
            loop {
                if current.connect().await.is_err() {
                    break;
                }
                let Ok(next) = ServerOptions::new()
                    .reject_remote_clients(true)
                    .create(&path)
                else {
                    break;
                };
                let mut peer = std::mem::replace(&mut current, next);
                let _ = timeout(Duration::from_millis(750), async {
                    let mut proof = [0; 32];
                    peer.read_exact(&mut proof).await?;
                    if proof != session.as_bytes()[32..] {
                        return Ok::<_, io::Error>(());
                    }
                    let Some(mut bytes) =
                        state.lock().ok().and_then(|v| serde_json::to_vec(&*v).ok())
                    else {
                        return Ok(());
                    };
                    if bytes.len() > LIMIT {
                        return Ok(());
                    }
                    bytes.push(b'\n');
                    peer.write_all(&bytes).await?;
                    // Windows discards unread bytes on close. Wait for the reader.
                    peer.read_u8().await?;
                    Ok(())
                })
                .await;
            }
        }))
    }
    pub(super) async fn read(dir: &Path) -> io::Result<Value> {
        let bytes = quota_deck_core::providers::read_bounded(&dir.join(FILE), 64)?;
        if bytes.len() != 64 || !bytes.iter().all(u8::is_ascii_hexdigit) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let session = std::str::from_utf8(&bytes).map_err(|_| io::ErrorKind::InvalidData)?;
        timeout(Duration::from_millis(1500), async {
            let mut peer = ClientOptions::new().open(name(session))?;
            peer.write_all(&bytes[32..]).await?;
            let mut buf = Vec::new();
            while buf.len() <= LIMIT {
                if peer.read_buf(&mut buf).await? == 0 {
                    break;
                }
                if buf.last() == Some(&b'\n') && buf.len() <= LIMIT + 1 {
                    peer.write_all(b".").await?;
                    let mut frame: Value = serde_json::from_slice(&buf)?;
                    if frame.is_object() {
                        frame["session"] = json!(&session[..32]);
                    }
                    return Ok(frame);
                }
            }
            Err(io::ErrorKind::InvalidData.into())
        })
        .await?
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[tokio::test(flavor = "current_thread")]
    async fn acquisition_survives_an_abrupt_owner_exit() {
        use crate::collector::Collector;
        use std::{
            fs,
            io::{BufRead, BufReader},
            process::{Command, Stdio},
        };
        // Use a child process so the kernel (not Drop) releases the lease.
        let collector = Collector::default();
        if std::env::var_os("QUOTA_SYNTHETIC_OWNER").is_some() {
            let dir = std::env::current_dir().unwrap();
            assert!(
                dir.file_name()
                    .unwrap()
                    .to_string_lossy()
                    .starts_with("qd-lease-test-")
            );
            let lease = collector.acquire(&dir).unwrap().unwrap();
            lease.publish_builtin(
                &dir,
                &json!({"glm":{"dataAt":quota_deck_core::providers::clock(),
                "data":{"tokenWindow":{"usedPercent":37},"key":"private"}}}),
                7,
            );
            println!("ready");
            tokio::time::sleep(std::time::Duration::from_secs(15)).await;
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "qd-lease-test-{}-{}",
            std::process::id(),
            quota_deck_core::providers::clock()
        ));
        fs::create_dir(&root).unwrap();
        let mut owner = Command::new(std::env::current_exe().unwrap())
            .current_dir(&root)
            .env("QUOTA_SYNTHETIC_OWNER", "1")
            .args(["--nocapture", "acquisition_survives_an_abrupt_owner_exit"])
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let ready = BufReader::new(owner.stdout.take().unwrap())
            .lines()
            .any(|line| line.is_ok_and(|s| s.contains("ready")));
        let blocked = collector.acquire(&root).unwrap().is_none();
        let frame = receive(&root).await;
        let _ = owner.kill();
        owner.wait().unwrap();
        assert!(ready && blocked);
        assert_eq!(frame["glm"]["data"]["tokenWindow"]["usedPercent"], 37.0);
        assert!(!frame.to_string().contains("private"));
        assert!(collector.acquire(&root).unwrap().is_some());
        assert!(Collector::default().acquire(&root).unwrap().is_none());
        collector.disconnect();
        fs::remove_file(root.join("quota-collector.lock")).unwrap();
        fs::remove_file(root.join("quota-follow-v1")).unwrap();
        fs::remove_file(root.join("quota-last-poll-v1")).unwrap();
        fs::remove_dir(root).unwrap();
    }

    #[test]
    fn glm_relay_keeps_only_display_fields_even_without_a_session() {
        let provider = json!({"dataAt":100,"data":{"weeklyWindow":{
            "usedPercent":32,"periodMs":604800000,"resetAt":200,"key":"private"
        }}});
        let sample = display(&provider, true, 110).unwrap();
        assert!(sample["data"]["tokenWindow"].is_null());
        assert_eq!(sample["data"]["weeklyWindow"],
            json!({"usedPercent":32.0,"periodMs":604800000,"resetAt":200}));
    }

    #[test]
    fn display_only_bound_to_local_slots_and_revision() {
        let mut frame = json!({"extra":{"foo":{"revision":"r","provider":{"dataAt":100,"data":{
            "planType":"private","windows":[{"id":"a","label":"private","usedPercent":23,"url":"private"}]}}}}});
        let meta = json!({"id":"foo","viewRevision":"r","viewSlots":[{"id":"a","label":"Hour"}]});
        let p = extra(&frame, &meta, 110).unwrap();
        assert_eq!(p["data"]["windows"][0]["label"], "Hour");
        assert!(!p.to_string().contains("private"));
        assert!(extra(&frame, &meta, 99).is_none());
        assert!(extra(&frame, &meta, 8_000_000).is_none());
        frame["extra"]["foo"]["revision"] = json!("changed");
        assert!(extra(&frame, &meta, 110).is_none());
    }
}
