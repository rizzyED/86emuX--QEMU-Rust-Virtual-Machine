//! Control channel to the engine (QEMU Machine Protocol over a private socket).
use crate::error::{err, Error, Result};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
use std::sync::Mutex;
use std::time::{Duration, Instant};

const MAX_LINE: u64 = 1 << 20;

pub struct Qmp {
    inner: Mutex<Inner>,
}

struct Inner {
    out: UnixStream,
    replies: Receiver<Value>,
    next_id: u64,
}

impl Qmp {
    /// `on_event` runs on the reader thread with the event name and its data.
    pub fn new(stream: UnixStream, on_event: impl Fn(&str, &Value) + Send + 'static) -> Result<Self> {
        let (tx, replies) = sync_channel(16);
        let input = stream.try_clone()?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        std::thread::Builder::new().name("qmp".into()).spawn(move || read_loop(input, tx, on_event))?;
        let q = Qmp { inner: Mutex::new(Inner { out: stream, replies, next_id: 0 }) };
        q.run("qmp_capabilities", json!({}))?;
        Ok(q)
    }

    pub fn run(&self, command: &str, args: Value) -> Result<Value> {
        let mut s = self.inner.lock().unwrap();
        s.next_id += 1;
        let id = s.next_id;
        let mut line = serde_json::to_vec(&json!({"execute": command, "arguments": args, "id": id}))?;
        line.push(b'\n');
        s.out.write_all(&line)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            match s.replies.recv_timeout(left) {
                // A late reply to a command that timed out earlier.
                Ok(v) if v["id"] != id => continue,
                Ok(mut v) => {
                    if let Some(e) = v.get("error") {
                        return err(format!("Engine refused {command}: {}", e["desc"].as_str().unwrap_or("?")));
                    }
                    return Ok(v["return"].take());
                }
                Err(RecvTimeoutError::Timeout) => return err("The engine isn't responding."),
                Err(RecvTimeoutError::Disconnected) => return Err(Error("The VM has stopped.".into())),
            }
        }
    }
}

fn read_loop(input: UnixStream, replies: SyncSender<Value>, on_event: impl Fn(&str, &Value)) {
    let mut input = BufReader::new(input);
    let mut line = Vec::new();
    loop {
        line.clear();
        match input.by_ref().take(MAX_LINE).read_until(b'\n', &mut line) {
            Ok(n) if n > 0 && line.ends_with(b"\n") => {}
            _ => return,
        }
        let Ok(v) = serde_json::from_slice::<Value>(&line) else { return };
        if let Some(name) = v["event"].as_str() {
            on_event(name, &v["data"]);
        } else if v.get("id").is_some() && replies.send(v).is_err() {
            return;
        }
    }
}
