// SPDX-License-Identifier: GPL-2.0-or-later
//! `.pingpong-checks`: the command a repository says checks a branch, and running it on the branch in
//! a throwaway worktree.
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// The top of the repository a directory is in, by git: None when it isn't in one.
pub fn repo_root(dir: &Path) -> Option<PathBuf> {
    let out = git_command().arg("-C").arg(dir).args(["rev-parse", "--show-toplevel"]).output().ok()?;
    let top = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !top.is_empty()).then(|| PathBuf::from(top))
}

/// A `.pingpong-checks` file's text as the one command it is: blank lines and lines whose trimmed form
/// starts with '#' are dropped; None when nothing is left.
pub fn command(text: &str) -> Option<String> {
    let lines: Vec<&str> = text.lines().filter(|l| {
        let t = l.trim();
        !t.is_empty() && !t.starts_with('#')
    }).collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// The checks file in a repository: `repo/.pingpong-checks`, when it is there.
pub fn file(repo: &Path) -> Option<PathBuf> {
    let path = repo.join(".pingpong-checks");
    path.is_file().then_some(path)
}

/// The last `lines` non-empty lines, trimmed, on one line; cut to `chars` characters (with …).
pub fn tail(text: &str, lines: usize, chars: usize) -> String {
    let kept: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let mut out = kept[kept.len().saturating_sub(lines)..].join(" | ");
    if out.is_empty() {
        return "(no output)".to_string();
    }
    if out.chars().count() > chars {
        out = out.chars().take(chars).collect::<String>() + "…";
    }
    out
}

/// How a checks command went: whether it passed and whether it ran at all, and what it printed.
pub struct Outcome {
    pub passed: bool,
    pub ran: bool,
    pub output: String,
}

/// What goes in a Ready line's tests: "checks passed: ...", "checks FAILED: ...", or why it couldn't run.
pub fn summary(o: &Outcome) -> String {
    let tail = tail(&o.output, 8, 500);
    if !o.ran {
        format!("checks couldn't run: {tail}")
    } else if o.passed {
        format!("checks passed: {tail}")
    } else {
        format!("checks FAILED: {tail}")
    }
}

fn git_command() -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // (no console flashes: the window has none)
    }
    c
}

fn shell_command(command: &str) -> Command {
    let mut c = if cfg!(windows) { Command::new("cmd") } else { Command::new("sh") };
    if cfg!(windows) {
        c.arg("/C").arg(command);
    } else {
        c.arg("-c").arg(command);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

fn git_out(repo: &Path, args: &[&str]) -> Result<std::process::Output, String> {
    git_command().arg("-C").arg(repo).args(args).output().map_err(|e| format!("git couldn't run: {e}"))
}

fn git_error(out: &std::process::Output) -> String {
    let err = String::from_utf8_lossy(&out.stderr).trim().to_string();
    if err.is_empty() { String::from_utf8_lossy(&out.stdout).trim().to_string() } else { err }
}

/// A commit as its full id, when it is one here (so a review later sees what the checks ran on, not a
/// moving HEAD or a short id that may have become ambiguous).
pub fn resolve(repo: &Path, commit: &str) -> Option<String> {
    let verify = format!("{commit}^{{commit}}");
    let out = git_out(repo, &["rev-parse", "--verify", &verify]).ok()?;
    let id = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !id.is_empty()).then_some(id)
}

/// Run a repository's checks command on `commit`, in a worktree of its own torn down afterwards. No
/// timeout: a long suite is the point.
pub fn run(repo: &Path, commit: &str, command: &str) -> Outcome {
    let nothing = |output: String| Outcome { passed: false, ran: false, output };
    let verify = format!("{commit}^{{commit}}");
    match git_out(repo, &["rev-parse", "--verify", &verify]) {
        Ok(o) if o.status.success() => {}
        Ok(o) => return nothing(git_error(&o)),
        Err(e) => return nothing(e),
    }
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    // (an absolute path: a relative TMPDIR would mean two different folders to worktree add and remove)
    let tmp = std::path::absolute(std::env::temp_dir().join(format!("pingpong-check-{}-{nanos}", std::process::id()))).unwrap_or_else(|_| std::env::temp_dir().join(format!("pingpong-check-{}-{nanos}", std::process::id())));
    let tmp_text = tmp.to_string_lossy().to_string();
    match git_out(repo, &["worktree", "add", "--detach", "--force", &tmp_text, commit]) {
        Ok(o) if o.status.success() => {}
        Ok(o) => return nothing(git_error(&o)),
        Err(e) => return nothing(e),
    }
    let out = shell_command(command).current_dir(&tmp).output();
    let outcome = match out {
        Ok(o) => {
            let mut output = String::from_utf8_lossy(&o.stdout).to_string();
            output.push_str(&String::from_utf8_lossy(&o.stderr));
            Outcome { passed: o.status.success(), ran: true, output }
        }
        Err(e) => Outcome { passed: false, ran: false, output: format!("couldn't run the checks: {e}") },
    };
    let _ = git_out(repo, &["worktree", "remove", "--force", &tmp_text]);
    if tmp.exists() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    let _ = git_out(repo, &["worktree", "prune"]);
    outcome
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_checks_file_is_the_lines_that_are_not_comments() {
        assert_eq!(command("echo one\n\n# a note\n  # another\necho two\n"), Some("echo one\necho two".to_string()));
        assert_eq!(command(" \n\t\n# only\n"), None);
        assert_eq!(command(""), None);
        assert_eq!(command("cargo test --all\n"), Some("cargo test --all".to_string()));
    }

    #[test]
    fn a_tail_is_the_last_lines_and_so_many_characters() {
        assert_eq!(tail("", 8, 500), "(no output)");
        assert_eq!(tail("\n \n", 8, 500), "(no output)");
        assert_eq!(tail("one\ntwo\nthree\n", 2, 500), "two | three");
        assert_eq!(tail("  one  \n\n two \n", 2, 500), "one | two");
        assert_eq!(tail("abcdef", 8, 3), "abc…");
        assert_eq!(tail("one\ntwo\nthree\nfour\n", 2, 500), "three | four");
    }

    #[test]
    fn a_scratch_repository_runs_the_checks_on_that_commit_and_not_the_head() {
        let dir = std::env::temp_dir().join(format!("pingpong-check-e2e-{}-{}", std::process::id(), SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            // (the settings a machine of someone else may have: signing on, colour on, are not ours here)
            let out = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=pingpong", "-c", "user.email=pingpong@example.invalid", "-c", "commit.gpgsign=false", "-c", "color.ui=never"]).args(args).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let sha = |args: &[&str]| String::from_utf8_lossy(&Command::new("git").arg("-C").arg(&dir).args(args).output().unwrap().stdout).trim().to_string();
        git(&["init", "-q"]);
        git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
        std::fs::write(dir.join("who.txt"), "main\n").unwrap();
        std::fs::write(dir.join(".pingpong-checks"), "git rev-parse HEAD\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        let main = sha(&["rev-parse", "HEAD"]);
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("who.txt"), "feature\n").unwrap();
        git(&["commit", "-q", "-am", "second"]);
        // the command prints the commit it was checked out at: main, though the working tree is on feature
        let cmd = command(&std::fs::read_to_string(dir.join(".pingpong-checks")).unwrap()).unwrap();
        let outcome = run(&dir, &main, &cmd);
        assert!(outcome.ran && outcome.passed, "{}", outcome.output);
        assert!(outcome.output.contains(&main), "{}", outcome.output);
        assert_eq!(sha(&["rev-parse", "HEAD"]), sha(&["rev-parse", "feature"]), "the working tree didn't move");
        // a check that fails says so, and a commit that isn't there never ran
        let failed = run(&dir, "HEAD", "exit 3");
        assert!(failed.ran && !failed.passed, "{}", failed.output);
        let never = run(&dir, "no-such-commit", "true");
        assert!(!never.ran && !never.passed, "{}", never.output);
        assert_eq!(resolve(&dir, "HEAD"), Some(sha(&["rev-parse", "HEAD"])));
        assert_eq!(resolve(&dir, "no-such-commit"), None);
        let out = Command::new("git").arg("-C").arg(&dir).args(["worktree", "list", "--porcelain"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout).lines().filter(|l| l.starts_with("worktree ")).count(), 1, "the worktree was torn down");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_summary_says_how_the_checks_went() {
        let o = |passed, ran, output: &str| Outcome { passed, ran, output: output.to_string() };
        assert_eq!(summary(&o(true, true, "ok")), "checks passed: ok");
        assert_eq!(summary(&o(false, true, "bad")), "checks FAILED: bad");
        assert_eq!(summary(&o(false, false, "no git")), "checks couldn't run: no git");
        assert_eq!(summary(&o(true, true, "")), "checks passed: (no output)");
    }
}
