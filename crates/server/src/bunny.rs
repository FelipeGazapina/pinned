//! Streaming HTTP proxy for Bunny.net Edge Storage object transfers (`PUT` and `GET`
//! `/api/bunny/object`). Keeps Storage Zone access keys on the hub and streams object bodies
//! straight between machines and Bunny Edge Storage with O(1) memory.

use crate::db::MachineAuth;
use crate::http::Server;
use crate::hub::Hub;
use axum::body::Body;
use axum::extract::rejection::QueryRejection;
use axum::extract::{Query, State};
use axum::http::{header, HeaderMap, HeaderName, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::Json;
use futures_util::StreamExt;
use pinned_core::account::Failure;
use pinned_core::bunny::access::{Grant, Op};
use pinned_core::bunny::client::UploadResult;
use pinned_core::bunny::{encode_path_segments, AccessKey, Zone, MAX_OBJECT_BYTES, UNKNOWN_TAB};
use serde::Deserialize;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};
use uuid::Uuid;

pub const BUNNY_CONCURRENCY_PER_ACCOUNT: usize = 8;

const HEADER_BUNNY_SHA256: &str = "x-bunny-sha256";
const HEADER_BUNNY_ZONE: HeaderName = HeaderName::from_static("x-bunny-zone");
const HEADER_BUNNY_PATH: HeaderName = HeaderName::from_static("x-bunny-path");

/// Per-account cap on concurrent streaming Bunny Storage transfers.
pub struct Concurrency {
    limit: usize,
    accounts: Mutex<HashMap<Uuid, Arc<Semaphore>>>,
}

impl Default for Concurrency {
    fn default() -> Self {
        Self::new(BUNNY_CONCURRENCY_PER_ACCOUNT)
    }
}

impl Concurrency {
    pub fn new(limit: usize) -> Self {
        Self { limit, accounts: Mutex::default() }
    }

    pub fn try_acquire(&self, account: Uuid) -> Option<OwnedSemaphorePermit> {
        let sem = {
            let mut accounts = self.accounts.lock().unwrap();
            accounts.retain(|_, s| Arc::strong_count(s) > 1 || s.available_permits() < self.limit);
            accounts.entry(account).or_insert_with(|| Arc::new(Semaphore::new(self.limit))).clone()
        };
        sem.try_acquire_owned().ok()
    }
}

pub enum GrantError {
    Refused(String),
    Internal(String),
}

#[derive(Deserialize)]
pub struct ObjectQuery {
    pub tab: String,
    pub path: String,
    #[serde(default)]
    pub zone: Option<String>,
}

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

trait Backend: Send + Sync {
    fn authenticate<'a>(&'a self, token: &'a str) -> BoxFuture<'a, Result<Option<MachineAuth>, String>>;
    fn grant<'a>(&'a self, account: Uuid, machine: &'a str, dedicated: bool, tab: &'a str, op: Op<'a>) -> BoxFuture<'a, Result<(Grant, String, AccessKey), GrantError>>;
    #[allow(clippy::too_many_arguments)]
    fn upload<'a>(
        &'a self,
        zone: &'a Zone,
        key: &'a AccessKey,
        path: &'a str,
        content_type: &'a str,
        content_length: Option<u64>,
        checksum_sha256: Option<&'a str>,
        body: reqwest::Body,
    ) -> BoxFuture<'a, Result<UploadResult, String>>;
    fn download<'a>(&'a self, zone: &'a Zone, key: &'a AccessKey, path: &'a str) -> BoxFuture<'a, Result<(Option<u64>, Option<String>, reqwest::Response), String>>;
    fn concurrency(&self) -> &Concurrency;
    fn max_object_bytes(&self) -> u64 {
        MAX_OBJECT_BYTES
    }
}

struct HubBackend<'a>(&'a Hub);

impl<'a> Backend for HubBackend<'a> {
    fn authenticate<'b>(&'b self, token: &'b str) -> BoxFuture<'b, Result<Option<MachineAuth>, String>> {
        Box::pin(self.0.db.machine_by_token(token))
    }

    fn grant<'b>(&'b self, account: Uuid, machine: &'b str, dedicated: bool, tab: &'b str, op: Op<'b>) -> BoxFuture<'b, Result<(Grant, String, AccessKey), GrantError>> {
        Box::pin(async move {
            let acc = self.0.account(account).await.map_err(GrantError::Internal)?;
            self.0.bunny_grant(&acc, machine, dedicated, tab, op).await
        })
    }

    fn upload<'b>(
        &'b self,
        zone: &'b Zone,
        key: &'b AccessKey,
        path: &'b str,
        content_type: &'b str,
        content_length: Option<u64>,
        checksum_sha256: Option<&'b str>,
        body: reqwest::Body,
    ) -> BoxFuture<'b, Result<UploadResult, String>> {
        Box::pin(pinned_core::bunny::client::upload_stream(zone, key, path, content_type, content_length, checksum_sha256, body))
    }

    fn download<'b>(&'b self, zone: &'b Zone, key: &'b AccessKey, path: &'b str) -> BoxFuture<'b, Result<(Option<u64>, Option<String>, reqwest::Response), String>> {
        Box::pin(pinned_core::bunny::client::download_stream(zone, key, path))
    }

    fn concurrency(&self) -> &Concurrency {
        &self.0.bunny_concurrency
    }
}

pub async fn put_object(
    State(server): State<Arc<Server>>,
    query: Result<Query<ObjectQuery>, QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    put_object_with(&HubBackend(&server.hub), query, headers, body).await
}

pub async fn get_object(
    State(server): State<Arc<Server>>,
    query: Result<Query<ObjectQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    get_object_with(&HubBackend(&server.hub), query, headers).await
}

async fn put_object_with(
    backend: &dyn Backend,
    query: Result<Query<ObjectQuery>, QueryRejection>,
    headers: HeaderMap,
    body: Body,
) -> Response {
    let query = match parse_query(query) {
        Ok(q) => q,
        Err(resp) => return resp,
    };
    let auth = match authenticate(backend, &headers).await {
        Ok(auth) => auth,
        Err(resp) => return resp,
    };

    let content_type = headers
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("application/octet-stream");

    let max_bytes = backend.max_object_bytes();
    let content_length = match parse_content_length(&headers) {
        Ok(Some(len)) if len > max_bytes => {
            return json_error(StatusCode::PAYLOAD_TOO_LARGE, format!("object is {len} bytes, exceeding the {max_bytes}-byte limit"));
        }
        Ok(len) => len,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    let sha256 = match parse_sha256(&headers) {
        Ok(sha) => sha,
        Err(msg) => return json_error(StatusCode::BAD_REQUEST, msg),
    };

    let zone_opt = query.zone.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let machine_id = auth.machine_id.to_string();
    let (grant, effective_path, key) = match backend
        .grant(auth.account_id, &machine_id, auth.dedicated, &query.tab, Op::Upload { zone: zone_opt, remote_path: &query.path })
        .await
    {
        Ok(resolved) => resolved,
        Err(err) => return grant_error_response(err),
    };

    let Some(_permit) = backend.concurrency().try_acquire(auth.account_id) else {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "too many concurrent Bunny Storage transfers; try again shortly");
    };

    let counted = Arc::new(AtomicU64::new(0));
    let overflowed = Arc::new(AtomicBool::new(false));
    let counted_stream = counted.clone();
    let overflowed_stream = overflowed.clone();
    let mut seen: u64 = 0;
    let stream = body.into_data_stream().map(move |chunk| match chunk {
        Ok(bytes) => {
            seen = seen.saturating_add(bytes.len() as u64);
            counted_stream.store(seen, Ordering::Relaxed);
            if seen > max_bytes {
                overflowed_stream.store(true, Ordering::Relaxed);
                Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "object exceeds maximum size"))
            } else {
                Ok(bytes)
            }
        }
        Err(e) => Err(std::io::Error::other(e.to_string())),
    });

    let req_body = reqwest::Body::wrap_stream(stream);
    match backend
        .upload(&grant.active, &key, &effective_path, content_type, content_length, sha256.as_deref(), req_body)
        .await
    {
        Ok(mut result) => {
            result.size = counted.load(Ordering::Relaxed);
            (StatusCode::OK, Json(result)).into_response()
        }
        Err(err) => {
            if overflowed.load(Ordering::Relaxed) {
                json_error(StatusCode::PAYLOAD_TOO_LARGE, format!("object exceeds the {max_bytes}-byte limit"))
            } else {
                upstream_error(key.scrub(&err))
            }
        }
    }
}

async fn get_object_with(
    backend: &dyn Backend,
    query: Result<Query<ObjectQuery>, QueryRejection>,
    headers: HeaderMap,
) -> Response {
    let query = match parse_query(query) {
        Ok(q) => q,
        Err(resp) => return resp,
    };
    let auth = match authenticate(backend, &headers).await {
        Ok(auth) => auth,
        Err(resp) => return resp,
    };

    let zone_opt = query.zone.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let machine_id = auth.machine_id.to_string();
    let (grant, effective_path, key) = match backend
        .grant(auth.account_id, &machine_id, auth.dedicated, &query.tab, Op::Download { zone: zone_opt, remote_path: &query.path })
        .await
    {
        Ok(resolved) => resolved,
        Err(err) => return grant_error_response(err),
    };

    let Some(permit) = backend.concurrency().try_acquire(auth.account_id) else {
        return json_error(StatusCode::TOO_MANY_REQUESTS, "too many concurrent Bunny Storage transfers; try again shortly");
    };

    let (content_length, content_type, resp) = match backend.download(&grant.active, &key, &effective_path).await {
        Ok(streamed) => streamed,
        Err(err) => return upstream_error(key.scrub(&err)),
    };

    // Moving `permit` into the stream closure holds the per-account slot until the download completes or drops.
    let stream = resp.bytes_stream().map(move |chunk| {
        let _keep = &permit;
        chunk
    });

    let mut response = Response::new(Body::from_stream(stream));
    *response.status_mut() = StatusCode::OK;
    let resp_headers = response.headers_mut();
    let ct = content_type
        .as_deref()
        .and_then(|v| HeaderValue::from_str(v).ok())
        .unwrap_or_else(|| HeaderValue::from_static("application/octet-stream"));
    resp_headers.insert(header::CONTENT_TYPE, ct);
    if let Some(len) = content_length {
        resp_headers.insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    }
    if let Ok(zone_hdr) = HeaderValue::from_str(&grant.active.id) {
        resp_headers.insert(HEADER_BUNNY_ZONE, zone_hdr);
    }
    if let Ok(path_hdr) = HeaderValue::from_str(&encode_path_segments(&effective_path)) {
        resp_headers.insert(HEADER_BUNNY_PATH, path_hdr);
    }
    response
}

fn parse_query(query: Result<Query<ObjectQuery>, QueryRejection>) -> Result<ObjectQuery, Response> {
    let Query(query) = query.map_err(|e| json_error(StatusCode::BAD_REQUEST, format!("invalid query parameters: {}", e.body_text())))?;
    if query.tab.trim().is_empty() {
        return Err(json_error(StatusCode::BAD_REQUEST, "missing tab query parameter"));
    }
    if query.path.trim().is_empty() {
        return Err(json_error(StatusCode::BAD_REQUEST, "missing path query parameter"));
    }
    Ok(query)
}

async fn authenticate(backend: &dyn Backend, headers: &HeaderMap) -> Result<MachineAuth, Response> {
    let token = bearer(headers).ok_or_else(|| json_error(StatusCode::UNAUTHORIZED, "missing machine token"))?;
    let auth = match backend.authenticate(token).await {
        Ok(Some(auth)) => auth,
        Ok(None) => return Err(json_error(StatusCode::UNAUTHORIZED, "invalid machine token")),
        Err(err) => return Err(crate::http::internal_response(err)),
    };
    if auth.team {
        return Err(json_error(StatusCode::FORBIDDEN, "Bunny Storage is not available on team accounts"));
    }
    Ok(auth)
}

fn bearer(headers: &HeaderMap) -> Option<&str> {
    let value = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    let (scheme, token) = value.split_once(' ')?;
    scheme.eq_ignore_ascii_case("bearer").then(|| token.trim()).filter(|t| !t.is_empty())
}

fn parse_content_length(headers: &HeaderMap) -> Result<Option<u64>, String> {
    let Some(raw) = headers.get(header::CONTENT_LENGTH) else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| "invalid Content-Length header".to_owned())?.trim();
    text.parse::<u64>().map(Some).map_err(|_| "invalid Content-Length header".to_owned())
}

fn parse_sha256(headers: &HeaderMap) -> Result<Option<String>, String> {
    let Some(raw) = headers.get(HEADER_BUNNY_SHA256) else {
        return Ok(None);
    };
    let text = raw.to_str().map_err(|_| "invalid X-Bunny-Sha256 header".to_owned())?.trim();
    if text.is_empty() {
        return Ok(None);
    }
    if text.len() != 64 || !text.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err("X-Bunny-Sha256 must be 64 hexadecimal characters".into());
    }
    Ok(Some(text.to_ascii_lowercase()))
}

fn grant_error_response(err: GrantError) -> Response {
    match err {
        GrantError::Internal(e) => crate::http::internal_response(e),
        GrantError::Refused(msg) if msg == UNKNOWN_TAB => json_error(StatusCode::NOT_FOUND, msg),
        GrantError::Refused(msg) => json_error(StatusCode::FORBIDDEN, msg),
    }
}

fn upstream_error(msg: String) -> Response {
    let status = if msg.contains("(404)") { StatusCode::NOT_FOUND } else { StatusCode::BAD_GATEWAY };
    json_error(status, msg)
}

fn json_error(status: StatusCode, msg: impl Into<String>) -> Response {
    (status, Json(Failure { error: msg.into() })).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::extract::DefaultBodyLimit;
    use axum::handler::Handler;
    use axum::routing::{get, put};
    use axum::Router;
    use pinned_core::bunny::AccessMode;
    use pinned_core::connectors::{Connector, Connectors, FileStorage};
    use pinned_core::wire::TabView;
    use serde_json::{json, Value};
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    const SECRET_KEY: &str = "bunny-secret-key-99887766";

    struct TestBackend {
        tokens: HashMap<String, MachineAuth>,
        connectors: Arc<Connectors>,
        tabs: Vec<(String, TabView)>,
        upstream_base: String,
        concurrency: Concurrency,
        max_bytes: u64,
    }

    impl Backend for TestBackend {
        fn authenticate<'a>(&'a self, token: &'a str) -> BoxFuture<'a, Result<Option<MachineAuth>, String>> {
            let found = self.tokens.get(token).cloned();
            Box::pin(async move { Ok(found) })
        }

        fn grant<'a>(&'a self, _account: Uuid, machine: &'a str, _dedicated: bool, tab: &'a str, op: Op<'a>) -> BoxFuture<'a, Result<(Grant, String, AccessKey), GrantError>> {
            let find = |on: &str, id: &str| self.tabs.iter().find(|(m, t)| m == on && t.id == id).map(|(_, t)| t.clone());
            let res = self.connectors.bunny_grant(machine, tab, &find, op).map_err(GrantError::Refused);
            Box::pin(async move { res })
        }

        fn upload<'a>(
            &'a self,
            zone: &'a Zone,
            key: &'a AccessKey,
            path: &'a str,
            content_type: &'a str,
            content_length: Option<u64>,
            checksum_sha256: Option<&'a str>,
            body: reqwest::Body,
        ) -> BoxFuture<'a, Result<UploadResult, String>> {
            let url = format!("{}/{}/{}", self.upstream_base.trim_end_matches('/'), zone.id, encode_path_segments(path));
            let ct = content_type.to_owned();
            let sha = checksum_sha256.map(str::to_owned);
            let zone = zone.clone();
            let path = path.to_owned();
            Box::pin(async move {
                let mut req = reqwest::Client::new()
                    .put(&url)
                    .header("AccessKey", SECRET_KEY)
                    .header("Content-Type", &ct);
                if let Some(len) = content_length {
                    req = req.header("Content-Length", len.to_string());
                }
                if let Some(ref s) = sha {
                    req = req.header("Checksum", s.to_ascii_uppercase());
                }
                let resp = req
                    .body(body)
                    .send()
                    .await
                    .map_err(|e| format!("Bunny Storage upload failed: {}", key.scrub(&e.to_string())))?;
                let status = resp.status();
                if !status.is_success() {
                    let text = resp.text().await.unwrap_or_default();
                    return Err(format!("Bunny Storage answered {}: {}", status.as_u16(), text));
                }
                Ok(UploadResult {
                    zone: zone.id.clone(),
                    path: path.clone(),
                    size: content_length.unwrap_or(0),
                    content_type: ct,
                    sha256: sha.unwrap_or_default(),
                    public_url: zone.public_url(&path),
                    deleted_local: None,
                    warning: None,
                })
            })
        }

        fn download<'a>(&'a self, zone: &'a Zone, key: &'a AccessKey, path: &'a str) -> BoxFuture<'a, Result<(Option<u64>, Option<String>, reqwest::Response), String>> {
            let url = format!("{}/{}/{}", self.upstream_base.trim_end_matches('/'), zone.id, encode_path_segments(path));
            Box::pin(async move {
                let resp = reqwest::Client::new()
                    .get(&url)
                    .header("AccessKey", SECRET_KEY)
                    .send()
                    .await
                    .map_err(|e| format!("Bunny Storage download failed: {}", key.scrub(&e.to_string())))?;
                let status = resp.status();
                if !status.is_success() {
                    let text = resp.text().await.unwrap_or_default();
                    return Err(format!("Bunny Storage answered ({}): {}", status.as_u16(), text));
                }
                let len = resp.content_length();
                let ct = resp.headers().get(reqwest::header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).map(str::to_owned);
                Ok((len, ct, resp))
            })
        }

        fn concurrency(&self) -> &Concurrency {
            &self.concurrency
        }

        fn max_object_bytes(&self) -> u64 {
            self.max_bytes
        }
    }

    async fn spawn_proxy(backend: Arc<TestBackend>) -> SocketAddr {
        async fn put_h(State(b): State<Arc<TestBackend>>, q: Result<Query<ObjectQuery>, QueryRejection>, h: HeaderMap, body: Body) -> Response {
            put_object_with(&*b, q, h, body).await
        }
        async fn get_h(State(b): State<Arc<TestBackend>>, q: Result<Query<ObjectQuery>, QueryRejection>, h: HeaderMap) -> Response {
            get_object_with(&*b, q, h).await
        }
        let app = Router::new()
            .route("/api/bunny/object", put(put_h.layer(DefaultBodyLimit::disable())))
            .route("/api/bunny/object", get(get_h))
            .with_state(backend);
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        addr
    }

    async fn spawn_mock_bunny(
        handler: impl Fn(String, Vec<(String, String)>, Vec<u8>) -> BoxFuture<'static, (u16, Vec<(String, String)>, Vec<u8>)> + Send + Sync + 'static,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 8192];
                    let header_end = loop {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            return;
                        }
                        buf.extend_from_slice(&tmp[..n]);
                        if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                            break pos + 4;
                        }
                    };
                    let head = String::from_utf8_lossy(&buf[..header_end]).into_owned();
                    let mut lines = head.lines();
                    let req_line = lines.next().unwrap_or_default().to_owned();
                    let mut headers = Vec::new();
                    let mut content_len: Option<usize> = None;
                    let mut chunked = false;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            let kl = k.trim().to_ascii_lowercase();
                            let vt = v.trim().to_owned();
                            if kl == "content-length" {
                                content_len = vt.parse().ok();
                            }
                            if kl == "transfer-encoding" && vt.to_ascii_lowercase().contains("chunked") {
                                chunked = true;
                            }
                            headers.push((kl, vt));
                        }
                    }
                    let mut body = buf[header_end..].to_vec();
                    if let Some(len) = content_len {
                        while body.len() < len {
                            let n = sock.read(&mut tmp).await.unwrap_or(0);
                            if n == 0 {
                                break;
                            }
                            body.extend_from_slice(&tmp[..n]);
                        }
                        body.truncate(len);
                    } else if chunked {
                        let mut decoded = Vec::new();
                        let mut raw = body;
                        loop {
                            while !raw.windows(2).any(|w| w == b"\r\n") {
                                let n = sock.read(&mut tmp).await.unwrap_or(0);
                                if n == 0 {
                                    break;
                                }
                                raw.extend_from_slice(&tmp[..n]);
                            }
                            let Some(crlf) = raw.windows(2).position(|w| w == b"\r\n") else { break };
                            let size_str = String::from_utf8_lossy(&raw[..crlf]);
                            let size = usize::from_str_radix(size_str.trim(), 16).unwrap_or(0);
                            raw.drain(..crlf + 2);
                            if size == 0 {
                                break;
                            }
                            while raw.len() < size + 2 {
                                let n = sock.read(&mut tmp).await.unwrap_or(0);
                                if n == 0 {
                                    break;
                                }
                                raw.extend_from_slice(&tmp[..n]);
                            }
                            if raw.len() < size {
                                break;
                            }
                            decoded.extend_from_slice(&raw[..size]);
                            let drain = (size + 2).min(raw.len());
                            raw.drain(..drain);
                        }
                        body = decoded;
                    }
                    let (status, resp_headers, resp_body) = handler(req_line, headers, body).await;
                    let mut resp = format!("HTTP/1.1 {status} OK\r\nContent-Length: {}\r\nConnection: close\r\n", resp_body.len());
                    for (k, v) in resp_headers {
                        resp.push_str(&format!("{k}: {v}\r\n"));
                    }
                    resp.push_str("\r\n");
                    let _ = sock.write_all(resp.as_bytes()).await;
                    let _ = sock.write_all(&resp_body).await;
                });
            }
        });
        format!("http://{addr}")
    }

    fn tab(id: &str, connector: Option<&str>) -> TabView {
        serde_json::from_value(json!({
            "id": id,
            "cwd": "/w/site",
            "bypass": false,
            "running": true,
            "status": null,
            "title": null,
            "message": null,
            "resume_at": null,
            "connector": connector,
            "opened": 1
        }))
        .unwrap()
    }

    fn setup_connectors(dir: &std::path::Path) -> (Arc<Connectors>, String, String) {
        let storage = FileStorage::new(dir.to_path_buf());
        let key = AccessKey::parse("media-zone", SECRET_KEY).unwrap();
        key.keep(&storage).unwrap();
        std::fs::write(
            dir.join("connectors.json"),
            serde_json::to_vec(&json!({
                "bunny": [{
                    "id": "media-zone",
                    "region": "ny",
                    "pull_url": "https://cdn.example.com",
                    "key_hint": key.hint()
                }],
                "connectors": []
            }))
            .unwrap(),
        )
        .unwrap();
        let connectors = Arc::new(Connectors::new(storage, "pinned".into()));
        let wf_default: Connector = serde_json::from_value(json!({
            "name": "Reels",
            "enabled": false,
            "trigger": { "kind": "manual" },
            "folder": "/w/site",
            "model": "",
            "effort": "medium",
            "permissionMode": "acceptEdits",
            "worktree": false,
            "instructions": "Make reels."
        }))
        .unwrap();
        let wf_default_id = connectors.save_connector(wf_default).unwrap().id;

        let wf_ro: Connector = serde_json::from_value(json!({
            "name": "Reader",
            "enabled": false,
            "trigger": { "kind": "manual" },
            "folder": "/w/site",
            "model": "",
            "effort": "medium",
            "permissionMode": "acceptEdits",
            "worktree": false,
            "instructions": "Read only.",
            "graph": {
                "nodes": [
                    { "id": "t", "name": "Trigger", "position": [0, 0], "type": "trigger", "watch": { "kind": "manual" } },
                    { "id": "b", "name": "Bunny", "position": [1, 0], "type": "bunny-storage", "zone": "media-zone", "prefix": "public/", "mode": AccessMode::ReadOnly },
                    { "id": "s", "name": "Session", "position": [2, 0], "type": "session" }
                ],
                "edges": [
                    { "from": "t", "port": "out", "to": "b" },
                    { "from": "b", "port": "out", "to": "s" }
                ]
            }
        }))
        .unwrap();
        let wf_ro_id = connectors.save_connector(wf_ro).unwrap().id;
        (connectors, wf_default_id, wf_ro_id)
    }

    #[tokio::test]
    async fn streaming_upload_download_auth_jailing_limits_and_scrubbing() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let (connectors, wf_default_id, wf_ro_id) = setup_connectors(dir.path());
        let account_id = Uuid::new_v4();
        let machine_id = Uuid::new_v4();
        let team_account_id = Uuid::new_v4();
        let team_machine_id = Uuid::new_v4();

        let uploaded_log: Arc<Mutex<Vec<(String, String, String, usize)>>> = Arc::default();
        let uploaded_log_srv = uploaded_log.clone();
        let upstream_base = spawn_mock_bunny(move |req_line, headers, body| {
            let uploaded_log_srv = uploaded_log_srv.clone();
            Box::pin(async move {
                let auth = headers.iter().find(|(k, _)| k == "accesskey").map(|(_, v)| v.as_str()).unwrap_or("");
                assert_eq!(auth, SECRET_KEY);
                if req_line.starts_with("PUT /media-zone/leak.bin ") {
                    return (500, vec![], format!("upstream failed for key {SECRET_KEY}").into_bytes());
                }
                if req_line.starts_with("PUT /media-zone/") {
                    let ct = headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.clone()).unwrap_or_default();
                    let chk = headers.iter().find(|(k, _)| k == "checksum").map(|(_, v)| v.clone()).unwrap_or_default();
                    uploaded_log_srv.lock().unwrap().push((req_line, ct, chk, body.len()));
                    return (201, vec![], b"{\"HttpCode\":201}".to_vec());
                }
                if req_line == "GET /media-zone/reels/clip.mp4 HTTP/1.1" {
                    return (
                        200,
                        vec![("Content-Type".into(), "video/mp4".into())],
                        b"streamed-video-payload".to_vec(),
                    );
                }
                (404, vec![], b"not found".to_vec())
            })
        })
        .await;

        let mut tokens = HashMap::new();
        tokens.insert("good-token".into(), MachineAuth { machine_id, account_id, team: false, dedicated: false });
        tokens.insert("team-token".into(), MachineAuth { machine_id: team_machine_id, account_id: team_account_id, team: true, dedicated: true });
        let m_str = machine_id.to_string();
        let backend = Arc::new(TestBackend {
            tokens,
            connectors,
            tabs: vec![
                (m_str.clone(), tab("interactive", None)),
                (m_str.clone(), tab("wf-default-tab", Some(&wf_default_id))),
                (m_str, tab("wf-ro-tab", Some(&wf_ro_id))),
            ],
            upstream_base,
            concurrency: Concurrency::new(4),
            max_bytes: 4 * 1024 * 1024,
        });
        let addr = spawn_proxy(backend).await;
        let client = reqwest::Client::new();
        let sha = "a".repeat(64);

        let unauth = client
            .get(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .send()
            .await
            .unwrap();
        assert_eq!(unauth.status(), 401);

        let bad_tok = client
            .get(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .bearer_auth("wrong-token")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_tok.status(), 401);

        let team_resp = client
            .get(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .bearer_auth("team-token")
            .send()
            .await
            .unwrap();
        assert_eq!(team_resp.status(), 403);

        let unknown_tab = client
            .get(format!("http://{addr}/api/bunny/object?tab=missing&path=reels/clip.mp4"))
            .bearer_auth("good-token")
            .send()
            .await
            .unwrap();
        assert_eq!(unknown_tab.status(), 404);

        let bad_sha = client
            .put(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .bearer_auth("good-token")
            .header("X-Bunny-Sha256", "not-hex")
            .body("hi")
            .send()
            .await
            .unwrap();
        assert_eq!(bad_sha.status(), 400);

        let big_payload = vec![b'x'; 2 * 1024 * 1024 + 1024];
        let put_ok = client
            .put(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .bearer_auth("good-token")
            .header("Content-Type", "video/mp4")
            .header("X-Bunny-Sha256", &sha)
            .body(big_payload.clone())
            .send()
            .await
            .unwrap();
        assert_eq!(put_ok.status(), 200);
        let parsed: UploadResult = put_ok.json().await.unwrap();
        assert_eq!(parsed.zone, "media-zone");
        assert_eq!(parsed.path, "reels/clip.mp4");
        assert_eq!(parsed.size, big_payload.len() as u64);
        assert_eq!(parsed.content_type, "video/mp4");
        assert_eq!(parsed.sha256, sha);
        assert_eq!(parsed.public_url.as_deref(), Some("https://cdn.example.com/reels/clip.mp4"));

        let jailed = client
            .put(format!("http://{addr}/api/bunny/object?tab=wf-default-tab&path=ep01.mp4"))
            .bearer_auth("good-token")
            .header("Content-Type", "video/mp4")
            .body("clip")
            .send()
            .await
            .unwrap();
        assert_eq!(jailed.status(), 200);
        let jailed_res: UploadResult = jailed.json().await.unwrap();
        assert_eq!(jailed_res.path, format!("workflows/{wf_default_id}/ep01.mp4"));

        {
            let log = uploaded_log.lock().unwrap();
            assert_eq!(log[0].0, "PUT /media-zone/reels/clip.mp4 HTTP/1.1");
            assert_eq!(log[0].1, "video/mp4");
            assert_eq!(log[0].2, "A".repeat(64));
            assert_eq!(log[0].3, big_payload.len());
            assert_eq!(log[1].0, format!("PUT /media-zone/workflows/{wf_default_id}/ep01.mp4 HTTP/1.1"));
        }

        let ro_put = client
            .put(format!("http://{addr}/api/bunny/object?tab=wf-ro-tab&path=file.txt"))
            .bearer_auth("good-token")
            .body("nope")
            .send()
            .await
            .unwrap();
        assert_eq!(ro_put.status(), 403);

        let too_large = client
            .put(format!("http://{addr}/api/bunny/object?tab=interactive&path=huge.bin"))
            .bearer_auth("good-token")
            .body(vec![0u8; 4 * 1024 * 1024 + 1])
            .send()
            .await
            .unwrap();
        assert_eq!(too_large.status(), 413);

        let chunk_stream = futures_util::stream::iter(vec![
            Ok::<axum::body::Bytes, std::io::Error>(axum::body::Bytes::from(vec![b'z'; 3 * 1024 * 1024])),
            Ok(axum::body::Bytes::from(vec![b'z'; 2 * 1024 * 1024])),
        ]);
        let chunked_too_large = client
            .put(format!("http://{addr}/api/bunny/object?tab=interactive&path=chunked.bin"))
            .bearer_auth("good-token")
            .body(reqwest::Body::wrap_stream(chunk_stream))
            .send()
            .await
            .unwrap();
        assert_eq!(chunked_too_large.status(), 413);

        let leaked = client
            .put(format!("http://{addr}/api/bunny/object?tab=interactive&path=leak.bin"))
            .bearer_auth("good-token")
            .body("boom")
            .send()
            .await
            .unwrap();
        assert_eq!(leaked.status(), 502);
        let leaked_json: Value = leaked.json().await.unwrap();
        let err_msg = leaked_json["error"].as_str().unwrap();
        assert!(!err_msg.contains(SECRET_KEY), "key leaked: {err_msg}");
        assert!(err_msg.contains("[hidden]"), "expected scrubbed token: {err_msg}");

        let get_ok = client
            .get(format!("http://{addr}/api/bunny/object?tab=interactive&path=reels/clip.mp4"))
            .bearer_auth("good-token")
            .send()
            .await
            .unwrap();
        assert_eq!(get_ok.status(), 200);
        assert_eq!(get_ok.headers().get("content-type").unwrap().to_str().unwrap(), "video/mp4");
        assert_eq!(get_ok.headers().get("x-bunny-zone").unwrap().to_str().unwrap(), "media-zone");
        assert_eq!(get_ok.headers().get("x-bunny-path").unwrap().to_str().unwrap(), "reels/clip.mp4");
        assert_eq!(get_ok.bytes().await.unwrap().as_ref(), b"streamed-video-payload");
    }

    #[tokio::test]
    async fn concurrency_limit_returns_429_while_streams_are_active_and_releases_on_completion() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let dir = tempfile::tempdir().unwrap();
        let (connectors, _, _) = setup_connectors(dir.path());
        let account_id = Uuid::new_v4();
        let machine_id = Uuid::new_v4();
        let release = Arc::new(tokio::sync::Notify::new());
        let started = Arc::new(tokio::sync::Notify::new());

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mock_addr = listener.local_addr().unwrap();
        let release_srv = release.clone();
        let started_srv = started.clone();
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let release_srv = release_srv.clone();
                let started_srv = started_srv.clone();
                tokio::spawn(async move {
                    let mut tmp = [0u8; 4096];
                    let _ = sock.read(&mut tmp).await;
                    let _ = sock
                        .write_all(b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: 10\r\nConnection: close\r\n\r\nhello")
                        .await;
                    let _ = sock.flush().await;
                    started_srv.notify_one();
                    release_srv.notified().await;
                    let _ = sock.write_all(b"world").await;
                });
            }
        });

        let mut tokens = HashMap::new();
        tokens.insert("tok".into(), MachineAuth { machine_id, account_id, team: false, dedicated: false });
        let backend = Arc::new(TestBackend {
            tokens,
            connectors,
            tabs: vec![(machine_id.to_string(), tab("t1", None))],
            upstream_base: format!("http://{mock_addr}"),
            concurrency: Concurrency::new(1),
            max_bytes: MAX_OBJECT_BYTES,
        });
        let addr = spawn_proxy(backend).await;
        let client = reqwest::Client::new();

        let first = client
            .get(format!("http://{addr}/api/bunny/object?tab=t1&path=slow.bin"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(first.status(), 200);
        started.notified().await;

        let second = client
            .get(format!("http://{addr}/api/bunny/object?tab=t1&path=slow.bin"))
            .bearer_auth("tok")
            .send()
            .await
            .unwrap();
        assert_eq!(second.status(), 429);

        release.notify_waiters();
        assert_eq!(first.bytes().await.unwrap().as_ref(), b"helloworld");

        // Permit drops right after stream finishes; poll briefly for server task cleanup.
        let mut third_status = StatusCode::TOO_MANY_REQUESTS;
        for _ in 0..20 {
            let resp = client
                .get(format!("http://{addr}/api/bunny/object?tab=t1&path=slow.bin"))
                .bearer_auth("tok")
                .send()
                .await
                .unwrap();
            third_status = resp.status();
            if third_status == StatusCode::OK {
                release.notify_waiters();
                let _ = resp.bytes().await;
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(third_status, StatusCode::OK);
    }
}
