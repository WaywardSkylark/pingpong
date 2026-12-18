// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong turns NAME COMMAND...`: an agent out of any program that answers one message per run.
//! It is what runs in the agent's tmux session (`pingpong agent start NAME --turns "COMMAND"`): each
//! message pingpong types in is one run of COMMAND with the message as its last argument, and what
//! the run prints is said in the chat as NAME. Keeping a conversation between runs is the program's
//! own business (its session flag, a file).

use std::io::BufRead;
use std::process::{Command, Stdio};

/// The most of an answer that's said (pingpong say makes a shared file of anything long).
const ANSWER_MAX: usize = 6000;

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
    let out = stdout.trim();
    if out == "-" {
        return None;
    }
    if !out.is_empty() {
        return Some(out.chars().take(ANSWER_MAX).collect());
    }
    let why: String = stderr.trim().chars().take(300).collect();
    Some(if ok && why.is_empty() { "(no answer: the run printed nothing)".into() } else { format!("(no answer: {})", if why.is_empty() { "the run failed and said nothing" } else { &why }) })
}

/// Says it as the agent: by the session's name when there is one (it follows a rename, which the
/// name on this command's own line can't), else as `name`.
fn say(name: &str, text: &str) {
    let me = std::env::current_exe().unwrap_or_else(|_| "pingpong".into());
    let who = crate::chat::own_name().unwrap_or_else(|| name.to_string());
    let _ = Command::new(me).args(["--from", &who, "say", text]).stdin(Stdio::null()).stdout(Stdio::null()).status();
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
    println!("This is {name}. Each message addressed to @{name} is one run of: {}", command.join(" "));
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        match typed(&line) {
            Typed::Skip(why) => {
                if why != "empty" {
                    println!("> {line}\n[no reply: {why}]");
                }
            }
            Typed::Welcome => say(name, &format!("{} is here.", crate::chat::own_name().unwrap_or_else(|| name.to_string()))),
            Typed::Message => {
                println!("> {line}");
                let reply = match Command::new(program).args(first).arg(line.trim()).stdin(Stdio::null()).output() {
                    Ok(o) => answer(o.status.success(), &String::from_utf8_lossy(&o.stdout), &String::from_utf8_lossy(&o.stderr)),
                    Err(e) => Some(format!("(no answer: {program} can't be run: {e})")),
                };
                match reply {
                    Some(r) => {
                        println!("{r}\n");
                        say(name, &r);
                    }
                    None => println!("[nothing to say]\n"),
                }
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
        assert_eq!(typed("You are \"wailmer\", an agent in pingpong's chat, which the user reads"), Typed::Welcome);
        for l in ["[chat: done by onix] it's in", "[chat] 3 new: run pingpong inbox", "[chat: from pingpong] Your standing instructions have changed", "[chat: merged by claude] ok"] {
            assert_eq!(typed(l), Typed::Skip("a report"), "{l}");
        }
        // (a branch sent back is work to do, not a report: wailmer sat on one for half an hour)
        for l in ["[chat: sent back by claude] the base is wrong", "[chat: order from claude] @wailmer build it", "[chat: from you@desk] hello", "[chat: answer from you@desk] push? -> yes"] {
            assert_eq!(typed(l), Typed::Message, "{l}");
        }
    }

    #[test]
    fn what_a_run_printed_is_the_answer() {
        assert_eq!(answer(true, " hello\n", "noise"), Some("hello".into()));
        assert_eq!(answer(false, "partial", "boom"), Some("partial".into()));
        assert_eq!(answer(true, "-\n", ""), None);
        assert_eq!(answer(false, "", "boom\n"), Some("(no answer: boom)".into()));
        assert_eq!(answer(true, "", ""), Some("(no answer: the run printed nothing)".into()));
        assert_eq!(answer(true, &"x".repeat(7000), "").map(|a| a.len()), Some(ANSWER_MAX));
    }
}
