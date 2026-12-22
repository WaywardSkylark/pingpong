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
