// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong turns NAME COMMAND...`: an agent out of any program that answers one message per run.
//! It is what runs in the agent's tmux session (`pingpong agent start NAME --turns "COMMAND"`): each
//! message pingpong types in is one run of COMMAND with the message as its last argument, and what
//! the run prints is said in the chat as NAME. Keeping a conversation between runs is the program's
//! own business (its session flag, a file).
//!
//! `pingpong turns NAME --stay COMMAND...` keeps the program up between messages, for one that's slow
//! to start or holds a conversation: see `Staying`.

use crate::adapter::{Adapter, Turns};
use crate::limits::{Limits, Ran};
use std::collections::HashSet;
use std::io::{BufRead, Read, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};

/// What a line typed into the session is.
#[derive(Debug, PartialEq)]
pub enum Typed {
    /// Nothing to answer, and why: a report or one of pingpong's own notes (answering one would
    /// start a turn, and two agents loop).
    Skip(&'static str),
    /// pingpong's welcome, typed at every start.
    Welcome,
    /// A message: one run.
    Message,
}

/// What the session shows while a run is going, and when none is: a line of its own each.
const RUNNING: &str = "[running: Esc stops it]";
const READY: &str = "[ready]";

/// Whether a run is going, by the session's screen (a run may print nothing for minutes, so whether
/// the screen moves doesn't tell). None: neither line is on it, as in a session an older version started.
pub fn at_work(screen: &str) -> Option<bool> {
    screen.lines().rev().map(str::trim).find(|l| *l == RUNNING || *l == READY).map(|l| l == RUNNING)
}

pub fn typed(line: &str) -> Typed {
    let l = line.trim();
    if l.is_empty() {
        Typed::Skip("empty")
    } else if l.starts_with("You are \"") && l.contains("an agent in pingpong's chat") {
        Typed::Welcome
    } else if ["[chat: done by ", "[chat: ready to merge, from ", "[chat: merged by ", "[chat] ", "[chat: from pingpong]"].iter().any(|p| l.starts_with(p)) {
        Typed::Skip("a report")
    } else {
        Typed::Message
    }
}

/// What's said for a run: what it printed; when that's nothing, why (its error output, shortened);
/// None for "-" (the program's way of saying it has nothing to say).
pub fn answer(ok: bool, stdout: &str, stderr: &str) -> Option<String> {
    // (before it's cut short: half a key wouldn't be known for one)
    let (stdout, stderr) = (crate::redact::redact(stdout), crate::redact::redact(stderr));
    let out = stdout.trim();
    if out == "-" {
        return None;
    }
    if !out.is_empty() {
        return Some(out.to_string());
    }
    let why: String = stderr.trim().chars().take(300).collect();
    Some(if ok && why.is_empty() { "(no answer: the run printed nothing)".into() } else { format!("(no answer: {})", if why.is_empty() { "the run failed and said nothing" } else { &why }) })
}

/// The word before a command that stays up, and the last word such a command is started with.
pub const STAY: &str = "--stay";

/// Goes before a message that is given a second time, since the program broke off while it was at it.
const AGAIN: &str = "(The connection broke while you were at the message below, so part of it may be done already. Look at what's there first, then finish it.) ";

/// A program that is kept up: started once as `COMMAND --stay`, it's given each message as a line of
/// JSON, {"ask": TEXT}, and answers with one, {"answer": TEXT} or {"error": WHY}. Whatever else it prints
/// is only shown. When it ends, by itself or because a run was stopped, the next message starts it again.
struct Staying {
    child: Child,
    clock: crate::limits::Clock,
    to: mpsc::Sender<String>,
    lines: mpsc::Receiver<Option<String>>,
    seen: HashSet<u32>,
}

impl Staying {
    fn start(program: &str, first: &[String]) -> std::io::Result<Staying> {
        let mut command = Command::new(program);
        let clock = crate::limits::Clock::attach(&mut command)?;
        let mut child = command.args(first).arg(STAY).stdin(Stdio::piped()).stdout(Stdio::piped()).spawn()?;
        let (Some(mut input), Some(out)) = (child.stdin.take(), child.stdout.take()) else { return Err(std::io::Error::other("no pipe to it")) };
        // A provider can hang before reading even the first message. Keep the
        // timeout and Esc responsive when the request fills the pipe.
        let (to, requests) = mpsc::channel::<String>();
        let (tx, lines) = mpsc::sync_channel(16);
        let failed = tx.clone();
        std::thread::spawn(move || {
            for request in requests {
                if writeln!(input, "{request}").and_then(|_| input.flush()).is_err() {
                    let _ = failed.send(None);
                    break;
                }
            }
        });
        std::thread::spawn(move || {
            for line in std::io::BufReader::new(out).lines() {
                if line.is_err() || line.is_ok_and(|l| tx.send(Some(l)).is_err()) {
                    break;
                }
            }
            let _ = tx.send(None);
        });
        Ok(Staying { child, clock, to, lines, seen: HashSet::new() })
    }

    fn ended(&mut self) -> bool {
        !matches!(self.child.try_wait(), Ok(None))
    }

    fn end(&mut self) {
        crate::limits::end_family(self.child.id(), &mut self.seen);
        let _ = self.child.kill();
        let _ = self.child.wait();
    }

    /// Its answer to one message; None: it ended instead. A stop and the time limit end it.
    fn ask(&mut self, message: &str, limit: Option<Duration>, most: usize, stop: &AtomicBool) -> Option<Ran> {
        let ran = |ok, out: &str, err: &str| Ran { ok, late: false, stopped: false, out: crate::limits::cut(&crate::redact::redact(out), most), err: err.into() };
        self.clock.reset();
        let mut looked = Instant::now();
        self.to.send(serde_json::json!({ "ask": message }).to_string()).ok()?;
        loop {
            match self.lines.recv_timeout(Duration::from_millis(50)) {
                Ok(None) => return None,
                Ok(Some(line)) => match serde_json::from_str::<serde_json::Value>(&line) {
                    Ok(v) if v["answer"].is_string() => return Some(ran(true, v["answer"].as_str()?, "")),
                    Ok(v) if v["error"].is_string() => return Some(ran(false, "", v["error"].as_str()?)),
                    _ => println!("{}", crate::redact::redact(&line)),
                },
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
            }
            let stopped = stop.load(Ordering::SeqCst);
            let late = !stopped && limit.is_some_and(|l| self.clock.elapsed() >= l);
            if stopped || late {
                self.end();
                return Some(Ran { late, stopped, ..ran(false, "", "") });
            }
            if looked.elapsed() > Duration::from_secs(5) {
                crate::limits::note_family(self.child.id(), &mut self.seen);
                looked = Instant::now();
            }
        }
    }
}

/// One message for a program that's kept up (`kept`: the one that is). If it breaks off, it's started
/// again and given the message once more; if that breaks off too, the message gets a run of its own.
fn ask_staying(kept: &mut Option<Staying>, program: &str, first: &[String], message: &str, limit: Option<Duration>, most: usize, stop: &AtomicBool) -> std::io::Result<Ran> {
    let mut text = message.to_string();
    for _ in 0..2 {
        if kept.as_mut().is_some_and(Staying::ended) {
            *kept = None;
        }
        if kept.is_none() {
            *kept = Staying::start(program, first).ok();
        }
        let Some(up) = kept else { break };
        if let Some(ran) = up.ask(&text, limit, most, stop) {
            return Ok(ran);
        }
        up.end();
        *kept = None;
        println!("[{program} broke off]");
        text = format!("{AGAIN}{message}");
        // (a stop that came as it broke off)
        if stop.load(Ordering::SeqCst) {
            return Ok(Ran { ok: false, late: false, stopped: true, out: String::new(), err: String::new() });
        }
    }
    println!("[{program} doesn't stay up: a run of its own for this message]");
    let mut c = Command::new(program);
    c.args(first).arg(&text);
    crate::limits::run(c, limit, most, stop)
}

/// Whether a run ended without an answer of the program's own: it broke off saying nothing, ran out
/// of time, or never started. (One that was stopped did as it was told.)
fn failed(ran: &std::io::Result<Ran>) -> bool {
    match ran {
        Ok(r) => !r.stopped && (r.late || (!r.ok && r.out.trim().is_empty())),
        Err(_) => true,
    }
}

/// A moment before the next try. False: a stop came meanwhile.
fn pause(stop: &AtomicBool) -> bool {
    for _ in 0..20 {
        if stop.load(Ordering::SeqCst) {
            return false;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    true
}

/// Only failed runs can signal a provider outage. Never retry an answer that
/// merely mentions billing or authentication.
fn unavailable(ran: &std::io::Result<Ran>) -> bool {
    let Ok(r) = ran else { return false };
    if r.ok || r.late || r.stopped { return false; }
    let why = format!("{} {}", r.err, r.out).to_lowercase();
    ["usage limit", "usage_limit_reached", "insufficient_quota", "quota exceeded",
     "exceeded your current quota", "rate limit reached", "out of credits",
     "not logged in", "not signed in", "please log in", "please sign in",
     "login required", "authentication required", "refresh token has expired",
     "http 401", "http 402", "http 429"].iter().any(|part| why.contains(part))
}

/// A provider retry and a delivery retry are different. A finished answer
/// never goes back to the provider. Only the first request lost to an outage
/// has already passed the duplicate check, so save it without its id.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Pending {
    messages: std::collections::VecDeque<String>,
    answers: std::collections::VecDeque<String>,
    down: bool,
    #[serde(default)]
    limited_until: u64,
}

impl Pending {
    fn load(path: &std::path::Path) -> std::io::Result<Self> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e),
        }
    }

    fn save(&self, path: &std::path::Path) -> std::io::Result<()> {
        if self.messages.is_empty() && self.answers.is_empty() {
            return match std::fs::remove_file(path) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                other => other,
            };
        }
        std::fs::create_dir_all(path.parent().unwrap())?;
        let part = path.with_extension("part");
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).truncate(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&part)?.write_all(&serde_json::to_vec(self)?)?;
        std::fs::rename(part, path)
    }

    fn keep(&self, path: &std::path::Path) {
        if let Err(e) = self.save(path) {
            eprintln!("couldn't save waiting messages: {e}");
        }
    }

    fn flush(&mut self, path: &std::path::Path, now: u64, mut send: impl FnMut(&str) -> Option<i32>) {
        while let Some(text) = self.answers.front() {
            if now < self.limited_until { break; }
            match send(text) {
                Some(0 | crate::control::SAY_REFUSED) => self.limited_until = 0,
                Some(crate::control::SAY_LIMITED) => {
                    self.limited_until = now + 60;
                    self.keep(path);
                    break;
                }
                _ => break,
            }
            self.answers.pop_front();
            self.keep(path);
        }
    }
}

pub(crate) fn pending_path(name: &str) -> std::path::PathBuf {
    crate::config::path().with_file_name("turns-pending").join(name)
}

/// Says it as the agent: by the session's name when there is one (it follows a rename, which the
/// name on this command's own line can't), else as `name`.
fn say(name: &str, text: &str) -> Option<i32> {
    // After an upgrade current_exe() can end in " (deleted)" on Linux.
    #[cfg(target_os = "linux")]
    let me = "/proc/self/exe";
    #[cfg(not(target_os = "linux"))]
    let me = std::env::current_exe().ok()?;
    let who = crate::chat::own_name().unwrap_or_else(|| name.to_string());
    let mut child = Command::new(me).args(["--from", &who, "say", "--stdin"]).stdin(Stdio::piped()).stdout(Stdio::null()).spawn().ok()?;
    let sent = child.stdin.take().is_some_and(|mut input| input.write_all(text.as_bytes()).is_ok());
    child.wait().ok()?.code().filter(|_| sent)
}

/// Reads what's typed in, on a thread of its own: each line goes on, and an Esc (how `pingpong stop`
/// reaches any agent) sets `stop` at once, while a run is going too, and is never part of a line.
/// shortcut: a key that sends an Esc sequence (an arrow) stops the run too; tell them apart if people type in here.
fn typed_in(mut from: impl Read + Send + 'static, stop: Arc<AtomicBool>) -> mpsc::Receiver<String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let (mut line, mut buf) = (Vec::new(), [0u8; 4096]);
        loop {
            let n = match from.read(&mut buf) {
                Ok(n) => n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(_) => 0,
            };
            for &b in &buf[..n] {
                match b {
                    0x1b => stop.store(true, Ordering::SeqCst),
                    b'\n' => {
                        if tx.send(String::from_utf8_lossy(&std::mem::take(&mut line)).into_owned()).is_err() {
                            return;
                        }
                    }
                    b => line.push(b),
                }
            }
            if n == 0 {
                if !line.is_empty() {
                    let _ = tx.send(String::from_utf8_lossy(&line).into_owned());
                }
                return;
            }
        }
    });
    rx
}

/// The loop. Returns the exit status (it ends when its input does).
pub fn run(name: &str, command: &[String]) -> i32 {
    let stays = command.first().is_some_and(|w| w == STAY);
    let mut kept: Option<Staying> = None;
    let Some((program, first)) = command[stays as usize..].split_first() else {
        eprintln!("pingpong: pingpong turns NAME COMMAND...: each message for NAME is one run of COMMAND with the message as its last argument; what it prints is said in the chat");
        return 1;
    };
    // (a terminal's line editing cuts a typed line at 4096 bytes: off, so a long message arrives whole)
    #[cfg(unix)]
    let _ = Command::new("stty").arg("-icanon").stderr(Stdio::null()).status();
    // (what one run may take and print: from the agent's start, else the settings)
    let limits = Limits::parse(&std::env::var(crate::limits::ENV).unwrap_or_default()).over(Limits::from_settings(&crate::config::Config::load().settings));
    let timeout = Turns.timeout(&limits);
    let stop = Arc::new(AtomicBool::new(false));
    let what = if stays { "goes to one program that stays up" } else { "is one run of" };
    println!("This is {name}. Each message addressed to @{name} {what}: {}", command[stays as usize..].join(" "));
    if !crate::chat::good_name(name) { return 1; }
    let input = typed_in(std::io::stdin(), stop.clone());
    let who = || crate::chat::own_name().unwrap_or_else(|| name.to_owned());
    let helper = matches!(std::path::Path::new(program).file_name().and_then(|n| n.to_str()), Some("pingpong-api" | "pingpong-codex")) && first == ["ask", name];
    let mut arguments = first.to_vec();
    let path = pending_path(&who());
    let mut pending = match Pending::load(&path) {
        Ok(p) => p,
        Err(e) => {
            eprintln!("cannot read waiting messages: {e}");
            return 1;
        }
    };
    let mut retry = Instant::now();
    let mut resend = retry;
    println!("{READY}");
    loop {
        if !pending.answers.is_empty() && Instant::now() >= resend {
            let path = pending_path(&who());
            pending.flush(&path, crate::chat::now(), |text| say(name, text));
            resend = Instant::now() + Duration::from_secs(5);
        }
        let raw = if !pending.messages.is_empty() && (!pending.down || Instant::now() >= retry) {
            pending.messages.pop_front().unwrap()
        } else {
            match input.recv_timeout(Duration::from_secs(1)) {
                Ok(line) if pending.down => {
                    let path = pending_path(&who());
                    pending.messages.push_back(line);
                    pending.keep(&path);
                    continue;
                }
                Ok(line) => line,
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
                Err(mpsc::RecvTimeoutError::Timeout) => continue,
            }
        };
        let (line, id) = crate::chat::split_id(&raw);
        let current = who();
        let path = pending_path(&current);
        if helper && arguments[1] != current {
            if let Some(mut up) = kept.take() { up.end(); }
            arguments[1] = current;
        }
        let first = arguments.as_slice();
        match typed(line) {
            Typed::Skip(why) => {
                if why != "empty" {
                    println!("> {line}\n[no reply: {why}]");
                }
            }
            Typed::Welcome => pending.answers.push_back(format!("{} is here.", who())),
            Typed::Message => {
                println!("> {line}");
                // (noted before the run: one cut off halfway isn't started a second time)
                if id.is_some_and(|id| !crate::chat::first_run(&crate::chat::own_name().unwrap_or_else(|| name.to_string()), id)) {
                    pending.keep(&path);
                    println!("[no reply: it was run for this message already]");
                    continue;
                }
                // (a stop while nothing ran was for nothing)
                stop.store(false, Ordering::SeqCst);
                println!("{RUNNING}");
                let (mut tries, most) = (1, 1 + limits.retries.unwrap_or(0));
                let ran = loop {
                    let bytes = limits.output.unwrap_or(0) as usize;
                    let ran = if stays {
                        ask_staying(&mut kept, program, first, line.trim(), timeout, bytes, &stop)
                    } else {
                        let mut c = Command::new(program);
                        c.args(first).arg(line.trim());
                        crate::limits::run(c, timeout, bytes, &stop)
                    };
                    if unavailable(&ran) || tries >= most || !failed(&ran) || !pause(&stop) {
                        break ran;
                    }
                    tries += 1;
                    println!("[the run failed: try {tries} of {most}]");
                };
                if unavailable(&ran) && !stop.load(Ordering::SeqCst) {
                    if let Some(mut up) = kept.take() { up.end(); }
                    pending.messages.push_front(line.to_string());
                    if !pending.down {
                        let note = "Waiting for provider usage to reset or sign-in to be restored. Messages are saved and will be retried automatically.";
                        println!("{note}");
                        pending.answers.push_back(note.to_string());
                    }
                    pending.down = true;
                    pending.keep(&path);
                    retry = Instant::now() + Duration::from_secs(60);
                    continue;
                }
                pending.down = false;
                let again = if tries > 1 && failed(&ran) && !stop.load(Ordering::SeqCst) { format!(" (tried {tries} times)") } else { String::new() };
                let stopped = failed(&ran) && stop.load(Ordering::SeqCst); // (between two tries)
                let reply = match ran {
                    _ if stopped => Some("stopped".into()),
                    Ok(r) if r.stopped => Some("stopped".into()),
                    Ok(r) if r.late => Some(format!("(the run was stopped: it passed its time limit of {} min)\n{}", timeout.unwrap_or_default().as_secs() / 60, r.out).trim().to_string()),
                    Ok(r) => answer(r.ok, &r.out, &r.err),
                    Err(e) => Some(format!("(no answer: {program} can't be run: {e})")),
                };
                match reply {
                    Some(r) => {
                        let r = r + &again;
                        println!("{r}\n");
                        pending.answers.push_back(r);
                    }
                    None => println!("[nothing to say]\n"),
                }
                println!("{READY}");
            }
        }
        pending.keep(&path);
        resend = Instant::now();
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_is_final_but_a_missing_window_is_retried() {
        let path = std::env::temp_dir().join(crate::control::token());
        let mut p = Pending::default();
        p.answers.extend(["refused".to_owned(), "next".to_owned()]);
        let mut tried = Vec::new();
        p.flush(&path, 1, |text| {
            tried.push(text.to_owned());
            Some(if text == "refused" { crate::control::SAY_REFUSED } else { 1 })
        });
        let mut p = Pending::load(&path).unwrap();
        p.flush(&path, 1, |_| None);
        p.flush(&path, 1, |_| Some(crate::control::SAY_LIMITED));
        let mut p = Pending::load(&path).unwrap();
        p.flush(&path, 60, |_| panic!("too soon"));
        p.flush(&path, 61, |text| { tried.push(text.to_owned()); Some(0) });
        assert_eq!(tried, ["refused", "next", "next"]);
        assert!(!path.exists());
    }

    #[test]
    fn a_report_starts_no_turn_and_a_message_does() {
        assert_eq!(typed("  "), Typed::Skip("empty"));
        assert_eq!(typed("You are \"wren\", an agent in pingpong's chat, which the user reads"), Typed::Welcome);
        for l in ["[chat: done by onix] it's in", "[chat] 3 new: run pingpong inbox", "[chat: from pingpong] Your standing instructions have changed", "[chat: merged by claude] ok"] {
            assert_eq!(typed(l), Typed::Skip("a report"), "{l}");
        }
        // (a branch sent back is work to do, not a report: wren sat on one for half an hour)
        for l in ["[chat: sent back by claude] the base is wrong", "[chat: order from claude] @wren build it", "[chat: from you@desk] hello", "[chat: answer from you@desk] push? -> yes"] {
            assert_eq!(typed(l), Typed::Message, "{l}");
        }
    }

    #[test]
    fn a_session_shows_whether_a_run_is_going() {
        let start = format!("This is kite.\n{READY}\n");
        assert_eq!(at_work(&start), Some(false));
        // (what's typed in meanwhile shows below it)
        let going = format!("{start}> build it\n{RUNNING}\n[chat: from you@desk] and [ready] this\n\n");
        assert_eq!(at_work(&going), Some(true));
        assert_eq!(at_work(&format!("{going}built\n\n{READY}\n")), Some(false));
        assert_eq!(at_work("> build it\n"), None);
    }

    #[test]
    fn only_failed_provider_requests_signal_an_outage() {
        let r = |ok| Ok(Ran { ok, late: false, stopped: false, out: String::new(), err: "Please sign in again".into() });
        assert!(unavailable(&r(false)));
        assert!(!unavailable(&r(true)));
    }

    #[test]
    fn a_run_is_tried_again_only_when_it_gave_no_answer() {
        let ran = |ok, late, stopped, out: &str| Ok(Ran { ok, late, stopped, out: out.into(), err: "boom".into() });
        assert!(failed(&ran(false, false, false, " \n")) && failed(&ran(false, true, false, "half")) && failed(&Err(std::io::Error::other("gone"))));
        assert!(!failed(&ran(true, false, false, "")) && !failed(&ran(false, false, false, "no")) && !failed(&ran(false, false, true, "")));
    }

    #[test]
    fn what_a_run_printed_is_the_answer() {
        assert_eq!(answer(true, " hello\n", "noise"), Some("hello".into()));
        assert_eq!(answer(false, "partial", "boom"), Some("partial".into()));
        assert_eq!(answer(true, "-\n", ""), None);
        assert_eq!(answer(false, "", "boom\n"), Some("(no answer: boom)".into()));
        assert_eq!(answer(true, "", ""), Some("(no answer: the run printed nothing)".into()));
    }

    /// A stand-in that stays up, as a shell script: `up` is what it does with each line it's given, and
    /// a run of its own prints "alone: MESSAGE". `starts` in its folder has a line for each start.
    #[cfg(unix)]
    fn standin(folder: &std::path::Path, up: &str) -> Vec<String> {
        let script = format!("cd {} || exit 1\n[ \"$1\" = --stay ] || {{ echo \"alone: $1\"; exit; }}\necho up >>starts\nwhile read -r line; do\n{up}\ndone", folder.display());
        ["-c", &script, "standin"].map(String::from).to_vec()
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_stays_up_is_started_again_when_it_breaks_off() {
        let folder = tempfile_dir("staying");
        let starts = || std::fs::read_to_string(folder.join("starts")).unwrap_or_default().lines().count();
        let stop = AtomicBool::new(false);
        let ask = |kept: &mut Option<Staying>, up: &str, message: &str| ask_staying(kept, "sh", &standin(&folder, up), message, Some(Duration::from_secs(20)), 1000, &stop).unwrap();

        // two messages, one start; what isn't an answer is passed over, and a refusal isn't a crash
        let fine = r#"echo noise; case "$line" in *no*) echo '{"error":"not that"}';; *) echo '{"answer":"done"}';; esac"#;
        let mut kept = None;
        assert_eq!(ask(&mut kept, fine, "one").out, "done");
        let refused = ask(&mut kept, fine, "no");
        assert_eq!((refused.ok, refused.err.as_str(), ask(&mut kept, fine, "two").out.as_str(), starts()), (false, "not that", "done", 1));
        // gone between two messages: the next starts it again, and isn't told that anything broke
        kept.as_mut().unwrap().end();
        assert_eq!((ask(&mut kept, r#"case "$line" in *broke*) echo '{"answer":"told"}';; *) echo '{"answer":"plain"}';; esac"#, "three").out.as_str(), starts()), ("plain", 2));
        kept.as_mut().unwrap().end();

        // breaks off at its first message only: given it again, with the word that it was
        let once = r#"[ -e broke ] || { touch broke; exit 1; }; case "$line" in *"broke while"*four*) echo '{"answer":"finished"}';; esac"#;
        let mut kept = None;
        assert_eq!((ask(&mut kept, once, "four").out.as_str(), starts()), ("finished", 4));
        kept.as_mut().unwrap().end();

        // never stays up: a run of its own, after two starts
        let mut kept = None;
        let alone = ask(&mut kept, "exit 1", "five");
        assert!(alone.ok && alone.out.trim() == format!("alone: {AGAIN}five") && kept.is_none(), "{}", alone.out);
        assert_eq!(starts(), 6);

        // a stop and the time limit end it
        let mut kept = None;
        stop.store(true, Ordering::SeqCst);
        assert!(ask(&mut kept, "sleep 30", "six").stopped && kept.as_mut().unwrap().ended());
        stop.store(false, Ordering::SeqCst);
        let late = ask_staying(&mut kept, "sh", &standin(&folder, "sleep 30"), "seven", Some(Duration::from_millis(300)), 1000, &stop).unwrap();
        assert!(late.late && kept.as_mut().unwrap().ended());
        let blocked = ["-c".to_string(), "exec sleep 30".to_string()];
        let late = ask_staying(&mut kept, "sh", &blocked, &"x".repeat(1024 * 1024), Some(Duration::from_millis(300)), 1000, &stop).unwrap();
        assert!(late.late && kept.as_mut().unwrap().ended());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[cfg(unix)]
    fn tempfile_dir(name: &str) -> std::path::PathBuf {
        let folder = std::env::temp_dir().join(format!("pingpong-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// What's typed a byte at a time, as a terminal gives it, each when the test says.
    struct Keys(mpsc::Receiver<&'static [u8]>);
    impl Read for Keys {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let Ok(keys) = self.0.recv() else { return Ok(0) };
            buf[..keys.len()].copy_from_slice(keys);
            Ok(keys.len())
        }
    }

    #[test]
    fn an_esc_sets_stop_and_never_gets_into_a_line() {
        let (keys, rx) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let lines = typed_in(Keys(rx), stop.clone());
        keys.send(b"[chat: from you@desk] bu".as_slice()).unwrap();
        keys.send(b"ild it\n").unwrap();
        assert_eq!(lines.recv().unwrap(), "[chat: from you@desk] build it");
        assert!(!stop.load(Ordering::SeqCst));
        // (both in one read: the stop, then the next message)
        keys.send(b"\x1b[chat: done by onix] it's in\nlast").unwrap();
        let next = lines.recv().unwrap();
        assert!(stop.load(Ordering::SeqCst));
        assert_eq!((next.as_str(), typed(&next)), ("[chat: done by onix] it's in", Typed::Skip("a report")));
        drop(keys);
        assert_eq!((lines.recv().unwrap().as_str(), lines.recv().is_err()), ("last", true));
    }
}
