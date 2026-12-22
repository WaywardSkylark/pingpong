// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong turns NAME COMMAND...`: an agent out of any program that answers one message per run.
//! It is what runs in the agent's tmux session (`pingpong agent start NAME --turns "COMMAND"`): each
//! message pingpong types in is one run of COMMAND with the message as its last argument, and what
//! the run prints is said in the chat as NAME. Keeping a conversation between runs is the program's
//! own business (its session flag, a file).

use crate::adapter::{Adapter, Turns};
use crate::limits::{Limits, Ran};
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::time::Duration;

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

/// Says it as the agent: by the session's name when there is one (it follows a rename, which the
/// name on this command's own line can't), else as `name`.
fn say(name: &str, text: &str) {
    let me = std::env::current_exe().unwrap_or_else(|_| "pingpong".into());
    let who = crate::chat::own_name().unwrap_or_else(|| name.to_string());
    let _ = Command::new(me).args(["--from", &who, "say", text]).stdin(Stdio::null()).stdout(Stdio::null()).status();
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
    let Some((program, first)) = command.split_first() else {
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
    println!("This is {name}. Each message addressed to @{name} is one run of: {}", command.join(" "));
    println!("{READY}");
    for line in typed_in(std::io::stdin(), stop.clone()) {
        let (line, id) = crate::chat::split_id(&line);
        match typed(line) {
            Typed::Skip(why) => {
                if why != "empty" {
                    println!("> {line}\n[no reply: {why}]");
                }
            }
            Typed::Welcome => say(name, &format!("{} is here.", crate::chat::own_name().unwrap_or_else(|| name.to_string()))),
            Typed::Message => {
                println!("> {line}");
                // (noted before the run: one cut off halfway isn't started a second time)
                if id.is_some_and(|id| !crate::chat::first_run(&crate::chat::own_name().unwrap_or_else(|| name.to_string()), id)) {
                    println!("[no reply: it was run for this message already]");
                    continue;
                }
                // (a stop while nothing ran was for nothing)
                stop.store(false, Ordering::SeqCst);
                println!("{RUNNING}");
                let (mut tries, most) = (1, 1 + limits.retries.unwrap_or(0));
                let ran = loop {
                    let mut c = Command::new(program);
                    c.args(first).arg(line.trim());
                    let ran = crate::limits::run(c, timeout, limits.output.unwrap_or(0) as usize, &stop);
                    if tries >= most || !failed(&ran) || !pause(&stop) {
                        break ran;
                    }
                    tries += 1;
                    println!("[the run failed: try {tries} of {most}]");
                };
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
                        say(name, &r);
                    }
                    None => println!("[nothing to say]\n"),
                }
                println!("{READY}");
            }
        }
    }
    0
}

#[cfg(test)]
mod tests {
    use super::*;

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
