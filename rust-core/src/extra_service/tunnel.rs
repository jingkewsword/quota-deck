//! A normal HTTPS proxy resolves the domain itself, ignoring reqwest's
//! .resolve() override. CONNECT to the reviewed numeric address instead;
//! TLS verification, SNI and Host still use the original supplier domain.
use super::{private, providers, Endpoint};
use hyper::{client::conn::http1, Request};
use hyper_util::{
    client::legacy::connect::{proxy::Tunnel, HttpConnector},
    rt::TokioIo,
};
use reqwest::header::HeaderValue;
use serde_json::Value;
use std::{sync::Arc, time::Duration};
use tokio_rustls::{
    rustls::{pki_types::ServerName, ClientConfig, RootCertStore},
    TlsConnector,
};
use tower_service::Service;

const FAILED: &str = "代理连接失败，请检查本机 HTTP 代理";
const TLS: &str = "供应商 HTTPS 连接失败";
const PRIVATE: &str = "私网供应商仅支持直连";

pub(super) async fn get(
    proxy: &str,
    end: &Endpoint,
    header: &str,
    key: HeaderValue,
) -> Result<Value, &'static str> {
    // Never hand a private address to a proxy, including mixed DNS sets.
    if end.addresses.iter().copied().any(private) {
        return Err(PRIVATE);
    }
    tokio::time::timeout(Duration::from_secs(12), async {
        let host = end.url.host_str().ok_or(TLS)?;
        let server = ServerName::try_from(host.to_owned()).map_err(|_| TLS)?;
        let target = format!("https://{}:443/", end.addresses[0])
            .parse()
            .map_err(|_| FAILED)?;
        let mut tunnel = Tunnel::new(proxy.parse().map_err(|_| FAILED)?, HttpConnector::new());
        let socket = tunnel.call(target).await.map_err(|_| FAILED)?;

        let roots = RootCertStore::from_iter(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let tls = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let secure = TlsConnector::from(Arc::new(tls))
            .connect(server, socket.into_inner())
            .await
            .map_err(|_| TLS)?;
        let (mut sender, connection) = http1::handshake(TokioIo::new(secure))
            .await
            .map_err(|_| TLS)?;
        let request = Request::get(end.url.path())
            .header("Host", host)
            .header(header, key)
            .header("Accept", "application/json")
            .header("Accept-Encoding", "identity")
            .body(reqwest::Body::default())
            .map_err(|_| TLS)?;

        // Drive exactly one request. A timeout or cancellation drops the
        // tunnel too; no detached socket, redirect, retry or direct fallback.
        let response = async {
            let response = sender.send_request(request).await.map_err(|_| TLS)?;
            providers::tunnel_json(response.map(reqwest::Body::wrap).into()).await
        };
        tokio::pin!(response);
        tokio::select! {
            result = &mut response => result,
            _ = connection => response.await,
        }
    })
    .await
    .map_err(|_| "代理连接超时")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    #[tokio::test]
    async fn only_approved_public_ip_goes_into_connect_and_original_domain_into_tls() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let mut end = Endpoint {
            url: "https://quota.invalid/private/path".parse().unwrap(),
            addresses: vec!["8.8.8.8".parse().unwrap(), "10.0.0.1".parse().unwrap()],
            fingerprint: [0; 32],
        };
        let token = HeaderValue::from_static("synthetic-secret");

        assert_eq!(
            get(&proxy, &end, "X-API-Key", token.clone()).await,
            Err(PRIVATE)
        );
        end.addresses.pop();

        // Simulate only the loopback proxy. Never dial the synthetic upstream.
        let observe = async {
            let (mut conn, _) = listener.accept().await.unwrap();
            let mut head = Vec::new();
            while !head.ends_with(b"\r\n\r\n") {
                head.push(conn.read_u8().await.unwrap());
                assert!(head.len() < 1024);
            }
            assert_eq!(
                head,
                b"CONNECT 8.8.8.8:443 HTTP/1.1\r\nHost: 8.8.8.8:443\r\n\r\n"
            );
            conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
            assert_eq!(conn.read_u8().await.unwrap(), 22);
            let _tls_version = conn.read_u16().await.unwrap();
            let mut hello = vec![0; conn.read_u16().await.unwrap() as usize];
            conn.read_exact(&mut hello).await.unwrap();
            let contains = |bytes: &[u8]| hello.windows(bytes.len()).any(|v| v == bytes);
            assert!(contains(b"quota.invalid"));
            assert!(!contains(b"synthetic-secret"));
            assert!(!contains(b"/private/path"));
            // Not a valid TLS peer: fail closed; never send the request.
            conn.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
        };
        let (result, ()) = tokio::time::timeout(Duration::from_secs(4), async {
            tokio::join!(get(&proxy, &end, "X-API-Key", token.clone()), observe)
        })
        .await
        .unwrap();
        assert_eq!(result, Err(TLS));
    }

    #[tokio::test]
    async fn tunneled_responses_obey_the_same_bounds_and_reject_redirects() {
        for (status, encoding, bytes) in [
            (302, "identity", 2),
            (200, "gzip", 2),
            (200, "identity", 262145),
        ] {
            let response = hyper::Response::builder()
                .status(status)
                .header("Content-Encoding", encoding)
                .body(format!("{{}}{}", " ".repeat(bytes - 2)))
                .unwrap();
            assert!(providers::tunnel_json(response.into()).await.is_err());
        }
        let response = hyper::Response::new(r#"{"usage":1}"#);
        assert_eq!(
            providers::tunnel_json(response.into()).await.unwrap()["usage"],
            1
        );
    }
}
