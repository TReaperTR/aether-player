//! Shared pooled HTTP/2 + HTTP/1.1 IMDb GraphQL client with staggered mirror fallback.
//!
//! Consolidates all IMDb GraphQL traffic (`discover`, `reviews`, `trivia`, `moreLikeThis`,
//! `person`, `trailer`) onto a single warm HTTP/2 connection pool (cutting TLS handshakes
//! across pages) and staggers the secondary mirror (`api.graphql.imdb.com`) by `380ms`
//! (immediately cancelled when `caching.graphql.imdb.com` answers first, cutting IMDb
//! request volume in half while preserving sub-second failover).

use anyhow::{anyhow, Result};
use futures::future::select_ok;
use serde_json::{Map, Value};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::Notify;

pub const IMDB_GRAPHQL_PRIMARY_URL: &str = "https://caching.graphql.imdb.com/";
pub const IMDB_GRAPHQL_FALLBACK_URL: &str = "https://api.graphql.imdb.com/";
pub const IMDB_GRAPHQL_STAGGER_MS: u64 = 380;
pub const IMDB_GRAPHQL_HTTP1_STAGGER_MS: u64 = 950;
pub const IMDB_CLIENT_NAME_HEADER: &str = "x-imdb-client-name";
pub const IMDB_CLIENT_NAME_VALUE: &str = "imdb-web-next";

/// Browser User-Agent paired with mandatory `x-imdb-client-name: imdb-web-next` header
/// (omitting `x-imdb-client-name` triggers CloudFront HTTP 403).
const IMDB_WEB_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// Single shared HTTP/2 + IPv4 pooled client for all IMDb GraphQL endpoints.
pub fn imdb_http2_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(12))
            .user_agent(IMDB_WEB_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Single shared HTTP/1.1 + IPv4 fallback client used only when HTTP/2 primary/mirror stalls.
pub fn imdb_http1_client() -> &'static reqwest::Client {
    static CLIENT: OnceLock<reqwest::Client> = OnceLock::new();
    CLIENT.get_or_init(|| {
        reqwest::Client::builder()
            .local_address(IpAddr::V4(Ipv4Addr::UNSPECIFIED))
            .http1_only()
            .pool_max_idle_per_host(6)
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_nodelay(true)
            .gzip(true)
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(12))
            .user_agent(IMDB_WEB_USER_AGENT)
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    })
}

/// Pure offline builder for an IMDb GraphQL JSON POST body.
pub fn build_imdb_graphql_payload(
    query: &str,
    variables: Value,
    operation_name: Option<&str>,
) -> Value {
    let mut obj = Map::with_capacity(3);
    if let Some(op) = operation_name.map(str::trim).filter(|s| !s.is_empty()) {
        obj.insert("operationName".to_string(), Value::String(op.to_string()));
    }
    obj.insert("query".to_string(), Value::String(query.to_string()));
    obj.insert("variables".to_string(), variables);
    Value::Object(obj)
}

async fn post_single_endpoint(
    client: &'static reqwest::Client,
    url: &str,
    body_bytes: Vec<u8>,
    timeout: Duration,
) -> Result<Value> {
    let resp = client
        .post(url)
        .timeout(timeout)
        .header(reqwest::header::CONTENT_TYPE, "application/json")
        .header(reqwest::header::ACCEPT, "application/json")
        .header(IMDB_CLIENT_NAME_HEADER, IMDB_CLIENT_NAME_VALUE)
        .body(body_bytes)
        .send()
        .await
        .map_err(|e| anyhow!("IMDb GraphQL POST {url} failed: {e:#}"))?;
    let status = resp.status();
    if !status.is_success() {
        return Err(anyhow!("HTTP {} from IMDb GraphQL {url}", status.as_u16()));
    }
    let val: Value = resp
        .json()
        .await
        .map_err(|e| anyhow!("IMDb GraphQL JSON decode error from {url}: {e:#}"))?;

    // IMDb frequently emits soft `extensions.entitlements` warnings while returning full `data`.
    // Only treat the payload as an error when `data` is missing/null and `errors` is present.
    if val.get("data").map_or(true, |d| d.is_null()) {
        if let Some(msg) = val
            .get("errors")
            .and_then(|e| e.as_array())
            .and_then(|arr| arr.first())
            .and_then(|err| err.get("message"))
            .and_then(|m| m.as_str())
        {
            return Err(anyhow!("IMDb GraphQL error from {url}: {msg}"));
        }
    }

    Ok(val)
}

async fn post_imdb_graphql_to_mirrors(
    primary_url: &str,
    fallback_url: &str,
    query: &str,
    variables: Value,
    operation_name: Option<&str>,
    timeout_secs: u64,
    stagger_ms: u64,
) -> Result<Value> {
    let timeout = Duration::from_secs(timeout_secs.max(1));
    let payload = build_imdb_graphql_payload(query, variables, operation_name);
    let body_bytes = serde_json::to_vec(&payload)?;

    let primary_failed = Arc::new(Notify::new());
    let fallback_failed = Arc::new(Notify::new());

    let primary_u = primary_url.to_string();
    let fallback_u = fallback_url.to_string();

    // Attempt 0 (0ms): HTTP/2 primary mirror (`caching.graphql.imdb.com`)
    let f_primary_h2 = {
        let u = primary_u.clone();
        let bytes = body_bytes.clone();
        let notify = Arc::clone(&primary_failed);
        Box::pin(async move {
            let res = post_single_endpoint(imdb_http2_client(), &u, bytes, timeout).await;
            if res.is_err() {
                notify.notify_waiters();
            }
            res
        }) as futures::future::BoxFuture<'static, Result<Value>>
    };

    // Attempt 1 (+380ms, or immediate if primary fails early): HTTP/2 fallback mirror (`api.graphql.imdb.com`)
    let f_fallback_h2 = {
        let u = fallback_u.clone();
        let bytes = body_bytes.clone();
        let wait_primary = Arc::clone(&primary_failed);
        let notify_fb = Arc::clone(&fallback_failed);
        Box::pin(async move {
            if stagger_ms > 0 {
                tokio::select! {
                    _ = wait_primary.notified() => {}
                    _ = tokio::time::sleep(Duration::from_millis(stagger_ms)) => {}
                }
            }
            let res = post_single_endpoint(imdb_http2_client(), &u, bytes, timeout).await;
            if res.is_err() {
                notify_fb.notify_waiters();
            }
            res
        }) as futures::future::BoxFuture<'static, Result<Value>>
    };

    // Attempt 2 (+950ms, or immediate if fallback also failed): HTTP/1.1 primary mirror
    let f_primary_h1 = {
        let u = primary_u;
        let bytes = body_bytes.clone();
        let wait_fb = Arc::clone(&fallback_failed);
        let h1_delay = IMDB_GRAPHQL_HTTP1_STAGGER_MS.max(stagger_ms.saturating_mul(2));
        Box::pin(async move {
            tokio::select! {
                _ = wait_fb.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(h1_delay)) => {}
            }
            post_single_endpoint(imdb_http1_client(), &u, bytes, timeout).await
        }) as futures::future::BoxFuture<'static, Result<Value>>
    };

    // Attempt 3 (+1100ms): HTTP/1.1 fallback mirror
    let f_fallback_h1 = {
        let u = fallback_u;
        let bytes = body_bytes;
        let h1_delay = IMDB_GRAPHQL_HTTP1_STAGGER_MS
            .saturating_add(150)
            .max(stagger_ms.saturating_mul(2).saturating_add(150));
        Box::pin(async move {
            tokio::time::sleep(Duration::from_millis(h1_delay)).await;
            post_single_endpoint(imdb_http1_client(), &u, bytes, timeout).await
        }) as futures::future::BoxFuture<'static, Result<Value>>
    };

    let probes = vec![f_primary_h2, f_fallback_h2, f_primary_h1, f_fallback_h1];

    tokio::time::timeout(timeout, async move {
        match select_ok(probes).await {
            Ok((val, _remaining)) => Ok(val),
            Err(last_err) => Err(anyhow!("all IMDb GraphQL mirrors failed: {last_err}")),
        }
    })
    .await
    .map_err(|_| anyhow!("IMDb GraphQL timed out after {}s", timeout.as_secs()))?
}

/// Posts a GraphQL query to IMDb using the shared pooled HTTP/2 client:
/// - Fires `caching.graphql.imdb.com` at `0ms`.
/// - Staggers `api.graphql.imdb.com` at `+380ms` (or immediately on primary error),
///   cancelling the staggered mirror immediately whenever the primary answers first.
/// - Includes staggered HTTP/1.1 fallback probes for middlebox/ALPN resilience.
pub async fn post_imdb_graphql(
    query: &str,
    variables: Value,
    operation_name: Option<&str>,
    timeout_secs: u64,
) -> Result<Value> {
    post_imdb_graphql_to_mirrors(
        IMDB_GRAPHQL_PRIMARY_URL,
        IMDB_GRAPHQL_FALLBACK_URL,
        query,
        variables,
        operation_name,
        timeout_secs,
        IMDB_GRAPHQL_STAGGER_MS,
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn graphql_payload_builder_handles_optional_operation_name() {
        let with_op = build_imdb_graphql_payload(
            "query Test($id: ID!) { title(id: $id) { id } }",
            json!({ "id": "tt15239678" }),
            Some("Test"),
        );
        assert_eq!(with_op["operationName"], "Test");
        assert_eq!(with_op["variables"]["id"], "tt15239678");
        assert!(with_op["query"].as_str().unwrap().contains("query Test"));

        let without_op = build_imdb_graphql_payload(
            "{ title(id: \"tt15239678\") { id } }",
            json!({}),
            None,
        );
        assert!(without_op.get("operationName").is_none());
        assert_eq!(without_op["variables"], json!({}));

        let blank_op = build_imdb_graphql_payload("{ a }", json!({}), Some("   "));
        assert!(blank_op.get("operationName").is_none());
    }

    #[test]
    fn staggered_mirror_skips_fallback_when_primary_wins_fast() {
        let primary_listener = TcpListener::bind("127.0.0.1:0").expect("bind primary");
        let primary_addr = primary_listener.local_addr().unwrap();
        let fallback_listener = TcpListener::bind("127.0.0.1:0").expect("bind fallback");
        let fallback_addr = fallback_listener.local_addr().unwrap();
        fallback_listener
            .set_nonblocking(true)
            .expect("nonblocking fallback");

        let primary_hits = Arc::new(AtomicUsize::new(0));
        let primary_hits_srv = Arc::clone(&primary_hits);
        let saw_client_header = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let saw_hdr_srv = Arc::clone(&saw_client_header);

        let srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = primary_listener.accept() {
                primary_hits_srv.fetch_add(1, Ordering::SeqCst);
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req_text = String::from_utf8_lossy(&buf[..n]).to_ascii_lowercase();
                if req_text.contains("x-imdb-client-name: imdb-web-next") {
                    saw_hdr_srv.store(true, Ordering::SeqCst);
                }
                let body = r#"{"data":{"title":{"id":"tt15239678"}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let primary_url = format!("http://{primary_addr}/");
        let fallback_url = format!("http://{fallback_addr}/");

        let result = crate::tokio_runtime()
            .block_on(post_imdb_graphql_to_mirrors(
                &primary_url,
                &fallback_url,
                "query Q { title { id } }",
                json!({}),
                Some("Q"),
                4,
                IMDB_GRAPHQL_STAGGER_MS,
            ))
            .expect("primary must succeed");
        let _ = srv.join();

        assert_eq!(result["data"]["title"]["id"], "tt15239678");
        assert_eq!(primary_hits.load(Ordering::SeqCst), 1);
        assert!(
            saw_client_header.load(Ordering::SeqCst),
            "must send mandatory x-imdb-client-name: imdb-web-next header"
        );
        // Fallback mirror must never have received a connection when primary won fast!
        assert!(
            fallback_listener.accept().is_err(),
            "staggered fallback must not be contacted when primary answers under 380ms"
        );
    }

    #[test]
    fn staggered_mirror_fails_over_immediately_on_primary_500() {
        let primary_listener = TcpListener::bind("127.0.0.1:0").expect("bind primary");
        let primary_addr = primary_listener.local_addr().unwrap();
        let fallback_listener = TcpListener::bind("127.0.0.1:0").expect("bind fallback");
        let fallback_addr = fallback_listener.local_addr().unwrap();

        let p_srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = primary_listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let resp = "HTTP/1.1 503 Service Unavailable\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let f_srv = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = fallback_listener.accept() {
                let mut buf = [0u8; 2048];
                let _ = stream.read(&mut buf);
                let body = r#"{"data":{"title":{"id":"tt0903747"}}}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
            }
        });

        let primary_url = format!("http://{primary_addr}/");
        let fallback_url = format!("http://{fallback_addr}/");

        let started = std::time::Instant::now();
        let result = crate::tokio_runtime()
            .block_on(post_imdb_graphql_to_mirrors(
                &primary_url,
                &fallback_url,
                "query Q { title { id } }",
                json!({}),
                Some("Q"),
                4,
                IMDB_GRAPHQL_STAGGER_MS,
            ))
            .expect("fallback must succeed after primary 503");
        let elapsed = started.elapsed();
        let _ = p_srv.join();
        let _ = f_srv.join();

        assert_eq!(result["data"]["title"]["id"], "tt0903747");
        assert!(
            elapsed < Duration::from_millis(350),
            "error failover should wake fallback immediately instead of sleeping 380ms (took {elapsed:?})"
        );
    }
}
