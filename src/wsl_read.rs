// SPDX-License-Identifier: GPL-2.0-or-later
//! One WSL crossing for the window's repeated reads. The command line is always
//! ours. Session names, transcript offsets etc. are separate arguments.
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::{Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};

const LIMIT: Duration = Duration::from_secs(3);
const FALLBACK: Duration = Duration::from_secs(30);
const MAX: usize = 16 << 20;
const SCRIPT: &str = r#"
import json, struct, subprocess, sys
for line in sys.stdin.buffer:
    try:
        p = subprocess.run(json.loads(line), stdin=subprocess.DEVNULL,
                           stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=2.8)
    except (OSError, subprocess.TimeoutExpired):
        break
    data = p.stderr if p.returncode else p.stdout
    sys.stdout.buffer.write(struct.pack('<BI', int(bool(p.returncode)), len(data)))
    sys.stdout.buffer.write(data)
"#;

type Answer = Result<Vec<u8>, String>;
struct Pipe {
    child: Child,
    requests: mpsc::Sender<(Vec<u8>, mpsc::Sender<Answer>)>,
}

impl Pipe {
    fn open() -> Option<Self> {
        let mut child = crate::chat::wsl().args(["--exec", "python3", "-I", "-u", "-c", SCRIPT])
            .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut input = child.stdin.take()?;
        let mut output = child.stdout.take()?;
        let (send, requests) = mpsc::channel::<(Vec<u8>, mpsc::Sender<Answer>)>();
        // Neither writing the pipe nor reading a partial answer can hold the caller.
        std::thread::spawn(move || {
            for (line, reply) in requests {
                let mut head = [0; 5];
                if input.write_all(&line).and_then(|_| output.read_exact(&mut head)).is_err() { break }
                let size = u32::from_le_bytes(head[1..].try_into().unwrap()) as usize;
                if head[0] > 1 || size > MAX { break }
                let mut data = vec![0; size];
                if output.read_exact(&mut data).is_err() { break }
                let _ = reply.send(if head[0] == 0 { Ok(data) } else { Err(String::from_utf8_lossy(&data).trim().to_owned()) });
            }
        });
        Some(Self { child, requests: send })
    }
}

impl Drop for Pipe {
    fn drop(&mut self) {
        let _ = self.child.kill();
    }
}

#[derive(Default)]
pub(crate) struct Reader(Mutex<Session>);

#[derive(Default)]
struct Session {
    pipe: Option<Pipe>,
    retry: Option<Instant>,
}

impl Reader {
    pub(crate) fn ask(&self, argv: &[&str], limit: Duration) -> Option<Answer> {
        let start = Instant::now();
        let mut session = loop {
            if let Ok(p) = self.0.try_lock() { break p }
            if start.elapsed() >= limit { return None }
            std::thread::sleep(Duration::from_millis(2));
        };
        // A distribution with no Python must not pay for an extra launch
        // on every read. Losing a working reader allows an immediate retry.
        if session.pipe.is_none() {
            if session.retry.is_some_and(|t| t > Instant::now()) { return None }
            session.retry = Some(Instant::now() + Duration::from_secs(60));
            session.pipe = Pipe::open();
        }
        let p = session.pipe.as_ref()?;
        let mut line = serde_json::to_vec(argv).ok()?;
        line.push(b'\n');
        let (tx, rx) = mpsc::channel();
        let answer = p.requests.send((line, tx)).ok().and_then(|_| rx.recv_timeout(limit.saturating_sub(start.elapsed())).ok());
        // Never reuse a stream after a missing answer, even if it arrives later.
        if answer.is_none() { session.pipe = None } else { session.retry = None }
        answer
    }
}

static WINDOW: OnceLock<Reader> = OnceLock::new();

pub fn enable() {
    WINDOW.get_or_init(Reader::default);
}

/// Called only for read-only commands. Other programs (including the CLI) use
/// the original one-shot path. A failed helper can be retried on the next read.
pub fn read(command: Command) -> Option<Answer> {
    query(WINDOW.get(), command)
}

fn query(reader: Option<&Reader>, command: Command) -> Option<Answer> {
    if let Some(reader) = reader {
        let args: Vec<_> = command.get_args().map(|s| s.to_str()).collect::<Option<_>>()?;
        if let ["--exec", rest @ ..] = args.as_slice() {
            if let Some(answer) = reader.ask(rest, LIMIT) { return Some(answer) }
        }
    }
    once(command, FALLBACK)
}

/// No answer (including an expired deadline) is different from a nonzero exit.
fn once(mut command: Command, limit: Duration) -> Option<Answer> {
    // Drain both pipes as for output(), but don't wait forever on a stuck WSL.
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().ok()?;
    fn drain(mut pipe: impl Read + Send + 'static) -> mpsc::Receiver<std::io::Result<Vec<u8>>> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut data = Vec::new();
            let _ = tx.send(pipe.read_to_end(&mut data).map(|_| data));
        });
        rx
    }
    let out = drain(child.stdout.take().unwrap());
    let err = drain(child.stderr.take().unwrap());
    let start = Instant::now();
    loop {
        if let Some(status) = child.try_wait().ok()? {
            // The tmux queries return 0 or 1. A launcher error (e.g. WSL
            // shutting down) is not a negative reply from tmux.
            if !matches!(status.code(), Some(0 | 1)) { return None }
            let stream = if status.success() { out } else { err };
            let data = stream.recv_timeout(limit.saturating_sub(start.elapsed())).ok()?.ok()?;
            return Some(if status.success() { Ok(data) } else { Err(String::from_utf8_lossy(&data).trim().to_string()) });
        }
        if start.elapsed() >= limit {
            let _ = child.kill();
            return None;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_slow_one_shot_gives_no_verdict() {
        assert_eq!(FALLBACK.as_secs(), 30);
        let mut c = crate::chat::wsl();
        c.args(["--exec", "sleep", "1"]);
        assert!(once(c, Duration::from_millis(100)).is_none());
    }

    #[test]
    fn fallback_keeps_raw_bytes() {
        let r = Reader::default();
        r.0.lock().unwrap().retry = Some(Instant::now() + Duration::from_secs(60));
        let mut cmd = crate::chat::wsl();
        cmd.args(["--exec", "printf", r"\377"]);
        assert_eq!(query(Some(&r), cmd).unwrap().unwrap(), [255]);
        assert!(r.0.lock().unwrap().pipe.is_none());
    }

    #[test]
    fn wsl_replies_are_private_and_literal() {
        let r = Reader::default();
        std::thread::scope(|s| {
            for i in 0..8 {
                let r = &r;
                s.spawn(move || {
                    let text = format!("{i} \n $HOME \"' $(echo bad); ✓");
                    assert_eq!(r.ask(&["printf", "%s", &text], LIMIT).unwrap().unwrap(), text.as_bytes());
                });
            }
        });
        assert!(r.ask(&["false"], LIMIT).unwrap().is_err());
    }

    #[test]
    fn wsl_death_and_timeout_discard_the_pipe() {
        let r = Reader::default();
        let ok = || assert_eq!(r.ask(&["true"], LIMIT), Some(Ok(vec![])));
        ok();
        r.0.lock().unwrap().pipe.as_mut().unwrap().child.kill().unwrap();
        assert!(r.ask(&["true"], LIMIT).is_none());
        ok();
        assert!(r.ask(&["sleep", "1"], Duration::from_millis(80)).is_none());
        ok();
    }
}
