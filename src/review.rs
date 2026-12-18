// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong queue show`: what a queued branch changes against its base, and how its checks went.
use crate::chat;
use crate::checks;
use std::process::Command;

/// What a review shows: the branch or commit it's against, the stat, and the diff itself.
pub struct Review {
    pub base: String,
    pub stat: String,
    pub diff: String,
}

/// The nearest of the candidates (the fewest commits between it and the commit); a tie keeps the
/// candidate that came first.
pub fn nearest_of(ranked: &[(String, u64)]) -> Option<String> {
    ranked.iter().min_by_key(|(_, ahead)| *ahead).map(|(base, _)| base.clone())
}

/// Is a candidate the branch being reviewed (a remote-tracking ref of it counts as it)?
fn same_branch(candidate: &str, branch: &str) -> bool {
    candidate == branch || candidate.strip_prefix("origin/") == Some(branch)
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

fn git_ok(repo: &str, args: &[&str]) -> Option<String> {
    let out = git_command().arg("-C").arg(repo).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).trim_end().to_string();
    (out.status.success() && !text.is_empty()).then_some(text)
}

fn git(repo: &str, args: &[&str]) -> Result<String, String> {
    let out = git_command().arg("-C").arg(repo).args(args).output().map_err(|e| format!("git couldn't run: {e}"))?;
    if out.status.success() {
        // (the diff's last line may be spaces: only the final line ends are taken off)
        Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_string())
    } else {
        Err(checks::tail(&String::from_utf8_lossy(&out.stderr), 8, 500))
    }
}

/// A branch at a commit, against the base it is nearest to: of origin/HEAD, develop, main and master
/// (not the branch itself), the one with the fewest commits between it and the commit; a tie keeps
/// today's order. With none of those, the head, when it's another branch.
pub fn review(repo: &str, branch: &str, commit: &str) -> Result<Review, String> {
    if repo.is_empty() {
        return Err("this queue entry doesn't say which repository it came from: run pingpong ready again in the repository".to_string());
    }
    if !std::path::Path::new(repo).is_dir() {
        // (a branch made ready on the other machine: its folder is not here)
        return Err(format!("that branch is in {repo} on the other machine: run pingpong queue show there"));
    }
    let verify = format!("{commit}^{{commit}}");
    git(repo, &["rev-parse", "--verify", &verify]).map_err(|_| format!("{commit} isn't a commit in {repo}: was the branch made ready from another folder? Run pingpong ready again in its repository"))?;
    let mut candidates: Vec<String> = Vec::new();
    if let Some(name) = git_ok(repo, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]) {
        if git_ok(repo, &["rev-parse", "--verify", name.as_str()]).is_some() {
            candidates.push(name);
        }
    }
    for name in ["develop", "main", "master"] {
        let full = format!("refs/heads/{name}");
        if !same_branch(name, branch) && git_ok(repo, &["rev-parse", "--verify", &full]).is_some() {
            candidates.push(name.to_string());
        }
    }
    let ranked: Vec<(String, u64)> = candidates.iter().filter(|c| !same_branch(c, branch)).filter_map(|c| {
        git_ok(repo, &["rev-list", "--count", &format!("{c}..{commit}")]).and_then(|n| n.parse::<u64>().ok()).map(|ahead| (c.clone(), ahead))
    }).collect();
    let head = git_ok(repo, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let base = nearest_of(&ranked).or_else(|| (!head.is_empty() && !same_branch(&head, branch)).then(|| head.clone())).ok_or_else(|| format!("can't find a base to review {branch} against: no origin/HEAD, develop, main or master, and HEAD is {}", if head.is_empty() { "unknown".to_string() } else { head.clone() }))?;
    let range = format!("{base}...{commit}");
    // (a reviewed repository is not trusted to run anything: no textconv, no external diff, no colour
    // escapes in text or JSON)
    let stat = git(repo, &["diff", "--stat", "--no-color", "--no-ext-diff", "--no-textconv", &range])?;
    let mut diff = git(repo, &["diff", "--no-color", "--no-ext-diff", "--no-textconv", "--unified=3", &range])?;
    if diff.chars().count() > 120_000 {
        diff = diff.chars().take(120_000).collect::<String>();
        diff.push_str("\n… (the diff is longer: see the branch itself)\n");
    }
    Ok(Review { base, stat, diff })
}

/// A review as one line of JSON: the queue entry, then what it's against and what it changes.
pub fn review_json(r: &chat::Ready, rev: &Review, age: u64) -> String {
    format!("{{\"id\":{},\"agent\":{},\"branch\":{},\"commit\":{},\"tests\":{},\"age\":{},\"base\":{},\"stat\":{},\"diff\":{}}}\n", chat::json_str(&r.id), chat::json_str(&r.agent), chat::json_str(&r.branch), chat::json_str(&r.commit), chat::json_str(&r.tests), age, chat::json_str(&rev.base), chat::json_str(&rev.stat), chat::json_str(&rev.diff))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_nearest_candidate_wins_and_a_tie_keeps_the_order() {
        let c = |pairs: &[(&str, u64)]| pairs.iter().map(|(b, n)| (b.to_string(), *n)).collect::<Vec<_>>();
        assert_eq!(nearest_of(&c(&[("origin/main", 5), ("develop", 2), ("main", 5)])), Some("develop".to_string()));
        assert_eq!(nearest_of(&c(&[("origin/main", 3), ("develop", 3)])), Some("origin/main".to_string()), "a tie keeps today's order");
        assert_eq!(nearest_of(&[]), None);
        assert!(same_branch("develop", "develop") && same_branch("origin/develop", "develop"));
        assert!(!same_branch("origin/main", "develop"));
    }

    #[test]
    fn a_scratch_review_is_against_main() {
        let dir = std::env::temp_dir().join(format!("pingpong-review-e2e-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=pingpong", "-c", "user.email=pingpong@example.invalid", "-c", "commit.gpgsign=false", "-c", "color.ui=never"]).args(args).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let repo = dir.to_string_lossy().to_string();
        git(&["init", "-q"]);
        git(&["checkout", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "first"]);
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\n").unwrap();
        git(&["commit", "-q", "-am", "second"]);
        let rev = review(&repo, "feature", "HEAD").unwrap();
        assert_eq!(rev.base, "main");
        assert!(rev.stat.contains("a.txt"), "{}", rev.stat);
        assert!(rev.diff.contains("+two"), "{}", rev.diff);
        // a branch with nothing new is a review with no changes, not an error
        git(&["branch", "same", "main"]);
        let same = review(&repo, "same", "main").unwrap();
        assert_eq!((same.base.as_str(), same.stat.as_str(), same.diff.as_str()), ("main", "", ""));
        // origin/HEAD comes first when it's known
        git(&["update-ref", "refs/remotes/origin/main", "main"]);
        git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        assert_eq!(review(&repo, "feature", "HEAD").unwrap().base, "origin/main");
        assert_eq!(review("", "feature", "HEAD").err().unwrap(), "this queue entry doesn't say which repository it came from: run pingpong ready again in the repository");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scratch_review_picks_develop_when_the_work_is_off_develop() {
        let dir = std::env::temp_dir().join(format!("pingpong-review-develop-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&dir).unwrap();
        let git = |args: &[&str]| {
            let out = Command::new("git").arg("-C").arg(&dir).args(["-c", "user.name=pingpong", "-c", "user.email=pingpong@example.invalid", "-c", "commit.gpgsign=false", "-c", "color.ui=never"]).args(args).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        let repo = dir.to_string_lossy().to_string();
        git(&["init", "-q"]);
        git(&["checkout", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "main\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "main"]);
        // develop is ahead of main, and the feature is off develop
        git(&["checkout", "-q", "-b", "develop"]);
        std::fs::write(dir.join("b.txt"), "develop\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "develop"]);
        git(&["checkout", "-q", "-b", "feature"]);
        std::fs::write(dir.join("c.txt"), "feature\n").unwrap();
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "feature"]);
        // origin/HEAD says origin/main, as it does in pingpong itself: it is farther away
        git(&["update-ref", "refs/remotes/origin/main", "main"]);
        git(&["symbolic-ref", "refs/remotes/origin/HEAD", "refs/remotes/origin/main"]);
        let rev = review(&repo, "feature", "HEAD").unwrap();
        assert_eq!(rev.base, "develop", "the base is the nearest candidate, not the first");
        assert!(rev.stat.contains("c.txt") && !rev.stat.contains("b.txt"), "only the feature's own change is shown: {}", rev.stat);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_repository_that_is_not_here_says_so_plainly() {
        let elsewhere = std::env::temp_dir().join(format!("pingpong-not-here-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        let folder = elsewhere.to_string_lossy().to_string();
        assert_eq!(review(&folder, "feature", "HEAD").err().unwrap(), format!("that branch is in {folder} on the other machine: run pingpong queue show there"));
    }

    #[test]
    fn a_review_is_json_with_every_string_escaped() {
        let r = chat::Ready { id: "r1".to_string(), agent: "a\"b".to_string(), branch: "b\n1".to_string(), commit: "c".to_string(), tests: "1 pass".to_string(), repo: "/r".to_string(), time: 10 };
        let rev = Review { base: "main".to_string(), stat: "1 file".to_string(), diff: "a\\b".to_string() };
        assert_eq!(review_json(&r, &rev, 5), "{\"id\":\"r1\",\"agent\":\"a\\\"b\",\"branch\":\"b\\n1\",\"commit\":\"c\",\"tests\":\"1 pass\",\"age\":5,\"base\":\"main\",\"stat\":\"1 file\",\"diff\":\"a\\\\b\"}\n");
    }
}
