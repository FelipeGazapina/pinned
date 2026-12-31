//! A machine for one program on this computer: the hub's own frames (`wire::ToMachine`,
//! `wire::MachineFrame`), one JSON object a line, over a pair of pipes. The Blood shell runs it as
//! a child for the calls Blood does not answer yet.

use crate::machine::Machine;
use crate::wire::{Bytes, Call, MachineFrame, Reply, ToMachine};
use std::io::{BufRead, Write};
use std::sync::{mpsc, Arc, Mutex};

/// The part of a frame this version can't read that says who waits for its answer.
#[derive(serde::Deserialize)]
struct Asked {
    id: u64,
}

/// Where frames go, one line each and never two mixed.
#[derive(Clone)]
pub struct Out(Arc<Mutex<dyn Write + Send>>);

impl Out {
    pub fn new(to: impl Write + Send + 'static) -> Out {
        Out(Arc::new(Mutex::new(to)))
    }

    /// Writes `frame`. A reader that is gone ends `serve` through its own pipe, so nothing is lost here.
    pub fn send(&self, frame: &MachineFrame) {
        let mut line = serde_json::to_vec(frame).unwrap_or_default();
        line.push(b'\n');
        let mut to = self.0.lock().unwrap();
        let _ = to.write_all(&line).and_then(|()| to.flush());
    }
}

/// Answers the frames of `input` until it ends. Calls run in the order they came, except those
/// that may wait (`Call::may_wait`), as on the hub's link.
pub fn serve(machine: &Arc<Machine>, input: impl BufRead, out: &Out) {
    let (calls, queue) = mpsc::channel::<(u64, Call)>();
    let answer = |machine: Arc<Machine>, out: Out| move |(id, call): (u64, Call)| out.send(&MachineFrame::Reply(Reply::new(id, machine.call(call))));
    let ordered = answer(machine.clone(), out.clone());
    let worker = std::thread::spawn(move || queue.into_iter().for_each(ordered));
    for line in input.lines().map_while(Result::ok) {
        match serde_json::from_str::<ToMachine>(&line) {
            Ok(ToMachine::Call { id, call }) if call.may_wait() => {
                let run = answer(machine.clone(), out.clone());
                std::thread::spawn(move || run((id, call)));
            }
            Ok(ToMachine::Call { id, call }) => drop(calls.send((id, call))),
            Ok(ToMachine::Subscribe { tab, viewer }) => {
                let (to, name, of) = (out.clone(), viewer.clone(), tab.clone());
                let sink = move |bytes: &[u8]| to.send(&MachineFrame::Output { viewer: name.clone(), tab: of.clone(), data: Bytes(bytes.to_vec()) });
                if let Err(e) = machine.attach(&tab, viewer, Box::new(sink)) {
                    eprintln!("pinned: could not attach to {tab}: {e}");
                }
            }
            Ok(ToMachine::Unsubscribe { tab, viewer }) => machine.detach(&tab, &viewer),
            Ok(ToMachine::WatchThreads { viewer, tabs }) => machine.set_watched_threads(&viewer, &tabs),
            Ok(ToMachine::Hello { .. } | ToMachine::Reply(_) | ToMachine::SyncChanged { .. }) => {}
            Err(e) => match serde_json::from_str::<Asked>(&line) {
                Ok(Asked { id }) => out.send(&MachineFrame::Reply(Reply::new(id, Err(e.to_string())))),
                Err(_) => eprintln!("pinned: could not read a frame: {e}"),
            },
        }
    }
    drop(calls);
    let _ = worker.join();
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    #[test]
    fn frames_on_a_pipe_are_answered_by_id_and_an_unknown_call_is_refused() {
        #[derive(Clone, Default)]
        struct Kept(Arc<Mutex<Vec<u8>>>);
        impl Write for Kept {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.lock().unwrap().write(bytes)
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let machine = Machine::new(crate::machine::tests::launch(), Some(dir.path().to_owned()), None, |_| {});
        let kept = Kept::default();
        let input = concat!(
            r#"{"type":"call","id":1,"call":{"cmd":"git_remote","path":"/"}}"#, "\n",
            "not a frame\n",
            r#"{"type":"call","id":2,"call":{"cmd":"from_the_future"}}"#, "\n",
            r#"{"type":"call","id":3,"call":{"cmd":"set_folder","tab":"gone","path":"/"}}"#, "\n",
        );
        serve(&machine, input.as_bytes(), &Out::new(kept.clone()));
        let text = || String::from_utf8(kept.0.lock().unwrap().clone()).unwrap();
        for _ in 0..200 {
            if text().lines().count() == 3 {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut replies: Vec<Value> = text().lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        replies.sort_by_key(|r| r["id"].as_u64());
        assert_eq!(replies.len(), 3, "{replies:?}");
        assert_eq!(replies[0], json!({ "type": "reply", "id": 1, "ok": null }));
        assert!(replies[1]["err"].as_str().unwrap().starts_with("unknown variant `from_the_future`"), "{replies:?}");
        assert!(replies[2]["err"].is_string(), "{replies:?}");
    }
}
