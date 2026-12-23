// SPDX-License-Identifier: GPL-2.0-or-later
//! What one agent may use: a cap on its memory and on its processes, a time limit and an output cap
//! for each run of a `--turns` agent, and a cap on one chat message.
//!
//! Memory and processes: where systemd runs user sessions, the agent's program starts in a scope of
//! its own (`systemd-run --user --scope`) and the kernel holds it to MemoryMax and TasksMax.
//! Everywhere on Linux (WSL without systemd too), a small watcher beside the agent
//! (`pingpong limits`, started by tmux) adds up what the agent and everything it started use, once a
//! second, and ends them all when that's over the cap. Not setrlimit: its address-space limit
//! (RLIMIT_AS) counts memory that's only reserved (Node reserves many gigabytes), and holds for
//! each process alone; its process limit (RLIMIT_NPROC) counts every process of the user, the other agents' too.

use std::collections::HashSet;
use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::RecvTimeoutError;
use std::time::{Duration, Instant};

/// Caps: None is "not said here" (the setting holds), 0 is "no cap".
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Limits {
    /// Bytes of memory, swap included, for the agent and all it started.
    pub mem: Option<u64>,
    /// Processes and threads, as TasksMax counts them.
    pub procs: Option<u64>,
    /// How long one run of a --turns agent may take, in minutes.
    pub minutes: Option<u64>,
    /// How much of what one such run prints is kept, in bytes.
    pub output: Option<u64>,
    /// How many times a run that failed without an answer is tried again.
    pub retries: Option<u64>,
}

/// The variable an agent's session has its caps in, for `pingpong turns`.
pub const ENV: &str = "PINGPONG_LIMITS";

/// Less memory than this and no agent program even starts.
const MEM_MIN: u64 = 64 << 20;
const PROCS_MIN: u64 = 8;
const RETRIES_MOST: u64 = 10;

impl Limits {
    pub fn from_settings(s: &crate::config::Settings) -> Limits {
        Limits { mem: Some(s.agent_memory_mb << 20), procs: Some(s.agent_procs), minutes: Some(s.turn_minutes), output: Some(s.turn_output_kb << 10), retries: None }
    }

    /// These caps, and `under`'s where these say nothing.
    pub fn over(self, under: Limits) -> Limits {
        Limits { mem: self.mem.or(under.mem), procs: self.procs.or(under.procs), minutes: self.minutes.or(under.minutes), output: self.output.or(under.output), retries: self.retries.or(under.retries) }
    }

    /// As one word ("mem=4294967296,procs=512"), and back.
    pub fn spec(&self) -> String {
        [("mem", self.mem), ("procs", self.procs), ("minutes", self.minutes), ("output", self.output), ("retries", self.retries)].iter().filter_map(|(k, v)| v.map(|v| format!("{k}={v}"))).collect::<Vec<_>>().join(",")
    }

    pub fn parse(spec: &str) -> Limits {
        let mut l = Limits::default();
        for (key, value) in spec.trim().split(',').filter_map(|p| p.split_once('=')) {
            let value = value.parse().ok();
            match key {
                "mem" => l.mem = value,
                "procs" => l.procs = value,
                "minutes" => l.minutes = value,
                "output" => l.output = value,
                "retries" => l.retries = value,
                _ => {}
            }
        }
        l
    }

    /// Whether anything has to be watched while the agent runs.
    fn watched(&self) -> bool {
        self.mem.unwrap_or(0) > 0 || self.procs.unwrap_or(0) > 0
    }

    /// For a person: "memory 4 GB, 512 processes, 60 min a run".
    pub fn shown(&self) -> String {
        let cap = |v: Option<u64>, some: &dyn Fn(u64) -> String, none: &str| v.map(|v| if v == 0 { none.to_string() } else { some(v) });
        [
            cap(self.mem, &|v| format!("memory {}", crate::chat::file_size(v)), "memory without a cap"),
            cap(self.procs, &|v| format!("{v} processes"), "processes without a cap"),
            cap(self.minutes, &|v| format!("{v} min for a --turns run"), "--turns runs without a time limit"),
            self.retries.filter(|n| *n > 0).map(|n| format!("a failed run tried again {n} time{}", if n == 1 { "" } else { "s" })),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(", ")
    }
}

/// "4G", "512M", "1.5G" in bytes; "off" or "0": no cap.
fn size(text: &str) -> Option<u64> {
    let t = text.trim().to_lowercase();
    if t == "off" || t == "0" {
        return Some(0);
    }
    let t = t.trim_end_matches('b').trim_end_matches('i');
    let (number, unit) = t.split_at_checked(t.len().checked_sub(1)?)?;
    let unit = match unit { "m" => 1u64 << 20, "g" => 1 << 30, "t" => 1 << 40, _ => return None };
    number.trim().parse::<f64>().ok().filter(|n| *n > 0.0 && *n < 1e6).map(|n| (n * unit as f64) as u64)
}

/// Takes --mem, --procs, --minutes and --retries out of `pingpong agent start`'s words.
pub fn take_flags(words: &mut Vec<String>) -> Result<Limits, String> {
    let mut take = |flag: &str| -> Result<Option<String>, String> {
        let Some(i) = words.iter().position(|w| w == flag) else { return Ok(None) };
        if i + 1 >= words.len() {
            return Err(format!("{flag} wants a value (--mem 4G, --procs 512, --minutes 30; off: no cap)"));
        }
        words.remove(i);
        Ok(Some(words.remove(i)))
    };
    let count = |flag: &str, text: Option<String>, least: u64| match text {
        None => Ok(None),
        Some(t) if t == "off" => Ok(Some(0)),
        Some(t) => t.parse::<u64>().ok().filter(|n| *n == 0 || (least..=1_000_000).contains(n)).map(Some).ok_or(format!("{flag} wants a number, {least} or more, or off, not '{t}'")),
    };
    let mem = match take("--mem")? {
        None => None,
        Some(t) => Some(size(&t).filter(|n| *n == 0 || *n >= MEM_MIN).ok_or(format!("--mem wants a size like 4G or 512M (64M at least), or off, not '{t}'"))?),
    };
    let procs = count("--procs", take("--procs")?, PROCS_MIN)?;
    let minutes = count("--minutes", take("--minutes")?, 1)?;
    let retries = count("--retries", take("--retries")?, 1)?;
    if retries.is_some_and(|n| n > RETRIES_MOST) {
        return Err(format!("--retries is {RETRIES_MOST} at most: each try is a whole run"));
    }
    if cfg!(target_os = "macos") && (mem.unwrap_or(0) > 0 || procs.unwrap_or(0) > 0) {
        return Err("--mem and --procs work on Linux (WSL too), not on a Mac yet".into());
    }
    Ok(Limits { mem, procs, minutes, output: None, retries })
}

// ---- starting an agent under its caps ----

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// The agent's start script, run in a systemd scope with the caps where systemd takes them (tried
/// first with `true`: no user session, or a systemd too old for one of the properties, and the
/// script runs as it is, with the watcher alone).
pub fn wrap(name: &str, limits: &Limits, script: &str) -> String {
    if !limits.watched() {
        return script.to_string();
    }
    let mut caps = String::from("-p OOMPolicy=kill");
    if let Some(m) = limits.mem.filter(|m| *m > 0) {
        caps.push_str(&format!(" -p MemoryMax={m} -p MemorySwapMax=0"));
    }
    if let Some(p) = limits.procs.filter(|p| *p > 0) {
        caps.push_str(&format!(" -p TasksMax={p}"));
    }
    let run = format!("systemd-run --user --scope --quiet {caps}");
    format!("if timeout 5 {run} true >/dev/null 2>&1; then exec {run} --unit=\"pingpong-{name}-$$\" sh -c {} \"$0\" \"$@\"; fi; {script}", quote(script))
}

/// What `tmux new-session -P -F` is asked to print, for `start_watch`.
pub const MADE: &str = "#{pane_pid} #{pane_id}";

/// Has tmux run the watcher beside the agent's session (it ends when the agent does). `made`: the
/// session's process and pane, as tmux printed them (MADE).
pub fn start_watch(name: &str, limits: &Limits, made: &str) {
    let Some((pid, pane)) = made.trim().split_once(' ').filter(|_| limits.watched()) else { return };
    let args = format!("limits {name} {} '{pid}' '{pane}'", limits.spec());
    let command = if cfg!(windows) {
        format!("bash -lc {}", quote(&format!("pingpong {args}")))
    } else {
        let me = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "pingpong".into());
        format!("{} {args}", quote(&me))
    };
    let mut c = crate::chat::tmux();
    // (&: tmux ends what it runs when its last session goes, which may be this agent's)
    let command = format!("{command} >/dev/null 2>&1 &");
    c.args(["run-shell", "-b", &command]);
    // (that agent gone already, and tmux with it: the watcher still says why)
    if crate::chat::run(c).is_err() && !cfg!(windows) {
        let _ = Command::new("sh").args(["-c", &command]).status();
    }
}

/// `pingpong limits NAME SPEC PID PANE`: the watcher.
pub fn client(words: &[String]) -> i32 {
    let [name, spec, pid, pane] = words else {
        eprintln!("pingpong: pingpong limits is what pingpong runs beside an agent with a cap (pingpong agent start NAME --mem 4G --procs 512)");
        return 1;
    };
    let Some(root) = pid.parse::<u32>().ok().filter(|p| *p > 1) else { return 1 };
    // (its name now: a rename while it ran is the session's)
    let mut now_called = || {
        let mut c = crate::chat::tmux();
        c.args(["display-message", "-p", "-t", pane, "#{session_name}"]);
        crate::chat::run(c).ok().and_then(|s| s.trim().strip_prefix(crate::chat::prefix()).map(str::to_string)).unwrap_or_else(|| name.clone())
    };
    let mut say = |text: &str| {
        let me = std::env::current_exe().unwrap_or_else(|_| "pingpong".into());
        let _ = Command::new(me).args(["--from", "pingpong", "say", text]).stdin(Stdio::null()).stdout(Stdio::null()).status();
    };
    watch(root, &Limits::parse(spec), Duration::from_secs(1), &format!("pingpong-{name}-{root}.scope"), &mut now_called, &mut say, &out_of_memory);
    0
}

// ---- the processes of one agent ----

struct Proc {
    pid: u32,
    parent: u32,
    name: String,
    threads: u64,
    mem: u64,
}

/// Every running process, from /proc (none where there's no /proc). Zombies are left out: they hold nothing.
fn processes() -> Vec<Proc> {
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    dir.flatten().filter_map(|e| read_proc(e.file_name().to_str()?.parse().ok()?)).collect()
}

fn read_proc(pid: u32) -> Option<Proc> {
    let text = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let field = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix(':')).map(str::trim);
    let number = |key: &str| field(key).and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
    (!field("State")?.starts_with('Z')).then(|| Proc { pid, parent: number("PPid") as u32, name: field("Name").unwrap_or("").into(), threads: number("Threads"), mem: (number("VmRSS") + number("VmSwap")) << 10 })
}

/// `root` and everything it started. `seen` keeps who belonged at the last look, so a process whose
/// parent has ended since (a background job) still counts.
fn family<'a>(all: &'a [Proc], root: u32, seen: &mut HashSet<u32>) -> Vec<&'a Proc> {
    seen.retain(|p| all.iter().any(|a| a.pid == *p));
    seen.insert(root);
    loop {
        let before = seen.len();
        seen.extend(all.iter().filter(|p| seen.contains(&p.parent)).map(|p| p.pid).collect::<Vec<_>>());
        if seen.len() == before {
            break;
        }
    }
    all.iter().filter(|p| seen.contains(&p.pid)).collect()
}

/// A process's memory with what it shares split between its sharers, swap included (slower to ask
/// than the plain figure, which counts shared memory once for each).
fn fair_share(p: &Proc) -> u64 {
    let Ok(text) = std::fs::read_to_string(format!("/proc/{}/smaps_rollup", p.pid)) else { return p.mem };
    let kb = |key: &str| text.lines().find_map(|l| l.strip_prefix(key)?.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
    (kb("Pss:") + kb("SwapPss:")) << 10
}

/// Why this family is over a cap, in words; None when it isn't.
fn over_cap(family: &[&Proc], limits: &Limits) -> Option<String> {
    let most = limits.mem.unwrap_or(0);
    if most > 0 && family.iter().map(|p| p.mem).sum::<u64>() > most {
        let shares: Vec<(u64, &str)> = family.iter().map(|p| (fair_share(p), p.name.as_str())).collect();
        let used: u64 = shares.iter().map(|s| s.0).sum();
        if used > most {
            let (big, who) = shares.iter().max().copied().unwrap_or_default();
            return Some(format!("it used {} of memory, over its cap of {} (the biggest: {who}, {})", crate::chat::file_size(used), crate::chat::file_size(most), crate::chat::file_size(big)));
        }
    }
    let (most, tasks) = (limits.procs.unwrap_or(0), family.iter().map(|p| p.threads).sum::<u64>());
    (most > 0 && tasks > most).then(|| format!("it ran {tasks} processes and threads, over its cap of {most}"))
}

#[cfg(unix)]
fn signal(pid: u32, sig: i32) {
    unsafe extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
    }
    // (never 0 or 1, nor a number that turns negative: those mean many processes)
    if let Some(pid) = i32::try_from(pid).ok().filter(|p| *p > 1 && *p as u32 != std::process::id()) {
        // SAFETY: kill(2) takes two plain numbers and touches no memory of this program
        unsafe { kill(pid, sig) };
    }
}

/// Notes who `root` has started by now: one whose parent has ended is still ended with it.
pub(crate) fn note_family(root: u32, seen: &mut HashSet<u32>) {
    family(&processes(), root, seen);
}

/// Ends `root` and all it started: stopped first, so that nothing new is started meanwhile.
pub(crate) fn end_family(root: u32, seen: &mut HashSet<u32>) {
    #[cfg(unix)]
    {
        const KILL: i32 = 9;
        const STOP: i32 = if cfg!(any(target_os = "linux", target_os = "android")) { 19 } else { 17 };
        for _ in 0..5 {
            let before = seen.clone();
            let all = processes();
            family(&all, root, seen).iter().for_each(|p| signal(p.pid, STOP));
            if *seen == before {
                break;
            }
        }
        seen.iter().for_each(|p| signal(*p, KILL));
    }
    #[cfg(not(unix))]
    let _ = (root, seen);
}

/// The scope `wrap` started the agent in: its cgroup's path, when it's in one.
fn scope_of(root: u32) -> Option<String> {
    let text = std::fs::read_to_string(format!("/proc/{root}/cgroup")).ok()?;
    text.lines().find_map(|l| l.strip_prefix("0::")).filter(|p| p.rsplit('/').next().is_some_and(|u| u.starts_with("pingpong-") && u.ends_with(".scope"))).map(str::to_string)
}

/// Whether the kernel ended this scope at its MemoryMax (systemd keeps a failed one until it's told).
fn out_of_memory(unit: &str) -> bool {
    let show = Command::new("systemctl").args(["--user", "show", unit, "-p", "Result", "--value"]).output();
    let oom = show.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "oom-kill");
    if oom {
        let _ = Command::new("systemctl").args(["--user", "reset-failed", unit]).status();
    }
    oom
}

/// Looks every `every` until the agent has ended or is ended here, and says so. `unit`: the scope
/// `wrap` starts it in, where there's systemd (known by name: the agent may be gone before the first look).
fn watch(root: u32, limits: &Limits, every: Duration, unit: &str, name: &mut dyn FnMut() -> String, say: &mut dyn FnMut(&str), out_of_memory: &dyn Fn(&str) -> bool) {
    let (mut seen, mut scope, mut refused) = (HashSet::new(), None, false);
    let mut called = name();
    let mut asked = Instant::now();
    let stopped = |name: &str, why: &str| format!("{name} was stopped: {why}. The other agents go on. pingpong agent start {name} brings it back (--mem and --procs change its caps).");
    loop {
        let all = processes();
        if !all.iter().any(|p| p.pid == root) {
            break;
        }
        if asked.elapsed() > Duration::from_secs(60) {
            (called, asked) = (name(), Instant::now());
        }
        if let Some(why) = over_cap(&family(&all, root, &mut seen), limits) {
            let called = name();
            end_family(root, &mut seen);
            return say(&stopped(&called, &why));
        }
        scope = scope.or_else(|| scope_of(root));
        // (the kernel refuses a process over TasksMax, and the agent goes on: said once)
        if let Some(path) = scope.as_ref().filter(|_| !refused) {
            let events = std::fs::read_to_string(format!("/sys/fs/cgroup{path}/pids.events")).unwrap_or_default();
            if events.lines().any(|l| l.strip_prefix("max ").is_some_and(|n| n.trim() != "0")) {
                refused = true;
                say(&format!("{called} is at its cap of {} processes and threads: what it starts beyond that fails.", limits.procs.unwrap_or(0)));
            }
        }
        std::thread::sleep(every);
    }
    // ended by itself, or by the kernel at MemoryMax: systemd knows which
    if let Some(most) = limits.mem.filter(|m| *m > 0) {
        std::thread::sleep(every);
        if out_of_memory(unit) {
            say(&stopped(&called, &format!("it went over its memory cap of {}", crate::chat::file_size(most))));
        }
    }
}

// ---- one message, one run ----

/// `bytes` as text, and when they're only the start of `total`, how much is missing.
fn marked(bytes: &[u8], total: usize) -> String {
    // (a letter cut in half goes whole)
    let whole = match std::str::from_utf8(bytes) {
        Err(e) if e.error_len().is_none() && total > bytes.len() => &bytes[..e.valid_up_to()],
        _ => bytes,
    };
    let text = String::from_utf8_lossy(whole);
    if total > bytes.len() { format!("{}\n[cut: {} bytes]", text.trim_end(), total - whole.len()) } else { text.into_owned() }
}

/// Text of `most` bytes at most, then "[cut: N bytes]".
pub fn cut(text: &str, most: usize) -> String {
    marked(&text.as_bytes()[..most.min(text.len())], text.len())
}

/// What a run came to.
pub struct Ran {
    pub ok: bool,
    /// It was stopped at its time limit.
    pub late: bool,
    /// It was stopped because `stop` was set.
    pub stopped: bool,
    pub out: String,
    pub err: String,
}

/// Read past the cap, so that a secret lying across it is still seen whole, and taken out.
const SPARE: usize = 4096;

/// Reads all of it (so the program never blocks on a full pipe), keeping the first `most` bytes,
/// without secrets.
fn reader(mut from: impl Read + Send + 'static, most: usize) -> std::sync::mpsc::Receiver<String> {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut kept, mut total, mut buf) = (Vec::new(), 0, [0u8; 8192]);
        while let Ok(n @ 1..) = from.read(&mut buf) {
            kept.extend_from_slice(&buf[..n.min(most + SPARE - kept.len())]);
            total += n;
        }
        let text = crate::redact::redact(&String::from_utf8_lossy(&kept));
        let _ = tx.send(marked(&text.as_bytes()[..most.min(text.len())], text.len() + total - kept.len()));
    });
    rx
}

/// A per-process file, held by the approval client only while waiting. The OS
/// releases the lock even on Esc. No provider output can accidentally pause a run.
const PAUSE: &str = "PINGPONG_APPROVAL_CLOCK";

pub(crate) fn approval_pause() -> Option<std::fs::File> {
    let id = std::env::var(PAUSE).ok()?;
    if id.len() != 32 || !id.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let f = std::fs::File::open(std::env::temp_dir().join(format!("pingpong-clock-{id}"))).ok()?;
    f.lock_shared().ok()?;
    Some(f)
}

pub(crate) struct Clock {
    path: std::path::PathBuf,
    file: std::fs::File,
    last: Instant,
    used: Duration,
}

impl Clock {
    pub(crate) fn attach(command: &mut Command) -> std::io::Result<Self> {
        let id = crate::control::token();
        let path = std::env::temp_dir().join(format!("pingpong-clock-{id}"));
        let file = std::fs::File::create_new(&path)?;
        command.env(PAUSE, id);
        Ok(Self { path, file, last: Instant::now(), used: Duration::ZERO })
    }

    pub(crate) fn reset(&mut self) {
        self.last = Instant::now();
        self.used = Duration::ZERO;
    }

    pub(crate) fn elapsed(&mut self) -> Duration {
        let now = Instant::now();
        let delta = now.duration_since(self.last);
        self.last = now;
        match self.file.try_lock() {
            Err(std::fs::TryLockError::WouldBlock) => return self.used,
            Ok(()) => { let _ = self.file.unlock(); }
            Err(_) => {}
        }
        self.used += delta;
        self.used
    }
}

impl Drop for Clock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Runs a command to its end, or to `limit`, or until `stop` is set, when it and what it started are ended.
pub fn run(mut command: Command, limit: Option<Duration>, most: usize, stop: &AtomicBool) -> std::io::Result<Ran> {
    let mut clock = limit.map(|_| Clock::attach(&mut command)).transpose()?;
    let mut child = command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (Some(out), Some(err)) = (child.stdout.take(), child.stderr.take()) else { return Err(std::io::Error::other("no pipe to it")) };
    let (out, err) = (reader(out, most), reader(err, most));
    let mut elapsed = || clock.as_mut().map_or(Duration::ZERO, Clock::elapsed);
    let (mut seen, mut late, mut stopped, mut looked) = (HashSet::new(), false, false, Instant::now());
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        stopped = stop.load(Ordering::SeqCst);
        late = !stopped && limit.is_some_and(|l| elapsed() >= l);
        if stopped || late {
            end_family(child.id(), &mut seen);
            let _ = child.kill(); // (where there's no /proc: the program itself at least)
            break child.wait()?;
        }
        if looked.elapsed() > Duration::from_secs(5) {
            note_family(child.id(), &mut seen);
            looked = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    // (as before, a run is over when its output is closed, by whatever it left running too; one that
    // was ended isn't waited for)
    let least = Duration::from_secs(2);
    let mut text = |rx: std::sync::mpsc::Receiver<String>| {
        let wait = if late || stopped { Some(least) } else { limit.map(|l| l.saturating_sub(elapsed()).max(least)) };
        let from = Instant::now();
        loop {
            match rx.recv_timeout(Duration::from_millis(50)) {
                Err(RecvTimeoutError::Timeout) if wait.is_none_or(|w| from.elapsed() < w) && (stopped || !stop.load(Ordering::SeqCst)) => {}
                got => {
                    stopped |= got.is_err() && stop.load(Ordering::SeqCst);
                    return got.unwrap_or_default();
                }
            }
        }
    };
    let (out, err) = (text(out), text(err));
    Ok(Ran { ok: status.success(), late, stopped, out, err })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn approval_wait_does_not_consume_run_time() {
        let mut clock = Clock::attach(&mut Command::new("unused")).unwrap();
        let waiting = std::fs::File::open(&clock.path).unwrap();
        waiting.lock_shared().unwrap();
        clock.last -= Duration::from_secs(600);
        assert_eq!(clock.elapsed(), Duration::ZERO);
        drop(waiting);
        clock.last -= Duration::from_secs(1);
        assert!(clock.elapsed() >= Duration::from_secs(1));
    }

    fn words(w: &[&str]) -> Vec<String> {
        w.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn caps_come_from_the_flags_then_what_was_kept_then_the_settings() {
        let mut w = words(&["/tmp", "--mem", "1.5G", "--procs", "512"]);
        let asked = take_flags(&mut w).unwrap();
        assert_eq!((w, asked), (words(&["/tmp"]), Limits { mem: Some(3 << 29), procs: Some(512), ..Limits::default() }));
        assert_eq!(Limits::parse(&asked.spec()), asked);
        assert_eq!(take_flags(&mut words(&["--mem", "off", "--minutes", "off"])).unwrap(), Limits { mem: Some(0), minutes: Some(0), ..Limits::default() });
        assert_eq!(Limits::parse(&take_flags(&mut words(&["--retries", "2"])).unwrap().spec()).retries, Some(2));
        for bad in [&["--retries", "11"][..], &["--mem"], &["--mem", "4"], &["--mem", "4K"], &["--mem", "1M"], &["--mem", "é"], &["--mem", ""], &["--procs", "2"], &["--procs", "lots"], &["--minutes", "-1"]] {
            assert!(take_flags(&mut words(bad)).is_err(), "{bad:?}");
        }
        let kept = Limits { mem: Some(0), minutes: Some(5), ..Limits::default() };
        let all = asked.over(kept).over(Limits::from_settings(&crate::config::Settings::default()));
        assert_eq!((all.mem, all.procs, all.minutes, all.output), (Some(3 << 29), Some(512), Some(5), Some(16 << 10)));
    }

    #[test]
    fn a_cut_says_how_much_went() {
        assert_eq!(cut("hello", 5), "hello");
        assert_eq!(cut("hello world", 5), "hello\n[cut: 6 bytes]");
        assert_eq!(cut("aé", 2), "a\n[cut: 2 bytes]", "never half a letter");
    }

    #[cfg(unix)]
    #[test]
    fn a_wrapped_script_runs_as_it_did() {
        let script = r#"echo "it's $0 $1""#;
        let run = |limits: Limits, path: &str| {
            let out = Command::new("/bin/sh").args(["-c", &wrap("kite", &limits, script), "a", "b c"]).env("PATH", path).output().unwrap();
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        let capped = Limits { mem: Some(1 << 30), procs: Some(64), ..Limits::default() };
        assert_eq!(wrap("kite", &Limits { minutes: Some(5), ..Limits::default() }, script), script, "nothing to hold: untouched");
        let usual = std::env::var("PATH").unwrap_or_default();
        // (a systemd-run that isn't there, then a stand-in that takes the caps and runs the rest)
        let dir = std::env::temp_dir().join(format!("pp-limits-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let stand_in = dir.join("systemd-run");
        let put = |text: &str| {
            use std::os::unix::fs::PermissionsExt;
            std::fs::write(&stand_in, text).unwrap();
            std::fs::set_permissions(&stand_in, std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        let path = format!("{}:{usual}", dir.display());
        put("#!/bin/sh\nexit 1\n");
        assert_eq!(run(capped, &path), "it's a b c\n");
        put("#!/bin/sh\nwhile [ $# -gt 0 ]; do case $1 in -p) echo \"$2\"; shift 2;; -*) shift;; *) break;; esac; done; exec \"$@\"\n");
        assert_eq!(run(capped, &path), "OOMPolicy=kill\nMemoryMax=1073741824\nMemorySwapMax=0\nTasksMax=64\nit's a b c\n");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "linux")]
    fn watched(script: &str, limits: Limits) -> (Vec<String>, bool, Duration) {
        let mut agent = Command::new("sh").args(["-c", script]).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let mut other = Command::new("sleep").arg("60").spawn().unwrap();
        let (mut said, started) = (Vec::new(), Instant::now());
        watch(agent.id(), &limits, Duration::from_millis(50), "", &mut || "kite".into(), &mut |t| said.push(t.to_string()), &|_| false);
        let took = started.elapsed();
        let _ = agent.wait();
        let other_goes_on = other.try_wait().unwrap().is_none();
        let _ = other.kill();
        let _ = other.wait();
        (said, other_goes_on, took)
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_agent_over_its_memory_cap_is_stopped_alone() {
        // (tail keeps a line without an end in memory: 160 MB of it, then it waits)
        let (said, other_goes_on, took) = watched("(head -c 160M /dev/zero; sleep 40) | tail -n 1; :", Limits { mem: Some(80 << 20), ..Limits::default() });
        assert!(took < Duration::from_secs(20) && other_goes_on, "{took:?}");
        assert!(said.len() == 1 && said[0].starts_with("kite was stopped: it used ") && said[0].contains("over its cap of 80") && said[0].contains("tail"), "{said:?}");
        // under its cap: left alone, and nothing said
        let (said, _, _) = watched("head -c 10M /dev/zero | tail -n 1; :", Limits { mem: Some(500 << 20), procs: Some(100), ..Limits::default() });
        assert!(said.is_empty(), "{said:?}");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_agent_the_kernel_ended_before_the_first_look_is_told_of() {
        let mut gone = Command::new("true").spawn().unwrap();
        let (pid, _) = (gone.id(), gone.wait().unwrap());
        let unit = format!("pingpong-kite-{pid}.scope");
        let said = |oom: bool, limits: Limits| {
            let mut said = Vec::new();
            watch(pid, &limits, Duration::from_millis(5), &unit, &mut || "kite".into(), &mut |t| said.push(t.to_string()), &|u| oom && u == unit);
            said
        };
        let capped = Limits { mem: Some(200 << 20), ..Limits::default() };
        assert!(said(true, capped)[0].starts_with("kite was stopped: it went over its memory cap of 200.0 MB."));
        assert!(said(false, capped).is_empty(), "ended by itself");
        // the name `wrap` gives the scope is the one that's asked about ($$: the session's own process)
        assert!(wrap("kite", &capped, "true").contains("--unit=\"pingpong-kite-$$\""));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn an_agent_over_its_process_cap_is_stopped_with_all_it_started() {
        let mark = format!("41.{}", std::process::id()); // (a sleep only this test runs)
        let (said, other_goes_on, _) = watched(&format!("for i in 1 2 3 4 5 6 7 8 9 10 11 12; do sleep {mark} & done; wait"), Limits { procs: Some(8), ..Limits::default() });
        assert!(other_goes_on && said.len() == 1 && said[0].contains("over its cap of 8"), "{said:?}");
        std::thread::sleep(Duration::from_millis(300));
        let left = processes().iter().filter(|p| std::fs::read_to_string(format!("/proc/{}/cmdline", p.pid)).is_ok_and(|c| c == format!("sleep\0{mark}\0"))).count();
        assert_eq!(left, 0);
    }

    #[cfg(unix)]
    #[test]
    fn a_run_is_held_to_its_time_and_its_output() {
        let go = AtomicBool::new(false);
        let sh = |script: &str| {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            c
        };
        let r = run(sh("printf 0123456789; echo oops >&2; exit 3"), Some(Duration::from_secs(20)), 4, &go).unwrap();
        assert_eq!((r.ok, r.late, r.out.as_str(), r.err.as_str()), (false, false, "0123\n[cut: 6 bytes]", "oops\n[cut: 1 bytes]"));
        let started = Instant::now();
        let r = run(sh("echo begun; sleep 30; echo ended"), Some(Duration::from_millis(400)), 1000, &go).unwrap();
        assert!(r.late && !r.ok && r.out == "begun\n" && started.elapsed() < Duration::from_secs(10), "{:?}", r.out);
        // (a key across the cap doesn't leave its first half)
        let key = format!("sk-ant-api03-{}", "aB3dE5gH".repeat(6));
        let r = run(sh(&format!("printf 'the key is {key} and more after it'")), None, 24, &go).unwrap();
        assert!(!r.out.contains("sk-") && r.out.contains("[secret]"), "{}", r.out);
        // (more than a pipe holds: read to its end, not blocked on)
        assert!(run(sh("head -c 300000 /dev/zero | tr '\\0' x"), None, 10, &go).unwrap().out.ends_with("[cut: 299990 bytes]"));
    }
}
