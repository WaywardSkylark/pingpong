// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong done|failed|blocked --help` shows that command's help without closing or contacting
//! anything, and a bogus option is refused before the window is asked.
#![cfg(not(windows))]
use std::path::{Path, PathBuf};
use std::process::Command;

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("pp-done-help-{}-{now}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &Path, args: &[&str]) -> (bool, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_pingpong"))
        .args(args)
        .env("PINGPONG_CONFIG_DIR", dir)
        .env_remove("TMUX")
        .env_remove("PINGPONG_AGENT")
        .output()
        .unwrap();
    (out.status.success(), String::from_utf8_lossy(&out.stdout).to_string() + &String::from_utf8_lossy(&out.stderr))
}

fn assert_help_only(said: &str, entries: &[&str], case: &str) {
    for entry in entries {
        assert!(said.contains(entry), "{case}: missing help entry {entry:?}: {said}");
    }
    assert!(!said.contains("isn't running"), "{case}: contacted a window: {said}");
    assert!(!said.contains("pingpong: "), "{case}: printed an error: {said}");
    assert!(!said.contains("is not an option"), "{case}: refused an option: {said}");
    assert!(!said.contains("closed"), "{case}: closed something: {said}");
}

#[test]
fn help_shows_the_commands_help_without_closing_anything() {
    let dir = TempDir::new("help");
    assert!(!dir.0.join("control").exists());

    let (ok, said) = run(&dir.0, &["--from", "sbx-done", "done", "--help"]);
    assert!(ok, "done --help: {said}");
    assert_help_only(&said, &["pingpong done [ID] SUMMARY"], "done --help");

    let (ok, said) = run(&dir.0, &["--from", "sbx-done", "failed", "--help"]);
    assert!(ok, "failed --help: {said}");
    assert_help_only(&said, &["pingpong failed [ID] WHY", "--no-report: the person only"], "failed --help");

    let (ok, said) = run(&dir.0, &["--from", "sbx-done", "blocked", "-h"]);
    assert!(ok, "blocked -h: {said}");
    assert_help_only(&said, &["pingpong blocked [ID] WHY", "stays open, marked blocked"], "blocked -h");

    let (ok, said) = run(&dir.0, &["--from", "sbx-done", "done", "--help", "extra"]);
    assert!(ok, "done --help extra: {said}");
    assert_help_only(&said, &["pingpong done [ID] SUMMARY"], "done --help extra");

    // help comes before the agent guard, so a person with no --from and no agent session gets it too
    let (ok, said) = run(&dir.0, &["done", "--help"]);
    assert!(ok, "done --help with no agent: {said}");
    assert_help_only(&said, &["pingpong done [ID] SUMMARY"], "done --help with no agent");

    assert!(!dir.0.join("control").exists());
}

#[test]
fn a_bogus_option_is_refused_without_asking_the_window() {
    let dir = TempDir::new("refused");
    assert!(!dir.0.join("control").exists());
    for (args, bad) in [
        (&["--from", "sbx-done", "done", "--bogus"][..], "--bogus"),
        (&["--from", "sbx-done", "failed", "-x"][..], "-x"),
        (&["--from", "sbx-done", "blocked", "--whatever"][..], "--whatever"),
    ] {
        let (ok, said) = run(&dir.0, args);
        assert!(!ok, "{args:?}: expected failure: {said}");
        assert!(said.contains("is not an option"), "{args:?}: {said}");
        assert!(said.contains(bad), "{args:?}: missing {bad:?}: {said}");
        assert!(!said.contains("isn't running"), "{args:?}: contacted a window: {said}");
        assert!(!said.contains("closed as failed") && !said.contains("marked "), "{args:?}: closed something: {said}");
    }
    assert!(!dir.0.join("control").exists());
}
