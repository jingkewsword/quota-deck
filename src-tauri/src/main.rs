#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(feature = "desktop"))]
fn main() {}

#[cfg(feature = "desktop")]
mod desktop {
    use quota_deck_lite::{parse_quota, Quota};
    use reqwest::Client;
    use serde_json::Value;
    use std::{
        fs::File,
        io::Read,
        sync::atomic::{AtomicBool, Ordering},
        time::Duration,
    };

    struct AppState {
        busy: AtomicBool,
        client: Client,
    }

    struct Busy<'a>(&'a AtomicBool);
    impl Drop for Busy<'_> {
        fn drop(&mut self) {
            self.0.store(false, Ordering::Release);
        }
    }

    fn auth() -> Result<(String, String), &'static str> {
        let dir = std::env::var_os("CODEX_HOME")
            .map(std::path::PathBuf::from)
            .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
            .ok_or("未找到 Codex 登录目录")?;
        let mut body = Vec::new();
        File::open(dir.join("auth.json"))
            .map_err(|_| "未找到本机 Codex 文件式登录")?
            .take(65537)
            .read_to_end(&mut body)
            .map_err(|_| "无法读取 Codex 登录")?;
        if body.len() > 65536 {
            return Err("Codex 登录文件过大");
        }
        let value: Value = serde_json::from_slice(&body).map_err(|_| "Codex 登录文件格式不正确")?;
        let tokens = &value["tokens"];
        let token = tokens["access_token"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少 Codex 登录信息")?;
        let id = tokens["account_id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .ok_or("缺少 Codex 账号信息")?;
        Ok((token.to_owned(), id.to_owned()))
    }

    #[tauri::command]
    async fn read_quota(state: tauri::State<'_, AppState>) -> Result<Quota, &'static str> {
        if state.busy.swap(true, Ordering::AcqRel) {
            return Err("已有额度查询在运行");
        }
        let _busy = Busy(&state.busy);
        let (token, id) = auth()?;
        let mut response = state
            .client
            .get("https://chatgpt.com/backend-api/wham/usage")
            .bearer_auth(token)
            .header("ChatGPT-Account-Id", id)
            .header("Accept", "application/json")
            .send()
            .await
            .map_err(|_| "额度查询连接失败")?;
        match response.status().as_u16() {
            200 => (),
            401 | 403 => return Err("额度查询未获授权，请检查 Codex 登录"),
            429 => return Err("额度查询频率受限，请稍后重试"),
            _ => return Err("额度服务返回错误"),
        }
        let mut body = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| "额度响应读取失败")? {
            if body.len() + chunk.len() > 262144 {
                return Err("额度响应过大");
            }
            body.extend_from_slice(&chunk);
        }
        let value = serde_json::from_slice::<Value>(&body).map_err(|_| "额度响应不是有效 JSON")?;
        parse_quota(&value)
    }

    pub fn run() {
        let client = Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .expect("HTTPS client");
        tauri::Builder::default()
            .manage(AppState {
                busy: AtomicBool::new(false),
                client,
            })
            .invoke_handler(tauri::generate_handler![read_quota])
            .run(tauri::generate_context!())
            .expect("start desktop window");
    }
}
#[cfg(feature = "desktop")]
fn main() {
    desktop::run();
}
