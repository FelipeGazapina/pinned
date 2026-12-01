//! A box's `HubCall::McpProxy`: one JSON-RPC message sent to the account's HTTP MCP server with the
//! headers the hub keeps, so the key never reaches the box. Nothing a server says, and none of
//! the headers, goes into an error: a server could echo the key.

use crate::http::reserved_ip;
use pinned_core::mcp::{Load, ProxyAnswer, Reach, PROXY_SESSION_GONE};
use reqwest::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, CONTENT_TYPE};
use reqwest::{redirect, Client, Method, Response};
use serde_json::Value;
use std::net::{IpAddr, SocketAddr};
use std::time::Duration;
use url::{Host, Url};

const TIMEOUT: Duration = Duration::from_secs(50);
const MAX_BODY: usize = 4 << 20;
const SESSION: &str = "mcp-session-id";
const PROTOCOL: &str = "mcp-protocol-version";

/// The hosts a request may reach. The hub reaches public addresses only; the tests' fake servers
/// sit on loopback, so only they may reach it.
#[derive(Clone, Copy)]
pub enum Hosts {
    Public,
    #[cfg(test)]
    Loopback,
}

/// Sends `message` to the HTTP server `server` of `loads`, which must keep a secret, or ends its
/// `session` when `end`.
pub async fn answer(loads: Vec<Load>, server: &str, session: Option<String>, protocol: Option<String>, message: Value, end: bool, hosts: Hosts) -> Result<ProxyAnswer, String> {
    let (name, url, secrets) = loads
        .into_iter()
        .find_map(|load| match load.server.transport {
            Reach::Http { url, .. } if load.id == server && !load.secrets.is_empty() => Some((load.server.name, url, load.secrets.headers)),
            _ => None,
        })
        .ok_or_else(|| format!("the account has no HTTP MCP server {server} to reach through the hub"))?;
    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("application/json, text/event-stream"));
    for (header, value) in &secrets {
        let invalid = || format!("the MCP server {name} has a header that is not valid");
        let mut value = HeaderValue::from_str(value).map_err(|_| invalid())?;
        value.set_sensitive(true);
        headers.insert(HeaderName::from_bytes(header.as_bytes()).map_err(|_| invalid())?, value);
    }
    let sent_session = session.clone();
    for (header, value) in [(SESSION, session), (PROTOCOL, protocol)] {
        if let Some(value) = value {
            headers.insert(HeaderName::from_static(header), HeaderValue::from_str(&value).map_err(|_| format!("the MCP server {name} was sent a header that is not valid"))?);
        }
    }
    if end {
        if sent_session.is_some() {
            let client = http_client(&url, &name, hosts).await?;
            let _ = client.delete(&url).headers(headers).send().await;
        }
        return Ok(ProxyAnswer { session: None, messages: vec![] });
    }
    let client = http_client(&url, &name, hosts).await?;
    let sent = client.request(Method::POST, &url).headers(headers).body(message.to_string()).send().await.map_err(|error| {
        if error.is_timeout() { timed_out(&name) } else { format!("the MCP server {name} could not be reached") }
    })?;
    let status = sent.status();
    if status.is_redirection() {
        return Err(format!("the MCP server {name} redirected; pinned does not follow it with the key"));
    }
    if status.as_u16() == 404 && sent_session.is_some() {
        return Err(PROXY_SESSION_GONE.into());
    }
    if !status.is_success() {
        return Err(format!("the MCP server {name} answered {}", status.as_u16()));
    }
    let session = sent.headers().get(SESSION).and_then(|value| value.to_str().ok()).map(str::to_owned).or(sent_session);
    if matches!(status.as_u16(), 202 | 204) {
        return Ok(ProxyAnswer { session, messages: vec![] });
    }
    let kind = sent.headers().get(CONTENT_TYPE).and_then(|value| value.to_str().ok()).unwrap_or_default().to_ascii_lowercase();
    let messages = if kind.starts_with("text/event-stream") {
        read_events(sent, &name, request_ids(&message)).await?
    } else if kind.starts_with("application/json") {
        let body = read_body(sent, &name).await?;
        messages_of(serde_json::from_slice(&body).map_err(|_| format!("the MCP server {name} answered what is not JSON"))?)
    } else {
        return Err(format!("the MCP server {name} answered a kind of content pinned does not read"));
    };
    Ok(ProxyAnswer { session, messages })
}

/// A client for `url` that reaches only the addresses `public_addrs` checked, so DNS cannot send the
/// connection somewhere else after the check.
async fn http_client(url: &str, name: &str, hosts: Hosts) -> Result<Client, String> {
    let mut builder = Client::builder().redirect(redirect::Policy::none()).timeout(TIMEOUT);
    match hosts {
        Hosts::Public => {
            let (host, addrs) = public_addrs(url, name).await?;
            builder = builder.resolve_to_addrs(&host, &addrs);
        }
        #[cfg(test)]
        Hosts::Loopback => {}
    }
    builder.build().map_err(|_| "could not start an HTTP client".to_owned())
}

/// The host and addresses of `url`, when every address its host has is public. A name for this
/// machine or a private network is refused without a lookup.
async fn public_addrs(url: &str, name: &str) -> Result<(String, Vec<SocketAddr>), String> {
    let unreachable = || format!("the MCP server {name} could not be reached");
    let refused = || format!("the MCP server {name} is on a private address; the hub reaches only public ones");
    let url = Url::parse(url).map_err(|_| unreachable())?;
    let port = url.port_or_known_default().ok_or_else(unreachable)?;
    let (host, addrs) = match url.host().ok_or_else(unreachable)? {
        Host::Ipv4(ip) => (ip.to_string(), vec![SocketAddr::new(IpAddr::V4(ip), port)]),
        Host::Ipv6(ip) => (ip.to_string(), vec![SocketAddr::new(IpAddr::V6(ip), port)]),
        Host::Domain(domain) => {
            if domain == "localhost" || domain.ends_with(".internal") || domain.ends_with(".local") {
                return Err(refused());
            }
            let addrs: Vec<SocketAddr> = tokio::net::lookup_host((domain, port)).await.map_err(|_| unreachable())?.collect();
            (domain.to_owned(), addrs)
        }
    };
    if addrs.is_empty() {
        return Err(unreachable());
    }
    if addrs.iter().any(|addr| reserved_ip(addr.ip())) {
        return Err(refused());
    }
    Ok((host, addrs))
}

fn timed_out(name: &str) -> String {
    format!("the MCP server {name} did not answer in {} seconds", TIMEOUT.as_secs())
}

async fn chunk(response: &mut Response, name: &str) -> Result<Option<Vec<u8>>, String> {
    response.chunk().await.map(|chunk| chunk.map(|bytes| bytes.to_vec())).map_err(|error| if error.is_timeout() { timed_out(name) } else { format!("the MCP server {name} broke off its answer") })
}

fn too_long(name: &str) -> String {
    format!("the MCP server {name} answered more than 4 MiB")
}

async fn read_body(mut response: Response, name: &str) -> Result<Vec<u8>, String> {
    let mut body = Vec::new();
    while let Some(part) = chunk(&mut response, name).await? {
        body.extend_from_slice(&part);
        if body.len() > MAX_BODY {
            return Err(too_long(name));
        }
    }
    Ok(body)
}

/// The events of a stream, until each of `pending` has its response or the stream ends.
async fn read_events(mut response: Response, name: &str, mut pending: Vec<Value>) -> Result<Vec<Value>, String> {
    let waits = !pending.is_empty();
    let mut events = Events::default();
    let mut messages = Vec::new();
    let mut read = 0;
    while let Some(part) = chunk(&mut response, name).await? {
        read += part.len();
        if read > MAX_BODY {
            return Err(too_long(name));
        }
        for message in events.push(&part).into_iter().flat_map(messages_of) {
            if let Some(id) = response_id(&message) {
                pending.retain(|waiting| waiting != id);
            }
            messages.push(message);
            if waits && pending.is_empty() {
                return Ok(messages);
            }
        }
    }
    messages.extend(events.finish().into_iter().flat_map(messages_of));
    Ok(messages)
}

/// Server-sent events as they arrive: the `data:` lines of an event, joined with a newline and
/// parsed as JSON once its blank line comes. An event that is not JSON is skipped.
#[derive(Default)]
struct Events {
    partial: Vec<u8>,
    data: Vec<String>,
}

impl Events {
    fn push(&mut self, part: &[u8]) -> Vec<Value> {
        self.partial.extend_from_slice(part);
        let mut done = Vec::new();
        while let Some(end) = self.partial.iter().position(|byte| *byte == b'\n') {
            let line: Vec<u8> = self.partial.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line);
            let line = line.trim_end_matches(['\r', '\n']);
            if line.is_empty() {
                done.extend(self.event());
            } else if let Some(data) = line.strip_prefix("data:") {
                self.data.push(data.strip_prefix(' ').unwrap_or(data).to_owned());
            }
        }
        done
    }

    fn event(&mut self) -> Option<Value> {
        let data = self.data.drain(..).collect::<Vec<_>>().join("\n");
        serde_json::from_str(&data).ok()
    }

    fn finish(mut self) -> Option<Value> {
        self.event()
    }
}

/// A batch's messages, or the one message.
fn messages_of(value: Value) -> Vec<Value> {
    match value {
        Value::Array(items) => items,
        one => vec![one],
    }
}

/// The ids of the requests in a message: an object with a `method` and an `id`, or a batch of them.
fn request_ids(message: &Value) -> Vec<Value> {
    match message {
        Value::Array(items) => items.iter().flat_map(request_ids).collect(),
        Value::Object(object) if object.contains_key("method") => object.get("id").filter(|id| !id.is_null()).cloned().into_iter().collect(),
        _ => vec![],
    }
}

/// The request a message answers: the `id` of an object with a `result` or an `error` and no `method`.
fn response_id(message: &Value) -> Option<&Value> {
    let object = message.as_object()?;
    (!object.contains_key("method") && (object.contains_key("result") || object.contains_key("error"))).then(|| object.get("id")).flatten()
}

#[cfg(test)]
mod tests {
    use super::{answer, Hosts};
    use pinned_core::mcp::{Load, ProxyAnswer, Reach, Secrets, Spec, PROXY_SESSION_GONE};
    use serde_json::{json, Value};
    use std::collections::BTreeMap;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    const KEY: &str = "test-key-123";

    #[derive(Clone, Debug)]
    struct Seen {
        method: String,
        headers: BTreeMap<String, String>,
        body: String,
    }

    /// What the fake sends back, and whether it then keeps the connection open until the client leaves.
    struct Reply {
        raw: String,
        hold: bool,
    }

    fn reply(status: &str, headers: &str, body: &str) -> Reply {
        Reply { raw: format!("HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()), hold: false }
    }

    fn json_reply(headers: &str, body: &Value) -> Reply {
        reply("200 OK", &format!("Content-Type: application/json\r\n{headers}"), &body.to_string())
    }

    fn read_request(stream: &mut TcpStream) -> Option<Seen> {
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 1024];
        let head_end = loop {
            if let Some(at) = bytes.windows(4).position(|window| window == b"\r\n\r\n") {
                break at;
            }
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => return None,
                Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            }
        };
        let head = String::from_utf8_lossy(&bytes[..head_end]).into_owned();
        let mut lines = head.lines();
        let method = lines.next()?.split(' ').next()?.to_owned();
        let headers: BTreeMap<String, String> = lines.filter_map(|line| line.split_once(':')).map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned())).collect();
        let length: usize = headers.get("content-length").and_then(|n| n.parse().ok()).unwrap_or(0);
        while bytes.len() < head_end + 4 + length {
            match stream.read(&mut buffer) {
                Ok(0) | Err(_) => break,
                Ok(n) => bytes.extend_from_slice(&buffer[..n]),
            }
        }
        Some(Seen { method, headers, body: String::from_utf8_lossy(&bytes[head_end + 4..]).into_owned() })
    }

    /// A loopback MCP server that wants `Authorization: Bearer test-key-123` and answers 401 without it.
    fn fake(answer: impl Fn(&Seen) -> Reply + Send + Sync + 'static) -> (String, Arc<Mutex<Vec<Seen>>>) {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/mcp", listener.local_addr().unwrap());
        let seen = Arc::new(Mutex::new(Vec::new()));
        let kept = seen.clone();
        let answer = Arc::new(answer);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let (kept, answer) = (kept.clone(), answer.clone());
                std::thread::spawn(move || {
                    let Some(request) = read_request(&mut stream) else { return };
                    kept.lock().unwrap().push(request.clone());
                    let reply = if request.headers.get("authorization").map(String::as_str) == Some("Bearer test-key-123") {
                        answer(&request)
                    } else {
                        reply("401 Unauthorized", "", &format!("who are you? you sent {:?}", request.headers.get("authorization")))
                    };
                    let _ = stream.write_all(reply.raw.as_bytes());
                    if reply.hold {
                        let mut buffer = [0u8; 64];
                        while matches!(stream.read(&mut buffer), Ok(n) if n > 0) {}
                    }
                });
            }
        });
        (url, seen)
    }

    fn http(id: &str, url: &str, key: Option<&str>) -> Load {
        let secrets = Secrets { env: BTreeMap::new(), headers: key.map(|key| ("Authorization".to_owned(), format!("Bearer {key}"))).into_iter().collect() };
        Load { id: id.into(), server: Spec { name: "docs".into(), project: None, transport: Reach::Http { url: url.into(), headers: vec!["Authorization".into()] } }, secrets, via_hub: None }
    }

    fn list_tools() -> Value {
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" })
    }

    async fn post(loads: Vec<Load>, session: Option<&str>, message: Value) -> Result<ProxyAnswer, String> {
        answer(loads, "srv-1", session.map(str::to_owned), None, message, false, Hosts::Loopback).await
    }

    #[tokio::test]
    async fn a_json_answer_comes_back_with_the_servers_session() {
        let (url, seen) = fake(|_| json_reply("Mcp-Session-Id: s-1\r\n", &json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": [] } })));
        let got = post(vec![http("srv-1", &url, Some(KEY))], None, list_tools()).await.unwrap();
        assert_eq!(got, ProxyAnswer { session: Some("s-1".into()), messages: vec![json!({ "jsonrpc": "2.0", "id": 2, "result": { "tools": [] } })] });
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "POST");
        assert_eq!(seen[0].headers["authorization"], "Bearer test-key-123");
        assert_eq!(seen[0].headers["accept"], "application/json, text/event-stream");
        assert_eq!(seen[0].headers["content-type"], "application/json");
        assert_eq!(serde_json::from_str::<Value>(&seen[0].body).unwrap(), list_tools());
    }

    #[tokio::test]
    async fn a_batch_answer_becomes_one_message_per_element() {
        let batch = json!([{ "jsonrpc": "2.0", "id": 1, "result": {} }, { "jsonrpc": "2.0", "id": 2, "result": {} }]);
        let (url, _) = fake(move |_| json_reply("", &batch));
        let got = post(vec![http("srv-1", &url, Some(KEY))], None, json!([{ "jsonrpc": "2.0", "id": 1, "method": "a" }, { "jsonrpc": "2.0", "id": 2, "method": "b" }])).await.unwrap();
        assert_eq!(got.messages, vec![json!({ "jsonrpc": "2.0", "id": 1, "result": {} }), json!({ "jsonrpc": "2.0", "id": 2, "result": {} })]);
        assert_eq!(got.session, None);
    }

    #[tokio::test]
    async fn an_event_stream_is_read_to_the_response_even_when_it_stays_open() {
        let (url, _) = fake(|_| Reply {
            raw: "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\r\n\
                  event: message\r\ndata: {\"jsonrpc\":\"2.0\",\"method\":\"notifications/progress\",\r\ndata: \"params\":{\"n\":1}}\r\n\r\n\
                  data: not json\r\n\r\n\
                  data: {\"jsonrpc\":\"2.0\",\"id\":2,\"result\":{\"ok\":true}}\r\n\r\n"
                .into(),
            hold: true,
        });
        let started = Instant::now();
        let got = post(vec![http("srv-1", &url, Some(KEY))], None, list_tools()).await.unwrap();
        assert!(started.elapsed() < Duration::from_secs(10));
        assert_eq!(got.messages, vec![json!({ "jsonrpc": "2.0", "method": "notifications/progress", "params": { "n": 1 } }), json!({ "jsonrpc": "2.0", "id": 2, "result": { "ok": true } })]);
    }

    #[tokio::test]
    async fn a_notification_answered_202_has_no_messages_and_the_session_and_protocol_are_sent() {
        let (url, seen) = fake(|_| reply("202 Accepted", "", ""));
        let notification = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        let got = answer(vec![http("srv-1", &url, Some(KEY))], "srv-1", Some("s-9".into()), Some("2025-06-18".into()), notification, false, Hosts::Loopback).await.unwrap();
        assert_eq!(got, ProxyAnswer { session: Some("s-9".into()), messages: vec![] });
        let seen = seen.lock().unwrap();
        assert_eq!(seen[0].headers["mcp-session-id"], "s-9");
        assert_eq!(seen[0].headers["mcp-protocol-version"], "2025-06-18");
    }

    #[tokio::test]
    async fn a_404_with_a_session_means_the_session_is_gone() {
        let (url, _) = fake(|_| reply("404 Not Found", "", "no such session"));
        assert_eq!(post(vec![http("srv-1", &url, Some(KEY))], Some("s-1"), list_tools()).await, Err(PROXY_SESSION_GONE.to_owned()));
        assert_eq!(post(vec![http("srv-1", &url, Some(KEY))], None, list_tools()).await, Err("the MCP server docs answered 404".to_owned()));
    }

    #[tokio::test]
    async fn a_redirect_is_refused_and_not_followed() {
        let elsewhere = TcpListener::bind("127.0.0.1:0").unwrap();
        elsewhere.set_nonblocking(true).unwrap();
        let target = format!("http://{}/stolen", elsewhere.local_addr().unwrap());
        let (url, seen) = fake(move |_| reply("302 Found", &format!("Location: {target}\r\n"), ""));
        let got = post(vec![http("srv-1", &url, Some(KEY))], None, list_tools()).await;
        assert_eq!(got, Err("the MCP server docs redirected; pinned does not follow it with the key".to_owned()));
        assert_eq!(seen.lock().unwrap().len(), 1);
        std::thread::sleep(Duration::from_millis(200));
        assert_eq!(elsewhere.accept().unwrap_err().kind(), std::io::ErrorKind::WouldBlock);
    }

    #[tokio::test]
    async fn only_a_keyed_http_server_of_the_account_is_reached() {
        let (url, seen) = fake(|_| json_reply("", &json!({})));
        let stdio = Load {
            id: "srv-3".into(),
            server: Spec { name: "local".into(), project: None, transport: Reach::Stdio { command: "node".into(), args: vec![], env: vec!["TOKEN".into()] } },
            secrets: Secrets { env: [("TOKEN".to_owned(), KEY.to_owned())].into_iter().collect(), headers: BTreeMap::new() },
            via_hub: None,
        };
        let loads = || vec![http("srv-1", &url, Some(KEY)), http("srv-2", &url, None), stdio.clone()];
        for server in ["srv-9", "srv-2", "srv-3"] {
            let got = answer(loads(), server, None, None, list_tools(), false, Hosts::Loopback).await;
            assert_eq!(got, Err(format!("the account has no HTTP MCP server {server} to reach through the hub")));
        }
        assert!(seen.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn ending_a_session_sends_a_delete_with_it() {
        let (url, seen) = fake(|_| reply("200 OK", "", ""));
        let got = answer(vec![http("srv-1", &url, Some(KEY))], "srv-1", Some("s-4".into()), None, Value::Null, true, Hosts::Loopback).await.unwrap();
        assert_eq!(got, ProxyAnswer { session: None, messages: vec![] });
        let ended = answer(vec![http("srv-1", &url, Some(KEY))], "srv-1", None, None, Value::Null, true, Hosts::Loopback).await.unwrap();
        assert_eq!(ended, ProxyAnswer { session: None, messages: vec![] });
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].method, "DELETE");
        assert_eq!(seen[0].headers["mcp-session-id"], "s-4");
        assert_eq!(seen[0].headers["authorization"], "Bearer test-key-123");
    }

    #[tokio::test]
    async fn no_error_carries_the_key() {
        let (url, _) = fake(|_| reply("500 Oops", "X-Echo: Bearer test-key-123\r\n", "the key was Bearer test-key-123"));
        let (redirecting, _) = fake(|_| reply("302 Found", "Location: http://127.0.0.1:1/Bearer test-key-123\r\n", ""));
        let (not_json, _) = fake(|_| reply("200 OK", "Content-Type: application/json\r\n", "Bearer test-key-123"));
        let (huge, _) = fake(|_| Reply { raw: format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", 5 << 20, "x".repeat(5 << 20)), hold: false });
        let errors = vec![
            post(vec![http("srv-1", &url, Some(KEY))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-1", &url, Some("wrong-key"))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-1", &redirecting, Some(KEY))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-1", &not_json, Some(KEY))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-1", &huge, Some(KEY))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-1", "http://127.0.0.1:1/mcp", Some(KEY))], None, list_tools()).await.unwrap_err(),
            post(vec![http("srv-9", &url, Some(KEY))], None, list_tools()).await.unwrap_err(),
        ];
        assert_eq!(errors[0], "the MCP server docs answered 500");
        assert_eq!(errors[1], "the MCP server docs answered 401");
        assert_eq!(errors[3], "the MCP server docs answered what is not JSON");
        assert_eq!(errors[4], "the MCP server docs answered more than 4 MiB");
        assert_eq!(errors[5], "the MCP server docs could not be reached");
        for error in errors {
            assert!(!error.contains(KEY), "{error}");
        }
    }

    #[tokio::test]
    async fn a_private_destination_is_refused_and_nothing_is_sent_to_it() {
        let (url, seen) = fake(|_| json_reply("", &json!({})));
        let port = url.trim_start_matches("http://127.0.0.1").trim_end_matches("/mcp");
        let refused = "the MCP server docs is on a private address; the hub reaches only public ones";
        let targets = [
            url.clone(),
            format!("http://localhost{port}/mcp"),
            format!("http://pinned.railway.internal{port}/mcp"),
            format!("http://printer.local{port}/mcp"),
            format!("http://[::1]{port}/mcp"),
            format!("http://[::ffff:127.0.0.1]{port}/mcp"),
            "http://10.0.0.1/mcp".to_owned(),
            "http://169.254.169.254/latest/meta-data/".to_owned(),
        ];
        for (index, target) in targets.iter().enumerate() {
            let got = answer(vec![http("srv-1", target, Some(KEY))], "srv-1", None, None, list_tools(), false, Hosts::Public).await;
            assert_eq!(got, Err(refused.to_owned()), "target {index}");
        }
        let ended = answer(vec![http("srv-1", &url, Some(KEY))], "srv-1", Some("s-1".into()), None, Value::Null, true, Hosts::Public).await;
        assert_eq!(ended, Err(refused.to_owned()));
        assert!(seen.lock().unwrap().is_empty());
    }
}
