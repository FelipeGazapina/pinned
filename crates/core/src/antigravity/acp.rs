//! The JSON-RPC connection to an Agent Client Protocol agent, one message per line each way.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// What the agent sent that no `call` waits for.
#[derive(Debug, PartialEq)]
pub enum Incoming {
    /// `session/update`, its `update`.
    Update(Value),
    /// A request the client answers with `reply` or `refuse`.
    Request { id: Value, method: String, params: Value },
    /// The answer to a request `start` sent.
    Response { id: u64, result: Answer },
    /// The agent closed its output: it is gone.
    Closed,
}

pub type Answer = Result<Value, RpcError>;

#[derive(Clone, Debug, PartialEq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl RpcError {
    fn local(message: impl Into<String>) -> RpcError {
        RpcError { code: 0, message: message.into() }
    }
}

type Waiting = Arc<Mutex<HashMap<u64, Sender<Answer>>>>;

pub struct Agent {
    out: Mutex<Box<dyn Write + Send>>,
    next: AtomicU64,
    waiting: Waiting,
}

impl Agent {
    /// Reads the agent's messages on a thread of its own, which hands them to `on`.
    pub fn over(input: impl Read + Send + 'static, output: impl Write + Send + 'static, on: impl Fn(Incoming) + Send + 'static) -> Agent {
        let waiting = Waiting::default();
        let agent = Agent { out: Mutex::new(Box::new(output)), next: AtomicU64::new(1), waiting: waiting.clone() };
        std::thread::spawn(move || {
            for line in BufReader::new(input).split(b'\n') {
                let Ok(line) = line else { break };
                let Ok(message) = serde_json::from_slice::<Value>(&line) else { continue };
                if let Some(incoming) = incoming(message, &waiting) {
                    on(incoming);
                }
            }
            // Dropping the senders ends every call that still waits.
            waiting.lock().unwrap().clear();
            on(Incoming::Closed);
        });
        agent
    }

    fn send(&self, message: Value) -> std::io::Result<()> {
        let mut out = self.out.lock().unwrap();
        writeln!(out, "{message}")?;
        out.flush()
    }

    /// Sends a request whose answer arrives as `Incoming::Response`.
    pub fn start(&self, method: &str, params: Value) -> u64 {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        // A failed write means the agent is gone, which `Incoming::Closed` reports.
        let _ = self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        id
    }

    /// Sends a request and waits for its answer.
    pub fn call(&self, method: &str, params: Value, wait: Duration) -> Answer {
        let id = self.next.fetch_add(1, Ordering::SeqCst);
        let (done, answer) = channel();
        self.waiting.lock().unwrap().insert(id, done);
        self.send(json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params })).map_err(|e| RpcError::local(format!("the agent is gone: {e}")))?;
        answer.recv_timeout(wait).unwrap_or_else(|e| {
            self.waiting.lock().unwrap().remove(&id);
            Err(RpcError::local(match e {
                std::sync::mpsc::RecvTimeoutError::Timeout => format!("the agent did not answer {method} in {} s", wait.as_secs()),
                std::sync::mpsc::RecvTimeoutError::Disconnected => format!("the agent ended before it answered {method}"),
            }))
        })
    }

    pub fn notify(&self, method: &str, params: Value) {
        let _ = self.send(json!({ "jsonrpc": "2.0", "method": method, "params": params }));
    }

    pub fn reply(&self, id: &Value, result: Value) {
        let _ = self.send(json!({ "jsonrpc": "2.0", "id": id, "result": result }));
    }

    pub fn refuse(&self, id: &Value, method: &str) {
        let _ = self.send(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32601, "message": format!("{method} is not supported") } }));
    }
}

fn incoming(mut message: Value, waiting: &Waiting) -> Option<Incoming> {
    if let Some(method) = message["method"].as_str().map(str::to_owned) {
        let params = message["params"].take();
        return match message.get("id") {
            Some(id) => Some(Incoming::Request { id: id.clone(), method, params }),
            None if method == "session/update" => Some(Incoming::Update(params["update"].clone())),
            None => None,
        };
    }
    let id = message["id"].as_u64()?;
    let result = match message.get("error") {
        Some(error) => Err(RpcError { code: error["code"].as_i64().unwrap_or_default(), message: error["message"].as_str().unwrap_or("the agent failed").to_owned() }),
        None => Ok(message["result"].take()),
    };
    match waiting.lock().unwrap().remove(&id) {
        Some(call) => {
            let _ = call.send(result);
            None
        }
        None => Some(Incoming::Response { id, result }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_reach_their_call_and_the_rest_reaches_the_listener() {
        let (agent_in, client_out) = std::io::pipe().unwrap();
        let (client_in, mut agent_out) = std::io::pipe().unwrap();
        let (tx, rx) = channel();
        let agent = Agent::over(client_in, client_out, move |m| tx.send(m).unwrap());
        let mut lines = BufReader::new(agent_in).lines();
        let mut heard = move || serde_json::from_str::<Value>(&lines.next().unwrap().unwrap()).unwrap();

        let serving = std::thread::spawn(move || {
            let asked = heard();
            assert_eq!((asked["method"].as_str(), &asked["params"]), (Some("initialize"), &json!({ "protocolVersion": 1 })));
            writeln!(agent_out, "{}", json!({ "jsonrpc": "2.0", "method": "session/update", "params": { "sessionId": "s", "update": { "sessionUpdate": "x" } } })).unwrap();
            writeln!(agent_out, "not json").unwrap();
            writeln!(agent_out, "{}", json!({ "jsonrpc": "2.0", "id": "7", "method": "session/request_permission", "params": { "a": 1 } })).unwrap();
            writeln!(agent_out, "{}", json!({ "jsonrpc": "2.0", "id": asked["id"], "result": { "ok": true } })).unwrap();
            let started = heard();
            writeln!(agent_out, "{}", json!({ "jsonrpc": "2.0", "id": started["id"], "error": { "code": -32603, "message": "no" } })).unwrap();
        });
        assert_eq!(agent.call("initialize", json!({ "protocolVersion": 1 }), Duration::from_secs(5)), Ok(json!({ "ok": true })));
        let id = agent.start("session/prompt", json!({}));
        assert_eq!(rx.recv().unwrap(), Incoming::Update(json!({ "sessionUpdate": "x" })));
        assert_eq!(rx.recv().unwrap(), Incoming::Request { id: json!("7"), method: "session/request_permission".into(), params: json!({ "a": 1 }) });
        assert_eq!(rx.recv().unwrap(), Incoming::Response { id, result: Err(RpcError { code: -32603, message: "no".into() }) });
        serving.join().unwrap();
        assert_eq!(rx.recv().unwrap(), Incoming::Closed);
        assert!(agent.call("initialize", json!({}), Duration::from_secs(5)).is_err(), "a call to an agent that is gone fails");
    }
}
