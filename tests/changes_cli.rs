// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong changes` through the real binary, with a fake window that answers for the task: open, its
//! files come from the audit log; closed with `pingpong done`, they are kept, whatever comes after.
#![cfg(not(windows))]
use std::io::{Read, Write};
use std::process::Command;

#[test]
fn a_tasks_files_are_shown_and_kept_when_it_closes() {
    let dir = std::env::temp_dir().join(format!("pp-changes-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let id = "desk-18ee235d490f54cc-77";
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    std::fs::write(dir.join("control"), format!("{} tok\n", listener.local_addr().unwrap().port())).unwrap();
    std::thread::spawn(move || {
        let mut closed = false;
        for tcp in listener.incoming() {
            let (mut tcp, mut request) = (tcp.unwrap(), String::new());
            tcp.read_to_string(&mut request).unwrap();
            let verb = request.lines().nth(1).unwrap_or("").to_string();
            let answer = match verb.as_str() {
                "close-task" => {
                    closed = true;
                    format!("closed {id}: tidy up\n")
                }
                "task-to-close" => format!("{id}\n"),
                "task" => {
                    let done = if closed { format!(",{{\"time\":{now},\"what\":\"done\"}}") } else { String::new() };
                    format!("{{\"id\":\"{id}\",\"agent\":\"sbx-ch\",\"text\":\"tidy up\",\"state\":\"{}\",\"events\":[{{\"time\":{},\"what\":\"given\"}}{done}]}}\n", if closed { "done" } else { "taken" }, now - 60)
                }
                "tasks" if request.contains("json") => format!("{{\"tasks\":[{{\"id\":\"{id}\",\"agent\":\"sbx-ch\",\"text\":\"tidy up\",\"state\":\"taken\",\"age\":60}}]}}\n"),
                _ => format!("{id}  sbx-ch  from you, 1 min ago, taken  tidy up\n"),
            };
            tcp.write_all(format!("ok\n{answer}").as_bytes()).unwrap();
        }
    });
    let run = |args: &[&str], stdin: &str| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pingpong"));
        c.args(["--from", "sbx-ch"]).args(args).env("PINGPONG_CONFIG_DIR", &dir).env_remove("TMUX").env_remove("PINGPONG_AGENT");
        let mut child = c.stdin(std::process::Stdio::piped()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped()).spawn().unwrap();
        child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
        let out = child.wait_with_output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
    };
    let edit = |file: &str| run(&["audit", "--record"], &format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"Write","tool_input":{{"file_path":"{file}"}}}}"#));
    let (ok, said) = run(&["changes", id], "");
    assert!(!ok && said.contains("isn't an agent of this machine"), "{said}");
    assert!(edit("/w/one.rs").0);
    for args in [&["changes"][..], &["changes", "sbx-ch"], &["changes", id]] {
        let (ok, said) = run(args, "");
        assert!(ok && said.contains("sbx-ch, taken: 1 file\n") && said.contains("  /w/one.rs\n"), "{args:?}: {said}");
    }
    // it changed a file: no done without a report
    let (ok, said) = run(&["done", id, "tidied"], "");
    assert!(!ok && said.contains(&format!("pingpong done {id} \"WHAT CHANGED\"")) && said.contains("  /w/one.rs"), "{said}");
    assert!(!dir.join("changes").exists());
    let (ok, said) = run(&["done", id, "tidied", "--tests", "none", "--results", "none", "--unverified", "all of it"], "");
    assert!(ok, "{said}");
    assert!(dir.join("changes").join(format!("{id}.json")).exists());
    let _ = std::fs::remove_file(dir.join("audit.log"));
    let (_, said) = run(&["changes", id, "--json"], "");
    let v: serde_json::Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
    assert_eq!((&v["tasks"][0]["state"], &v["tasks"][0]["files"][0]), (&"done".into(), &serde_json::json!({ "path": "/w/one.rs", "how": "edited" })));
    assert!(!run(&["changes", "a", "b"], "").0);
    let _ = std::fs::remove_dir_all(&dir);
}
