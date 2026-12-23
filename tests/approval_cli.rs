// SPDX-License-Identifier: GPL-2.0-or-later
//! Explicit provider approvals through the binary and a local stand-in for the window.
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

fn ask(dir: &Path, input: &str) -> String {
    let mut child = Command::new(env!("CARGO_BIN_EXE_pingpong"))
        .args(["--from", "kite", "approve", "--ask"])
        .env_remove("TMUX")
        .env_remove("PINGPONG_AGENT")
        .env_remove("PINGPONG_APPROVAL_CLOCK")
        .env("PINGPONG_CONFIG_DIR", dir)
        .env("HOME", dir)
        .current_dir(dir)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
    child.stdin.take().unwrap().write_all(input.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(out.status.success());
    String::from_utf8(out.stdout).unwrap()
}

#[test]
fn providers_need_an_explicit_yes_even_when_the_hook_is_off() {
    let dir = std::env::temp_dir().join(format!("pp-provider-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("approve-off"), "kite\n").unwrap();
    let input = |what: &str| serde_json::json!({"what":what, "cwd":dir, "why":"to publish"}).to_string();
    assert_ne!(ask(&dir, "{}").trim(), "run");
    assert!(ask(&dir, &input("echo hello")).contains("couldn't be asked"));
    std::fs::write(dir.join(".pingpong-rules"), "push nobody\n").unwrap();
    assert!(ask(&dir, &input("git push")).contains("nobody"));
    std::fs::remove_file(dir.join(".pingpong-rules")).unwrap();
    std::fs::write(dir.join("hosts.toml"), "[settings]\nrules = 'push lead'\n").unwrap();
    let server = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = server.local_addr().unwrap();
    std::fs::write(dir.join("control"), format!("{} test\n", address.port())).unwrap();
    let questions = Arc::new(Mutex::new(Vec::new()));
    let sent = questions.clone();
    let window = std::thread::spawn(move || {
        for stream in server.incoming() {
            let mut socket = stream.unwrap();
            let mut request = String::new();
            socket.read_to_string(&mut request).unwrap();
            if request.is_empty() {
                break;
            }
            let mut words = request.splitn(4, '\n');
            assert_eq!(words.next(), Some("test"));
            let mut seen = sent.lock().unwrap();
            let reply = match words.next().unwrap() {
                "lead-name" => "chief",
                "tasks" => "no open tasks",
                "approve" => {
                    assert_eq!(words.next(), Some("kite"));
                    seen.push(words.next().unwrap().to_string());
                    "step"
                }
                "approve-state" => match seen.len() {
                    1 => "run",
                    2 => "the user refused it",
                    _ => "time ran out",
                },
                other => panic!("unexpected call {other}"),
            };
            write!(socket, "ok\n{reply}").unwrap();
        }
    });
    assert_eq!(ask(&dir, &input("echo hello")).trim(), "run");
    assert!(ask(&dir, &input("git push")).contains("refused"));
    assert!(ask(&dir, &input("git status")).contains("time ran out"));
    drop(std::net::TcpStream::connect(address).unwrap());
    window.join().unwrap();
    let seen = questions.lock().unwrap();
    assert_eq!(seen.len(), 3);
    assert!(seen[0].contains("to publish") && seen[0].ends_with("echo hello"));
    assert!(seen[1].starts_with("lead:") && seen[1].ends_with("git push"));
    let log = std::fs::read_to_string(dir.join("audit.log")).unwrap();
    assert!(log.contains("Approval") && log.contains("allowed: echo hello") && log.contains("nobody"));
    std::fs::remove_dir_all(dir).unwrap();
}
