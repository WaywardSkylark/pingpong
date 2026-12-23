// SPDX-License-Identifier: GPL-2.0-or-later
//! The audit command through the real binary: the hook feeds `audit --record` JSON on standard
//! input (agent, open task and command/file paths are stored), then `audit [NAME]` reads it back.
use pingpong::chat::{Kind, Line};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

fn temp_dir() -> std::path::PathBuf {
    // counted: with a coarse clock two tests starting together read the same time
    static COUNT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    let n = COUNT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("pp-audit-cli-{}-{n}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn run(dir: &std::path::Path, args: &[&str], stdin: Option<&str>) -> (bool, String, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_pingpong"));
    c.args(args)
        .env("PINGPONG_CONFIG_DIR", dir)
        .env_remove("TMUX")
        .env_remove("PINGPONG_AGENT")
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = c.spawn().unwrap();
    if let Some(text) = stdin {
        child.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    }
    let out = child.wait_with_output().unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned(), String::from_utf8_lossy(&out.stderr).into_owned())
}

#[test]
fn audit_records_hooks_and_queries_by_name_since_and_task() {
    let dir = temp_dir();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // a fake window answering the tasks query: --record puts the first task's id in the audit line
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(dir.join("control"), format!("{port} tok\n")).unwrap();
    let server = std::thread::spawn(move || {
        let reply = "ok\ntask-42  sbx-audit  from you@test, 1 min ago, taken  audit this\n";
        let mut requests = Vec::new();
        for _ in 0..4 {
            let (mut tcp, _) = listener.accept().unwrap();
            let mut request = String::new();
            tcp.read_to_string(&mut request).unwrap();
            requests.push(request);
            tcp.write_all(reply.as_bytes()).unwrap();
            tcp.flush().unwrap();
        }
        requests
    });

    let hooks = [
        (r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls -la"}}"#, "Bash", "ls -la"),
        (r#"{"hook_event_name":"PostToolUse","tool_name":"Edit","tool_input":{"file_path":"/tmp/one.rs","old_string":"a","new_string":"b"}}"#, "Edit", "/tmp/one.rs"),
        (r#"{"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{"file_path":"/tmp/two.txt","content":"hi"}}"#, "Write", "/tmp/two.txt"),
        (r#"{"hook_event_name":"PostToolUseFailure","tool_name":"Bash","tool_input":{"command":"false"},"error":"exit status 1"}"#, "Bash", "false"),
    ];
    for (json, _, _) in hooks {
        let (ok, stdout, stderr) = run(&dir, &["--from", "sbx-audit", "audit", "--record"], Some(json));
        assert!(ok, "record failed: {stderr}");
        assert!(stdout.is_empty() && stderr.is_empty(), "record is silent: {stdout:?} {stderr:?}");
    }
    let requests = server.join().unwrap();
    assert_eq!(requests.len(), 4);
    for request in &requests {
        assert!(request.contains("tasks"), "asks the window for tasks: {request:?}");
        assert!(request.contains("agent sbx-audit"), "asks about this agent: {request:?}");
    }
    let log = std::fs::read_to_string(dir.join("audit.log")).unwrap();
    assert_eq!(log.lines().count(), 4, "{log}");
    for (_, tool, detail) in &hooks[..3] {
        assert!(log.lines().any(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            f.len() == 7 && f[1].parse::<u64>().is_ok_and(|t| t >= now) && f[2] == "sbx-audit" && f[3] == "task-42" && f[4] == *tool && f[5] == "ok" && f[6] == *detail
        }), "{tool} {detail}: {log}");
    }
    assert!(log.lines().any(|l| l.split('\t').nth(5) == Some("fail") && l.ends_with("\tfalse")));

    let (ok, out, err) = run(&dir, &["audit", "sbx-audit", "--since", "2h", "--task", "task-42"], None);
    assert!(ok, "query failed: {err}");
    assert_eq!(out.lines().count(), 4, "{out}");
    assert!(out.contains("  sbx-audit  task-42  Bash  ok  ls -la\n")
        && out.contains("  sbx-audit  task-42  Edit  ok  /tmp/one.rs\n")
        && out.contains("  sbx-audit  task-42  Write  ok  /tmp/two.txt\n")
        && out.contains("  sbx-audit  task-42  Bash  fail  false\n"), "{out}");

    let (ok, out, _) = run(&dir, &["audit", "other"], None);
    assert!(ok && out.contains("no audit entries"), "{out}");
    let (ok, out, _) = run(&dir, &["audit", "--task", "another-task"], None);
    assert!(ok && out.contains("no audit entries"), "{out}");
    let (ok, _, err) = run(&dir, &["audit", "--since", "soon"], None);
    assert!(!ok && err.contains("--since wants a span"), "{err}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn record_records_dash_when_the_window_does_not_answer_in_time() {
    let dir = temp_dir();
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    // an open task in chat.log proves it isn't read when the window doesn't answer
    let order = Line {
        id: "task-42".into(),
        time: now.saturating_sub(60),
        from: "you@test".into(),
        human: true,
        kind: Kind::Order,
        to: "sbx-audit".into(),
        text: "audit this".into(),
    };
    std::fs::write(dir.join("chat.log"), format!("{}\n", order.write())).unwrap();

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::fs::write(dir.join("control"), format!("{port} tok\n")).unwrap();
    std::thread::spawn(move || {
        let (mut tcp, _) = listener.accept().unwrap();
        let mut request = String::new();
        let _ = tcp.read_to_string(&mut request);
        // A successful but late answer must be ignored. Start the delay here so a
        // slow binary launch or log write cannot change what the test measures.
        std::thread::sleep(Duration::from_secs(3));
        let _ = tcp.write_all(b"ok\ntask-42  sbx-audit  from you@test, 1 min ago, taken  audit this\n");
    });

    let json = r#"{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{"command":"ls -la"}}"#;
    let (ok, stdout, stderr) = run(&dir, &["--from", "sbx-audit", "audit", "--record"], Some(json));
    assert!(ok, "record failed: {stderr}");
    assert!(stdout.is_empty() && stderr.is_empty(), "record is silent: {stdout:?} {stderr:?}");

    let log = std::fs::read_to_string(dir.join("audit.log")).unwrap();
    assert_eq!(log.lines().count(), 1, "{log}");
    let fields: Vec<&str> = log.lines().next().unwrap().split('\t').collect();
    assert_eq!(fields.len(), 7, "{log}");
    assert_eq!(fields[3], "-", "the audit must not fall back to chat.log: {log}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn load_is_known_with_an_agents_name_before_it() {
    let dir = temp_dir();
    for args in [&["load", "--for", "lunch"][..], &["--from", "wren", "load", "--for", "lunch"]] {
        let (ok, _, err) = run(&dir, args, None);
        assert!(!ok && err.contains("pingpong load [--for build|tests|light]"), "{args:?}: {err}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
