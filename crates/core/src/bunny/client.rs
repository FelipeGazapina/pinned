//! Async HTTP client for Bunny.net Edge Storage API.
//! Redirects are disabled so the `AccessKey` header can never be forwarded to another host.

use super::{encode_path_segments, normalize_prefix, normalize_remote_path, AccessKey, Region, Zone};
use serde::{Deserialize, Serialize};
use std::time::Duration;

const CONTROL_TIMEOUT: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);
const STREAM_TIMEOUT: Duration = Duration::from_secs(1800);
const MAX_ERROR_BODY: usize = 64 * 1024;
const MAX_LIST_BODY: usize = 16 * 1024 * 1024;
const DEFAULT_LIMIT: u32 = 100;
const MAX_LIMIT: u32 = 500;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ListEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub last_changed: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ListResult {
    pub zone: String,
    pub prefix: String,
    pub entries: Vec<ListEntry>,
    pub truncated: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct UploadResult {
    pub zone: String,
    pub path: String,
    pub size: u64,
    pub content_type: String,
    pub sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub public_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deleted_local: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct RawObject {
    #[serde(default)]
    object_name: String,
    #[serde(default)]
    is_directory: bool,
    #[serde(default)]
    length: u64,
    #[serde(default)]
    last_changed: String,
    #[serde(default)]
    content_type: Option<String>,
}

fn control_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(CONTROL_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Bunny Storage client error: {e}"))
}

fn stream_client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .timeout(STREAM_TIMEOUT)
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .map_err(|e| format!("Bunny Storage client error: {e}"))
}

async fn read_bounded(mut response: reqwest::Response, max: usize) -> Vec<u8> {
    let mut out = Vec::new();
    while let Ok(Some(chunk)) = response.chunk().await {
        let take = (max - out.len()).min(chunk.len());
        out.extend_from_slice(&chunk[..take]);
        if out.len() >= max {
            break;
        }
    }
    out
}

fn map_error(status: reqwest::StatusCode, body: &[u8], key: &AccessKey, region: Region, path: Option<&str>) -> String {
    let detail = String::from_utf8_lossy(body);
    let detail = key.scrub(detail.trim());
    let snippet: String = detail.chars().take(200).collect();
    let suffix = if snippet.is_empty() { String::new() } else { format!(": {snippet}") };
    match status.as_u16() {
        401 => "Bunny Storage refused the access key (401). Check the Storage Zone password under FTP & API Access.".into(),
        403 => format!("Bunny Storage refused this access key's permissions (403){suffix}"),
        404 => match path {
            Some(p) => format!("Object `{p}` was not found in Bunny Storage zone `{}` (404).", key.zone()),
            None => format!("Bunny Storage zone `{}` was not found in region `{}` (404).", key.zone(), region.code()),
        },
        300..=399 => format!("Bunny Storage answered with redirect {} (refused for security).", status.as_u16()),
        code => format!("Bunny Storage answered {code}{suffix}"),
    }
}

pub async fn verify(region: Region, key: &AccessKey) -> Result<(), String> {
    verify_at(&region.base_url(), region, key).await
}

pub(crate) async fn verify_at(base_url: &str, region: Region, key: &AccessKey) -> Result<(), String> {
    let url = format!("{}/{}/", base_url.trim_end_matches('/'), key.zone());
    let response = control_client()?
        .get(&url)
        .header("AccessKey", key.secret())
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Bunny Storage is unreachable: {}", key.scrub(&e.without_url().to_string())))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = read_bounded(response, MAX_ERROR_BODY).await;
    Err(map_error(status, &body, key, region, None))
}

pub async fn list(zone: &Zone, key: &AccessKey, prefix: &str, limit: u32) -> Result<ListResult, String> {
    list_at(&zone.region.base_url(), zone, key, prefix, limit).await
}

async fn list_raw_at(base_url: &str, zone: &Zone, key: &AccessKey, clean_prefix: &str) -> Result<Vec<RawObject>, String> {
    let url = format!("{}/{}/{}", base_url.trim_end_matches('/'), zone.id, encode_path_segments(clean_prefix));
    let response = control_client()?
        .get(&url)
        .header("AccessKey", key.secret())
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|e| format!("Bunny Storage is unreachable: {}", key.scrub(&e.without_url().to_string())))?;
    let status = response.status();
    if !status.is_success() {
        let body = read_bounded(response, MAX_ERROR_BODY).await;
        return Err(map_error(status, &body, key, zone.region, (!clean_prefix.is_empty()).then_some(clean_prefix)));
    }
    let mut body = Vec::new();
    let mut response = response;
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|e| format!("Bunny Storage listing failed: {}", key.scrub(&e.without_url().to_string())))?
    {
        if body.len().saturating_add(chunk.len()) > MAX_LIST_BODY {
            return Err(format!("Bunny Storage listing exceeded {} MB; narrow the prefix", MAX_LIST_BODY / (1024 * 1024)));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body)
        .map_err(|e| format!("Bunny Storage returned an unreadable listing: {}", key.scrub(&e.to_string())))
}

pub(crate) async fn list_at(base_url: &str, zone: &Zone, key: &AccessKey, prefix: &str, limit: u32) -> Result<ListResult, String> {
    let clean_prefix = normalize_prefix(prefix)?;
    let cap = if limit == 0 { DEFAULT_LIMIT } else { limit.min(MAX_LIMIT) } as usize;
    let raw = list_raw_at(base_url, zone, key, &clean_prefix).await?;
    let truncated = raw.len() > cap;
    let entries = raw
        .into_iter()
        .take(cap)
        .map(|obj| {
            let path = if obj.is_directory {
                format!("{clean_prefix}{}/", obj.object_name.trim_end_matches('/'))
            } else {
                format!("{clean_prefix}{}", obj.object_name)
            };
            let public_url = if obj.is_directory { None } else { zone.public_url(&path) };
            let content_type = obj.content_type.filter(|ct| !ct.trim().is_empty());
            ListEntry {
                name: obj.object_name,
                path,
                is_dir: obj.is_directory,
                size: obj.length,
                last_changed: obj.last_changed,
                content_type,
                public_url,
            }
        })
        .collect();
    Ok(ListResult { zone: zone.id.clone(), prefix: clean_prefix, entries, truncated })
}

pub async fn delete(zone: &Zone, key: &AccessKey, path: &str) -> Result<(), String> {
    delete_at(&zone.region.base_url(), zone, key, path).await
}

pub(crate) async fn delete_at(base_url: &str, zone: &Zone, key: &AccessKey, path: &str) -> Result<(), String> {
    let clean = normalize_remote_path(path, false)?;
    // Bunny deletes a directory recursively even without a trailing slash; inspect its parent listing first.
    let (parent_prefix, leaf) = match clean.rsplit_once('/') {
        Some((parent, name)) => (format!("{parent}/"), name),
        None => (String::new(), clean.as_str()),
    };
    let siblings = list_raw_at(base_url, zone, key, &parent_prefix).await?;
    match siblings.iter().find(|obj| obj.object_name.trim_end_matches('/') == leaf) {
        Some(entry) if entry.is_directory => {
            return Err(format!("cannot delete directory `{clean}`: bunny_delete only deletes a single file"));
        }
        Some(_) => {}
        None => return Err(map_error(reqwest::StatusCode::NOT_FOUND, b"", key, zone.region, Some(&clean))),
    }
    let url = format!("{}/{}/{}", base_url.trim_end_matches('/'), zone.id, encode_path_segments(&clean));
    let response = control_client()?
        .delete(&url)
        .header("AccessKey", key.secret())
        .send()
        .await
        .map_err(|e| format!("Bunny Storage is unreachable: {}", key.scrub(&e.without_url().to_string())))?;
    let status = response.status();
    if status.is_success() {
        return Ok(());
    }
    let body = read_bounded(response, MAX_ERROR_BODY).await;
    Err(map_error(status, &body, key, zone.region, Some(&clean)))
}

pub async fn upload_stream(
    zone: &Zone,
    key: &AccessKey,
    path: &str,
    content_type: &str,
    content_length: Option<u64>,
    checksum_sha256: Option<&str>,
    body: reqwest::Body,
) -> Result<UploadResult, String> {
    upload_stream_at(&zone.region.base_url(), zone, key, path, content_type, content_length, checksum_sha256, body).await
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn upload_stream_at(
    base_url: &str,
    zone: &Zone,
    key: &AccessKey,
    path: &str,
    content_type: &str,
    content_length: Option<u64>,
    checksum_sha256: Option<&str>,
    body: reqwest::Body,
) -> Result<UploadResult, String> {
    let clean = normalize_remote_path(path, false)?;
    let url = format!("{}/{}/{}", base_url.trim_end_matches('/'), zone.id, encode_path_segments(&clean));
    let mut req = stream_client()?
        .put(&url)
        .header("AccessKey", key.secret())
        .header("Content-Type", content_type);
    if let Some(len) = content_length {
        req = req.header("Content-Length", len.to_string());
    }
    if let Some(sha) = checksum_sha256.filter(|s| !s.is_empty()) {
        req = req.header("Checksum", sha.to_ascii_uppercase());
    }
    let response = req
        .body(body)
        .send()
        .await
        .map_err(|e| format!("Bunny Storage upload failed: {}", key.scrub(&e.without_url().to_string())))?;
    let status = response.status();
    if !status.is_success() {
        let body = read_bounded(response, MAX_ERROR_BODY).await;
        return Err(map_error(status, &body, key, zone.region, Some(&clean)));
    }
    Ok(UploadResult {
        zone: zone.id.clone(),
        path: clean.clone(),
        size: content_length.unwrap_or(0),
        content_type: content_type.to_owned(),
        sha256: checksum_sha256.unwrap_or_default().to_ascii_lowercase(),
        public_url: zone.public_url(&clean),
        deleted_local: None,
        warning: None,
    })
}

pub async fn download_stream(zone: &Zone, key: &AccessKey, path: &str) -> Result<(Option<u64>, Option<String>, reqwest::Response), String> {
    download_stream_at(&zone.region.base_url(), zone, key, path).await
}

pub(crate) async fn download_stream_at(base_url: &str, zone: &Zone, key: &AccessKey, path: &str) -> Result<(Option<u64>, Option<String>, reqwest::Response), String> {
    let clean = normalize_remote_path(path, false)?;
    let url = format!("{}/{}/{}", base_url.trim_end_matches('/'), zone.id, encode_path_segments(&clean));
    let response = stream_client()?
        .get(&url)
        .header("AccessKey", key.secret())
        .send()
        .await
        .map_err(|e| format!("Bunny Storage download failed: {}", key.scrub(&e.without_url().to_string())))?;
    let status = response.status();
    if !status.is_success() {
        let body = read_bounded(response, MAX_ERROR_BODY).await;
        return Err(map_error(status, &body, key, zone.region, Some(&clean)));
    }
    let content_length = response.content_length();
    let content_type = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .map(str::to_owned);
    Ok((content_length, content_type, response))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    async fn mock_server(
        handler: impl Fn(String, Vec<(String, String)>, Vec<u8>) -> (u16, Vec<(String, String)>, Vec<u8>) + Send + Sync + 'static,
    ) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handler = std::sync::Arc::new(handler);
        tokio::spawn(async move {
            while let Ok((mut sock, _)) = listener.accept().await {
                let handler = handler.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut tmp = [0u8; 4096];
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
                    let mut content_len = 0usize;
                    for line in lines {
                        if let Some((k, v)) = line.split_once(':') {
                            let kl = k.trim().to_ascii_lowercase();
                            let vt = v.trim().to_owned();
                            if kl == "content-length" {
                                content_len = vt.parse().unwrap_or(0);
                            }
                            headers.push((kl, vt));
                        }
                    }
                    let mut body = buf[header_end..].to_vec();
                    while body.len() < content_len {
                        let n = sock.read(&mut tmp).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        body.extend_from_slice(&tmp[..n]);
                    }
                    body.truncate(content_len);
                    let (status, resp_headers, resp_body) = handler(req_line, headers, body);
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

    fn test_zone() -> (Zone, AccessKey) {
        let key = AccessKey::parse("media-zone", "super-secret-key-9999").unwrap();
        let zone = Zone {
            id: "media-zone".into(),
            region: Region::Ny,
            pull_url: Some("https://cdn.example.com".into()),
            key_hint: key.hint(),
        };
        (zone, key)
    }

    #[tokio::test]
    async fn verify_list_upload_download_delete_and_redirect_refusal() {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (zone, key) = test_zone();
        let base = mock_server(|req_line, headers, body| {
            let auth = headers.iter().find(|(k, _)| k == "accesskey").map(|(_, v)| v.as_str()).unwrap_or("");
            if auth != "super-secret-key-9999" {
                return (401, vec![], b"Unauthorized".to_vec());
            }
            match req_line.as_str() {
                "GET /media-zone/ HTTP/1.1" => (
                    200,
                    vec![("Content-Type".into(), "application/json".into())],
                    br#"[{"ObjectName":"reels","IsDirectory":true,"Length":0,"LastChanged":"2026-01-01T00:00:00Z","ContentType":""},{"ObjectName":"a.mp4","IsDirectory":false,"Length":12,"LastChanged":"2026-01-02T00:00:00Z","ContentType":"video/mp4"}]"#.to_vec(),
                ),
                "GET /media-zone/reels/ HTTP/1.1" => (
                    200,
                    vec![("Content-Type".into(), "application/json".into())],
                    br#"[{"ObjectName":"ep 1.mp4","IsDirectory":false,"Length":11,"LastChanged":"2026-01-02T00:00:00Z","ContentType":"video/mp4"}]"#.to_vec(),
                ),
                "DELETE /media-zone/reels HTTP/1.1" => panic!("directory delete must never send DELETE"),
                "DELETE /media-zone/reels/EP%201.mp4 HTTP/1.1" => panic!("a name the folder does not list must never send DELETE"),
                "PUT /media-zone/reels/ep%201.mp4 HTTP/1.1" => {
                    let ct = headers.iter().find(|(k, _)| k == "content-type").map(|(_, v)| v.as_str()).unwrap_or("");
                    let chk = headers.iter().find(|(k, _)| k == "checksum").map(|(_, v)| v.as_str()).unwrap_or("");
                    assert_eq!(ct, "video/mp4");
                    assert_eq!(chk, "ABCDEF012345");
                    assert_eq!(body, b"video-bytes");
                    (201, vec![], b"{\"HttpCode\":201}".to_vec())
                }
                "GET /media-zone/reels/ep%201.mp4 HTTP/1.1" => (
                    200,
                    vec![("Content-Type".into(), "video/mp4".into())],
                    b"video-bytes".to_vec(),
                ),
                "DELETE /media-zone/reels/ep%201.mp4 HTTP/1.1" => (200, vec![], b"".to_vec()),
                "GET /media-zone/redir.txt HTTP/1.1" => (
                    302,
                    vec![("Location".into(), "https://evil.example/steal".into())],
                    b"".to_vec(),
                ),
                _ => (404, vec![], b"not found".to_vec()),
            }
        })
        .await;

        verify_at(&base, Region::Ny, &key).await.unwrap();
        let bad_key = AccessKey::parse("media-zone", "wrong-secret-0000").unwrap();
        let err = verify_at(&base, Region::Ny, &bad_key).await.unwrap_err();
        assert!(err.contains("401") && !err.contains("wrong-secret-0000"), "{err}");

        let listed = list_at(&base, &zone, &key, "", 1).await.unwrap();
        assert_eq!(listed.zone, "media-zone");
        assert!(listed.truncated);
        assert_eq!(listed.entries.len(), 1);
        assert!(listed.entries[0].is_dir);
        assert_eq!(listed.entries[0].path, "reels/");
        assert_eq!(listed.entries[0].public_url, None);

        let listed_all = list_at(&base, &zone, &key, "", 10).await.unwrap();
        assert!(!listed_all.truncated);
        assert_eq!(listed_all.entries[1].public_url.as_deref(), Some("https://cdn.example.com/a.mp4"));

        let uploaded = upload_stream_at(
            &base,
            &zone,
            &key,
            "reels/ep 1.mp4",
            "video/mp4",
            Some(11),
            Some("abcdef012345"),
            reqwest::Body::from(&b"video-bytes"[..]),
        )
        .await
        .unwrap();
        assert_eq!(uploaded.path, "reels/ep 1.mp4");
        assert_eq!(uploaded.sha256, "abcdef012345");
        assert_eq!(uploaded.public_url.as_deref(), Some("https://cdn.example.com/reels/ep%201.mp4"));

        let (len, ct, resp) = download_stream_at(&base, &zone, &key, "reels/ep 1.mp4").await.unwrap();
        assert_eq!(len, Some(11));
        assert_eq!(ct.as_deref(), Some("video/mp4"));
        assert_eq!(resp.bytes().await.unwrap().as_ref(), b"video-bytes");

        delete_at(&base, &zone, &key, "reels/ep 1.mp4").await.unwrap();
        assert!(delete_at(&base, &zone, &key, "").await.is_err());
        assert!(delete_at(&base, &zone, &key, "reels/").await.is_err());
        let dir_err = delete_at(&base, &zone, &key, "reels").await.unwrap_err();
        assert!(dir_err.contains("cannot delete directory"), "{dir_err}");
        let gone = delete_at(&base, &zone, &key, "reels/EP 1.mp4").await.unwrap_err();
        assert!(gone.contains("was not found"), "{gone}");

        let redir_err = download_stream_at(&base, &zone, &key, "redir.txt").await.unwrap_err();
        assert!(redir_err.contains("redirect") && !redir_err.contains("super-secret-key-9999"), "{redir_err}");
    }
}
