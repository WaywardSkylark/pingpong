// SPDX-License-Identifier: GPL-2.0-or-later
//! Two agents on one file. Each file an agent writes for a task is noted in the chat (hidden lines, so
//! both machines know), and when another agent changed it for a task that's still open, or claimed it,
//! both are told, and whoever gave them the tasks. A project's `.pingpong-owners` names files that only
//! their owner writes without the person's yes.
//!
//! The same file is the same file on disk, or the same path in another work copy of the same
//! repository: that one is met when both are merged. What's noted comes from Claude Code's file tools
//! (its hook, `pingpong audit --record`); what a shell command writes isn't seen here.

use crate::chat::{self, Kind, Line, Task};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const TOOLS: [&str; 4] = ["Edit", "Write", "MultiEdit", "NotebookEdit"];
/// The file at a project's top (or in any folder of it) that says whose files are whose.
pub const OWNERS: &str = ".pingpong-owners";

/// The file a hook's JSON says is written, whole; None: that tool writes no file.
pub fn written(json: &str) -> Option<(String, String)> {
    let v: serde_json::Value = serde_json::from_str(json).ok()?;
    let tool = v["tool_name"].as_str().filter(|t| TOOLS.contains(t))?;
    let path = ["file_path", "notebook_path"].iter().find_map(|k| v["tool_input"][k].as_str()).filter(|p| !p.is_empty())?;
    Some((tool.to_string(), whole(path, v["cwd"].as_str().unwrap_or(""))))
}

/// A path with / between its parts; on Windows as WSL has it, since that's where the agents are.
fn slashed(path: &str) -> String {
    if cfg!(windows) { chat::wsl_path(path.trim_start_matches(r"\\?\")).replace('\\', "/") } else { path.to_string() }
}

/// The path from the root, its folders' links followed.
pub(crate) fn whole(path: &str, cwd: &str) -> String {
    let path = slashed(path);
    let full = if path.starts_with('/') { path } else { format!("{}/{path}", slashed(cwd)) };
    let mut parts: Vec<&str> = Vec::new();
    for p in full.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    crate::approve::real(&format!("/{}", parts.join("/")))
}

/// A whole path as this program can open it.
#[cfg(not(windows))]
fn openable(path: &str) -> PathBuf {
    path.into()
}

/// A whole path as this program can open it: a Windows disk's by its letter, the rest through WSL's share.
#[cfg(windows)]
fn openable(path: &str) -> PathBuf {
    static SHARE: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    if let Some(rest) = path.strip_prefix("/mnt/").filter(|r| r.as_bytes().first().is_some_and(u8::is_ascii_alphabetic) && matches!(r.as_bytes().get(1), None | Some(b'/'))) {
        return format!("{}:\\{}", &rest[..1], rest[1..].trim_start_matches('/').replace('/', "\\")).into();
    }
    // (run by an agent in WSL, this program's own folder is on the share: WSL is asked only when it isn't)
    let share = SHARE.get_or_init(|| {
        let here = std::env::current_dir().unwrap_or_default().display().to_string();
        let parts: Vec<&str> = here.trim_start_matches(r"\\?\").trim_start_matches(r"UNC\").trim_start_matches('\\').split('\\').collect();
        match parts[..] {
            [host, name, ..] if ["wsl.localhost", "wsl$"].contains(&host) => format!(r"\\{host}\{name}"),
            _ => crate::changes::ask("/", &["wslpath", "-w", "/"], std::time::Instant::now() + GIT_SECS).unwrap_or_default().trim().trim_end_matches('\\').to_string(),
        }
    });
    format!("{share}{}", path.replace('/', "\\")).into()
}

/// The files called `name` in the folders around `path`, the nearest first: each one's folder and text.
pub(crate) fn above(path: &str, name: &str) -> Vec<(String, String)> {
    let path = slashed(path);
    Path::new(&path).ancestors().skip(1).filter_map(|d| {
        let dir = d.to_str()?;
        Some((dir.to_string(), std::fs::read_to_string(openable(dir).join(name)).ok()?))
    }).collect()
}

/// How long git has to answer.
const GIT_SECS: std::time::Duration = std::time::Duration::from_secs(10);

/// Where a file is: in which repository (the same word for every copy of it; empty: in none), in which
/// copy of it, and its path there (outside a repository: from the root).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Place {
    pub repo: String,
    pub copy: String,
    pub path: String,
}

/// `ids`: the file that keeps each repository's word.
fn place_in(path: &str, ids: &Path) -> Place {
    let path = slashed(path);
    // (an empty .git is no repository: Codex's sandbox leaves some behind when it's ended halfway)
    let is_top = |d: &&str| { let git = openable(d).join(".git"); git.is_file() || git.join("HEAD").exists() };
    let Some(top) = Path::new(&path).ancestors().filter_map(Path::to_str).find(is_top) else {
        return Place { path, ..Place::default() };
    };
    Place { repo: repo_id(top, ids), copy: top.into(), path: path[top.len()..].trim_start_matches('/').into() }
}

pub fn place(path: &str) -> Place {
    place_in(path, &crate::config::path().with_file_name("repo-ids"))
}

/// A repository's first commit: its clones and worktrees all have it. Asked of git once for each copy
/// and kept, since git reads the whole history for it. Before any commit: the folder.
fn repo_id(top: &str, ids: &Path) -> String {
    let here = top.to_string();
    let known = std::fs::read_to_string(ids).unwrap_or_default();
    if let Some(id) = known.lines().filter_map(|l| l.split_once('\t')).find(|(dir, _)| *dir == here).map(|(_, id)| id.to_string()) {
        return id;
    }
    let said = crate::changes::ask(top, &["git", "rev-list", "--max-parents=0", "HEAD"], std::time::Instant::now() + GIT_SECS).unwrap_or_default();
    // (several first commits: the oldest is last)
    let Some(id) = said.lines().last().and_then(|l| l.get(..16)) else { return here };
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(ids) {
        let _ = std::io::Write::write_all(&mut f, format!("{here}\t{id}\n").as_bytes());
    }
    id.to_string()
}

/// What `pingpong claim` was given, as an area others' files can be compared with: a path that's there,
/// from its repository's top. With it, the repository's word (empty: in none).
pub fn area(word: &str, cwd: &str) -> (String, String) {
    let full = whole(word, cwd);
    let at = place(&full);
    let path = if at.path.is_empty() || !openable(&full).exists() { chat::claim_area(word) } else { at.path };
    (path, at.repo)
}

// ---- what the chat has ----

const WROTE: &str = "wrote\n";
const MET: &str = "met\n";
const CLAIMED: &str = "claimed-in\n";

/// A file an agent changed for a task.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub agent: String,
    /// The task's id; "-": it had none.
    pub task: String,
    /// `at.copy` has its machine in front ("desk:/home/sam/app").
    pub at: Place,
}

/// The line text that keeps a change.
pub fn wrote_text(c: &Change) -> String {
    format!("{WROTE}{}\n{}\n{}\n{}", c.task, c.at.repo, c.at.copy, c.at.path)
}

/// The line text that keeps which repository a claimed area is in.
pub fn claimed_text(area: &str, repo: &str) -> String {
    format!("{CLAIMED}{area}\n{repo}")
}

fn noted<'a>(lines: &'a [Line], what: &'static str) -> impl Iterator<Item = (&'a Line, &'a str)> {
    lines.iter().filter(|l| l.kind == Kind::Got && l.from == "pingpong" && !l.human).filter_map(move |l| Some((l, l.text.strip_prefix(what)?)))
}

/// Every file changed for a task, oldest first, once for each task.
pub fn changes(lines: &[Line]) -> Vec<Change> {
    let renames = chat::renames(lines);
    noted(lines, WROTE)
        .filter_map(|(l, text)| {
            let mut p = text.splitn(4, '\n').map(str::to_string);
            let (task, repo, copy, path) = (p.next()?, p.next()?, p.next()?, p.next()?);
            Some(Change { agent: chat::now_named(&renames, &l.to, l.time), task, at: Place { repo, copy, path } })
        })
        .collect()
}

/// Whether two are the same file: None, it isn't; Some(true), on disk; Some(false), in another copy.
pub fn same(a: &Place, b: &Place) -> Option<bool> {
    if a.path != b.path {
        None
    } else if a.copy == b.copy {
        Some(true)
    } else {
        (!a.repo.is_empty() && a.repo == b.repo).then_some(false)
    }
}

/// Something to say: `key` goes in the chat with it, so it's said once.
#[derive(Debug, PartialEq)]
pub struct Met {
    pub key: String,
    pub words: String,
    /// Whom it's for, beside the person: the agents, and the agents that gave them the tasks.
    pub to: Vec<String>,
    /// A task it's about ("-": none).
    pub task: String,
}

pub fn met_text(key: &str) -> String {
    format!("{MET}{key}")
}

/// What there is to say of the change `new` that hasn't been said.
pub fn met(lines: &[Line], now: u64, new: &Change) -> Vec<Met> {
    let mut near = changes(lines);
    near.retain(|c| c.agent != new.agent && same(&c.at, &new.at).is_some());
    let held = chat::claims(lines, now);
    let held = chat::claimed_by_others(&held, &new.agent, &new.at.path);
    if near.is_empty() && held.is_empty() {
        return Vec::new(); // (nearly every write: the tasks aren't worked out for it)
    }
    let all = chat::tasks(lines);
    let said: HashSet<&str> = noted(lines, MET).map(|(_, key)| key).collect();
    let task = |id: &str| all.iter().find(|t| t.id == id);
    let named = |c: &Change| task(&c.task).map_or(c.agent.clone(), |t| format!("{} (for {}: \"{}\")", c.agent, t.id, chat::task_gist(&t.text, 50)));
    let mut out: Vec<Met> = Vec::new();
    let mut say = |key: String, words: String, who: [&str; 2], tasks: [Option<&Task>; 2]| {
        if !said.contains(key.as_str()) && !out.iter().any(|m| m.key == key) {
            let mut to: Vec<String> = Vec::new();
            for name in who.into_iter().chain(tasks.iter().flatten().map(|t| t.from.as_str())) {
                if !name.contains('@') && !to.iter().any(|n| n == name) {
                    to.push(name.to_string());
                }
            }
            let task = tasks.iter().flatten().next().map_or("-".into(), |t| t.id.clone());
            out.push(Met { key, words, to, task });
        }
    };
    for old in &near {
        let Some(theirs) = task(&old.task).filter(|t| t.state.open()) else { continue };
        let Some(on_disk) = same(&old.at, &new.at) else { continue };
        // (an agent without a task is told apart by its name)
        let mut pair = [old, new].map(|c| if c.task == "-" { c.agent.clone() } else { c.task.clone() });
        pair.sort();
        let (key, words) = if on_disk {
            (format!("{} {}\n{}", pair[0], pair[1], new.at.path), format!("{} and {} both changed {} in {}. Agree on who goes on with it, and look at what the other wrote before writing more", named(old), named(new), new.at.path, new.at.copy))
        } else {
            (pair.join(" "), format!("{} and {} both changed {}, each in a work copy of their own: the two meet when they're merged. Other files they both change aren't said one by one: pingpong claims lists them", named(old), named(new), new.at.path))
        };
        say(key, words, [&old.agent, &new.agent], [Some(theirs), task(&new.task)]);
    }
    let renames = chat::renames(lines);
    for c in held {
        if elsewhere(lines, &renames, c, &new.at.repo) {
            continue;
        }
        let note = if c.note.is_empty() { String::new() } else { format!(" ({})", c.note) };
        say(format!("{} {} {}\n{}", new.agent, c.agent, c.time, c.area), format!("{} changed {}, and {} has claimed {}{note}. Agree on who goes on with it", named(new), new.at.path, c.agent, c.area), [&c.agent, &new.agent], [task(&new.task), None]);
    }
    out
}

/// Who else is on a file, and how: they changed it for a task still open, or have claimed it.
pub fn others(lines: &[Line], now: u64, agent: &str, at: &Place) -> Option<String> {
    let mut near = changes(lines);
    near.retain(|c| c.agent != agent && same(&c.at, at).is_some());
    if !near.is_empty() {
        let all = chat::tasks(lines);
        if let Some(c) = near.iter().find(|c| all.iter().any(|t| t.id == c.task && t.state.open())) {
            return Some(format!("{} changed it for {}", c.agent, c.task));
        }
    }
    let held = chat::claims(lines, now);
    let renames = chat::renames(lines);
    chat::claimed_by_others(&held, agent, &at.path).into_iter().find(|c| !elsewhere(lines, &renames, c, &at.repo)).map(|c| format!("{} has claimed {}", c.agent, c.area))
}

/// Whether a claim is on another repository's files than `repo`'s. (One made by an older pingpong
/// doesn't say where: it counts anywhere.)
fn elsewhere(lines: &[Line], renames: &[(u64, String, String)], c: &chat::Claim, repo: &str) -> bool {
    let mine = noted(lines, CLAIMED).filter(|(l, _)| chat::now_named(renames, &l.to, l.time) == c.agent);
    mine.filter_map(|(_, t)| t.rsplit_once('\n')).filter(|(a, _)| *a == c.area).last().is_some_and(|(_, r)| r != repo)
}

/// The files two agents have both changed for tasks that are still open.
pub fn overlaps(lines: &[Line]) -> Vec<(Change, Change)> {
    let all = changes(lines);
    let open: HashSet<String> = if all.is_empty() { HashSet::new() } else { chat::tasks(lines).into_iter().filter(|t| t.state.open()).map(|t| t.id).collect() };
    let live: Vec<&Change> = all.iter().filter(|c| open.contains(&c.task)).collect();
    let pairs = live.iter().enumerate().flat_map(|(i, a)| live[i + 1..].iter().map(move |b| (*a, *b)));
    pairs.filter(|(a, b)| a.agent != b.agent && same(&a.at, &b.at).is_some()).map(|(a, b)| (a.clone(), b.clone())).collect()
}

pub fn overlaps_shown(all: &[(Change, Change)]) -> String {
    let line = |(a, b): &(Change, Change)| format!("  {}  {} ({}) and {} ({}){}\n", a.at.path, a.agent, a.task, b.agent, b.task, if a.at.copy == b.at.copy { ", in the same folder" } else { "" });
    if all.is_empty() { String::new() } else { format!("changed by two agents, for tasks still open:\n{}", all.iter().map(line).collect::<String>()) }
}

/// The claims to let go of now that a task of `agent`'s has closed: those made while it was open, unless
/// an older task of that agent's is open still. None: there are none; empty: all it has.
pub fn let_go(lines: &[Line], tasks: &[Task], closed: &str, now: u64) -> Option<(String, Vec<String>)> {
    let done = tasks.iter().find(|t| t.id == closed && !t.state.open())?;
    let held: Vec<chat::Claim> = chat::claims(lines, now).into_iter().filter(|c| c.agent == done.agent).collect();
    let go: Vec<String> = held.iter().filter(|c| c.time >= done.time && !tasks.iter().any(|t| t.agent == done.agent && t.state.open() && t.time <= c.time)).map(|c| c.area.clone()).collect();
    (!go.is_empty()).then(|| (done.agent.clone(), if go.len() == held.len() { Vec::new() } else { go }))
}

// ---- owned files ----

/// Whether a path (from the owners file's folder) is one that `pattern` names: a file, a folder and all
/// in it, `*` for any part of one name; a pattern without a / is looked for in every folder.
pub(crate) fn names(pattern: &str, path: &str) -> bool {
    fn part(p: &[u8], n: &[u8]) -> bool {
        match (p.first(), n.first()) {
            (None, None) => true,
            (Some(b'*'), _) => part(&p[1..], n) || (!n.is_empty() && part(p, &n[1..])),
            (Some(a), Some(b)) => a == b && part(&p[1..], &n[1..]),
            _ => false,
        }
    }
    let anywhere = !pattern.trim_end_matches('/').contains('/');
    let (p, n): (Vec<&str>, Vec<&str>) = (pattern.trim_matches('/').split('/').collect(), path.split('/').collect());
    (0..if anywhere { n.len() } else { 1 }).any(|i| n.len() - i >= p.len() && p.iter().zip(&n[i..]).all(|(p, n)| part(p.as_bytes(), n.as_bytes())))
}

/// Who may write this file without the person's yes, as the owners files in the folders around it say
/// (in each, the last line that names it counts); empty: anyone. One list for each file that has a say.
fn owners(path: &str) -> Vec<Vec<String>> {
    let path = slashed(path);
    let one = |(dir, text): (String, String)| {
        let inside = path[dir.len()..].trim_start_matches('/');
        let mut own: Option<Vec<String>> = (inside == OWNERS).then(|| vec!["lead".into()]);
        for l in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            let mut w = l.split_whitespace();
            if w.next().is_some_and(|p| names(p, inside)) {
                own = Some(w.map(|n| n.trim_start_matches('@').to_lowercase()).collect());
            }
        }
        own
    };
    above(&path, OWNERS).into_iter().filter_map(one).collect()
}

/// Why `agent` needs the person's yes to write this file; None: it doesn't. `lead`: asked only when an
/// owner is "lead".
pub fn owned_by_another(path: &str, agent: &str, lead: impl Fn() -> String) -> Option<String> {
    let mine = |all: &Vec<String>| all.iter().any(|n| n == agent || (n == "lead" && lead() == agent));
    owners(path).into_iter().find(|all| !mine(all)).map(|all| if all.is_empty() { "a file nobody writes".into() } else { format!("{}'s file", all.join("'s or ")) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("pingpong-files-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    /// A chat: each line a second after the one before.
    #[derive(Default)]
    struct Log(Vec<Line>);

    impl Log {
        fn put(&mut self, from: &str, kind: Kind, to: &str, text: &str) -> String {
            let time = 1_000 + self.0.len() as u64;
            let id = format!("desk-18ee235d490f54cc-{time}");
            self.0.push(Line { id: id.clone(), time, from: from.into(), human: false, kind, to: to.into(), text: text.into() });
            id
        }

        /// The agent writes: what's said, kept as the window keeps it.
        fn write(&mut self, agent: &str, task: &str, copy: &str, path: &str) -> Vec<Met> {
            let c = Change { agent: agent.into(), task: task.into(), at: Place { repo: "abc".into(), copy: copy.into(), path: path.into() } };
            let met = met(&self.0, 2_000, &c);
            self.put("pingpong", Kind::Got, agent, &wrote_text(&c));
            for m in &met {
                self.put("pingpong", Kind::Got, "", &met_text(&m.key));
            }
            met
        }
    }

    /// Two agents with a task each, from claude and from robin's own giver.
    fn two() -> (Log, String, String) {
        let mut log = Log::default();
        log.put("x", Kind::Done, "y", &chat::done_text("before", true, ""));
        let a = log.put("claude", Kind::Order, "sam", "build the page");
        let b = log.put("you@desk", Kind::Order, "robin", "fix the page");
        (log, a, b)
    }

    #[test]
    fn two_agents_on_one_file_are_told_once() {
        let (mut log, a, b) = two();
        assert!(log.write("sam", &a, "desk:/app", "src/page.rs").is_empty());
        assert!(log.write("robin", &b, "desk:/app", "src/other.rs").is_empty());
        let met = log.write("robin", &b, "desk:/app", "src/page.rs");
        assert_eq!(met.len(), 1);
        assert_eq!(met[0].to, ["sam", "robin", "claude"], "both, and the agent that gave one");
        assert!(met[0].words.contains("build the page") && met[0].words.contains("src/page.rs in desk:/app"), "{}", met[0].words);
        assert!(log.write("robin", &b, "desk:/app", "src/page.rs").is_empty() && log.write("sam", &a, "desk:/app", "src/page.rs").is_empty(), "said once");
        assert_eq!(log.write("sam", &a, "desk:/app", "src/other.rs").len(), 1, "another file");
        // closed: no longer in anyone's way
        log.put("sam", Kind::Done, "claude", &chat::done_text(&a, true, "ok"));
        assert!(log.write("robin", &b, "desk:/app", "src/third.rs").is_empty());
        assert!(overlaps(&log.0).is_empty());
    }

    #[test]
    fn copies_of_a_repository_meet_once_for_two_tasks() {
        let (mut log, a, b) = two();
        log.write("sam", &a, "desk:/one", "src/page.rs");
        let met = log.write("robin", &b, "laptop:/two", "src/page.rs");
        assert!(met.len() == 1 && met[0].words.contains("work copy of their own"));
        log.write("sam", &a, "desk:/one", "README.md");
        assert!(log.write("robin", &b, "laptop:/two", "README.md").is_empty());
        let both = overlaps(&log.0);
        assert_eq!(both.iter().map(|(x, _)| x.at.path.as_str()).collect::<Vec<_>>(), ["src/page.rs", "README.md"]);
        assert!(overlaps_shown(&both).contains("README.md  sam ("));
        // the same path in a repository that isn't the same
        let other = Change { agent: "wren".into(), task: "-".into(), at: Place { repo: "zzz".into(), copy: "desk:/three".into(), path: "README.md".into() } };
        assert!(super::met(&log.0, 2_000, &other).is_empty());
    }

    #[test]
    fn a_claimed_file_is_told_of_and_a_claim_goes_with_its_task() {
        let (mut log, a, b) = two();
        log.put("pingpong", Kind::Got, "sam", &claimed_text("src", "abc"));
        log.put("sam", Kind::Claim, "", &chat::claim_text(true, "src", "the page"));
        let met = log.write("robin", &b, "desk:/two", "src/page.rs");
        assert!(met.len() == 1 && met[0].words.contains("sam has claimed src (the page)"), "{met:?}");
        assert!(log.write("robin", &b, "desk:/two", "src/more.rs").is_empty() && log.write("sam", &a, "desk:/one", "src/x.rs").is_empty());
        let elsewhere = Change { agent: "robin".into(), task: b.clone(), at: Place { repo: "zzz".into(), copy: "desk:/z".into(), path: "src/page.rs".into() } };
        assert!(super::met(&log.0, 2_000, &elsewhere).is_empty(), "another project's src");
        let who = |at: &Place| others(&log.0, 2_000, "robin", at);
        assert_eq!((who(&elsewhere.at), who(&Place { path: "src/new.rs".into(), repo: "abc".into(), copy: "desk:/two".into() })), (None, Some("sam has claimed src".into())));
        assert_eq!(who(&Place { path: "src/x.rs".into(), repo: "abc".into(), copy: "desk:/two".into() }), Some(format!("sam changed it for {a}")));

        let go = |log: &Log, id: &str| let_go(&log.0, &chat::tasks(&log.0), id, 2_000);
        assert_eq!(go(&log, &a), None, "still open");
        let later = log.put("claude", Kind::Order, "sam", "a second thing");
        log.put("sam", Kind::Claim, "", &chat::claim_text(true, "docs", ""));
        log.put("sam", Kind::Done, "claude", &chat::done_text(&later, true, "ok"));
        assert_eq!(go(&log, &later), None, "the first task is open still, and it may be for that");
        log.put("sam", Kind::Done, "claude", &chat::done_text(&a, true, "ok"));
        assert_eq!(go(&log, &a), Some(("sam".into(), vec![])));
        assert_eq!(go(&log, &b), None);
    }

    #[test]
    fn what_the_hook_says_was_written() {
        let json = |tool: &str, input: &str| format!(r#"{{"tool_name":"{tool}","tool_input":{input},"cwd":"/none/app/src"}}"#);
        assert_eq!(written(&json("Edit", r#"{"file_path":"../x.rs"}"#)), Some(("Edit".into(), "/none/app/x.rs".into())));
        assert_eq!(written(&json("NotebookEdit", r#"{"notebook_path":"/none/n.ipynb"}"#)).unwrap().1, "/none/n.ipynb");
        assert!(written(&json("Read", r#"{"file_path":"/x"}"#)).is_none() && written(&json("Write", "{}")).is_none() && written("no").is_none());
    }

    #[test]
    fn a_clone_and_a_worktree_are_the_same_repository() {
        let dir = temp("repo");
        let git = |args: &[&str]| assert!(std::process::Command::new("git").current_dir(&dir).args(["-c", "user.name=t", "-c", "user.email=t@localhost"]).args(args).output().unwrap().status.success(), "{args:?}");
        git(&["init", "-q", "one"]);
        git(&["init", "-q", "other"]);
        std::fs::create_dir_all(dir.join("one/src")).unwrap();
        std::fs::write(dir.join("one/src/a.rs"), "a").unwrap();
        git(&["-C", "one", "add", "."]);
        git(&["-C", "one", "commit", "-qm", "one"]);
        git(&["-C", "other", "commit", "-qm", "other", "--allow-empty"]);
        git(&["clone", "-q", "one", "two"]);
        git(&["-C", "one", "worktree", "add", "-q", "../three"]);
        let ids = dir.join("ids");
        let at = |p: &str| place_in(&dir.join(p).display().to_string(), &ids);
        let one = at("one/src/a.rs");
        assert_eq!((one.path.as_str(), one.copy.clone()), ("src/a.rs", slashed(&dir.join("one").display().to_string())));
        // (a worktree made by Windows' git isn't one to WSL's: the test below has one of WSL's)
        for copy in if cfg!(windows) { &["two"][..] } else { &["two", "three"] } {
            assert_eq!(same(&one, &at(&format!("{copy}/src/a.rs"))), Some(false), "{copy}");
        }
        assert_eq!(same(&one, &at("other/src/a.rs")), None);
        assert_eq!(std::fs::read_to_string(&ids).unwrap().lines().count(), if cfg!(windows) { 3 } else { 4 }, "git is asked once for each");
        assert_eq!(at("one/src/a.rs"), one);
        std::fs::create_dir(dir.join(".git")).unwrap();
        assert_eq!(at("loose.txt"), Place { path: slashed(&dir.join("loose.txt").display().to_string()), ..Place::default() });
        let _ = std::fs::remove_dir_all(dir);
    }

    /// An agent in WSL runs the Windows program: its files' paths are WSL's.
    #[cfg(windows)]
    #[test]
    fn on_windows_an_agents_files_are_wsls() {
        let sh = |script: &str| {
            let out = std::process::Command::new("wsl").args(["--exec", "sh", "-c", script]).output().unwrap();
            assert!(out.status.success(), "{script}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        let dir = sh("mktemp -d /tmp/pingpong-files-XXXXXX");
        sh(&format!("cd {dir} && git init -q one && cd one && mkdir -p src && touch src/a.rs && printf 'src/ sam\\n' > .pingpong-owners && git add . && git -c user.name=t -c user.email=t@localhost commit -qm one && git worktree add -q ../three && cd .. && git clone -q one two"));
        let ids = temp("wsl").join("ids");
        let file = |copy: &str| written(&format!(r#"{{"tool_name":"Edit","tool_input":{{"file_path":"src/a.rs"}},"cwd":"{dir}/{copy}"}}"#)).unwrap().1;
        let was = std::env::current_dir().unwrap();
        let mut wrong = Vec::new();
        // (an agent's folder is on WSL's own disk, or on a Windows one: /mnt/c)
        for (from, at) in [("WSL's disk", was.clone()), ("a Windows disk", std::env::temp_dir())] {
            std::env::set_current_dir(at).unwrap();
            let (one, two) = (place_in(&file("one"), &ids), place_in(&file("two"), &ids));
            if (one.path.as_str(), one.copy.as_str()) != ("src/a.rs", format!("{dir}/one").as_str()) {
                wrong.push(format!("from {from}: {one:?}"));
            }
            if same(&one, &place_in(&file("three"), &ids)) != Some(false) {
                wrong.push(format!("from {from}, a worktree isn't the same repository"));
            }
            if same(&one, &two) != Some(false) {
                wrong.push(format!("from {from}, a clone isn't the same repository: {one:?} {two:?}"));
            }
            if owned_by_another(&file("one"), "robin", || "claude".into()).as_deref() != Some("sam's file") {
                wrong.push(format!("from {from}: an owned file isn't asked about"));
            }
        }
        std::env::set_current_dir(was).unwrap();
        sh(&format!("rm -rf {dir}"));
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn an_owned_file_is_its_owners() {
        let dir = temp("owned");
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::write(dir.join(OWNERS), "# whose is what\nsrc/ @sam\nsrc/page.rs robin lead\n*.toml lead\nsrc/open.rs\n").unwrap();
        let asks = |path: &str, who: &str| owned_by_another(&dir.join(path).display().to_string(), who, || "claude".into());
        assert_eq!(asks("src/deep/x.rs", "robin").as_deref(), Some("sam's file"));
        assert_eq!(asks("src/deep/x.rs", "sam"), None);
        assert_eq!(asks("src/page.rs", "sam").as_deref(), Some("robin's or lead's file"), "the last line that names it");
        assert!(asks("src/page.rs", "claude").is_none() && asks("src/page.rs", "robin").is_none());
        assert!(asks("a/b/Cargo.toml", "sam").is_some() && asks("README.md", "sam").is_none() && asks("src2/x.rs", "wren").is_none());
        assert!(asks("src/open.rs", "sam").is_some(), "no owner: nobody's to write");
        assert!(asks(OWNERS, "sam").is_some() && asks(OWNERS, "claude").is_none(), "the list itself is the lead's");
        // one further in adds to it, and can't take away
        std::fs::write(dir.join("src/deep").join(OWNERS), "* wren\n").unwrap();
        assert!(asks("src/deep/x.rs", "wren").is_some() && asks("src/deep/x.rs", "sam").is_some());
        let _ = std::fs::remove_dir_all(dir);
    }
}
