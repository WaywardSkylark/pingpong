// SPDX-License-Identifier: GPL-2.0-or-later
//! Which files an agent changed for a task (`pingpong changes`): what its edit tools wrote, from the
//! audit log, and, where it ran shell commands, what git shows changed meanwhile in the work copies it
//! was in. Worked out when asked, and kept in `changes/ID.json` when the task closes: later, git only
//! shows what has become of it since.
use crate::audit::Entry;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

/// A task, as far as its files go.
#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub agent: String,
    pub text: String,
    pub state: String,
    pub given: u64,
    /// When it closed; None: it's open.
    pub closed: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum How {
    /// By an edit tool: the audit log names the file.
    Edited,
    /// Git shows it changed while the agent worked on the task (its shell commands may have done it).
    Git,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Changes {
    pub task: Task,
    /// Full paths, sorted.
    pub files: BTreeMap<String, How>,
    /// What isn't known, in words.
    pub notes: Vec<String>,
}

/// What an audit entry's edit tool wrote; None: it's no edit, or it failed.
pub fn written(e: &Entry) -> Option<&str> {
    (e.ok && !e.detail.is_empty() && ["Edit", "Write", "MultiEdit", "NotebookEdit"].contains(&e.tool.as_str())).then_some(e.detail.as_str())
}

fn is_shell(e: &Entry) -> bool {
    ["Bash", "PowerShell", "Monitor"].contains(&e.tool.as_str())
}

/// What's known of the agents on this machine: name, folder, whether it's Claude Code (whose tools
/// are in the audit log) and whether it runs in a sandbox.
#[derive(Clone, Debug)]
pub struct Agent {
    pub name: String,
    pub dir: String,
    pub claude: bool,
    pub sandboxed: bool,
}

fn agents_here() -> Vec<Agent> {
    let agent = |a: crate::chat::Remembered| Agent { sandboxed: !["", "none"].contains(&a.extra("sandbox")), claude: a.command.is_empty(), name: a.name, dir: a.dir };
    crate::chat::remembered().into_iter().map(agent).collect()
}

/// At most so many work copies are looked at for a task, those it was in last first; so long in all;
/// and so many files are kept from each.
const COPIES: usize = 12;
const PATIENCE: Duration = Duration::from_secs(15);
const FILES: usize = 2000;

/// The folders a command goes to: `cd DIR` and `git -C DIR`, where DIR is a whole path.
/// shortcut: no spaces in it and no variable but $HOME; the hook's own folder isn't in the log.
pub(crate) fn folders<'a>(command: &'a str, home: &str) -> Vec<String> {
    let words: Vec<&'a str> = command.split(|c: char| c.is_whitespace() || ";&|()".contains(c)).filter(|w| !w.is_empty()).collect();
    let goes = |w: &[&str]| (w[0] == "cd" || w[0] == "-C").then(|| w[1].trim_matches(['"', '\'']).to_string());
    let whole = |d: String| match d.strip_prefix("$HOME").or_else(|| d.strip_prefix('~')) {
        Some(rest) if rest.is_empty() || rest.starts_with('/') => Some(format!("{home}{rest}")),
        _ => d.starts_with('/').then_some(d),
    };
    words.windows(2).filter_map(goes).filter_map(whole).collect()
}

/// A program run in a folder of the agents' (on Windows they are in WSL), until `end` at the latest.
/// Err: it failed, or took too long.
pub(crate) fn ask(dir: &str, words: &[&str], end: Instant) -> Result<String, String> {
    #[cfg(windows)]
    let c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("wsl");
        c.args(["--cd", dir, "--exec"]).args(words).creation_flags(0x0800_0000); // no console window flashing up
        c
    };
    #[cfg(not(windows))]
    let c = {
        let mut c = Command::new(words[0]);
        c.args(&words[1..]).current_dir(dir);
        c
    };
    let left = end.saturating_duration_since(Instant::now());
    match crate::limits::run(c, Some(left), 4 << 20, &Default::default()) {
        Ok(r) if r.late => Err(format!("looking at {dir} took too long")),
        Ok(r) if r.ok => Ok(r.out),
        Ok(r) => Err(r.err.trim().to_string()),
        Err(e) => Err(e.to_string()),
    }
}

/// When each file was last written (unix seconds); one that isn't there is left out.
fn written_at(top: &str, names: &[String], end: Instant) -> BTreeMap<String, u64> {
    #[cfg(not(windows))]
    {
        let _ = end;
        let at = |n: &String| std::fs::symlink_metadata(Path::new(top).join(n)).ok()?.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs());
        names.iter().filter_map(|n| Some((n.clone(), at(n)?))).collect()
    }
    #[cfg(windows)]
    {
        let mut out = BTreeMap::new();
        // (a command line holds about 32,000 characters)
        for some in names.chunks(100) {
            let mut words = vec!["sh", "-c", "stat -c '%Y %n' -- \"$@\" 2>/dev/null; true", "sh"];
            words.extend(some.iter().map(String::as_str));
            for l in ask(top, &words, end).unwrap_or_default().lines() {
                out.extend(l.split_once(' ').and_then(|(t, n)| Some((n.to_string(), t.parse().ok()?))));
            }
        }
        out
    }
}

/// The files git shows changed between two moments in the work copy at `top`: those in the commits
/// made here then (its reflog: not what a fetch or a merge brought), and those changed and not
/// committed that were last written then. Whole paths.
fn changed_in_git(top: &str, from: u64, to: u64, end: Instant) -> Result<Vec<String>, String> {
    let git = |words: &[&str]| ask(top, &[&["git", "--no-optional-locks", "-c", "core.fsmonitor=false"], words].concat(), end);
    let mut names: Vec<String> = Vec::new();
    // (no commit yet: there is no reflog)
    let log = git(&["reflog", "show", "--date=unix", "-n", "500", "--format=%H %gd %gs", "HEAD", "--"]).unwrap_or_default();
    let made: Vec<&str> = log
        .lines()
        .filter_map(|l| {
            let (id, rest) = l.split_once(" HEAD@{")?;
            let (at, what) = rest.split_once("} ")?;
            let here = ["commit", "cherry-pick", "revert", "am"].contains(&what.split([':', ' ']).next()?);
            (here && (from..=to).contains(&at.parse().ok()?)).then_some(id)
        })
        .take(100)
        .collect();
    if !made.is_empty() {
        let shown = git(&[&["show", "--format=", "--name-only", "--no-renames", "-z"], made.as_slice()].concat())?;
        names.extend(shown.split('\0').map(|n| n.trim_start_matches('\n').to_string()).filter(|n| !n.is_empty()));
    }
    let status = git(&["status", "--porcelain", "-z", "--no-renames", "--untracked-files=all"])?;
    let now: Vec<String> = status.split('\0').filter_map(|l| l.get(3..)).map(str::to_string).take(FILES).collect();
    let at = written_at(top, &now, end);
    // (one that's gone has no time of its own: its folder's, which its going changed)
    let up = |n: &str| n.rsplit_once('/').map_or(".", |(d, _)| d).to_string();
    let gone: Vec<String> = now.iter().filter(|n| !at.contains_key(*n)).map(|n| up(n)).collect();
    let folder_at = if gone.is_empty() { BTreeMap::new() } else { written_at(top, &gone, end) };
    names.extend(now.into_iter().filter(|n| at.get(n).or_else(|| folder_at.get(&up(n))).is_none_or(|t| (from..=to).contains(t))));
    names.truncate(FILES);
    Ok(names.into_iter().map(|n| format!("{}/{n}", top.trim_end_matches('/'))).collect())
}

/// What the task's agent changed, from the audit log's entries (all agents', oldest first) and git.
pub fn find(task: &Task, log: &[Entry], agents: &[Agent], home: &str, now: u64) -> Changes {
    let to = task.closed.unwrap_or(now);
    let theirs = |e: &Entry| e.agent.eq_ignore_ascii_case(&task.agent);
    // (no id was noted when the window didn't answer: then its time and agent say whose it is)
    let mine = |e: &Entry| e.task == task.id || (e.task == "-" && theirs(e) && (task.given..=to).contains(&e.time));
    let entries: Vec<&Entry> = log.iter().filter(|e| mine(e)).collect();
    let mut out = Changes { task: task.clone(), files: entries.iter().filter_map(|e| written(e)).map(|p| (p.to_string(), How::Edited)).collect(), notes: Vec::new() };

    // git, for what shell commands did; and for a program whose tools aren't in the log, all there is
    let agent = agents.iter().find(|a| a.name == task.agent);
    let unseen = !log.iter().any(theirs) && agent.is_some_and(|a| !a.claude);
    if !unseen && !entries.iter().any(|e| is_shell(e)) {
        return out;
    }
    if agent.is_some_and(|a| a.sandboxed) {
        out.notes.push("it runs in a sandbox, so git isn't asked what its shell commands changed".into());
        return out;
    }
    // (what it was on before this one isn't this one's, though this one was given by then)
    let first = entries.first().map_or(task.given, |e| e.time);
    let from = log.iter().filter(|e| theirs(e) && !mine(e) && (task.given..first).contains(&e.time)).map(|e| e.time).max().unwrap_or(task.given);

    let mut dirs: Vec<String> = entries.iter().rev().filter(|e| is_shell(e)).flat_map(|e| folders(&e.detail, home)).collect();
    dirs.extend(out.files.keys().filter_map(|f| f.rsplit_once('/')).map(|(d, _)| d.to_string()));
    dirs.extend(agent.map(|a| a.dir.replacen('~', home, 1)).filter(|d| d.starts_with('/')));
    let mut asked: Vec<&String> = Vec::new();
    let mut tops: Vec<String> = Vec::new();
    let end = Instant::now() + PATIENCE;
    for d in &dirs {
        // (a folder in a work copy that's known already is most of them)
        if asked.contains(&d) || tops.iter().any(|t| Path::new(d).starts_with(t) && !Path::new(d).join(".git").exists()) {
            continue;
        }
        asked.push(d);
        if tops.len() == COPIES || asked.len() > COPIES * 4 {
            out.notes.push(format!("it was in more than {COPIES} work copies: only the last ones were looked at"));
            break;
        }
        // (its folder, and where its .git is: elsewhere for a linked work copy. Not one: nothing to ask)
        let Ok(at) = ask(d, &["git", "rev-parse", "--path-format=absolute", "--show-toplevel", "--git-common-dir"], end) else { continue };
        let Some(top) = at.lines().next().map(str::to_string).filter(|t| !t.is_empty() && !tops.contains(t)) else { continue };
        // (git runs what a repository's own settings say: never on one that a sandboxed agent can write)
        if let Some(a) = agents.iter().find(|a| a.sandboxed && at.lines().any(|p| Path::new(p).starts_with(&a.dir))) {
            out.notes.push(format!("{top} is {}'s, which runs in a sandbox: git isn't asked there", a.name));
            continue;
        }
        tops.push(top);
    }

    let others: Vec<&Entry> = log.iter().filter(|e| !theirs(e) && (from..=to).contains(&e.time)).collect();
    for top in &tops {
        match changed_in_git(top, from, to, end) {
            Ok(files) => {
                let mut added = false;
                for f in files {
                    // (another agent's own edit in the same work copy isn't this one's doing)
                    if !out.files.contains_key(&f) && !others.iter().any(|e| written(e) == Some(&f)) {
                        out.files.insert(f, How::Git);
                        added = true;
                    }
                }
                let mut too: Vec<&str> = others.iter().filter(|e| is_shell(e) && folders(&e.detail, home).iter().any(|d| Path::new(d).starts_with(top))).map(|e| e.agent.as_str()).collect();
                too.sort();
                too.dedup();
                if added && !too.is_empty() {
                    out.notes.push(format!("{} ran commands in {top} meanwhile: what git shows there may be theirs", too.join(", ")));
                }
            }
            Err(why) => out.notes.push(format!("git in {top}: {why}")),
        }
    }
    out
}

fn to_json(c: &Changes) -> Value {
    let files: Vec<Value> = c.files.iter().map(|(p, how)| json!({ "path": p, "how": if *how == How::Edited { "edited" } else { "git" } })).collect();
    json!({ "id": c.task.id, "agent": c.task.agent, "state": c.task.state, "text": c.task.text, "given": c.task.given, "closed": c.task.closed, "files": files, "notes": c.notes })
}

fn from_json(v: &Value) -> Option<Changes> {
    let word = |k: &str| v[k].as_str().map(str::to_string);
    let files = v["files"].as_array()?.iter().map(|f| Some((f["path"].as_str()?.to_string(), if f["how"] == "edited" { How::Edited } else { How::Git }))).collect::<Option<_>>()?;
    let notes = v["notes"].as_array()?.iter().filter_map(|n| n.as_str().map(str::to_string)).collect();
    Some(Changes { task: Task { id: word("id")?, agent: word("agent")?, text: word("text")?, state: word("state")?, given: v["given"].as_u64()?, closed: v["closed"].as_u64() }, files, notes })
}

fn shown(c: &Changes) -> String {
    let n = c.files.len();
    let mut out = format!("{}  {}, {}: {}\n    {}\n", c.task.id, c.task.agent, c.task.state, if n == 1 { "1 file".into() } else { format!("{n} files") }, crate::chat::task_gist(&c.task.text, 100));
    for (path, how) in &c.files {
        out += &format!("  {path}{}\n", if *how == How::Git { "  (by git)" } else { "" });
    }
    for n in &c.notes {
        out += &format!("  note: {n}\n");
    }
    out
}

/// A task as the window tells it (`pingpong task ID --json`, or one of `pingpong tasks --json`).
fn read_task(v: &Value, now: u64) -> Option<Task> {
    let word = |k: &str| v[k].as_str().map(str::to_string);
    let state = word("state")?;
    let events = v["events"].as_array().map(Vec::as_slice).unwrap_or_default();
    let open = !["done", "failed"].contains(&state.as_str());
    // (a merge can come after the close)
    let close = events.iter().find(|e| e["what"] == state.as_str()).or(events.last()).and_then(|e| e["time"].as_u64());
    let given = events.first().and_then(|e| e["time"].as_u64()).or_else(|| Some(now.saturating_sub(v["age"].as_u64()?)))?;
    Some(Task { id: word("id")?, agent: word("agent")?, text: word("text")?, state, given, closed: if open { None } else { Some(close.unwrap_or(now)) } })
}

/// What the window answers to a command, as JSON.
pub(crate) fn window(verb: &str, words: &str) -> Result<Value, String> {
    let text = crate::control::call(verb, "", words.as_bytes())?;
    serde_json::from_str(&text).map_err(|e| format!("the window's answer can't be read: {e}"))
}

/// Closed tasks' files are kept, for so many tasks.
const KEPT: usize = 500;

fn kept(id: &str) -> std::path::PathBuf {
    crate::config::path().with_file_name("changes").join(format!("{id}.json"))
}

fn home() -> String {
    if cfg!(windows) {
        ask("/", &["printenv", "HOME"], Instant::now() + Duration::from_secs(5)).unwrap_or_default().trim().to_string()
    } else {
        dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default()
    }
}

/// The files changed for one task: as kept when it closed, or worked out now. Err: it's an agent of
/// another machine, or the log can't be read.
pub fn of(task: &Task) -> Result<Changes, String> {
    let now = crate::chat::now();
    if task.closed.is_some() && crate::chat::looks_like_id(&task.id) {
        if let Some(c) = std::fs::read_to_string(kept(&task.id)).ok().and_then(|t| from_json(&serde_json::from_str(&t).ok()?)) {
            return Ok(c);
        }
    }
    let log = crate::audit::query(&crate::audit::audit_path(), None, Some(now.saturating_sub(task.given)), None, now)?;
    let agents = agents_here();
    if !agents.iter().any(|a| a.name == task.agent) && !log.iter().any(|e| e.task == task.id) {
        return Err(format!("{} isn't an agent of this machine, or left no trace here: ask with pingpong changes on the machine it ran on", task.agent));
    }
    let mut c = find(task, &log, &agents, &home(), now);
    if task.closed.is_some_and(|t| now.saturating_sub(t) > 60) && c.files.values().any(|h| *h == How::Git) {
        c.notes.push("worked out after it closed: what was changed again since isn't told apart".into());
    }
    Ok(c)
}

/// The task with this id, asked of the window.
pub fn task(id: &str) -> Result<Task, String> {
    window("task", &format!("{id}\njson")).and_then(|v| read_task(&v, crate::chat::now()).ok_or_else(|| "the window's answer can't be read".into()))
}

/// Keeps what a task that was just closed changed. `said`: the window's answer to the close, with its id.
pub fn keep(said: &str) {
    let Some(id) = said.split_whitespace().map(|w| w.trim_end_matches(':')).find(|w| crate::chat::looks_like_id(w)) else { return };
    let Ok(c) = task(id).and_then(|t| of(&t)) else { return };
    let file = kept(id);
    let Some(dir) = file.parent() else { return };
    if c.task.closed.is_none() || std::fs::create_dir_all(dir).is_err() || std::fs::write(&file, to_json(&c).to_string()).is_err() {
        return;
    }
    let mut all: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    all.sort();
    for (_, old) in all.iter().take(all.len().saturating_sub(KEPT)) {
        let _ = std::fs::remove_file(old);
    }
}

/// `pingpong changes [ID|NAME] [--json]`; neither: the open tasks of the agent asking, or of all here.
pub fn client(words: &[String], from: &str, json: bool) -> Result<String, String> {
    let which = match words {
        [] => from.to_string(),
        [one] if !one.starts_with('-') => one.trim_start_matches('@').to_string(),
        _ => return Err("pingpong changes [ID|NAME] [--json]".into()),
    };
    let now = crate::chat::now();
    let mut all = Vec::new();
    if crate::chat::looks_like_id(&which) {
        all.push(of(&task(&which)?)?);
    } else {
        let name = which.to_lowercase();
        let open = window("tasks", &if name.is_empty() { "json".into() } else { format!("agent {name}\njson") })?;
        let open: Vec<Task> = open["tasks"].as_array().into_iter().flatten().filter_map(|t| read_task(t, now)).collect();
        for t in &open {
            match of(t) {
                Ok(c) => all.push(c),
                // (all of them: the other machine's agents are its own to ask)
                Err(why) if !name.is_empty() => return Err(why),
                Err(_) => {}
            }
        }
        if all.is_empty() && !json {
            return Ok(format!("no open tasks {}(pingpong changes ID shows a closed one's)\n", if name.is_empty() { "here ".into() } else { format!("for {name} ") }));
        }
    }
    Ok(if json { json!({ "tasks": all.iter().map(to_json).collect::<Vec<_>>() }).to_string() + "\n" } else { all.iter().map(shown).collect() })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: u64, agent: &str, task: &str, tool: &str, detail: &str) -> Entry {
        Entry { time, agent: agent.into(), task: task.into(), tool: tool.into(), detail: detail.into(), ok: true }
    }

    fn agent(name: &str, dir: &str) -> Agent {
        Agent { name: name.into(), dir: dir.into(), claude: true, sandboxed: false }
    }

    fn a_task(given: u64, closed: Option<u64>) -> Task {
        Task { id: "t-1".into(), agent: "kite".into(), text: "do it".into(), state: if closed.is_some() { "done" } else { "taken" }.into(), given, closed }
    }

    #[test]
    fn edits_come_from_the_log_by_task() {
        let mut failed = entry(130, "kite", "t-1", "Write", "/w/failed");
        failed.ok = false;
        let log = [
            entry(90, "kite", "t-0", "Edit", "/w/before"),
            entry(110, "kite", "t-1", "Edit", "/w/a.rs"),
            entry(111, "kite", "t-1", "Edit", "/w/a.rs"),
            entry(112, "kite", "t-1", "Read", "/w/read"),
            entry(120, "kite", "-", "NotebookEdit", "/w/n.ipynb"),
            failed,
            entry(140, "wren", "t-2", "Write", "/w/hers"),
            entry(150, "wren", "-", "Write", "/w/hers-too"),
            entry(500, "kite", "-", "Write", "/w/after"),
        ];
        let c = find(&a_task(100, Some(200)), &log, &[agent("kite", "/nowhere")], "/home/x", 900);
        assert_eq!(c.files.keys().collect::<Vec<_>>(), ["/w/a.rs", "/w/n.ipynb"]);
        assert!(c.files.values().all(|h| *h == How::Edited) && c.notes.is_empty());
        assert!(shown(&c).starts_with("t-1  kite, done: 2 files\n    do it\n  /w/a.rs\n"), "{}", shown(&c));
        assert_eq!(from_json(&to_json(&c)), Some(c));
    }

    #[test]
    fn the_folders_a_command_goes_to() {
        let of = |c: &str| folders(c, "/home/x");
        assert_eq!(of("cd /w/a && make; git -C ~/b status; (cd \"$HOME/c\"; ls)"), ["/w/a", "/home/x/b", "/home/x/c"]);
        assert_eq!(of("cd '/w/a' python3 -"), ["/w/a"], "a newline is a space in the log");
        assert_eq!(of("cd ~ && cd sub && cd $D/x && echo cd ~other; cd"), ["/home/x"]);
    }

    #[test]
    fn a_task_as_the_window_tells_it() {
        let closed = json!({ "id": "a-1", "agent": "kite", "text": "x", "state": "done", "events": [{ "time": 5, "what": "given" }, { "time": 9, "what": "done" }, { "time": 12, "what": "merged" }] });
        let t = read_task(&closed, 100).unwrap();
        assert_eq!((t.given, t.closed), (5, Some(9)));
        let t = read_task(&json!({ "id": "a-2", "agent": "kite", "text": "x", "state": "taken", "age": 30 }), 100).unwrap();
        assert_eq!((t.given, t.closed), (70, None));
        assert!(read_task(&json!({ "error": 1 }), 100).is_none());
    }

    #[cfg(not(windows))]
    mod with_git {
        use super::*;
        use std::path::PathBuf;

        /// A repository whose commits and files have the times given.
        struct Repo(PathBuf);

        impl Repo {
            fn new(name: &str) -> Repo {
                let dir = std::env::temp_dir().join(format!("pp-test-changes-{}-{name}", std::process::id()));
                let _ = std::fs::remove_dir_all(&dir);
                std::fs::create_dir_all(&dir).unwrap();
                let r = Repo(dir.canonicalize().unwrap());
                r.git(1, &["init", "-q", "-b", "main"]);
                r
            }
            fn git(&self, at: u64, words: &[&str]) {
                let date = format!("@{at} +0000");
                let mut c = Command::new("git");
                c.args(["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false"]).args(words).current_dir(&self.0);
                let out = c.env("GIT_COMMITTER_DATE", &date).env("GIT_AUTHOR_DATE", &date).output().unwrap();
                assert!(out.status.success(), "{words:?}: {}", String::from_utf8_lossy(&out.stderr));
            }
            fn at(&self, name: &str) -> String {
                self.0.join(name).display().to_string()
            }
            fn write(&self, at: u64, name: &str) {
                let p = self.0.join(name);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(&p, format!("{at}\n")).unwrap();
                self.touch(at, name);
            }
            fn touch(&self, at: u64, name: &str) {
                std::fs::File::open(self.0.join(name)).unwrap().set_modified(std::time::UNIX_EPOCH + Duration::from_secs(at)).unwrap();
            }
            fn commit(&self, at: u64, names: &[&str]) {
                names.iter().for_each(|n| self.write(at, n));
                self.git(at, &["add", "-A", "--"].iter().chain(names).copied().collect::<Vec<_>>());
                self.git(at, &["commit", "-q", "-m", "x"]);
            }
            fn names(&self, c: &Changes) -> Vec<String> {
                c.files.keys().map(|f| f.strip_prefix(&format!("{}/", self.0.display())).unwrap_or(f).to_string()).collect()
            }
        }

        impl Drop for Repo {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn shell_steps_come_from_git_between_the_start_and_the_close() {
            let r = Repo::new("steps");
            r.commit(50, &["old", "gone", "dir/gone", "moved", "kept"]);
            r.git(60, &["checkout", "-q", "-b", "side"]);
            r.commit(150, &["merged-in"]); // (made here, in the task's time)
            r.git(150, &["checkout", "-q", "main"]);
            r.commit(160, &["committed", "a b\u{e9}\"c"]);
            r.commit(400, &["committed-later"]);
            r.write(170, "new/file");
            r.write(180, "old");
            r.write(90, "dirty-before");
            r.write(300, "dirty-after");
            r.write(175, "theirs");
            std::fs::remove_file(r.0.join("dir/gone")).unwrap();
            r.touch(185, "dir");
            let here = r.0.display().to_string();
            let mut log = vec![entry(110, "kite", "t-1", "Bash", &format!("cd {here}/new && make")), entry(175, "wren", "t-2", "Write", &r.at("theirs"))];
            // (its own folder is elsewhere: the command says where it was)
            let agents = [agent("kite", "/nowhere"), agent("wren", &here)];
            let c = find(&a_task(100, Some(200)), &log, &agents, "/home/x", 900);
            assert_eq!(r.names(&c), ["a b\u{e9}\"c", "committed", "dir/gone", "merged-in", "new/file", "old"]);
            assert!(c.files.values().all(|h| *h == How::Git) && c.notes.is_empty(), "{:?}", c.notes);
            // what its edit tool wrote is said to be edited; and another's commands there are mentioned
            log.push(entry(120, "kite", "t-1", "Edit", &r.at("old")));
            log.push(entry(130, "wren", "t-2", "Bash", &format!("git -C {here} status")));
            let c = find(&a_task(100, Some(200)), &log, &agents, "/home/x", 900);
            assert_eq!((c.files[&r.at("old")], c.files[&r.at("committed")]), (How::Edited, How::Git));
            assert!(c.notes.len() == 1 && c.notes[0].starts_with("wren ran commands in "), "{:?}", c.notes);
            // still open: up to now
            let c = find(&a_task(100, None), &log, &agents, "/home/x", 900);
            assert!(["committed-later", "dirty-after"].iter().all(|n| r.names(&c).contains(&n.to_string())));
            // given while it was on another: that one's files aren't this one's
            log.insert(0, entry(165, "kite", "t-0", "Bash", "make"));
            log.iter_mut().filter(|e| e.task == "t-1").for_each(|e| e.time = 172);
            let c = find(&a_task(100, Some(200)), &log, &agents, "/home/x", 900);
            assert_eq!(r.names(&c), ["dir/gone", "new/file", "old"]);
        }

        #[test]
        fn git_is_asked_only_where_it_should_be() {
            let r = Repo::new("where");
            // a repository's own settings can name programs, which git status would run
            let ran = r.0.join("ran");
            r.commit(50, &["old", ".gitattributes"]);
            std::fs::write(r.0.join(".gitattributes"), "* filter=x\n").unwrap();
            r.git(60, &["config", "filter.x.clean", &format!("touch {}; cat", ran.display())]);
            r.write(150, "old");
            let here = r.0.display().to_string();
            let task = a_task(100, Some(200));
            let shell = [entry(110, "kite", "t-1", "Bash", &format!("cd {here}; make"))];
            let boxed = |name: &str| Agent { sandboxed: true, ..agent(name, &here) };
            let c = find(&task, &shell, &[boxed("kite")], "/h", 900);
            assert!(c.files.is_empty() && c.notes[0].contains("sandbox"), "{:?}", c.notes);
            let c = find(&task, &shell, &[agent("kite", "/nowhere"), boxed("wren")], "/h", 900);
            assert!(c.files.is_empty() && c.notes[0].contains("is wren's"), "{:?}", c.notes);
            assert!(!ran.exists(), "a sandboxed agent's repository had its program run");
            // only edits, or nothing at all: a Claude Code agent's folder isn't looked at
            let edit = [entry(110, "kite", "t-1", "Edit", "/w/a")];
            assert_eq!(find(&task, &edit, &[agent("kite", &here)], "/h", 900).files.len(), 1);
            assert!(find(&task, &[], &[agent("kite", &here)], "/h", 900).files.is_empty());
            // a program whose tools aren't in the log: git is all there is
            let other = Agent { claude: false, ..agent("kite", &here) };
            assert!(find(&task, &[], &[other], "/h", 900).files.contains_key(&r.at("old")));
        }
    }
}
