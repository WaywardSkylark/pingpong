// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong cost` as it's run: its own options, and files read where the agents' programs keep them.
#![cfg(unix)]
use std::process::Command;

#[test]
fn what_agents_used_from_their_files() {
    let home = std::env::temp_dir().join(format!("pingpong-cost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&home);
    let (config, session) = (home.join("settings"), "0a0a0a0a-1b1b-2c2c-3d3d-4e4e4e4e4e4e");
    let sessions = home.join(".claude/projects/-work");
    let usage = home.join(".config/pingpong/api/wren");
    for dir in [&config, &usage, &sessions.join(session).join("subagents")] {
        std::fs::create_dir_all(dir).unwrap();
    }
    std::fs::write(config.join("agents"), format!("kite\t/work\t{session}\nwren\t/work\t\tpingpong-api wren\n")).unwrap();
    let now = chrono::Utc::now();
    let reply = |id: &str| format!("{{\"type\":\"assistant\",\"timestamp\":\"{}\",\"message\":{{\"id\":\"{id}\",\"model\":\"claude-opus-5-6\",\"usage\":{{\"input_tokens\":10,\"output_tokens\":5}}}}}}\n", now.to_rfc3339());
    // (zero bytes in the middle, as after a sudden stop: what follows counts too)
    let text = format!("{{\"type\":\"api-request-route\",\"credential\":\"login\"}}\n{}{}{}{}", reply("a"), "\0".repeat(5000), reply("b"), reply("c"));
    std::fs::write(sessions.join(format!("{session}.jsonl")), text).unwrap();
    std::fs::write(sessions.join(session).join("subagents/agent-1.jsonl"), reply("d")).unwrap();
    std::fs::write(usage.join("usage"), format!("{{\"time\": {}, \"model\": \"deepseek-flash\", \"input\": 1000000, \"output\": 0}}\n", now.timestamp())).unwrap();
    let run = |args: &[&str]| {
        let mut c = Command::new(env!("CARGO_BIN_EXE_pingpong"));
        for name in ["PINGPONG_AGENT", "TMUX", "TMUX_PANE", "CLAUDE_CONFIG_DIR", "XDG_CONFIG_HOME"] {
            c.env_remove(name);
        }
        let out = c.args(args).env("PINGPONG_CONFIG_DIR", &config).env("HOME", &home).env("TMUX_TMPDIR", &home).output().unwrap();
        (out.status.success(), String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr))
    };
    let (ok, said) = run(&["cost", "--by", "agent", "--since", "1d"]);
    assert!(ok && said.starts_with("by agent, the last 1d, this machine's agents\nwren\n    1.0M in, 0 out, 1 answers: about $0.30 estimated\nkite\n    40 in, 20 out, 4 answers: subscription\n"), "{said}");
    assert!(run(&["--from", "wren", "cost", "add", "wren", "in=5", "out=1", "usd=0.5"]).0);
    let (ok, said) = run(&["cost", "--by", "model", "--json"]);
    let v: serde_json::Value = serde_json::from_str(&said).unwrap_or_else(|e| panic!("{e}: {said}"));
    assert!(ok && v["by"] == "model" && v["rows"].as_array().unwrap().len() == 3 && v["total"]["reported_usd"] == 0.5 && v["total"]["answers"] == 6, "{said}");
    assert!(!run(&["cost", "--by", "colour"]).0);
    // what was read is kept, and only what's new is read: the start, changed in place, isn't looked at
    let file = sessions.join(format!("{session}.jsonl"));
    let kite = |run: &dyn Fn(&[&str]) -> (bool, String)| {
        let v: serde_json::Value = serde_json::from_str(&run(&["cost", "--by", "agent", "--json"]).1).unwrap();
        v["rows"].as_array().unwrap().iter().find(|r| r["agent"] == "kite").map(|r| r["answers"].as_u64().unwrap())
    };
    let old = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, old.replace("\"id\":\"a\"", "\"id\":\"z\"") + &reply("a") + &reply("e")).unwrap();
    assert_eq!(kite(&run), Some(5));
    // a file that got shorter is read again from its start, and one that's gone counts no more
    std::fs::write(&file, reply("f")).unwrap();
    assert_eq!(kite(&run), Some(2));
    std::fs::write(config.join("cost-read.json"), "{\"version\":1,\"files\":{\"x").unwrap();
    assert_eq!(kite(&run), Some(2));
    std::fs::remove_file(&file).unwrap();
    assert_eq!(kite(&run), Some(1));
    let _ = std::fs::remove_dir_all(&home);
}
