// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong turns` through the real binary: a stop (Esc) ends the run that's going, with what it
//! started, and doesn't change what the next message is taken for.
#![cfg(target_os = "linux")]
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn until(what: &str, mut yes: impl FnMut() -> bool) {
    let end = Instant::now() + Duration::from_secs(20);
    while !yes() {
        assert!(Instant::now() < end, "timed out: {what}");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_stop_ends_the_run_and_a_report_after_it_starts_none() {
    let dir = std::env::temp_dir().join(format!("pp-turns-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // a stand-in window, which keeps what the command says to it
    let window = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    std::fs::write(dir.join("control"), format!("{} tok\n", window.local_addr().unwrap().port())).unwrap();
    let heard = Arc::new(Mutex::new(String::new()));
    let hears = heard.clone();
    std::thread::spawn(move || {
        for tcp in window.incoming() {
            let (mut tcp, mut request) = (tcp.unwrap(), String::new());
            let _ = tcp.read_to_string(&mut request);
            hears.lock().unwrap().push_str(&request);
            let _ = tcp.write_all(b"ok\n");
        }
    });
    // each run is noted; one told "long" starts another program and waits for it
    let script = r#"echo "$1" >> runs; case "$1" in *long*) sleep 300 & echo $! > child; wait; echo ended-by-itself;; *) echo short-answer;; esac"#;
    let mut turns = Command::new(env!("CARGO_BIN_EXE_pingpong"))
        .args(["turns", "kite", "sh", "-c", script, "sh"])
        .current_dir(&dir)
        .env("PINGPONG_CONFIG_DIR", &dir)
        .env("HOME", &dir)
        .env_remove("TMUX")
        .env_remove("PINGPONG_AGENT")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let mut keys = turns.stdin.take().unwrap();
    let (runs, said) = (|| std::fs::read_to_string(dir.join("runs")).unwrap_or_default(), || heard.lock().unwrap().clone());

    keys.write_all(b"[chat: from you@desk] a long job\n").unwrap();
    let child = || std::fs::read_to_string(dir.join("child")).unwrap_or_default().trim().to_string();
    until("the run starts", || !child().is_empty());
    let started = std::path::PathBuf::from("/proc").join(child());
    assert!(started.exists());
    keys.write_all(b"\x1b").unwrap();
    until("the stop is said", || said().contains("stopped"));
    until("what the run started has ended", || !started.exists());

    // a stop while nothing runs, then a report: no run of it, and the next message is run as ever
    keys.write_all(b"\x1b").unwrap();
    std::thread::sleep(Duration::from_millis(200));
    keys.write_all(b"[chat: done by onix] it's in\n[chat: from you@desk] a quick one\n").unwrap();
    until("the next message is answered", || said().contains("short-answer"));
    assert_eq!(runs(), "[chat: from you@desk] a long job\n[chat: from you@desk] a quick one\n");
    assert!(!said().contains("ended-by-itself"), "a stopped run's answer isn't said");
    drop(keys);
    assert!(turns.wait().unwrap().success());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_run_that_crashed_is_tried_again_as_often_as_it_may() {
    let dir = std::env::temp_dir().join(format!("pp-retries-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // each run is noted; one told "flaky" crashes until its third time, one told "broken" always
    let script = r#"echo "$1" >> runs; case "$1" in *flaky*) [ $(grep -c flaky runs) -ge 3 ] && echo fine || exit 7;; *broken*) echo no >&2; exit 7;; *) echo wrong; exit 7;; esac"#;
    let out = Command::new("sh")
        .args(["-c", r#"printf '%s\n' 'a flaky one' 'a broken one' 'one that answers and fails' | "$0" turns kite sh -c "$1" sh"#, env!("CARGO_BIN_EXE_pingpong"), script])
        .current_dir(&dir)
        .env("PINGPONG_CONFIG_DIR", &dir)
        .env("PINGPONG_LIMITS", "retries=2")
        .env("HOME", &dir)
        .env_remove("TMUX")
        .env_remove("PINGPONG_AGENT")
        .output()
        .unwrap();
    let (runs, said) = (std::fs::read_to_string(dir.join("runs")).unwrap(), String::from_utf8_lossy(&out.stdout).to_string());
    let count = |what: &str| runs.lines().filter(|l| l.contains(what)).count();
    assert_eq!((count("flaky"), count("broken"), count("answers")), (3, 3, 1), "{said}");
    assert!(said.contains("\nfine\n") && said.contains("(no answer: no) (tried 3 times)") && said.contains("\nwrong\n"), "{said}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audit_unsent_long_answer_survives_restart_without_rerunning() {
    let dir = std::env::temp_dir().join(format!("pp-unsent-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let run = |input: &[u8]| {
        let mut p = Command::new(env!("CARGO_BIN_EXE_pingpong"))
            .args(["turns", "kite", "sh", "-c", "echo run >> runs; yes 'long answer' | head -300", "sh"])
            .current_dir(&dir).env("PINGPONG_CONFIG_DIR", &dir).env("HOME", &dir)
            .env_remove("TMUX").env_remove("PINGPONG_AGENT")
            .stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
        p.stdin.take().unwrap().write_all(input).unwrap();
        assert!(p.wait().unwrap().success());
    };
    run(b"first\n");
    let window = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    std::fs::write(dir.join("control"), format!("{} tok\n", window.local_addr().unwrap().port())).unwrap();
    let heard = Arc::new(Mutex::new(String::new()));
    let saved = heard.clone();
    std::thread::spawn(move || {
        for socket in window.incoming() {
            let mut s = socket.unwrap();
            let mut request = String::new();
            s.read_to_string(&mut request).unwrap();
            saved.lock().unwrap().push_str(&request);
            let _ = s.write_all(b"ok\n");
        }
    });
    run(b"");
    run(b"");
    assert_eq!(std::fs::read_to_string(dir.join("runs")).unwrap(), "run\n");
    assert_eq!(heard.lock().unwrap().matches("long answer").count(), 300);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn audit_a_provider_outage_keeps_the_original_message() {
    let dir = std::env::temp_dir().join(format!("pp-outage-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let script = r#"echo "$1" >> runs
if [ ! -e back ]; then echo "You've hit your usage limit" >&2; exit 1; fi
echo finished"#;
    for n in 0..2 {
        let mut p = Command::new(env!("CARGO_BIN_EXE_pingpong"))
            .args(["turns", "kite", "sh", "-c", script, "sh"])
            .current_dir(&dir).env("PINGPONG_CONFIG_DIR", &dir).env("HOME", &dir)
            .env_remove("TMUX").env_remove("PINGPONG_AGENT")
            .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        if n == 0 {
            p.stdin.take().unwrap().write_all(b"kept\n").unwrap();
        }
        let out = p.wait_with_output().unwrap();
        assert!(out.status.success());
        std::fs::write(dir.join("back"), "").unwrap();
    }
    assert_eq!(std::fs::read_to_string(dir.join("runs")).unwrap(), "kept\nkept\n");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_renamed_queue_stays_with_the_agent_during_an_outage() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("pp-held-rename-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("tmux"), "#!/bin/sh\ncat session\n").unwrap();
    std::fs::set_permissions(dir.join("tmux"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::write(dir.join("session"), "pp-kite").unwrap();
    let mut p = Command::new(env!("CARGO_BIN_EXE_pingpong"))
        .args(["turns", "kite", "sh", "-c", "echo 'not signed in' >&2; exit 1", "sh"])
        .current_dir(&dir).env("PINGPONG_CONFIG_DIR", &dir).env("HOME", &dir)
        .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
        .env("TMUX", "fake").env_remove("PINGPONG_STAGING").env_remove("PINGPONG_AGENT")
        .stdin(Stdio::piped()).stdout(Stdio::null()).spawn().unwrap();
    let mut input = p.stdin.take().unwrap();
    input.write_all(b"first\n").unwrap();
    let old = dir.join("turns-pending/kite");
    let new = dir.join("turns-pending/robin");
    until("held request", || old.exists());
    std::fs::rename(&old, &new).unwrap();
    std::fs::write(dir.join("session"), "pp-robin").unwrap();
    input.write_all(b"second\n").unwrap();
    drop(input);
    assert!(p.wait().unwrap().success());
    assert!(!old.exists());
    let saved: serde_json::Value = serde_json::from_slice(&std::fs::read(new).unwrap()).unwrap();
    assert_eq!(saved["messages"], serde_json::json!(["first", "second"]));
    let _ = std::fs::remove_dir_all(dir);
}
