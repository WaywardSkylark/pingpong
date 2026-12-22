// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong sandbox-run` for real: a home folder made for the test, and a shell script as the agent.
#![cfg(target_os = "linux")]
use std::path::{Path, PathBuf};
use std::process::Command;

/// A home with a key, a sign-in, pingpong's settings, a project and another agent's folder. (Not under
/// /tmp: that is the sandbox's own, so nothing in it would show there anyway.)
fn home(name: &str) -> PathBuf {
    let h = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("sbx-{name}"));
    let _ = std::fs::remove_dir_all(&h);
    let put = |file: &str, text: &str| {
        let f = h.join(file);
        std::fs::create_dir_all(f.parent().unwrap()).unwrap();
        std::fs::write(f, text).unwrap();
    };
    put(".ssh/id_test", "SECRET-key");
    put(".aws/credentials", "SECRET-aws");
    put(".claude.json", "SECRET-mcp");
    put(".claude/.credentials.json", r#"{"claudeAiOauth":{"accessToken":"short-lived","refreshToken":"SECRET-refresh"}}"#);
    put(".claude/settings.json", "{}");
    put(".claude/history.jsonl", "SECRET-history");
    put(".cache/x", "SECRET-cache");
    put("cfg/control", "1 SECRET-token");
    put("cfg/agents", &format!("other\t{0}/other\t\nsbx-test\t{0}/app\t\n", h.display()));
    put("cfg/files/1-report.md", "a shared report");
    put("other/work.txt", "SECRET-other");
    put("app/a.txt", "mine");
    put("notes.txt", "readable");
    h
}

fn sandboxed(h: &Path, profile: &str, program: &str, script: &str) -> (bool, String) {
    let o = Command::new(env!("CARGO_BIN_EXE_pingpong"))
        .args(["sandbox-run", "sbx-test", &h.join("app").display().to_string(), profile, program, "--", "sh", "-c", script])
        .env("HOME", h)
        .env("PINGPONG_CONFIG_DIR", h.join("cfg"))
        .env("WSL_INTEROP", "/run/WSL/1_interop")
        .env_remove("TMUX")
        .env_remove("CLAUDE_CONFIG_DIR")
        .env_remove("XDG_CONFIG_HOME")
        .output()
        .unwrap();
    (o.status.success(), String::from_utf8_lossy(&o.stdout).to_string() + &String::from_utf8_lossy(&o.stderr))
}

/// Whether this machine can make one (a build machine may have no bubblewrap, or not allow it).
fn can() -> bool {
    let ok = Command::new("bwrap").args(["--ro-bind", "/", "/", "true"]).status().is_ok_and(|s| s.success());
    if !ok {
        eprintln!("skipped: no working bubblewrap here");
    }
    ok
}

#[test]
fn edit_writes_in_its_folder_only() {
    if !can() {
        return;
    }
    let h = home("edit");
    let (ok, out) = sandboxed(&h, "edit", "sh", "pwd; echo new > b.txt && echo wrote; cat ~/notes.txt; echo t > /tmp/t && echo tmp; echo c > ~/.cache/c && echo cache; for f in ~/out.txt ~/notes.txt ~/.bashrc ~/.claude/settings.json ~/cfg/x/y /usr/x; do (echo no > $f) 2>/dev/null && echo ESCAPED $f; done; true");
    assert!(ok && out.contains("wrote") && out.contains("readable") && out.contains("tmp") && out.contains("cache"), "{out}");
    assert!(out.starts_with(&h.join("app").display().to_string()) && !out.contains("ESCAPED"), "{out}");
    assert_eq!(std::fs::read_to_string(h.join("app/b.txt")).unwrap(), "new\n");
    assert_eq!(std::fs::read_to_string(h.join("notes.txt")).unwrap(), "readable");
    assert!(!h.join("out.txt").exists() && !h.join(".bashrc").exists() && !h.join(".cache/c").exists());
}

#[test]
fn read_writes_nothing_of_the_persons() {
    if !can() {
        return;
    }
    let h = home("read");
    let (_, out) = sandboxed(&h, "read", "sh", "cat a.txt; echo t > /tmp/t && echo tmp; echo c > ~/.cache/c; for f in b.txt a.txt ~/out.txt; do (echo no > $f) 2>/dev/null && echo ESCAPED $f; done; true");
    assert!(out.contains("mine") && out.contains("tmp") && !out.contains("ESCAPED"), "{out}");
    assert_eq!(std::fs::read_to_string(h.join("app/a.txt")).unwrap(), "mine");
    assert!(!h.join(".cache/c").exists(), "its cache isn't the person's");
}

#[test]
fn no_secret_can_be_read() {
    if !can() {
        return;
    }
    let h = home("secrets");
    for (profile, program) in [("edit", "sh"), ("read", "sh"), ("edit", "claude")] {
        let (_, out) = sandboxed(&h, profile, program, "grep -rs SECRET ~ /proc/[0-9]*/environ; cat ~/cfg/files/1-report.md; ls -A ~/.ssh ~/other; echo looked");
        assert!(!out.contains("SECRET") && out.contains("a shared report") && out.contains("looked"), "{profile} {program}: {out}");
        // (only Claude Code is given a sign-in, and not what renews it)
        let (_, out) = sandboxed(&h, profile, program, "cat ~/.claude/.credentials.json");
        assert_eq!(out.contains("short-lived"), program == "claude", "{profile} {program}: {out}");
    }
}

#[test]
fn the_chat_is_reached_and_nothing_else_outside() {
    if !can() {
        return;
    }
    let h = home("relay");
    let (_, out) = sandboxed(&h, "read,no-net", "sh", "pingpong note one line; pingpong --from other notes; pingpong send tab ls; pingpong say --file ~/notes.txt; pingpong say hi; echo '{\"tool_name\":\"Bash\",\"tool_input\":{\"command\":\"ls here\"}}' | pingpong audit --record; pingpong audit");
    let log = std::fs::read_to_string(h.join("cfg/audit.log")).unwrap_or_default();
    assert!(log.contains("sbx-test") && log.contains("ls here") && out.contains("pingpong audit isn't there"), "its tool calls are recorded: {log} {out}");
    assert!(out.contains("Noted (1 of") && out.contains("one line"), "{out}");
    assert!(std::fs::read_to_string(h.join("cfg/notes/sbx-test.txt")).unwrap().contains("one line"), "its own notebook, whoever it says it is");
    assert!(out.contains("pingpong send isn't there for an agent in a sandbox") && out.contains("--file isn't there"), "{out}");
    assert!(out.contains("pingpong isn't running") || out.contains("the window"), "the relay asked the (missing) window: {out}");
    // no way round it: other programs' sockets, Windows programs, the network
    let (_, out) = sandboxed(&h, "read,no-net", "sh", "ls -A /run /tmp; [ -e /mnt/c/Windows ] && timeout 5 /mnt/c/Windows/System32/cmd.exe /c echo ESCAPED; tmux ls 2>&1; ls /sys/class/net; cat /proc/net/route | wc -l; env | grep -c -E '^(TMUX|WSL_INTEROP|SSH_AUTH_SOCK|DISPLAY)='; true");
    assert!(!out.contains("ESCAPED") && !out.contains("pp-"), "{out}");
    assert!(out.lines().any(|l| l == "0"), "none of those variables: {out}");
}

/// A listed step waits for the person outside: with no window to ask it's refused, never let through.
#[test]
fn a_destructive_step_is_still_asked_about() {
    if !can() {
        return;
    }
    let h = home("steps");
    let step = |command: &str| format!(r#"echo '{{"tool_name":"Bash","tool_input":{{"command":"{command}"}},"cwd":"/x"}}' | pingpong approve --check; echo "status $?""#);
    let (_, out) = sandboxed(&h, "edit", "sh", &step("rm -rf /x/../etc"));
    assert!(out.contains("\"permissionDecision\":\"deny\"") && out.contains("status 0"), "{out}");
    let (_, out) = sandboxed(&h, "edit", "sh", &step("ls"));
    assert_eq!(out.trim(), "status 0", "an ordinary command goes through unasked");
}

/// Whoever asked is gone: what ran outside for it ends too.
#[test]
fn what_nobody_waits_for_any_more_ends() {
    if !can() {
        return;
    }
    let h = home("gone");
    // a window that never answers
    let window = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(h.join("cfg/control"), format!("{} t\n", window.local_addr().unwrap().port())).unwrap();
    let outside = || {
        let o = Command::new("pgrep").args(["-f", "--", "--from sbx-test chat -n 7341"]).output().unwrap();
        String::from_utf8_lossy(&o.stdout).lines().count()
    };
    let comes_to = |n: usize| (0..100).any(|_| outside() == n || { std::thread::sleep(std::time::Duration::from_millis(100)); false });
    std::thread::scope(|t| {
        let agent = t.spawn(|| sandboxed(&h, "read", "sh", "timeout 5 pingpong chat -n 7341; sleep 8"));
        assert!(comes_to(1), "running while it's waited for");
        assert!(comes_to(0) && !agent.is_finished(), "ended once nobody waited, not with the agent");
    });
}
