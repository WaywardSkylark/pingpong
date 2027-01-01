// SPDX-License-Identifier: GPL-2.0-or-later
//! Tools for agents (0.11): `pingpong peek` (what another agent's terminal shows now),
//! `pingpong workspace` (a worktree, a private settings folder and a staging window in one go) and
//! `pingpong build` (builds in turn on a machine: one, or two when there is room for both; each agent is
//! told when its own is done).

use std::path::{Path, PathBuf};
use std::process::Command;

// ---- peek ----

/// What the agent's terminal on this machine shows now: its screen, or with `lines`, that many lines
/// of what scrolled past as well (wrapped lines joined; blank lines at the end left out).
pub fn peek_local(name: &str, lines: Option<u32>) -> Result<String, String> {
    let mut c = crate::chat::tmux();
    let target = format!("{}{name}", crate::chat::prefix());
    c.args(["capture-pane", "-p", "-J", "-t", &target]);
    if let Some(n) = lines {
        c.args(["-S", &format!("-{n}")]);
    }
    crate::chat::question(c).map(|s| tidy_screen(&s)).map_err(|e| format!("{name}'s terminal can't be read: {e}"))
}

/// A captured screen without the blank lines at its end, or the spaces at the end of each line.
pub fn tidy_screen(screen: &str) -> String {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).collect();
    let end = lines.iter().rposition(|l| !l.is_empty()).map(|i| i + 1).unwrap_or(0);
    lines[..end].iter().map(|l| format!("{l}\n")).collect()
}

/// `-n N` for peek: a number of lines, at most 5000.
pub fn peek_lines(text: Option<&str>) -> Result<Option<u32>, String> {
    match text.map(str::trim).filter(|t| !t.is_empty()) {
        None => Ok(None),
        Some(t) => t.parse::<u32>().map(|n| Some(n.min(5000))).map_err(|_| format!("-n wants a number of lines, not {t}")),
    }
}

/// The command that asks the pingpong on another machine for one of its agents' screens (`name`
/// already checked with good_name: it goes into a shell).
pub fn far_peek_command(name: &str, lines: Option<u32>, windows: bool) -> String {
    let n = lines.map(|n| format!(" -n {n}")).unwrap_or_default();
    if windows {
        crate::ssh::powershell(&format!("$p = (Get-Command pp -ErrorAction SilentlyContinue).Source; if (-not $p) {{ $p = \"$env:USERPROFILE\\pingpong\\pp.exe\" }}; & $p peek {name} --here{n}; exit $LASTEXITCODE"))
    } else {
        format!("PATH=\"$HOME/.local/bin:$PATH\" pingpong peek {name} --here{n}")
    }
}

// ---- the build slot ----

/// Where the build line is kept: a ticket per build (`TICKET.ticket`: who, the folder, the
/// command), its log, and when it's over its status.
pub fn builds_dir() -> PathBuf {
    crate::config::path().with_file_name("builds")
}

/// A build's tmux session is this and its ticket (not pp-: it isn't an agent).
pub fn build_prefix() -> &'static str {
    if crate::config::staging() { "ppsbuild-" } else { "ppbuild-" }
}

/// A ticket: when it was asked for (in nanoseconds, so names sort in the order they came) and by
/// which process.
pub fn new_ticket(nanos: u128, pid: u32) -> String {
    format!("{nanos:020}-{pid}")
}

/// A path as the build's shell sees it (on Windows that shell is in WSL).
fn shell_path(p: &Path) -> String {
    let s = p.display().to_string();
    if cfg!(windows) { crate::chat::wsl_path(&s) } else { s }
}

/// A word safe in a POSIX shell, whatever it holds.
fn quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The shell text of a build's command. One word is shell text already ("cd x && make"); of several,
/// each reaches the command as it was given. (The shell is sh on Windows too: a build runs in WSL.)
pub fn command_text(words: &[String]) -> String {
    let safe = |w: &str| w.chars().all(|c| c.is_ascii_alphanumeric() || "_./=:@%+,-".contains(c));
    let word = |w: &String| match w.split_once('=') {
        _ if !w.is_empty() && safe(w) => w.clone(),
        // (quoted whole, NAME=VALUE before the command would be the command)
        Some((name, value)) if name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') => format!("{name}={}", quote(value)),
        _ => quote(w),
    };
    if let [text] = words { text.clone() } else { words.iter().map(word).collect::<Vec<_>>().join(" ") }
}

/// The script a build's tmux session runs ($0: the command). It waits for its turn (the oldest
/// ticket whose session is still there goes first; one whose session has gone is dropped), runs the
/// command under nice with its output in the log, writes "STATUS SECONDS", then runs `me --done`
/// (which tells whoever asked) and gives its ticket up. `me` is `pingpong build`.
///
/// When its turn has come it also waits for room: `me --room` ends with 4 for too little memory and
/// 5 for full cores, and says why, which is kept in TICKET.why (empty once it goes on). Anything
/// else starts the build: a check that fails mustn't stop every build. See Holds for how long.
///
/// The second in line may run beside the first, once that one has started, when `me --room second`
/// says (with 0, and nothing else) that there is room for both. There are never more than two.
pub fn runner_script(queue: &str, ticket: &str, prefix: &str, me: &str, holds: Holds) -> String {
    format!(
        r#"q={q}; t={t}; p={p}
beside=
while :; do
  first=; second=
  for f in "$q"/*.ticket; do
    [ -e "$f" ] || break
    s=${{f##*/}}; s=${{s%.ticket}}
    if tmux has-session -t "$p$s" 2>/dev/null; then
      if [ -z "$first" ]; then first=$s; [ "$s" = "$t" ] && break; else second=$s; break; fi
      continue
    fi
    rm -f "$f"
  done
  [ "$first" = "$t" ] && break
  [ -z "$first" ] && break
  if [ "$second" = "$t" ] && [ -e "$q/$first.log" ] && {me} --room second >/dev/null 2>&1; then beside=1; break; fi
  printf 'pingpong build: waiting for %s\n' "$first"; sleep 3
done
since=$(date +%s); told=
while [ -z "$beside" ]; do
  why=$({me} --room 2>/dev/null); room=$?
  held=$(( $(date +%s) - since ))
  case $room in 4) ;; 5) [ $held -lt {cores} ] || break ;; *) break ;; esac
  printf '%s\n' "$why" > "$q/$t.why"
  printf 'pingpong build: waiting for room: %s\n' "$why"
  if [ $held -ge {tell} ] && [ -z "$told" ]; then told=1; {me} --held {t}; fi
  sleep {every}
done
[ ! -e "$q/$t.why" ] || : > "$q/$t.why"
echo "pingpong build: started $(date +%H:%M:%S): $0"
start=$(date +%s)
{{ nice -n 15 sh -c "$0"; echo $? > "$q/$t.code"; }} 2>&1 | tee "$q/$t.log"
code=$(cat "$q/$t.code" 2>/dev/null || echo 1)
echo "$code $(( $(date +%s) - start ))" > "$q/$t.status"
rm -f "$q/$t.code"
{me} --done {t}
rm -f "$q/$t.ticket"
echo "pingpong build: finished, status $code"
"#,
        q = quote(queue),
        t = quote(ticket),
        p = quote(prefix),
        cores = holds.cores,
        tell = holds.tell,
        every = holds.every,
    )
}

/// How a build whose turn it is waits for room, in seconds: how often it looks again, how long full
/// cores hold it (it runs under nice, so it can share them), and when whoever asked is told that it
/// still waits. Too little memory holds it until there is enough.
#[derive(Clone, Copy)]
pub struct Holds {
    pub every: u32,
    pub cores: u32,
    pub tell: u32,
}

const HOLDS: Holds = Holds { every: 10, cores: 15 * 60, tell: 30 * 60 };

/// Why the build whose turn it is hasn't started, if it waits for room.
fn held(q: &Path, id: &str) -> Option<String> {
    let why = std::fs::read_to_string(q.join(format!("{id}.why"))).ok()?;
    Some(why.trim().to_string()).filter(|w| !w.is_empty())
}

/// One build in the line, as its ticket file has it.
#[derive(Debug, PartialEq, Clone)]
pub struct Ticket {
    pub id: String,
    pub who: String,
    pub dir: String,
    pub command: String,
}

pub fn ticket_text(t: &Ticket) -> String {
    format!("{}\n{}\n{}\n", t.who, t.dir, t.command.replace('\n', " "))
}

pub fn read_ticket(id: &str, text: &str) -> Ticket {
    let mut l = text.lines();
    let mut next = || l.next().unwrap_or("").to_string();
    Ticket { id: id.to_string(), who: next(), dir: next(), command: next() }
}

/// "STATUS SECONDS" from a finished build's status file.
pub fn read_status(text: &str) -> Option<(i32, u64)> {
    let mut w = text.split_whitespace();
    Some((w.next()?.parse().ok()?, w.next()?.parse().ok()?))
}

fn took(secs: u64) -> String {
    if secs < 60 { format!("{secs} s") } else { format!("{} min {} s", secs / 60, secs % 60) }
}

/// The ticket's time, as seconds since 1970.
fn ticket_secs(id: &str) -> u64 {
    id.split('-').next().and_then(|n| n.parse::<u128>().ok()).map(|n| (n / 1_000_000_000) as u64).unwrap_or(0)
}

fn now_nanos() -> u128 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0)
}

fn session_alive(id: &str) -> bool {
    let mut c = crate::chat::tmux();
    c.args(["has-session", "-t", &format!("{}{id}", build_prefix())]);
    still_there(crate::chat::probe(c))
}

fn still_there(answer: Option<Result<String, String>>) -> bool {
    !matches!(answer, Some(Err(_)))
}

/// The builds waiting or running, in turn (the first is the one running).
pub fn queued() -> Vec<Ticket> {
    let dir = builds_dir();
    let mut ids: Vec<String> = std::fs::read_dir(&dir).map(|d| d.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".ticket").map(str::to_string)).collect()).unwrap_or_default();
    ids.sort();
    ids.into_iter().filter(|id| session_alive(id)).map(|id| read_ticket(&id, &std::fs::read_to_string(dir.join(format!("{id}.ticket"))).unwrap_or_default())).collect()
}

/// The build line for `pingpong load`, given the builds whose sessions are there: how long the first
/// that runs has been at it, how many run, how many wait, and how long a build usually takes (the middle one of
/// those that finished).
pub fn line_now(dir: &Path, sessions: &[String]) -> (Option<u64>, u64, u64, Option<u64>) {
    let (mut there, mut took) = (Vec::new(), Vec::new());
    for name in std::fs::read_dir(dir).into_iter().flatten().filter_map(|e| e.ok()?.file_name().into_string().ok()) {
        if let Some(id) = name.strip_suffix(".ticket").filter(|id| sessions.iter().any(|s| s == id)) {
            there.push(id.to_string());
        } else if name.ends_with(".status") {
            took.extend(std::fs::read_to_string(dir.join(&name)).ok().as_deref().and_then(read_status).filter(|(code, _)| *code != DROPPED).map(|(_, secs)| secs));
        }
    }
    there.sort();
    took.sort();
    // (one runs from when its log was made)
    let logs: Vec<_> = there.iter().filter_map(|id| std::fs::metadata(dir.join(format!("{id}.log"))).ok()).collect();
    let secs = logs.first().map(|m| m.created().ok().and_then(|t| t.elapsed().ok()).map_or(0, |d| d.as_secs()));
    (secs, logs.len() as u64, (there.len() - logs.len()) as u64, took.get(took.len() / 2).copied())
}

/// Keeps the newest `keep` finished builds' logs and drops the rest.
fn prune(dir: &Path, keep: usize) {
    let mut done: Vec<String> = std::fs::read_dir(dir).map(|d| d.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".status").map(str::to_string)).collect()).unwrap_or_default();
    done.sort();
    let n = done.len().saturating_sub(keep);
    for id in &done[..n] {
        for ext in ["status", "log", "done", "why"] {
            let _ = std::fs::remove_file(dir.join(format!("{id}.{ext}")));
        }
    }
}

/// `pingpong build COMMAND`: the build joins the line in a tmux session of its own and runs when
/// its turn comes; who asked is told when it's over. With `wait`, this waits for that and gives
/// the end of the log and the build's own status.
pub fn build(who: &str, dir: &Path, command: &str, wait: bool) -> Result<String, String> {
    if command.trim().is_empty() {
        return Err("pingpong build [--wait] COMMAND...: runs COMMAND here when it's this build's turn (one at a time on this machine, or two when memory and load leave room)".into());
    }
    let q = builds_dir();
    std::fs::create_dir_all(&q).map_err(|e| format!("{}: {e}", q.display()))?;
    prune(&q, 20);
    let ahead = queued();
    let id = new_ticket(now_nanos(), std::process::id());
    let ticket = Ticket { id: id.clone(), who: who.to_string(), dir: shell_path(dir), command: command.trim().to_string() };
    std::fs::write(q.join(format!("{id}.ticket")), ticket_text(&ticket)).map_err(|e| e.to_string())?;
    // (on Windows the build runs in WSL, where `pingpong` is the wrapper on a login shell's PATH)
    // (on Windows the build runs in WSL: it reports back through this same pp.exe, by its WSL path, with
    // the settings folder in use handed across by WSLENV, so a staging run's build reports to the
    // staging window and not to the installed one)
    let me = if cfg!(windows) {
        let me = std::env::current_exe().map(|p| crate::chat::wsl_path(&p.display().to_string())).unwrap_or_else(|_| "pingpong".into());
        format!("WSLENV=PINGPONG_STAGING:PINGPONG_CONFIG_DIR:PINGPONG_AGENT {} build", quote(&me))
    } else {
        format!("{} build", quote(&std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "pingpong".into())))
    };
    let script = runner_script(&shell_path(&q), &id, build_prefix(), &me, HOLDS);
    let session = format!("{}{id}", build_prefix());
    let mut c = crate::chat::tmux();
    c.args(["new-session", "-d", "-s", &session, "-x", "200", "-y", "50", "-c", &ticket.dir]);
    if !who.is_empty() {
        c.args(["-e", &format!("PINGPONG_AGENT={who}")]);
    }
    // (tmux's sessions get its server's environment, not this one's: the settings folder in use is
    // passed on, or the build would report to another pingpong's)
    for var in ["PINGPONG_STAGING", "PINGPONG_CONFIG_DIR", "XDG_CONFIG_HOME"] {
        if let Ok(v) = std::env::var(var) {
            c.args(["-e", &format!("{var}={v}")]);
        }
    }
    if cfg!(windows) {
        c.args(["bash", "-lc", &script, command.trim()]);
    } else {
        c.args(["sh", "-c", &script, command.trim()]);
    }
    if let Err(e) = crate::chat::run(c) {
        let _ = std::fs::remove_file(q.join(format!("{id}.ticket")));
        return Err(format!("the build couldn't be started: {e}"));
    }
    let log = shell_path(&q.join(format!("{id}.log")));
    if !wait {
        let place = if ahead.is_empty() { "It's starting now".to_string() } else { format!("{} ahead of it ({})", ahead.len(), ahead.iter().map(|t| if t.who.is_empty() { "you".to_string() } else { t.who.clone() }).collect::<Vec<_>>().join(", ")) };
        let told = if who.is_empty() { "pingpong builds shows how it's going".to_string() } else { format!("{who} is told in its prompt when it's over") };
        return Ok(format!("build {id}: {place}. {told}. To watch it: tmux attach -t {session}. Its log: {log}\n"));
    }
    // --wait: until its status is written (or its session is gone without one, a few checks in a row)
    wait_for_build(&id, &q, &log, || session_alive(&id), || std::thread::sleep(std::time::Duration::from_secs(2)))
}

/// Waits for a build's status file. A session check can miss now and then (from Windows it goes
/// through wsl), so give up only after three misses in a row, and never while the status file is
/// there (it may only be partly written).
fn wait_for_build(id: &str, q: &Path, log: &str, mut session_alive: impl FnMut() -> bool, mut pause: impl FnMut()) -> Result<String, String> {
    let status = q.join(format!("{id}.status"));
    let mut misses = 0u32;
    loop {
        pause();
        if let Some((code, secs)) = std::fs::read_to_string(&status).ok().as_deref().and_then(read_status) {
            let text = std::fs::read_to_string(q.join(format!("{id}.log"))).unwrap_or_default();
            let tail: Vec<&str> = text.lines().rev().take(30).collect();
            let tail: String = tail.into_iter().rev().map(|l| format!("{l}\n")).collect();
            let head = format!("{tail}pingpong build: {} in {} (log: {log})\n", if code == 0 { "ok".to_string() } else { format!("failed, status {code}") }, took(secs));
            return if code == 0 { Ok(head) } else { Err(head.trim_end().to_string()) };
        }
        if status.exists() {
            continue;
        }
        if session_alive() {
            misses = 0;
        } else {
            misses += 1;
            if misses >= 3 && !status.exists() {
                return Err(format!("the build's session ended without finishing (log: {log})"));
            }
        }
    }
}

/// What whoever asked for a build is told when it's over: how it went, how long it took, where
/// the log is, and on a failure the last lines of it.
pub fn done_text(t: &Ticket, code: i32, secs: u64, log_path: &str, log: &str) -> String {
    let what = format!("`{}` in {}", t.command, t.dir);
    if code == 0 {
        format!("[build] your build is done: ok in {} ({what}). Log: {log_path}", took(secs))
    } else {
        let tail: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).rev().take(5).collect();
        let tail: Vec<&str> = tail.into_iter().rev().collect();
        format!("[build] your build FAILED (status {code}) after {} ({what}). Last lines: {} Log: {log_path}", took(secs), tail.join(" | "))
    }
}

/// `pingpong build --done TICKET` (the build's own session runs it at the end): the one who
/// asked gets a message in its inbox (typed in when its prompt is ready, like any other).
pub fn build_done(id: &str) -> Result<String, String> {
    let q = builds_dir();
    let t = read_ticket(id, &std::fs::read_to_string(q.join(format!("{id}.ticket"))).map_err(|_| format!("there's no build {id}"))?);
    let (code, secs) = std::fs::read_to_string(q.join(format!("{id}.status"))).ok().as_deref().and_then(read_status).ok_or(format!("build {id} hasn't finished"))?;
    let log = std::fs::read_to_string(q.join(format!("{id}.log"))).unwrap_or_default();
    let text = done_text(&t, code, secs, &shell_path(&q.join(format!("{id}.log"))), &log);
    tell(&t, &format!("build-{id}"), &text)
}

/// `pingpong build --held TICKET` (from the build's own session): whoever asked is told that it
/// still waits for room, and why.
pub fn build_held(id: &str) -> Result<String, String> {
    let q = builds_dir();
    let t = read_ticket(id, &std::fs::read_to_string(q.join(format!("{id}.ticket"))).map_err(|_| format!("there's no build {id}"))?);
    let why = held(&q, id).ok_or(format!("build {id} isn't waiting for room"))?;
    tell(&t, &format!("build-{id}-held"), &format!("[build] your build has had its turn for {} but waits for room: {why}. It starts by itself when there is. ({})", took(u64::from(HOLDS.tell)), t.command))
}

/// The status of a build that was dropped.
const DROPPED: i32 = 143;

/// Who may drop a build: whoever asked for it, the user (who has no agent's name) and the lead.
fn may_drop(who: &str, asked: &str, lead: &str) -> bool {
    who.is_empty() || who == asked || who == lead
}

/// `pingpong build --drop ID`: a build that waits or runs here is ended and leaves the line. Whoever
/// asked for it is told, when it was someone else.
pub fn build_drop(who: &str, id: &str, lead: impl FnOnce() -> String) -> Result<String, String> {
    let t = queued().into_iter().find(|t| t.id == id).ok_or(format!("no build '{id}' waits or runs on this machine: pingpong builds lists them with their IDs"))?;
    if !may_drop(who, &t.who, "") && !may_drop(who, &t.who, &lead()) {
        return Err(format!("build {id} is {}: only whoever asked for it, the lead or the user drops it", if t.who.is_empty() { "the user's".to_string() } else { format!("{}'s", t.who) }));
    }
    let mut c = crate::chat::tmux();
    // (= : this session and no other whose name starts the same)
    c.args(["kill-session", "-t", &format!("={}{id}", build_prefix())]);
    crate::chat::run(c).map_err(|e| format!("build {id} couldn't be ended: {e}"))?;
    let q = builds_dir();
    let file = |ext: &str| q.join(format!("{id}.{ext}"));
    let secs = std::fs::metadata(file("log")).ok().and_then(|m| m.created().ok()?.elapsed().ok()).map_or(0, |d| d.as_secs());
    std::fs::write(file("status"), format!("{DROPPED} {secs}\n")).map_err(|e| e.to_string())?;
    for ext in ["ticket", "code"] {
        let _ = std::fs::remove_file(file(ext));
    }
    if who != t.who {
        tell(&t, &format!("build-{id}"), &format!("[build] your build was dropped by {}: {} (in {})", if who.is_empty() { "the user" } else { who }, t.command, t.dir))?;
    }
    Ok(format!("dropped build {id}: {}\n", t.command))
}

fn tell(t: &Ticket, line: &str, text: &str) -> Result<String, String> {
    if t.who.is_empty() || !crate::chat::good_name(&t.who) {
        return Ok(format!("{text}\n"));
    }
    let now = crate::chat::now();
    let line = crate::chat::Line { id: line.to_string(), time: now, from: "pingpong".into(), human: false, kind: crate::chat::Kind::Say, to: t.who.clone(), text: text.to_string() };
    crate::chat::inbox_add(&crate::chat::inbox_dir(), &t.who, &line).map_err(|e| format!("{}'s inbox can't be written: {e}", t.who))?;
    Ok(format!("{} was told: {text}\n", t.who))
}

/// The line `pingpong status` has for a build that waits for room here, or nothing.
pub fn next_held() -> String {
    let q = builds_dir();
    let ids = std::fs::read_dir(&q).into_iter().flatten().filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".why").map(str::to_string));
    ids.filter(|id| q.join(format!("{id}.ticket")).exists()).min().and_then(|id| held(&q, &id)).map_or(String::new(), |why| format!("the next build here waits for room: {why}\n"))
}

/// `pingpong builds`: what's running and waiting, in turn, and the last few that finished.
pub fn builds_shown() -> String {
    let q = builds_dir();
    let now = crate::chat::now();
    let ago = |id: &str| took(now.saturating_sub(ticket_secs(id)));
    let mut out = String::new();
    for t in queued() {
        let why = held(&q, &t.id);
        out += &format!("{}  build {}, {}, asked {} ago: {} (in {}){}\n", if q.join(format!("{}.log", t.id)).exists() { "running" } else { "waiting" }, t.id, if t.who.is_empty() { "you" } else { &t.who }, ago(&t.id), t.command, t.dir, why.map(|w| format!("\n         it's next, and waits for room: {w}")).unwrap_or_default());
    }
    if out.is_empty() {
        out += "No build is running: the next one starts at once.\n";
    }
    let mut done: Vec<String> = std::fs::read_dir(&q).map(|d| d.filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".status").map(str::to_string)).collect()).unwrap_or_default();
    done.sort();
    for id in done.iter().rev().take(5) {
        let (code, secs) = std::fs::read_to_string(q.join(format!("{id}.status"))).ok().as_deref().and_then(read_status).unwrap_or((1, 0));
        out += &format!("finished  build {id}, {} in {}, asked {} ago (log: {})\n", match code { 0 => "ok".to_string(), DROPPED => "dropped".into(), _ => format!("failed ({code})") }, took(secs), ago(id), shell_path(&q.join(format!("{id}.log"))));
    }
    out
}

// ---- work in hand: what chat or the lead has handed out, so nobody hands it out twice ----

/// The open tasks that chat (the agent that keeps the room: `keeper`) or the lead has handed out,
/// newest first: each is a claim on that piece of work. (A hand-off claims what it hands off: the
/// Shared files view was handed to two agents at once, by chat and by the lead.)
pub fn in_hand<'a>(open: &'a [crate::chat::OpenTask], lead: &str, keeper: &str) -> Vec<&'a crate::chat::OpenTask> {
    let mut out: Vec<&crate::chat::OpenTask> = open.iter().filter(|o| (!lead.is_empty() && o.task.from == lead) || (!keeper.is_empty() && o.task.from == keeper)).collect();
    out.sort_by(|a, b| b.task.time.cmp(&a.task.time));
    out
}

/// The work in hand on one line, the newest `n`: "sam: the Shared view (from claude, 20 min ago)".
pub fn in_hand_shown(list: &[&crate::chat::OpenTask], now: u64, n: usize) -> String {
    let mut parts: Vec<String> = list.iter().take(n).map(|o| format!("{}: {} (from {}, {} ago)", o.task.agent, crate::chat::task_gist(&o.task.text, 50), o.task.from, crate::chat::age(now.saturating_sub(o.task.time)))).collect();
    if list.len() > n {
        parts.push(format!("and {} more (pingpong claims)", list.len() - n));
    }
    parts.join("; ")
}

// ---- workspace ----

/// The part of `pingpong workspace` that git does, as sh ($1 the name, $2 where the branch starts,
/// or empty: main when there is one, else what's checked out). It prints "MADE|THERE PATH REPO".
pub const WORKTREE_SCRIPT: &str = r#"set -e
common=$(git rev-parse --path-format=absolute --git-common-dir)
repo_dir=${common%/.git}; repo=${repo_dir##*/}
wt="$HOME/build/$repo-$1"
if [ -d "$wt" ]; then echo "THERE $wt $repo"; exit 0; fi
mkdir -p "$HOME/build"
if git show-ref --verify --quiet "refs/heads/$1"; then
  git worktree add "$wt" "$1" >&2
else
  from=$2
  if [ -z "$from" ]; then if git show-ref --verify --quiet refs/heads/main; then from=main; else from=HEAD; fi; fi
  git worktree add -b "$1" "$wt" "$from" >&2
fi
echo "MADE $wt $repo"
"#;

/// The settings a workspace's staging window starts with: nothing restored or imported, no phone
/// page, no agent handed what's said untagged.
pub const WORKSPACE_SETTINGS: &str = "[settings]\nmachine_name = \"staging\"\nrestore_tabs = false\nimport_running = false\nimport_ssh_config = false\nuntagged_to = \"\"\nphone = false\n";

/// The workspace's own settings folder.
fn workspace_config(worktree: &str, repo: &str, name: &str) -> PathBuf {
    if cfg!(windows) {
        // (a window on Windows can't keep its settings in WSL's home: they go beside its usual ones)
        dirs::config_dir().unwrap_or_default().join("pingpong-workspaces").join(format!("{repo}-{name}"))
    } else {
        PathBuf::from(format!("{worktree}.config"))
    }
}

/// `pingpong workspace NAME [--from REF] [--window [BINARY]]`, run in a git repository: a worktree
/// at ~/build/REPO-NAME on branch NAME (made from REF, or main), a settings folder of its own, and
/// with --window a staging window on that folder.
pub fn workspace(cwd: &Path, name: &str, from: &str, window: Option<&str>) -> Result<String, String> {
    if !crate::chat::good_name(name) {
        return Err("pingpong workspace NAME [--base REF] [--window [BINARY]]: NAME is lowercase letters, digits, - and _ (it's the branch and the folder)".into());
    }
    if from.starts_with('-') {
        return Err(format!("--base wants a branch or commit, not {from}"));
    }
    let out = if cfg!(windows) {
        let mut c = Command::new("wsl");
        c.args(["--cd", &crate::chat::wsl_path(&cwd.display().to_string()), "--exec", "sh", "-c", WORKTREE_SCRIPT, "sh", name, from]);
        hide(&mut c);
        c.output()
    } else {
        Command::new("sh").current_dir(cwd).args(["-c", WORKTREE_SCRIPT, "sh", name, from]).output()
    }
    .map_err(|e| format!("git can't be run: {e}"))?;
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    let mut w = said.split_whitespace();
    let (Some(how), Some(tree), Some(repo)) = (w.next(), w.next(), w.next()) else {
        return Err(format!("the worktree couldn't be made (run this in a git repository): {}", String::from_utf8_lossy(&out.stderr).trim()));
    };
    let config = workspace_config(tree, repo, name);
    std::fs::create_dir_all(&config).map_err(|e| format!("{}: {e}", config.display()))?;
    let settings = config.join("hosts.toml");
    if !settings.exists() {
        std::fs::write(&settings, WORKSPACE_SETTINGS).map_err(|e| format!("{}: {e}", settings.display()))?;
    }
    let mut text = format!(
        "{} {tree} (branch {name}){}.\nIts settings folder: {}\nTo talk to its staging window from a shell: export PINGPONG_STAGING=1 PINGPONG_CONFIG_DIR={}\nWhen you're done with it: git worktree remove {tree}\n",
        if how == "MADE" { "Made the worktree" } else { "The worktree is there already:" },
        if how == "MADE" && !from.is_empty() { format!(", from {from}") } else { String::new() },
        config.display(),
        quote(&config.display().to_string()),
    );
    if let Some(binary) = window {
        text += &start_window(Path::new(tree), &config, binary)?;
    }
    Ok(text)
}

// ---- workspaces per task: pingpong workspace new|done|list ----

/// `pingpong workspace new|done|list` as sh, run where the repositories are (Linux, or WSL under
/// Windows). $1 the action, $2 the list of workspaces made (a line each: branch, folder, repository,
/// base; tab-separated), $3 the agents' tmux prefix, then the action's words. A refusal goes to
/// stderr with exit 1. Removal uses only git's safe forms (worktree remove without --force, branch
/// -d) and keeps what pingpong-tidy keeps: unsaved files, an unmerged branch, a running program in
/// the folder, and the repository's own branches.
pub const WORKSPACES_SCRIPT: &str = r#"set -u
act=$1 reg=$2 pre=$3; shift 3
case $reg in "~/"*) reg="$HOME/${reg#"~/"}" ;; esac
mkdir -p "${reg%/*}" && touch "$reg" || { echo "can't keep the list of workspaces at $reg" >&2; exit 1; }
die() { echo "$*" >&2; exit 1; }
under() { awk -v w="$1" '$0 == w || index($0, w "/") == 1' | grep -q .; }
in_use() { for p in /proc/[0-9]*; do readlink "$p/cwd" 2>/dev/null; done | under "$1"; }
forget() { awk -F'\t' -v b="$1" -v m="$2" '!($1 == b && $3 == m)' "$reg" >"$reg.new" && mv "$reg.new" "$reg"; }
case $act in
new)
  repo=$1 br=$2 base=${3:-}
  case $repo in "~/"*) repo="$HOME/${repo#"~/"}" ;; esac
  [ -d "$repo" ] || { [ -d "$HOME/projects/$repo" ] && repo=$HOME/projects/$repo; } || die "no folder $repo"
  common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || die "$repo isn't a git repository"
  main=${common%/.git}
  git check-ref-format --branch "$br" >/dev/null 2>&1 || die "'$br' can't be a branch's name"
  git -C "$main" show-ref -q --verify "refs/heads/$br" && die "branch $br is there already in $main: nothing made"
  if [ -z "$base" ]; then for b in develop main master; do git -C "$main" show-ref -q --verify "refs/heads/$b" && { base=$b; break; }; done; fi
  [ -n "$base" ] || die "$main has no develop, main or master: say which (--base B)"
  git -C "$main" rev-parse -q --verify "$base^{commit}" >/dev/null || die "$main has no branch or commit '$base'"
  wt="$HOME/build/${main##*/}-$(printf %s "$br" | tr / -)"
  [ -e "$wt" ] && die "$wt is there already: nothing made"
  mkdir -p "$HOME/build"
  err=$(git -C "$main" worktree add -q -b "$br" "$wt" "$base" 2>&1) || die "git couldn't make the worktree: $err"
  printf '%s\t%s\t%s\t%s\n' "$br" "$wt" "$main" "$base" >>"$reg"
  echo "$wt" ;;
done|done-if-any)
  br=$1 want=${2:-}
  rows=$(awk -F'\t' -v b="$br" -v r="$want" '$1 == b && (r == "" || $3 == r || $3 ~ ("/" r "$"))' "$reg")
  if [ -z "$rows" ]; then [ "$act" = done ] && die "no workspace for branch $br here (pingpong workspace list)"; exit 0; fi
  [ "$(printf '%s\n' "$rows" | wc -l)" = 1 ] || die "branch $br has a workspace in more than one repository: say which (pingpong workspace done $br REPO): $(printf '%s\n' "$rows" | cut -f3 | tr '\n' ' ')"
  wt=$(printf %s "$rows" | cut -f2) main=$(printf %s "$rows" | cut -f3)
  if ! cd "$main" 2>/dev/null; then forget "$br" "$main"; echo "$main is gone: its workspace $wt is forgotten"; exit 0; fi
  here=$(git symbolic-ref -q --short HEAD)
  case $br in develop|main|master|"$here") die "$br is one of $main's own branches: kept" ;; esac
  has=; git show-ref -q --verify "refs/heads/$br" && has=1
  # (git branch -d asks the same: merged into what the repository has checked out)
  [ -z "$has" ] || git merge-base --is-ancestor "refs/heads/$br" HEAD || die "$br isn't merged into ${here:-HEAD} (checked out in $main): nothing removed"
  if [ -d "$wt" ]; then
    in_use "$wt" && die "a running program is in $wt (an agent at work?): nothing removed"
    [ -z "$(git -C "$wt" status --porcelain 2>/dev/null | head -1)" ] || die "unsaved files in $wt (git status shows them): nothing removed"
    err=$(git worktree remove "$wt" 2>&1) || die "git kept $wt: $err"
  fi
  git worktree prune
  if [ -n "$has" ]; then err=$(git branch -q -d "$br" 2>&1) || die "$wt is removed, but git kept branch $br: $err"; fi
  forget "$br" "$main"
  echo "removed $wt and branch $br" ;;
list)
  [ -s "$reg" ] || { echo "no workspaces (pingpong workspace new REPO BRANCH makes one)"; exit 0; }
  t=$(command -v tmux || echo "$HOME/.local/bin/tmux")
  panes=$("$t" list-panes -a -F '#{session_name}	#{pane_current_path}' 2>/dev/null)
  while IFS='	' read -r br wt main base; do
    [ -n "$br" ] || continue
    agents=$(printf '%s\n' "$panes" | awk -F'\t' -v p="$pre" -v w="$wt" 'index($1, p) == 1 && ($2 == w || index($2, w "/") == 1) {print substr($1, length(p) + 1)}' | sort -u | tr '\n' ' ')
    if ! git -C "$main" show-ref -q --verify "refs/heads/$br" 2>/dev/null; then m="the branch is gone"
    elif git -C "$main" merge-base --is-ancestor "refs/heads/$br" "$base" 2>/dev/null; then m="merged into $base"
    else m="not merged into $base"; fi
    [ -d "$wt" ] || m="$m; the folder is gone"
    echo "$br  (${main##*/})  $wt"
    echo "    ${agents:+agent: ${agents% }; }$m"
  done <"$reg" ;;
esac
"#;

/// Runs WORKSPACES_SCRIPT where the repositories are: here on Linux, in WSL on Windows (a Windows
/// folder isn't supported yet). `home`: another home folder, with the list in it (the tests').
pub fn workspaces_run(act: &str, words: &[&str], home: Option<&Path>) -> Result<String, String> {
    let reg = if let Some(h) = home {
        h.join(".config/pingpong/workspaces.tsv").display().to_string()
    } else if cfg!(windows) {
        format!("~/.config/{}/workspaces.tsv", if crate::config::staging() { "pingpong-staging" } else { "pingpong" })
    } else {
        crate::config::path().with_file_name("workspaces.tsv").display().to_string()
    };
    let mut c = if cfg!(windows) {
        if words.iter().any(|w| w.contains('\\') || w.contains(':')) {
            return Err("a repository on the Windows side isn't supported yet: workspaces are made in WSL (give the repository's Linux path, like ~/projects/NAME)".into());
        }
        let mut c = Command::new("wsl");
        let cwd = std::env::current_dir().map(|d| crate::chat::wsl_path(&d.display().to_string())).unwrap_or_else(|_| "~".into());
        c.args(["--cd", &cwd, "--exec", "sh", "-c", WORKSPACES_SCRIPT, "sh"]);
        hide(&mut c);
        c
    } else {
        let mut c = Command::new("sh");
        c.args(["-c", WORKSPACES_SCRIPT, "sh"]);
        c
    };
    if let Some(h) = home {
        c.env("HOME", h);
    }
    c.arg(act).arg(&reg).arg(crate::chat::prefix()).args(words);
    let out = c.output().map_err(|e| format!("sh can't be run{}: {e}", if cfg!(windows) { " in WSL" } else { "" }))?;
    let said = String::from_utf8_lossy(&out.stdout).to_string();
    if out.status.success() { Ok(said) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// `pingpong workspace new REPO BRANCH [--base B]`: the branch and its worktree; the folder's path.
pub fn workspace_new(repo: &str, branch: &str, base: &str) -> Result<String, String> {
    if repo.is_empty() || branch.is_empty() || repo.starts_with('-') || branch.starts_with('-') {
        return Err("pingpong workspace new REPO BRANCH [--base B]: which repository, and which new branch?".into());
    }
    workspaces_run("new", &[repo, branch, base], None).map(|p| p.trim().to_string())
}

/// A staging window on the workspace's settings folder: `binary`, or the worktree's own debug
/// build when there is one, or this pingpong. It runs on by itself; its output goes to window.log.
fn start_window(tree: &Path, config: &Path, binary: &str) -> Result<String, String> {
    let bin = if !binary.is_empty() {
        PathBuf::from(binary)
    } else if cfg!(windows) {
        std::env::current_exe().map_err(|e| e.to_string())?.with_file_name("pingpong.exe")
    } else if tree.join("target/debug/pingpong").exists() {
        tree.join("target/debug/pingpong")
    } else {
        std::env::current_exe().map_err(|e| e.to_string())?
    };
    let log = std::fs::File::create(config.join("window.log")).map_err(|e| e.to_string())?;
    let mut c = Command::new(&bin);
    c.env("PINGPONG_STAGING", "1").env("PINGPONG_CONFIG_DIR", config).env_remove("PINGPONG_AGENT").env_remove("TMUX");
    c.stdin(std::process::Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
    detach(&mut c);
    c.spawn().map_err(|e| format!("{} can't be started: {e}", bin.display()))?;
    Ok(format!("A staging window is starting ({}); what it prints goes to {}\n", bin.display(), config.join("window.log").display()))
}

#[cfg(unix)]
fn detach(c: &mut Command) {
    use std::os::unix::process::CommandExt;
    c.process_group(0); // (its own group: the shell that asked can end without taking it along)
}

#[cfg(windows)]
fn detach(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x0000_0008 | 0x0000_0200); // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP
}

#[cfg(windows)]
fn hide(c: &mut Command) {
    use std::os::windows::process::CommandExt;
    c.creation_flags(0x0800_0000);
}

#[cfg(not(windows))]
#[allow(dead_code)]
fn hide(_: &mut Command) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_handed_out_is_in_hand() {
        use crate::chat::{OpenTask, Task, TaskState};
        let task = |agent: &str, from: &str, time: u64, text: &str| OpenTask { task: Task { id: format!("{agent}-{time}"), agent: agent.into(), from: from.into(), time, text: text.into(), state: TaskState::Taken, parent: Default::default() }, machine: "laptop".into(), last: time, stuck: None };
        let open = vec![task("sam", "claude", 100, "the Shared view"), task("robin", "chat", 200, "a Shared view too"), task("probe", "scout", 300, "a side job")];
        let held = in_hand(&open, "claude", "chat");
        assert_eq!(held.iter().map(|o| o.task.agent.as_str()).collect::<Vec<_>>(), vec!["robin", "sam"], "chat's and the lead's, newest first; another agent's order isn't a hand-off");
        assert_eq!(in_hand_shown(&held, 1300, 1), "robin: a Shared view too (from chat, 18 min ago); and 1 more (pingpong claims)");
        assert!(in_hand(&open, "", "").is_empty());
    }

    #[test]
    fn a_screen_is_tidied_and_lines_are_checked() {
        assert_eq!(tidy_screen("one  \ntwo\n\n   \n"), "one\ntwo\n");
        assert_eq!(tidy_screen("\n\n"), "");
        assert_eq!(peek_lines(None), Ok(None));
        assert_eq!(peek_lines(Some("40")), Ok(Some(40)));
        assert_eq!(peek_lines(Some("999999")), Ok(Some(5000)));
        assert!(peek_lines(Some("x")).is_err());
        assert_eq!(far_peek_command("desk-1", Some(20), false), "PATH=\"$HOME/.local/bin:$PATH\" pingpong peek desk-1 --here -n 20");
        assert!(far_peek_command("desk-1", None, true).starts_with("powershell"));
    }

    #[test]
    fn tickets_sort_in_the_order_they_came_and_read_back() {
        let (a, b) = (new_ticket(999, 7), new_ticket(1_000, 3));
        assert!(a < b, "{a} {b}");
        let t = Ticket { id: b.clone(), who: "desk-1".into(), dir: "/home/x/build/p".into(), command: "cargo build\n--release".into() };
        let back = read_ticket(&b, &ticket_text(&t));
        assert_eq!((back.who.as_str(), back.dir.as_str(), back.command.as_str()), ("desk-1", "/home/x/build/p", "cargo build --release"));
        assert_eq!(read_status("0 85\n"), Some((0, 85)));
        assert_eq!(read_status("2"), None);
        assert_eq!(ticket_secs(&new_ticket(1_700_000_000_123_456_789, 1)), 1_700_000_000);
    }

    #[test]
    fn whoever_asked_is_told_how_it_went() {
        let t = Ticket { id: "1".into(), who: "sam".into(), dir: "/w".into(), command: "make".into() };
        let ok = done_text(&t, 0, 75, "/q/1.log", "");
        assert!(ok.contains("done: ok in 1 min 15 s") && ok.contains("`make` in /w") && ok.contains("/q/1.log"), "{ok}");
        let bad = done_text(&t, 2, 5, "/q/1.log", "a\nb\n\nerror: x\n");
        assert!(bad.contains("FAILED (status 2)") && bad.contains("a | b | error: x"), "{bad}");
    }

    #[test]
    fn the_line_as_load_tells_it() {
        let dir = std::env::temp_dir().join(format!("pp-line-now-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(line_now(&dir, &[]), (None, 0, 0, None));
        // the first is running; one has lost its session, and doesn't count
        for f in ["01-1.ticket", "01-1.log", "02-2.ticket", "03-3.ticket", "04-4.ticket"] {
            std::fs::write(dir.join(f), "").unwrap();
        }
        for (id, secs) in [("00-1", 900), ("00-2", 0), ("00-3", 600)] {
            std::fs::write(dir.join(format!("{id}.status")), format!("0 {secs}\n")).unwrap();
        }
        // (dropped ones say nothing of how long a build takes)
        for id in ["00-4", "00-5", "00-6"] {
            std::fs::write(dir.join(format!("{id}.status")), format!("{DROPPED} 1\n")).unwrap();
        }
        let (running, n, waiting, usual) = line_now(&dir, &["01-1".into(), "02-2".into(), "04-4".into()]);
        assert!(running.is_some_and(|s| s < 60) && (n, waiting, usual) == (1, 2, Some(600)), "{running:?} {waiting}");
        assert_eq!(line_now(&dir, &["02-2".into()]).0, None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_build_is_dropped_by_whoever_asked_the_lead_or_the_user() {
        let may: Vec<bool> = ["robin", "", "wren", "kim"].iter().map(|who| may_drop(who, "robin", "wren")).collect();
        assert_eq!(may, [true, true, true, false]);
        // the user's own build, and no lead named
        assert!(may_drop("", "", "") && !may_drop("kim", "", "") && !may_drop("kim", "robin", ""));
    }

    #[test]
    fn a_builds_words_reach_it_as_given() {
        let text = |words: &[&str]| command_text(&words.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        // one is shell text, several are words
        assert_eq!(text(&["cd x && make A=\"b c\""]), "cd x && make A=\"b c\"");
        assert_eq!(text(&["./build.sh", "test", "-j4", "A=1"]), "./build.sh test -j4 A=1");
        assert_eq!(text(&["env", "DIR=/x/Quake 2", "./build.sh", "test"]), "env DIR='/x/Quake 2' ./build.sh test");
        assert_eq!(text(&[]), "");
        #[cfg(unix)]
        {
            let said = |words: &[&str]| String::from_utf8(Command::new("sh").args(["-c", &text(words)]).env("HOME", "/h").output().unwrap().stdout).unwrap();
            let odd = ["a b", "$HOME", "it's", "say \"hi\"", "back\\slash", "", "*", "x;y", "&&", "A=b c", "two\nlines", "~", "zoë"];
            assert_eq!(said(&[&["printf", "<%s>"][..], &odd].concat()), odd.map(|w| format!("<{w}>")).concat());
            assert_eq!(said(&["DIR=/x/Quake 2", "sh", "-c", "echo $DIR"]), "/x/Quake 2\n");
            assert_eq!(said(&["echo one && echo $HOME"]), "one\n/h\n");
        }
    }

    /// The runner, for real, in a tmux of its own (whose server ends with its last build): the second
    /// waits for the first, or runs beside it when there's room.
    #[cfg(unix)]
    #[test]
    fn builds_take_turns() {
        if Command::new("tmux").arg("-V").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("pp-builds-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock = dir.join("tmux.sock");
        let (q, p) = (dir.display().to_string(), "pptestbuild-");
        // a stand-in tmux on the PATH, on a server of its own
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let real = String::from_utf8(Command::new("sh").args(["-c", "command -v tmux"]).output().unwrap().stdout).unwrap();
        std::fs::write(bin.join("tmux"), format!("#!/bin/sh\nexec {} -S {} \"$@\"\n", real.trim(), sock.display())).unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(bin.join("tmux"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap_or_default());
        // a stand-in pingpong build: there's no memory for 0002 the first times it asks, and the cores stay full for 0003
        let me = dir.join("me");
        std::fs::write(&me, format!(r#"#!/bin/sh
cd {} || exit
case $1 in
  --done) echo "done $2" >> order ;;
  --held) echo "held $2: $(cat "$2.why")" >> order ;;
  --room) [ "$2" = second ] && {{ [ -e both ]; exit; }}
    f=$(ls ./*.ticket | head -1); n=$(cat "$f.left" 2>/dev/null || echo 0)
    case $f in *0003*) echo full; exit 5 ;; esac
    [ "$n" -gt 0 ] || exit 1
    echo $((n - 1)) > "$f.left"; echo "no memory"; exit 4 ;;
esac
"#, quote(&q))).unwrap();
        std::fs::set_permissions(&me, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::write(dir.join("0002.ticket.left"), "4").unwrap();
        let start = |id: &str, cmd: &str| {
            std::fs::write(dir.join(format!("{id}.ticket")), "x\n/\ncmd\n").unwrap();
            let script = runner_script(&q, id, p, &quote(&me.display().to_string()), Holds { every: 1, cores: 1, tell: 2 });
            // (again, when the server is just ending with the builds before)
            let ok = (0..20).any(|_| {
                let ok = Command::new("tmux").env("PATH", &path).args(["new-session", "-d", "-s", &format!("{p}{id}"), "sh", "-c", &script, cmd]).status().unwrap().success();
                if !ok {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                ok
            });
            assert!(ok);
        };
        // (start waits for tmux to make the session, so 0001 is in the line before 0002 looks)
        start("0001", &format!("sleep 1; echo first >> {}/order", quote(&q)));
        start("0002", &format!("echo second >> {}/order; exit 3", quote(&q)));
        start("0003", &format!("echo third >> {}/order", quote(&q)));
        let status2 = dir.join("0002.status");
        // over when both tickets are given up, which a runner does last (after its status and its
        // done): waiting on that, not on a time, since 0002 looks for its turn every 3 s and a
        // loaded machine is slow; a minute at most
        let over = || !dir.join("0001.ticket").exists() && !dir.join("0002.ticket").exists() && !dir.join("0003.ticket").exists();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !over() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let order = std::fs::read_to_string(dir.join("order")).unwrap_or_default();
        assert_eq!(order, "first\ndone 0001\nheld 0002: no memory\nsecond\ndone 0002\nthird\ndone 0003\n");
        assert!(held(&dir, "0002").is_none() && held(&dir, "0003").is_none(), "no reason is left behind");
        // told there's room for both, the second runs beside the first, and a third doesn't
        std::fs::write(dir.join("both"), "").unwrap();
        let _ = std::fs::remove_file(dir.join("order"));
        for (id, cmd) in [("0004", "echo a >> order; sleep 5; echo A >> order"), ("0005", "echo b >> order; sleep 5; echo B >> order"), ("0006", "echo c >> order")] {
            start(id, &format!("cd {}; {cmd}", quote(&q)));
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while dir.join("0006.ticket").exists() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let lines = std::fs::read_to_string(dir.join("order")).unwrap_or_default();
        let at = |w: &str| lines.lines().position(|l| l == w).unwrap_or(99);
        assert!(at("b") < at("A") && at("c") > at("A").min(at("B")) && at("c") < 99, "{lines}");
        assert_eq!(read_status(&std::fs::read_to_string(&status2).unwrap()).map(|s| s.0), Some(3));
        assert!(!dir.join("0001.ticket").exists() && !dir.join("0002.ticket").exists(), "tickets are given up");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_workspace_is_made_listed_and_removed_only_when_nothing_is_lost() {
        let home = std::env::temp_dir().join(format!("pp-ws-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let repo = home.join("projects/proj");
        std::fs::create_dir_all(&repo).unwrap();
        let git = |dir: &Path, args: &[&str]| {
            let out = Command::new("git").current_dir(dir).args(["-c", "user.name=t", "-c", "user.email=t@t"]).args(args).output().unwrap();
            assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
        };
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["commit", "-q", "--allow-empty", "-m", "one"]);
        git(&repo, &["branch", "develop"]);
        let run = |act: &str, words: &[&str]| workspaces_run(act, words, Some(&home));
        // made from develop (there is one), at ~/build/REPO-BRANCH; a branch or folder that's there is refused
        let wt = run("new", &["proj", "feat", ""]).unwrap().trim().to_string();
        assert_eq!(Path::new(&wt), home.join("build/proj-feat"));
        assert!(run("new", &["proj", "feat", ""]).unwrap_err().contains("branch feat is there already"));
        assert!(run("new", &["proj", "main", ""]).unwrap_err().contains("is there already"));
        std::fs::create_dir_all(home.join("build/proj-taken")).unwrap();
        assert!(run("new", &["proj", "taken", ""]).unwrap_err().contains("proj-taken is there already: nothing made"));
        assert!(run("new", &[home.join("nowhere").to_str().unwrap(), "x", ""]).is_err());
        let list = run("list", &[]).unwrap();
        assert!(list.starts_with(&format!("feat  (proj)  {wt}\n")) && list.contains("merged into develop") && !list.contains("taken"), "{list}");
        // unsaved files keep it; so does an unmerged branch; so does a program running in it
        std::fs::write(Path::new(&wt).join("work.txt"), "unsaved").unwrap();
        assert!(run("done", &["feat"]).unwrap_err().contains("unsaved files"));
        git(Path::new(&wt), &["add", "work.txt"]);
        git(Path::new(&wt), &["commit", "-q", "-m", "work"]);
        assert!(run("done", &["feat"]).unwrap_err().contains("feat isn't merged into main"));
        assert!(run("list", &[]).unwrap().contains("not merged into develop"));
        git(&repo, &["merge", "-q", "feat"]);
        let mut busy = Command::new("sleep").arg("30").current_dir(&wt).spawn().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(run("done", &["feat"]).unwrap_err().contains("a running program is in"));
        let _ = busy.kill();
        let _ = busy.wait();
        assert!(Path::new(&wt).join("work.txt").exists(), "nothing was removed while something kept it");
        // then it goes, the branch with it, and the list forgets it
        assert!(run("done", &["feat"]).unwrap().starts_with("removed"));
        assert!(!Path::new(&wt).exists());
        assert!(!Command::new("git").current_dir(&repo).args(["show-ref", "-q", "--verify", "refs/heads/feat"]).status().unwrap().success());
        assert!(run("list", &[]).unwrap().starts_with("no workspaces"));
        assert!(run("done", &["feat"]).unwrap_err().contains("no workspace for branch feat"));
        assert_eq!(run("done-if-any", &["feat"]), Ok(String::new()));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn build_wait_gives_up_after_three_consecutive_misses() {
        let dir = std::env::temp_dir().join(format!("pp-build-wait-miss-{}-{}", std::process::id(), now_nanos()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let answers = [false, true, false, false, true, false, false, false];
        let checks = std::cell::Cell::new(0usize);
        let next = std::cell::Cell::new(0usize);
        let alive = || {
            let i = next.get();
            assert!(i < answers.len(), "wait_for_build checked the session too many times");
            next.set(i + 1);
            checks.set(checks.get() + 1);
            answers[i]
        };
        let err = wait_for_build("b1", &dir, "/tmp/build.log", alive, || {}).unwrap_err();
        assert!(err.contains("session ended without finishing"), "{err}");
        assert_eq!(checks.get(), 8, "one miss, reset on alive, two misses, reset, then three in a row");
        assert!(!dir.join("b1.status").exists(), "no status file was written");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn build_wait_survives_three_timed_out_checks() {
        let dir = std::env::temp_dir().join(format!("pp-build-slow-{}-{}", std::process::id(), now_nanos()));
        std::fs::create_dir(&dir).unwrap();
        let mut n = 0;
        let pause = || {
            n += 1;
            if n == 4 { std::fs::write(dir.join("b.status"), "0 12\n").unwrap(); }
        };
        assert!(wait_for_build("b", &dir, "log", || still_there(None), pause).is_ok());
        assert!(!still_there(Some(Err("no session".into()))));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn build_wait_waits_while_status_file_exists() {
        let dir = std::env::temp_dir().join(format!("pp-build-wait-status-{}-{}", std::process::id(), now_nanos()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let status = dir.join("b2.status");
        std::fs::write(&status, "").unwrap();
        let alive_calls = std::cell::Cell::new(0usize);
        let pauses = std::cell::Cell::new(0usize);
        let alive = || {
            alive_calls.set(alive_calls.get() + 1);
            false
        };
        let pause = || {
            let n = pauses.get() + 1;
            pauses.set(n);
            if n == 5 {
                std::fs::write(&status, "0 12\n").unwrap();
            }
        };
        let ok = wait_for_build("b2", &dir, "/tmp/build2.log", alive, pause).unwrap();
        assert!(ok.contains("ok in 12 s"), "{ok}");
        assert_eq!(alive_calls.get(), 0, "a status file that isn't readable yet isn't given up on");
        assert_eq!(pauses.get(), 5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
