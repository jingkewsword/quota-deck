//! Native-only network settings. The UI selects a route, never a destination.
use super::{auth, clock, read_bounded, Auth, Cooldown, CODEX, GLM, ORIGIN, USAGE_COOLDOWN};
use hyper_util::client::proxy::matcher::Matcher;
use reqwest::{Client, Proxy, RequestBuilder};
use serde_json::{json, Value};
use std::{fs, io::Write, path::Path, time::Duration};

const FILE: &str = "codex-network.json";
const GLM_FILE: &str = "glm-network.json";
const INVALID: &str = "网络设置无效，请重新设置本机 HTTP 代理或连接方式";
const SAVE: &str = "无法保存网络设置";
const ROUTE: &str = "无法使用当前代理，请检查 Codex 网络设置";

pub(crate) enum Route {
    Auto,
    Direct,
    Manual(String),
}

impl Route {
    fn parse(config: &Value) -> Result<Self, &'static str> {
        if config.as_object().map(|o| o.len()) != Some(2) {
            return Err(INVALID);
        }
        let address = config["address"].as_str().ok_or(INVALID)?;
        match config["mode"].as_str() {
            Some("auto") if address.is_empty() => Ok(Self::Auto),
            Some("direct") if address.is_empty() => Ok(Self::Direct),
            Some("manual") => {
                // Parse a tiny grammar, not a general URL: no credentials,
                // DNS lookups, shortened IPs, encoding, paths or parameters.
                let authority = address.strip_prefix("http://").ok_or(INVALID)?;
                let (host, port) = authority
                    .strip_suffix('/')
                    .unwrap_or(authority)
                    .rsplit_once(':')
                    .ok_or(INVALID)?;
                let ip = match host {
                    "127.0.0.1" | "localhost" => "127.0.0.1",
                    "[::1]" => "[::1]",
                    _ => return Err(INVALID),
                };
                if port.len() > 5 || !port.bytes().all(|b| b.is_ascii_digit()) {
                    return Err(INVALID);
                }
                let port = port.parse::<std::num::NonZeroU16>().map_err(|_| INVALID)?;
                Ok(Self::Manual(format!("http://{ip}:{port}")))
            }
            _ => Err(INVALID),
        }
    }

    fn value(&self) -> Value {
        match self {
            Self::Auto => json!({"mode":"auto","address":""}),
            Self::Direct => json!({"mode":"direct","address":""}),
            Self::Manual(address) => json!({"mode":"manual","address":address}),
        }
    }

    fn load(profile: &Path) -> Result<Self, &'static str> {
        Self::from_file(&profile.join(FILE), Self::Auto)
    }

    fn from_file(path: &Path, default: Self) -> Result<Self, &'static str> {
        match read_bounded(path, 1024) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(default),
            Err(_) => Err(INVALID),
            Ok(bytes) => Self::parse(&serde_json::from_slice(&bytes).map_err(|_| INVALID)?),
        }
    }

    fn proxy(&self) -> Result<Option<Proxy>, &'static str> {
        match self {
            Self::Direct => Ok(None),
            Self::Manual(address) => Proxy::https(address.as_str())
                .map(Some)
                .map_err(|_| INVALID),
            Self::Auto => {
                let target = CODEX.parse().expect("static Codex URI");
                // Prefer an explicit environment rule (including ALL_PROXY)
                // over static system settings. NO_PROXY is respected by both.
                let env = |upper: &str, lower: &str| {
                    std::env::var(upper)
                        .or_else(|_| std::env::var(lower))
                        .unwrap_or_default()
                };
                let configured = [
                    env("HTTPS_PROXY", "https_proxy"),
                    env("ALL_PROXY", "all_proxy"),
                ]
                .into_iter()
                .find(|value| !value.is_empty());
                let matched = if let Some(value) = configured {
                    // A malformed explicit proxy must not turn into a direct request.
                    let rule = Matcher::builder()
                        .https(&value)
                        .build()
                        .intercept(&target)
                        .ok_or(ROUTE)?;
                    if Matcher::builder()
                        .https(value)
                        .no(env("NO_PROXY", "no_proxy"))
                        .build()
                        .intercept(&target)
                        .is_none()
                    {
                        return Ok(None);
                    }
                    Some(rule)
                } else {
                    Matcher::from_system().intercept(&target)
                };
                let Some(rule) = matched else { return Ok(None) };
                if rule.basic_auth().is_some()
                    || rule.raw_auth().is_some()
                    || !matches!(rule.uri().scheme_str(), Some("http" | "https"))
                {
                    return Err(ROUTE);
                }
                Proxy::https(rule.uri().to_string())
                    .map(Some)
                    .map_err(|_| ROUTE)
            }
        }
    }

    fn client(&self) -> Result<(Client, bool), &'static str> {
        let proxy = self.proxy()?;
        let proxied = proxy.is_some();
        build(proxy)
            .map(|client| (client, proxied))
            .map_err(|_| ROUTE)
    }
}

fn build(proxy: Option<Proxy>) -> Result<Client, reqwest::Error> {
    let builder = Client::builder()
        .no_proxy()
        .https_only(true)
        .timeout(Duration::from_secs(12))
        .retry(reqwest::retry::never())
        .redirect(reqwest::redirect::Policy::none());
    match proxy {
        Some(rule) => builder.proxy(rule),
        None => builder,
    }
    .build()
}

// Cargo features are additive: enabling system-proxy also changes the default
// reqwest builder for GLM. Explicitly retain its former environment-only rule.
pub(super) fn glm_client() -> Result<Client, reqwest::Error> {
    let target = GLM.parse().expect("static GLM URI");
    let proxy = Matcher::from_env()
        .intercept(&target)
        .map(|rule| {
            let mut proxy = Proxy::https(rule.uri().to_string())?;
            if let Some(auth) = rule.basic_auth() {
                proxy = proxy.custom_http_auth(auth.clone());
            }
            Ok::<_, reqwest::Error>(proxy)
        })
        .transpose()?;
    build(proxy)
}

pub fn settings(profile: &Path) -> Result<Value, &'static str> {
    Ok(Route::load(profile)?.value())
}

pub fn save(profile: &Path, config: &Value) -> Result<Value, &'static str> {
    save_route(profile, FILE, Route::parse(config)?)
}

fn save_route(profile: &Path, filename: &str, route: Route) -> Result<Value, &'static str> {
    let value = route.value();
    fs::create_dir_all(profile).map_err(|_| SAVE)?;
    let temp = profile.join(format!("{filename}.{}.{}.tmp", std::process::id(), clock()));
    let mut file = fs::File::create_new(&temp).map_err(|_| SAVE)?;
    let written = file
        .write_all(value.to_string().as_bytes())
        .and_then(|_| file.sync_all());
    drop(file);
    if written
        .and_then(|_| fs::rename(&temp, profile.join(filename)))
        .is_err()
    {
        let _ = fs::remove_file(temp);
        return Err(SAVE);
    }
    Ok(value)
}

pub fn glm_settings(profile: &Path) -> Result<Value, &'static str> {
    Ok(Route::from_file(&profile.join(GLM_FILE), Route::Auto)?.value())
}

pub fn save_glm(profile: &Path, config: &Value) -> Result<Value, &'static str> {
    save_route(profile, GLM_FILE, Route::parse(config)?)
}

fn glm_route(route: Route) -> Result<Client, &'static str> {
    match route {
        // Upgrading must not opt GLM into the OS proxy or Codex settings.
        Route::Auto => glm_client().map_err(|_| "GLM 代理环境变量无效"),
        _ => route
            .client()
            .map(|(client, _)| client)
            .map_err(|_| INVALID),
    }
}

pub fn glm_for_refresh(profile: &Path) -> Result<Client, &'static str> {
    glm_route(Route::from_file(&profile.join(GLM_FILE), Route::Auto)?)
}

pub async fn test_glm(config: &Value) -> Result<(), &'static str> {
    super::test_glm(&glm_route(Route::parse(config)?)?).await
}

// The native request identity includes provider ID, URL, auth and private-IP policy.
// Display edits retain the route; reusing an ID for a new target cannot inherit it.
pub(crate) struct ExtraRoute(String);
impl ExtraRoute {
    pub(crate) fn new(identity: &[u8; 32]) -> Self {
        let hash: String = identity.iter().map(|b| format!("{b:02x}")).collect();
        Self(format!("extra-network-{hash}.json"))
    }

    fn allowed(route: Route) -> Result<Route, &'static str> {
        match route {
            Route::Auto => Err(INVALID),
            _ => Ok(route),
        }
    }

    pub(crate) fn resolve(
        &self,
        profile: &Path,
        draft: Option<&Value>,
    ) -> Result<Route, &'static str> {
        Self::allowed(match draft {
            Some(value) => Route::parse(value)?,
            None => Route::from_file(&profile.join(&self.0), Route::Direct)?,
        })
    }

    pub(crate) fn settings(&self, profile: &Path) -> Result<Value, &'static str> {
        Ok(self.resolve(profile, None)?.value())
    }

    pub(crate) fn save(&self, profile: &Path, config: &Value) -> Result<Value, &'static str> {
        save_route(profile, &self.0, self.resolve(profile, Some(config))?)
    }
}

pub(super) fn for_refresh(profile: Result<&Path, &'static str>) -> Result<Client, &'static str> {
    let route = Route::load(profile?)?;
    route.client().map(|(client, _)| client)
}

pub(super) fn request(client: &Client, url: &'static str, login: Option<&Auth>) -> RequestBuilder {
    let req = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .header("Accept", "application/json")
        .header("Origin", ORIGIN)
        .header("Referer", "https://chatgpt.com/");
    match login {
        Some(a) => req
            .bearer_auth(&a.token)
            .header("ChatGPT-Account-Id", &a.workspace),
        None => req,
    }
}

fn classify(status: u16, signed_in: bool) -> &'static str {
    match status {
        200 if signed_in => "connected",
        200 | 401 => "login",
        403 => "denied",
        407 => "proxy",
        429 => "limited",
        _ => "service",
    }
}

// Never invoke normal collection: one read-only GET, no retries, no credit
// detail query, no history/cache mutation and no response text sent to JS.
pub async fn test(config: &Value) -> Result<&'static str, &'static str> {
    let route = Route::parse(config)?;
    let Ok((client, proxied)) = route.client() else {
        return Ok("proxy");
    };
    let login = auth().ok();
    if let Some(a) = login.as_ref() {
        let key = Cooldown::key(a);
        if USAGE_COOLDOWN
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|c| c.applies(&key, clock()))
        {
            return Ok("limited");
        }
    }
    Ok(match request(&client, CODEX, login.as_ref()).send().await {
        Ok(response) if response.status() == 200 && login.is_some() => {
            // A captive portal or an upstream HTML error can also return HTTP 200.
            match super::read_json(response, false).await {
                Ok(value) if super::parse_codex(&value).is_ok() => "connected",
                _ => "service",
            }
        }
        Ok(response) => classify(response.status().as_u16(), login.is_some()),
        Err(err) if err.is_builder() => "login",
        Err(_) if proxied => "proxy",
        Err(_) => "network",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    fn manual(address: &str) -> Value {
        json!({"mode":"manual", "address": address})
    }

    #[test]
    fn manual_grammar_never_accepts_authority_tricks_or_credentials() {
        for address in [
            "https://127.0.0.1:123",
            "http://127.0.0.1",
            "http://127.0.0.1:0",
            "http://127.0.0.1:65536",
            "http://localhost:+80",
            "http://127.1:80",
            "http://evil.com:443",
            "http://127.0.0.1:80?token=x",
            "http://127.0.0.1:80/#",
            "http://user:secret@127.0.0.1:80",
            "http://127.0.0.1:80@evil.com:443",
            "http://localhost:80/path",
            "http://[::1]:1//",
            "http://localhost:80\n",
        ] {
            assert_eq!(Route::parse(&manual(address)).err(), Some(INVALID));
        }
        assert!(Route::parse(&json!({"mode":"direct","address":"secret"})).is_err());
        assert!(Route::parse(&json!({"mode":"auto","address":"","url":"other"})).is_err());
        assert_eq!(
            Route::parse(&manual("http://localhost:7897/"))
                .unwrap()
                .value(),
            manual("http://127.0.0.1:7897")
        );
        assert!(Route::parse(&manual("http://[::1]:65535")).is_ok());
    }

    #[test]
    fn independent_settings_upgrade_and_repair() {
        let dir =
            std::env::temp_dir().join(format!("qd-network-{}-{}", std::process::id(), clock()));
        fs::create_dir(&dir).unwrap();
        let old = dir.join("layout.json");
        fs::write(&old, r#"{"theme":"dark"}"#).unwrap();
        assert_eq!(settings(&dir).unwrap(), Route::Auto.value());
        let value = manual("http://127.0.0.1:7897");
        save(&dir, &value).unwrap();
        assert!(save(&dir, &manual("http://user:password@localhost:8080")).is_err());
        assert_eq!(settings(&dir).unwrap(), value);
        fs::write(dir.join(FILE), "{").unwrap();
        assert!(for_refresh(Ok(&dir)).is_err()); // do not silently connect directly
        save(&dir, &Route::Direct.value()).unwrap();
        assert_eq!(settings(&dir).unwrap(), Route::Direct.value());
        assert_eq!(fs::read_to_string(old).unwrap(), r#"{"theme":"dark"}"#);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn upgrade_isolated_routes_and_corruption_fail_closed() {
        let dir =
            std::env::temp_dir().join(format!("qd-upgrade-{}-{}", std::process::id(), clock()));
        fs::create_dir(&dir).unwrap();
        let codex = manual("http://127.0.0.1:7897");
        let other = manual("http://127.0.0.1:9000");
        fs::write(dir.join(FILE), codex.to_string()).unwrap();
        let a = ExtraRoute::new(&[1; 32]);
        let b = ExtraRoute::new(&[2; 32]);
        assert_eq!(glm_settings(&dir).unwrap(), Route::Auto.value());
        assert_eq!(a.settings(&dir).unwrap(), Route::Direct.value());
        save_glm(&dir, &Route::Direct.value()).unwrap();
        a.save(&dir, &other).unwrap();
        assert!(a.save(&dir, &Route::Auto.value()).is_err());
        assert!(a
            .save(&dir, &manual("http://user:secret@127.0.0.1:7897"))
            .is_err());
        assert_eq!(a.settings(&dir).unwrap(), other);
        assert_eq!(b.settings(&dir).unwrap(), Route::Direct.value());
        assert_eq!(glm_settings(&dir).unwrap(), Route::Direct.value());
        assert_eq!(settings(&dir).unwrap(), codex);
        fs::write(dir.join(&a.0), "bad").unwrap();
        assert!(a.resolve(&dir, None).is_err());
        assert!(a.resolve(&dir, Some(&other)).is_ok());
        assert!(a.settings(&dir).is_err());
        save_glm(&dir, &other).unwrap();
        assert_eq!(glm_settings(&dir).unwrap(), other);
        fs::write(dir.join(GLM_FILE), "bad").unwrap();
        assert!(glm_for_refresh(&dir).is_err());
        assert_eq!(settings(&dir).unwrap(), codex);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn fixed_destinations_share_auth_and_never_attach_it_to_a_probe_without_login() {
        let login = Auth {
            token: "fixture".into(),
            workspace: "mock".into(),
            member: None,
        };
        let (client, _) = Route::Direct.client().unwrap();
        for endpoint in [CODEX, super::super::CREDIT] {
            let req = request(&client, endpoint, Some(&login)).build().unwrap();
            assert_eq!(req.url().host_str(), Some("chatgpt.com"));
            assert_eq!(req.url().scheme(), "https");
            assert_eq!(req.headers()["authorization"], "Bearer fixture");
            assert_eq!(req.headers()["chatgpt-account-id"], "mock");
        }
        let probe = request(&client, CODEX, None).build().unwrap();
        assert!(!probe.headers().contains_key("authorization"));
        assert!(!probe.headers().contains_key("chatgpt-account-id"));
    }

    #[test]
    fn reachable_is_not_necessarily_logged_in() {
        assert_eq!(classify(200, true), "connected");
        assert_eq!(classify(200, false), "login");
        assert_eq!(classify(401, true), "login");
        assert_eq!(classify(401, false), "login");
        assert_eq!(classify(403, true), "denied");
        assert_eq!(classify(407, true), "proxy");
        assert_eq!(classify(429, true), "limited");
        for code in [302, 404, 500] {
            assert_eq!(classify(code, true), "service");
        }
    }

    #[test]
    fn bad_environment_does_not_block_manual_or_direct() {
        let _isolation = crate::isolate_test_file_locks();
        if std::env::var_os("QD_INVALID_PROXY_TEST").is_none() {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "providers::network::tests::bad_environment_does_not_block_manual_or_direct",
                ])
                .env("QD_INVALID_PROXY_TEST", "1")
                .env("HTTPS_PROXY", "http://127.0.0.1:99999")
                .env("NO_PROXY", "")
                .env_remove("REQUEST_METHOD")
                .status()
                .unwrap();
            assert!(status.success());
            return;
        }
        let glm = super::super::client().ok();
        assert!(glm.is_none());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let (sample, key) = runtime.block_on(super::super::glm(glm.as_ref()));
        assert!(sample["error"].is_string() && key.is_none());
        assert!(glm_route(Route::Auto).is_err());
        assert!(glm_route(Route::Direct).is_ok());
        assert!(glm_route(Route::parse(&manual("http://localhost:8080")).unwrap()).is_ok());
        assert!(Route::Auto.client().is_err());
        assert!(Route::Direct.client().is_ok());
        assert!(Route::parse(&manual("http://127.0.0.1:7897"))
            .unwrap()
            .client()
            .is_ok());
    }

    // Run in a child so no test can accidentally inherit another test's proxy.
    #[test]
    fn transport() {
        let _isolation = crate::isolate_test_file_locks();
        use std::process::Command;
        let port = TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let status = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "providers::network::tests::loopback_only",
                "--ignored",
            ])
            .env("QD_TEST_PROXY_PORT", port.to_string())
            .env_remove("REQUEST_METHOD")
            .env("HTTPS_PROXY", format!("http://127.0.0.1:{port}"))
            .env("NO_PROXY", "open.bigmodel.cn")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    #[ignore = "launched by transport with a private synthetic proxy environment"]
    fn loopback_only() {
        let env = TcpListener::bind((
            "127.0.0.1",
            std::env::var("QD_TEST_PROXY_PORT")
                .unwrap()
                .parse::<u16>()
                .unwrap(),
        ))
        .unwrap();
        let local = TcpListener::bind("127.0.0.1:0").unwrap();
        let origin = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("https://{}/usage", origin.local_addr().unwrap());
        let route =
            Route::parse(&manual(&format!("http://{}", local.local_addr().unwrap()))).unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            for (mode, listener, tunnel) in [
                (Route::Auto, &env, true),
                (route, &local, true),
                (Route::Direct, &origin, false),
            ] {
                let (client, proxied) = mode.client().unwrap();
                assert_eq!(proxied, tunnel);
                let probe = listener.try_clone().unwrap();
                probe.set_nonblocking(true).unwrap();
                let probe = tokio::net::TcpListener::from_std(probe).unwrap();
                let observe = async {
                    let (peer, _) = probe.accept().await.unwrap();
                    let mut buf = [0u8; 1024];
                    let mut n = 0;
                    loop {
                        peer.readable().await.unwrap();
                        match peer.try_read(&mut buf[n..]) {
                            Ok(0) => panic!("unexpected EOF"),
                            Ok(count) => n += count,
                            Err(err) if err.kind() == std::io::ErrorKind::WouldBlock => continue,
                            Err(err) => panic!("{err}"),
                        }
                        if !tunnel || buf[..n].windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                            break;
                        }
                    }
                    if tunnel {
                        let headers = std::str::from_utf8(&buf[..n]).unwrap();
                        assert!(headers
                            .starts_with(&format!("CONNECT {} ", origin.local_addr().unwrap())));
                        assert!(!headers.contains("synthetic-secret"));
                        peer.writable().await.unwrap();
                        peer.try_write(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\n\r\n")
                            .unwrap();
                    } else {
                        assert_eq!(buf[0], 22); // TLS ClientHello, not plaintext or CONNECT
                    }
                };
                let send = client.get(&url).bearer_auth("synthetic-secret").send();
                let (_, response) = tokio::time::timeout(Duration::from_secs(5), async {
                    tokio::join!(observe, send)
                })
                .await
                .unwrap();
                assert!(response.is_err());
                for socket in [&origin, &env, &local] {
                    socket.set_nonblocking(true).unwrap();
                    assert_eq!(
                        socket.accept().unwrap_err().kind(),
                        std::io::ErrorKind::WouldBlock
                    );
                }
            }
        });
    }
}
