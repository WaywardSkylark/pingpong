// SPDX-License-Identifier: GPL-2.0-or-later
//! How loaded each machine is, for `pingpong load`: this machine is looked at every few seconds, the
//! figures go to the other machines as a word of the chat's swap (so they are never a line in the
//! chat), and from all of them comes one line of advice: work here, on another machine, or wait.
//! A program is known by its name and the agent it's for; its command line is never read.
use serde::Serialize;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A program that uses much: all of one name that belong to one agent, together.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Program {
    pub name: String,
    /// The agent it runs for; empty: not known.
    pub who: String,
    pub mb: u64,
    /// The cores it keeps busy.
    pub cores: f32,
    /// Part of a `pingpong build`.
    pub build: bool,
}

/// One machine's figures.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Load {
    pub cores: u64,
    /// Load for each core, over 1 and 5 minutes: from 1.0 there is more to do than the cores can.
    pub load1: f32,
    pub load5: f32,
    pub free_mb: Option<u64>,
    /// On Windows, what WSL has free (it has a cap of its own).
    pub wsl_free_mb: Option<u64>,
    /// Of that, what holds files read before: Windows counts it as used, but work in WSL can have it.
    pub wsl_cache_mb: Option<u64>,
    pub swap_mb: u64,
    /// The share of the last minute, in percent, in which something stood still for want of memory.
    pub pressure: Option<f32>,
    /// How long the build that runs has been at it.
    pub building_secs: Option<u64>,
    pub builds_running: u64,
    pub builds_waiting: u64,
    /// How long a build usually takes here.
    pub usual_secs: Option<u64>,
    /// Its settings: heavy work goes elsewhere first, and how much memory stays free after a job.
    pub protect: bool,
    pub headroom_mb: u64,
    pub programs: Vec<Program>,
}

impl Load {
    /// Memory that can still be given out: the lower of the two on Windows, where WSL's cache counts
    /// too as long as Windows isn't short itself.
    pub fn free(&self) -> Option<u64> {
        let system = self.free_mb.map(|mb| if mb < SHORT_MB { mb } else { mb + self.wsl_cache_mb.unwrap_or(0) });
        system.into_iter().chain(self.wsl_free_mb).min()
    }

    fn builds(&self) -> u64 {
        self.builds_waiting + self.builds_running
    }

    /// A big program outside the build line (another tool's build, say).
    fn unlined(&self) -> Option<&Program> {
        self.programs.iter().find(|p| !p.build && (p.cores >= 1.0 || p.mb >= 1000))
    }
}

// ---- looking at this machine ----

/// Prints the figures of a Linux (or WSL), a line each (its own ps left out); $0 is tmux. The environment is read only of
/// what is big, and only for the agent's name in it.
const LOOK: &str = r#"echo "L $(cat /proc/loadavg)"; echo "C $(nproc)"; grep -E '^(MemFree|MemAvailable|SwapTotal|SwapFree):' /proc/meminfo
sed -n 's/^some .*avg60=\([0-9.]*\).*/P \1/p' /proc/pressure/memory 2>/dev/null
"$0" list-panes -a -F 'A #{session_name} #{pane_pid}' 2>/dev/null
echo "U $(cat /proc/uptime)"; cat /proc/[0-9]*/stat 2>/dev/null | sed -n 's/^\([0-9]*\) .*) /T \1 /p'
all=$(ps -eo pid=,ppid=,rss=,pcpu=,comm= 2>/dev/null | sed '/ ps$/d'); printf '%s\n' "$all" | sed 's/^/R /'
for i in $(printf '%s\n' "$all" | awk '$3 > 204800 || $4 >= 10 {print $1}'); do
  tr '\0' '\n' 2>/dev/null < "/proc/$i/environ" | sed -n "s/^PINGPONG_AGENT=/E $i /p"
done 2>/dev/null
:"#;

const BIG_MB: u64 = 300;
/// With less than this free, a Windows is short of memory.
const SHORT_MB: u64 = 1000;
const BIG_CORES: f32 = 0.5;
const PROGRAMS: usize = 3;

/// The last look's processor time: how long the machine had been up (s), and each process's (known by
/// its id and when it started) in hundredths of a second.
type Spent = Option<(f32, HashMap<(u32, u64), u64>)>;

/// What LOOK printed: the figures, and the builds' sessions that are there. `owner` says who asked
/// for a build, `agent` and `build` are what those sessions' names start with. What a program uses is
/// what it used since the look before, kept in `spent`; on the first look, its average since it started.
fn read_look(text: &str, spent: &mut Spent, agent: &str, build: &str, owner: impl Fn(&str) -> String) -> Option<(Load, Vec<String>)> {
    let mut l = Load::default();
    let (mut swap, mut loads, mut unused) = ([0u64; 2], None, None);
    let mut panes: HashMap<u32, &str> = HashMap::new();
    let mut names: HashMap<u32, &str> = HashMap::new();
    let mut all: HashMap<u32, (u32, u64, f32, String)> = HashMap::new();
    let (mut up, mut times): (f32, HashMap<u32, (u64, u64)>) = (0.0, HashMap::new());
    for line in text.lines() {
        let mut w = line.split_whitespace();
        let first = w.next().unwrap_or("");
        let w: Vec<&str> = w.collect();
        let n = |i: usize| w.get(i).and_then(|v| v.parse::<u64>().ok());
        let f = |i: usize| w.get(i).and_then(|v| v.parse::<f32>().ok());
        match first {
            "L" => loads = f(0).zip(f(1)),
            "C" => l.cores = n(0).unwrap_or(0),
            "MemFree:" => unused = n(0),
            "MemAvailable:" => {
                l.free_mb = n(0).map(|kb| kb >> 10);
                l.wsl_cache_mb = n(0).zip(unused).map(|(all, unused)| all.saturating_sub(unused) >> 10).filter(|_| cfg!(windows));
            }
            "SwapTotal:" => swap[0] = n(0).unwrap_or(0),
            "SwapFree:" => swap[1] = n(0).unwrap_or(0),
            "P" => l.pressure = f(0),
            "A" if w.len() == 2 => {
                panes.insert(n(1).unwrap_or(0) as u32, w[0]);
            }
            "E" if w.len() == 2 => {
                names.insert(n(0).unwrap_or(0) as u32, w[1]);
            }
            "U" => up = f(0).unwrap_or(0.0),
            // (/proc/PID/stat from its state on: user and system time, and when it started)
            "T" if w.len() > 20 => {
                times.insert(n(0).unwrap_or(0) as u32, (n(20).unwrap_or(0), n(12).unwrap_or(0) + n(13).unwrap_or(0)));
            }
            "R" if w.len() >= 5 => {
                all.insert(n(0).unwrap_or(0) as u32, (n(1).unwrap_or(0) as u32, n(2).unwrap_or(0) >> 10, f(3).unwrap_or(0.0) / 100.0, w[4..].join("-")));
            }
            _ => {}
        }
    }
    let now: HashMap<(u32, u64), u64> = times.iter().map(|(pid, (start, t))| ((*pid, *start), *t)).collect();
    // (WSL may have started again since)
    if let Some((up0, before)) = spent.as_ref().filter(|(up0, _)| up - up0 >= 1.0) {
        for (pid, p) in &mut all {
            let Some((start, t)) = times.get(pid) else { continue };
            p.2 = t.saturating_sub(before.get(&(*pid, *start)).copied().unwrap_or(0)) as f32 / 100.0 / (up - up0);
        }
    }
    *spent = Some((up, now));
    let (load1, load5) = loads?;
    if l.cores == 0 {
        return None;
    }
    (l.load1, l.load5) = (load1 / l.cores as f32, load5 / l.cores as f32);
    l.swap_mb = swap[0].saturating_sub(swap[1]) >> 10;
    let mut sums: HashMap<(String, String, bool), (u64, f32)> = HashMap::new();
    for (pid, (_, mb, cores, name)) in &all {
        // whose it is: the terminal it was started in, up its parents; else the name it was given
        let (mut at, mut session) = (*pid, None);
        for _ in 0..64 {
            session = panes.get(&at).copied();
            match all.get(&at) {
                Some((parent, ..)) if session.is_none() && *parent > 1 => at = *parent,
                _ => break,
            }
        }
        let ticket = session.and_then(|s| s.strip_prefix(build));
        let who = match (ticket, session.and_then(|s| s.strip_prefix(agent))) {
            (Some(id), _) => owner(id),
            (_, Some(name)) => name.to_string(),
            _ => names.get(pid).map(|n| n.to_string()).unwrap_or_default(),
        };
        let sum = sums.entry((safe(name), safe(&who), ticket.is_some())).or_default();
        *sum = (sum.0 + mb, sum.1 + cores);
    }
    let mut big: Vec<Program> = sums.into_iter().filter(|(_, (mb, cores))| *mb >= BIG_MB || *cores >= BIG_CORES).map(|((name, who, build), (mb, cores))| Program { name, who, mb, cores, build }).collect();
    big.sort_by(|a, b| (b.cores + b.mb as f32 / 1000.0).total_cmp(&(a.cores + a.mb as f32 / 1000.0)).then(a.name.cmp(&b.name)));
    big.truncate(PROGRAMS);
    l.programs = big;
    Some((l, panes.values().filter_map(|s| s.strip_prefix(build)).map(str::to_string).collect()))
}

/// A name as it may stand in the shared word (which passes through a shell).
fn safe(name: &str) -> String {
    name.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).take(20).collect()
}

/// This machine as last seen, and when.
static HERE: Mutex<Option<(Load, Instant)>> = Mutex::new(None);
static SPENT: Mutex<Spent> = Mutex::new(None);
const LOOK_EVERY: Duration = Duration::from_secs(4);

/// Looks at this machine, if the last look isn't fresh. It can take seconds on Windows, so not on
/// the window's own thread. `wsl`: WSL may be asked too (that starts it).
pub fn look(wsl: bool) {
    if HERE.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|(_, at)| at.elapsed() < LOOK_EVERY) {
        return;
    }
    let mut found = None;
    if wsl || cfg!(not(windows)) {
        let tmux = crate::chat::tmux();
        let mut c = if cfg!(windows) { crate::chat::wsl() } else { std::process::Command::new("sh") };
        if cfg!(windows) {
            c.args(["--exec", "sh", "-c", LOOK, "tmux"]);
        } else {
            c.args(["-c", LOOK]).arg(tmux.get_program());
        }
        let dir = crate::tools::builds_dir();
        let owner = |id: &str| std::fs::read_to_string(dir.join(format!("{id}.ticket"))).map(|t| crate::tools::read_ticket(id, &t).who).unwrap_or_default();
        found = crate::chat::question(c).ok().and_then(|text| read_look(&text, &mut SPENT.lock().unwrap_or_else(|e| e.into_inner()), crate::chat::prefix(), crate::tools::build_prefix(), owner));
        let Some((l, sessions)) = &mut found else { return }; // (what was seen last stands, and its age tells)
        (l.building_secs, l.builds_running, l.builds_waiting, l.usual_secs) = crate::tools::line_now(&dir, sessions);
    }
    #[allow(unused_mut)]
    let mut l = found.map(|(l, _)| l).unwrap_or_default();
    #[cfg(windows)]
    windows::add(&mut l, wsl);
    *HERE.lock().unwrap_or_else(|e| e.into_inner()) = Some((l, Instant::now()));
}

/// This machine as last seen, with what its settings say, and its age.
pub fn here(settings: &crate::config::Settings) -> Option<(Load, u64)> {
    let (mut l, at) = HERE.lock().unwrap_or_else(|e| e.into_inner()).clone()?;
    l.protect = settings.protect_machine;
    l.headroom_mb = if l.protect { settings.protect_mb.max(settings.headroom_mb) } else { settings.headroom_mb };
    Some((l, at.elapsed().as_secs()))
}

#[cfg(windows)]
mod windows {
    use super::*;

    /// (when, idle and total time then, the busy share over 1 and 5 minutes)
    static BUSY: Mutex<Option<(Instant, u64, u64, Option<(f32, f32)>)>> = Mutex::new(None);

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetSystemTimes(idle: *mut u64, kernel: *mut u64, user: *mut u64) -> i32;
    }

    /// Windows' own figures over WSL's: it has no load, so the busy share of its cores stands for it.
    pub fn add(l: &mut Load, wsl: bool) {
        if wsl {
            l.wsl_free_mb = l.free_mb;
            if let Some(mb) = l.free_mb {
                crate::schedule::wsl_free(mb);
            }
        }
        l.free_mb = crate::schedule::system_free_mb();
        l.cores = std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
        let (mut idle, mut kernel, mut user) = (0u64, 0u64, 0u64);
        // SAFETY: three FILETIMEs, each two halves of a 64-bit count, low half first
        if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
            return;
        }
        let total = kernel + user; // (the kernel's time holds the idle time)
        let mut kept = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        let mut averages = None;
        if let Some((at, idle0, total0, before)) = *kept {
            averages = Some(average(before, at.elapsed().as_secs_f32(), idle.saturating_sub(idle0), total.saturating_sub(total0)));
        }
        *kept = Some((Instant::now(), idle, total, averages));
        if let Some((one, five)) = averages {
            (l.load1, l.load5) = (l.load1.max(one), l.load5.max(five));
        }
    }
}

/// The busy share over 1 and 5 minutes, taking in what the last `secs` had.
#[cfg_attr(not(windows), allow(dead_code))]
fn average(before: Option<(f32, f32)>, secs: f32, idle: u64, total: u64) -> (f32, f32) {
    let now = if total == 0 { 0.0 } else { 1.0 - idle.min(total) as f32 / total as f32 };
    let toward = |old: f32, over: f32| old + (now - old) * (1.0 - (-secs / over).exp());
    before.map_or((now, now), |(one, five)| (toward(one, 60.0), toward(five, 300.0)))
}

// ---- the word other machines get ----

const WORD: &str = "load:1,";

/// A machine's figures as one word of the chat's swap: it goes on a command line, so only letters,
/// digits and "._-:," are in it, and it stays under 300 characters.
pub fn packed(l: &Load, age: u64) -> String {
    let n = |v: Option<u64>| v.map_or("-".to_string(), |v| v.to_string());
    let hundredths = |v: f32| (v * 100.0).round().max(0.0) as u64;
    let mut out = format!(
        "{WORD}{},{age},{},{},{},{},{},{},{},{},{},{},{},{},{}",
        l.cores, hundredths(l.load1), hundredths(l.load5), n(l.free_mb), n(l.wsl_free_mb), n(l.wsl_cache_mb), l.swap_mb, n(l.pressure.map(hundredths)), n(l.building_secs), l.builds_running, l.builds_waiting, n(l.usual_secs), u8::from(l.protect), l.headroom_mb
    );
    for p in &l.programs {
        out += &format!(",{}:{}:{}:{}:{}", p.name, p.who, p.mb, hundredths(p.cores), u8::from(p.build));
    }
    out
}

/// The other side of packed, out of a swap's first line: the figures, and how old they were when sent.
pub fn unpacked(line: &str) -> Option<(Load, u64)> {
    let word = line.split_whitespace().find_map(|w| w.strip_prefix(WORD))?;
    let f: Vec<&str> = word.split(',').collect();
    let n = |i: usize| f.get(i)?.parse::<u64>().ok();
    let share = |i: usize| n(i).map(|v| v.min(1_000_000) as f32 / 100.0);
    let mut l = Load {
        cores: n(0).filter(|c| *c > 0)?,
        load1: share(2)?,
        load5: share(3)?,
        free_mb: n(4),
        wsl_free_mb: n(5),
        wsl_cache_mb: n(6),
        swap_mb: n(7)?,
        pressure: share(8),
        building_secs: n(9),
        builds_running: n(10)?,
        builds_waiting: n(11)?,
        usual_secs: n(12),
        protect: n(13)? == 1,
        headroom_mb: n(14)?,
        programs: Vec::new(),
    };
    for p in f[15..].iter().take(PROGRAMS) {
        let p: Vec<&str> = p.split(':').collect();
        let [name, who, mb, cores, build] = p[..] else { continue };
        let (Ok(mb), Ok(cores)) = (mb.parse(), cores.parse::<u32>()) else { continue };
        l.programs.push(Program { name: safe(name), who: safe(who), mb, cores: cores as f32 / 100.0, build: build == "1" });
    }
    Some((l, n(1)?))
}

// ---- the advice ----

/// What the work is: it says how much room it needs.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Work {
    Build,
    Tests,
    Light,
}

impl Work {
    pub fn read(word: &str) -> Option<Work> {
        match word {
            "build" => Some(Work::Build),
            "tests" => Some(Work::Tests),
            "light" => Some(Work::Light),
            _ => None,
        }
    }

    /// The memory it takes, over what is to stay free.
    fn mb(self) -> u64 {
        match self {
            Work::Build => 2000,
            Work::Tests => 1000,
            Work::Light => 0,
        }
    }
}

/// A machine as `pingpong load` knows it: its figures and their age, or None when it hasn't given any.
#[derive(Clone, Debug, Serialize)]
pub struct Machine {
    pub name: String,
    pub here: bool,
    pub age: u64,
    pub load: Option<Load>,
}

/// Past this a machine is silent: what it said last isn't used, or shown.
const SILENT_SECS: u64 = 30;
/// From here on, work on a machine only takes turns with the rest.
const FULL: f32 = 1.0;
/// More of a minute than this spent waiting for memory, in percent, and a machine is freezing.
const PRESSED: f32 = 10.0;

impl Machine {
    fn now(&self) -> Option<&Load> {
        self.load.as_ref().filter(|_| self.age <= SILENT_SECS)
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase", tag = "do")]
pub enum Advice {
    Here { why: String },
    Other { machine: String, why: String },
    Wait { secs: Option<u64>, why: String },
}

impl Advice {
    /// For a script: 0 here, 3 another machine, 4 wait.
    pub fn status(&self) -> i32 {
        match self {
            Advice::Here { .. } => 0,
            Advice::Other { .. } => 3,
            Advice::Wait { .. } => 4,
        }
    }

    pub fn words(&self) -> String {
        match self {
            Advice::Here { why } => format!("here: {why}"),
            Advice::Other { machine, why } => format!("{machine}: {why}"),
            Advice::Wait { secs: Some(s), why } => format!("wait (about {}): {why}", minutes(*s)),
            Advice::Wait { secs: None, why } => format!("wait (no telling how long): {why}"),
        }
    }
}

fn minutes(secs: u64) -> String {
    format!("{} min", secs.div_ceil(60).max(1))
}

fn gb(mb: u64) -> String {
    format!("{:.1} GB", mb as f32 / 1024.0)
}

/// Why this work can't start on a machine now, and whether it's the cores (else the memory); or None.
/// `beside` a build that runs, it needs twice the memory: that one may still take its own.
pub fn no_room(l: &Load, work: Work, beside: bool) -> Option<(String, bool)> {
    let need = work.mb() * if beside { 2 } else { 1 } + l.headroom_mb;
    if let Some(free) = l.free().filter(|free| *free < need) {
        return Some((format!("{} of memory free, and it takes {} with {} left over", gb(free), gb(need), gb(l.headroom_mb)), false));
    }
    if let Some(p) = l.pressure.filter(|p| *p > PRESSED) {
        return Some((format!("it's short of memory (it stood still for {p:.0}% of the last minute)"), false));
    }
    if work != Work::Light && l.load1 >= FULL {
        let big = l.unlined().map(|p| format!(", with {}{} outside the build line", p.name, if p.who.is_empty() { String::new() } else { format!(" ({})", p.who) })).unwrap_or_default();
        let rising = if l.load5 < FULL { ", only just" } else { "" };
        return Some((format!("its cores are full (load {:.1} for each{rising}){big}", l.load1), true));
    }
    None
}

/// Where to do this work: heavy work on a machine that isn't protected first, and only then on one
/// that is; of those alike, here, else the one with the least to do; with room nowhere, wait.
pub fn advise(all: &[Machine], work: Work) -> Advice {
    let heavy = work != Work::Light;
    let mut why_not = Vec::new();
    let mut good: Vec<&Machine> = Vec::new();
    let mut wait: Option<u64> = None;
    for m in all {
        let Some(l) = m.now() else {
            why_not.push(format!("{} is silent", m.name));
            continue;
        };
        // (one build leaves room for a second, if the figures do)
        if heavy && l.builds() > 0 && (l.builds_running != 1 || l.builds_waiting > 0 || no_room(l, work, true).is_some()) {
            let runs = if l.builds_running > 1 { format!("{} builds running", l.builds_running) } else { "a build running".into() };
            let line = match (l.builds_running, l.builds_waiting) {
                (1.., 0) => runs,
                (1.., n) => format!("{runs} and {n} waiting"),
                (0, n) => format!("{n} build{} waiting", if n == 1 { "" } else { "s" }),
            };
            why_not.push(format!("{} has {line}", m.name));
            if let Some(usual) = l.usual_secs {
                let left = (usual * l.builds()).saturating_sub(l.building_secs.unwrap_or(0).min(usual));
                wait = Some(wait.map_or(left, |w| w.min(left)));
            }
            continue;
        }
        match no_room(l, work, false) {
            Some((why, _)) => why_not.push(format!("{}: {why}", m.name)),
            None => good.push(m),
        }
    }
    let last = |m: &Machine| heavy && m.load.as_ref().is_some_and(|l| l.protect);
    if good.iter().any(|m| !last(m)) {
        for m in good.iter().filter(|m| last(m)) {
            why_not.push(format!("{} is protected: only when no other has room", m.name));
        }
        good.retain(|m| !last(m));
    }
    let room = |m: &Machine| m.load.as_ref().map_or(String::new(), |l| format!("load {:.1} for each core{}", l.load1, l.free().map_or(String::new(), |f| format!(", {} free", gb(f)))));
    if let Some(m) = good.iter().find(|m| m.here) {
        return Advice::Here { why: [vec![room(m)], why_not.into_iter().filter(|_| last(m)).collect()].concat().join("; ") };
    }
    let least = |m: &&&Machine| m.load.as_ref().map_or(u64::MAX, |l| (l.load1 * 100.0) as u64);
    match good.iter().min_by_key(least) {
        Some(m) => Advice::Other { machine: m.name.clone(), why: [vec![room(m)], why_not].concat().join("; ") },
        None => Advice::Wait { secs: wait, why: if why_not.is_empty() { "no machine is known".into() } else { why_not.join("; ") } },
    }
}

// ---- the command ----

/// The machines as the window hands them over, a line each: "here|far NAME WORD" (no word: no figures).
pub fn read_machines(text: &str) -> Vec<Machine> {
    text.lines()
        .filter_map(|line| {
            let mut w = line.split_whitespace();
            let (here, name) = (w.next()? == "here", w.next()?.to_string());
            let (load, age) = unpacked(line).map_or((None, 0), |(l, age)| (Some(l), age));
            Some(Machine { name, here, age, load })
        })
        .collect()
}

fn row(m: &Machine) -> Vec<String> {
    let Some(l) = m.now() else {
        return vec![m.name.clone(), if m.load.is_some() { format!("no word for {}", if m.age < 120 { format!("{} s", m.age) } else { minutes(m.age) }) } else { "gives no figures (an older pingpong, or it has only just started)".into() }];
    };
    let free = match (l.free_mb, l.wsl_free_mb) {
        (Some(w), Some(s)) => format!("{} free (WSL {})", gb(w), gb(s)),
        (Some(f), None) | (None, Some(f)) => format!("{} free", gb(f)),
        _ => "free memory not known".into(),
    };
    let more = if l.builds_running > 1 { format!(", {} running", l.builds_running) } else { String::new() };
    let builds = match (l.building_secs, l.builds_waiting) {
        (None, 0) => "no builds".to_string(),
        (Some(s), n) => format!("a build for {}{more}{}", minutes(s), if n > 0 { format!(", {n} waiting") } else { String::new() }),
        (None, n) => format!("{n} builds waiting"),
    };
    vec![m.name.clone(), format!("{} cores", l.cores), format!("load {:.1}, 5 min {:.1} a core", l.load1, l.load5), free, format!("swap {}", gb(l.swap_mb)), builds, format!("{} s ago{}", m.age, if l.protect { ", protected" } else { "" })]
}

/// Why a build asked for on this machine is refused: it's protected, and the build would leave it with
/// too little memory. (Elsewhere it joins the line, and waits there.)
pub fn refused(all: &[Machine]) -> Option<String> {
    let l = all.iter().find(|m| m.here).and_then(Machine::now).filter(|l| l.protect)?;
    let (why, _) = no_room(l, Work::Build, false).filter(|(_, cores)| !cores)?;
    Some(format!("not here: this machine is protected, and has {why}. pingpong load says where to build"))
}

/// For a build whose turn it is on this machine: 0 when it can start, 4 when memory is short and 5
/// when the cores are full, with why. Nothing known: it can. `beside` the one that runs: only when
/// it's known that there is room for both.
pub fn room(all: &[Machine], beside: bool) -> (String, i32) {
    let here = all.iter().find(|m| m.here).and_then(Machine::now);
    if beside && here.is_none_or(|l| l.free().is_none()) {
        return ("this machine's figures aren't known\n".into(), 4);
    }
    let found = here.and_then(|l| no_room(l, Work::Build, beside));
    found.map_or((String::new(), 0), |(why, cores)| (why + "\n", if cores { 5 } else { 4 }))
}

/// The machines without the advice, for `pingpong status`.
pub fn rows(all: &[Machine]) -> String {
    let text = shown(all, Work::Build, false).0;
    text.trim_end().rsplit_once('\n').map_or(String::new(), |(rows, _)| format!("{rows}\n"))
}

/// What `pingpong load` prints, and its exit status.
pub fn shown(all: &[Machine], work: Work, json: bool) -> (String, i32) {
    let advice = advise(all, work);
    if json {
        // (a silent machine's last figures aren't handed on: a script could take them for now's)
        let machines: Vec<Machine> = all.iter().map(|m| Machine { load: m.now().cloned(), ..m.clone() }).collect();
        return (serde_json::json!({ "machines": machines, "advice": advice }).to_string() + "\n", advice.status());
    }
    let rows: Vec<Vec<String>> = all.iter().map(row).collect();
    let wide = |i: usize| rows.iter().filter(|r| r.len() > 2 || i == 0).filter_map(|r| r.get(i)).map(|c| c.chars().count()).max().unwrap_or(0);
    let mut out = String::new();
    for (m, r) in all.iter().zip(&rows) {
        let cells: Vec<String> = r.iter().enumerate().map(|(i, c)| format!("{c:<w$}", w = if r.len() > 2 || i == 0 { wide(i) } else { 0 })).collect();
        out += &format!("{}\n", cells.join("  ").trim_end());
        for p in m.now().map(|l| l.programs.as_slice()).unwrap_or_default() {
            let whose = if p.who.is_empty() { String::new() } else { format!("  {}", p.who) };
            out += &format!("{:<w$}  {}{whose}: {:.1} cores, {}{}\n", "", p.name, p.cores, gb(p.mb), if p.build { ", in the build line" } else { "" }, w = wide(0));
        }
    }
    (out + &advice.words() + "\n", advice.status())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAVED: &str = "L 14.00 8.00 3.10 15/326 145\nC 8\nMemAvailable:    5879292 kB\nSwapTotal:       2097152 kB\nSwapFree:        1496632 kB\nP 0.25\n\
        A pp-robin 100\nA ppbuild-0017-9 200\nA notes 300\n\
        R 100 1 250000 2.0 claude\nR 110 100 100 0.0 sh\nR 111 110 1228800 400.0 q3map2\n\
        R 200 1 900 0.0 sh\nR 201 200 1024000 92.0 rustc\nR 202 200 1024000 80.0 rustc\n\
        R 300 1 900 0.0 bash\nR 400 1 700000 60.0 odin;rm\nE 400 kite\nE 201 wrong\nR 500 2 10 0.0 kworker/0:1 x\n";

    fn load() -> Load {
        Load { cores: 4, load1: 0.2, load5: 0.3, free_mb: Some(4000), headroom_mb: 500, ..Default::default() }
    }

    fn machine(name: &str, here: bool, load: Load) -> Machine {
        Machine { name: name.into(), here, age: 2, load: Some(load) }
    }

    #[test]
    fn a_look_gives_the_figures_and_whose_the_big_programs_are() {
        let (l, builds) = read_look(SAVED, &mut None, "pp-", "ppbuild-", |id| if id == "0017-9" { "wren".into() } else { String::new() }).unwrap();
        assert_eq!((l.cores, l.load1, l.load5, l.free_mb, l.swap_mb, l.pressure), (8, 1.75, 1.0, Some(5741), 586, Some(0.25)));
        let p: Vec<(&str, &str, u64, bool)> = l.programs.iter().map(|p| (p.name.as_str(), p.who.as_str(), p.mb, p.build)).collect();
        // by its terminal, by its build's ticket (which goes before the name it was given), by its name
        assert_eq!(p, [("q3map2", "robin", 1200, false), ("rustc", "wren", 2000, true), ("odinrm", "kite", 683, false)]);
        assert_eq!(builds, ["0017-9"]);
        assert_eq!(l.unlined().unwrap().name, "q3map2");
        assert!(read_look("sh: nproc: not found\n", &mut None, "pp-", "ppbuild-", |_| String::new()).is_none());
    }

    #[test]
    fn a_program_is_judged_by_what_it_uses_now() {
        let look = |up: u32, old: (u32, f32), fresh: (u32, f32), start: u32| {
            let t = |pid: u32, ticks: u32, start: u32| format!("T {pid} S 1 {}{ticks} 0 {}{start} 0 0\n", "0 ".repeat(9), "0 ".repeat(6));
            format!("L 1 1 1\nC 8\nU {up}.00 1.00\n{}{}R 10 1 700000 {} old\nR 20 1 700000 {} fresh\n", t(10, old.0, 5), t(20, fresh.0, start), old.1, fresh.1)
        };
        let mut spent = None;
        let mut cores = |text: String| {
            let l = read_look(&text, &mut spent, "pp-", "ppbuild-", |_| String::new()).unwrap().0;
            let of = |n: &str| l.programs.iter().find(|p| p.name == n).unwrap().cores;
            (of("old"), of("fresh"))
        };
        // the first look has only the averages
        assert_eq!(cores(look(1000, (90000, 90.0), (0, 0.0), 7)), (0.9, 0.0));
        // then the one that was busy once is idle, and the other uses three cores
        assert_eq!(cores(look(1010, (90000, 89.0), (3000, 20.0), 7)), (0.0, 3.0));
        // another program with a number used before starts from nothing; a machine started again, too
        assert_eq!(cores(look(1020, (90100, 88.0), (4000, 99.0), 9)), (0.1, 4.0));
        assert_eq!(cores(look(5, (10, 2.0), (20, 4.0), 9)), (0.02, 0.04));
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_look_runs_here() {
        // ("true" for tmux: no session of anyone's is asked about)
        let text = crate::chat::run({
            let mut c = std::process::Command::new("sh");
            c.args(["-c", LOOK, "true"]);
            c
        })
        .unwrap();
        let mut spent = None;
        let (l, _) = read_look(&text, &mut spent, "pp-", "ppbuild-", |_| String::new()).unwrap();
        assert!(spent.is_some_and(|(up, times)| up > 0.0 && times.keys().any(|(pid, start)| *pid == std::process::id() && *start > 0)));
        assert!(l.cores > 0 && l.free_mb.is_some_and(|m| m > 0), "{l:?}");
    }

    #[test]
    fn the_word_comes_back_and_is_safe_on_a_command_line() {
        let (mut l, _) = read_look(SAVED, &mut None, "pp-", "ppbuild-", |_| "t".repeat(60)).unwrap();
        (l.wsl_free_mb, l.wsl_cache_mb, l.building_secs, l.builds_running, l.builds_waiting, l.usual_secs, l.protect, l.headroom_mb) = (Some(900), Some(300), Some(65), 1, 3, Some(844), true, 512);
        let word = packed(&l, 7);
        assert_eq!(unpacked(&format!("120 desk sam - - {word} seq:a:1:2:b:3")), Some((l.clone(), 7)));
        assert!(word.len() < 300 && word.chars().all(|c| c.is_ascii_alphanumeric() || "._-:,".contains(c)), "{word}");
        // nothing known, an older pingpong, and nonsense
        let bare = Load { cores: 1, ..Default::default() };
        assert_eq!(unpacked(&packed(&bare, 0)), Some((bare, 0)));
        for bad in ["120 desk sam - - seq:a:1:2:b:3", "load:1,", "load:1,8,x", "load:1,0,1,1,1,1,1,1,1,1,1,1,1,1,1", "load:2,8"] {
            assert_eq!(unpacked(bad), None, "{bad}");
        }
        assert_eq!(unpacked("load:1,8,0,1,1,1,1,1,1,1,1,1,1,1,1,1,a:b,$(x):`y`:1:2:0").unwrap().0.programs, [Program { name: "x".into(), who: "y".into(), mb: 1, cores: 0.02, build: false }]);
    }

    #[test]
    fn the_advice() {
        let advise = |laptop: Load, tower: Load, here: &str, work| {
            let a = advise(&[machine("laptop", here == "laptop", laptop), machine("tower", here == "tower", tower)], work);
            (a.status(), a.words())
        };
        let guarded = Load { protect: true, headroom_mb: 1000, ..load() };
        let small = Load { free_mb: Some(1900), ..guarded.clone() };
        let full = Load { load1: 1.8, load5: 1.9, ..load() };
        let line = Load { building_secs: Some(300), builds_running: 1, builds_waiting: 2, usual_secs: Some(840), ..load() };
        // room here; none here, room there; a protected machine sends heavy work away, not light
        assert_eq!(advise(load(), load(), "laptop", Work::Build).0, 0);
        assert_eq!(advise(full.clone(), load(), "laptop", Work::Build).0, 3);
        assert_eq!(advise(guarded.clone(), load(), "laptop", Work::Tests).0, 3);
        assert_eq!(advise(guarded.clone(), load(), "laptop", Work::Light).0, 0);
        // the protected one is used when the other is busy, from either side, if enough stays free on it
        let (status, words) = advise(guarded.clone(), line.clone(), "laptop", Work::Build);
        assert_eq!((status, words.as_str()), (0, "here: load 0.2 for each core, 3.9 GB free; tower has a build running and 2 waiting"));
        assert_eq!(advise(guarded.clone(), full.clone(), "tower", Work::Tests).0, 3);
        assert_eq!(advise(guarded.clone(), load(), "tower", Work::Build).0, 0);
        // one build with room for a second doesn't make it wait; two do
        let one = Load { free_mb: Some(6000), building_secs: Some(300), builds_running: 1, ..load() };
        assert_eq!(advise(small.clone(), one.clone(), "tower", Work::Build).0, 0);
        assert_eq!(advise(small.clone(), Load { builds_running: 2, ..one }, "tower", Work::Build).0, 4);
        // else wait, and how long: three builds' time less what the first has had
        let (status, words) = advise(small.clone(), line.clone(), "laptop", Work::Tests);
        assert_eq!((status, words.as_str()), (4, "wait (about 37 min): laptop: 1.9 GB of memory free, and it takes 2.0 GB with 1.0 GB left over; tower has a build running and 2 waiting"));
        assert_eq!(advise(line, small.clone(), "laptop", Work::Light).0, 0);
        // cores full with a big job outside the line: it's named, and there's no telling how long
        let job = Load { programs: vec![Program { name: "q3map2".into(), who: "kite".into(), mb: 400, cores: 4.0, build: false }], ..full.clone() };
        let (status, words) = advise(small.clone(), job, "tower", Work::Build);
        assert!(status == 4 && words.starts_with("wait (no telling") && words.contains("with q3map2 (kite) outside the build line"), "{words}");
        assert_eq!(advise(small.clone(), full, "tower", Work::Light).0, 0);
        // memory: the lower of the two counts, each kind of work takes its own, and pressure alone is enough
        let low = |mb| Load { wsl_free_mb: Some(mb), ..load() };
        assert_eq!((advise(small.clone(), low(2400), "tower", Work::Build).0, advise(small.clone(), low(2400), "tower", Work::Tests).0), (4, 0));
        assert_eq!((advise(small.clone(), low(1400), "tower", Work::Tests).0, advise(small.clone(), low(400), "tower", Work::Light).0), (4, 0 + 3));
        // what WSL holds of files read before is there for a build, unless Windows itself is short
        let cached = |mb| Load { free_mb: Some(mb), wsl_free_mb: Some(6800), wsl_cache_mb: Some(2900), ..load() };
        assert_eq!((cached(2000).free(), cached(900).free(), cached(5000).free()), (Some(4900), Some(900), Some(6800)));
        assert_eq!((advise(small.clone(), cached(2000), "tower", Work::Build).0, advise(small.clone(), cached(900), "tower", Work::Build).0), (0, 4));
        assert_eq!(advise(small, Load { pressure: Some(30.0), ..load() }, "tower", Work::Build).0, 4);
    }

    #[test]
    fn a_build_whose_turn_it_is_asks_for_room() {
        let ask = |l| room(&[machine("laptop", true, l), machine("tower", false, Load { free_mb: Some(1), ..load() })], false).1;
        assert_eq!(ask(load()), 0);
        // (the builds in line don't hold it: it's first; nor does the setting: that's only advice)
        assert_eq!(ask(Load { builds_waiting: 3, protect: true, ..load() }), 0);
        assert_eq!((ask(Load { free_mb: Some(900), load1: 9.0, ..load() }), ask(Load { load1: 1.2, ..load() })), (4, 5));
        assert_eq!(room(&[Machine { age: 99, ..machine("laptop", true, Load { free_mb: Some(1), ..load() }) }], false).1, 0);
        // beside one that runs: with twice the memory, cores to spare, and figures that are known
        let second = |l| room(&[machine("laptop", true, l)], true).1;
        assert_eq!((second(Load { free_mb: Some(4600), ..load() }), second(Load { free_mb: Some(4400), ..load() })), (0, 4));
        assert_eq!((second(Load { free_mb: Some(9000), load1: 1.1, ..load() }), second(Load { free_mb: None, ..load() })), (5, 4));
        // a protected machine turns a build away with the figure; full cores alone don't
        let turn = |l| refused(&[machine("laptop", true, l)]);
        assert!(turn(Load { protect: true, headroom_mb: 1000, free_mb: Some(2500), ..load() }).is_some_and(|w| w.contains("2.4 GB of memory free")));
        assert!(turn(Load { protect: true, load1: 3.0, ..load() }).is_none() && turn(Load { free_mb: Some(1), ..load() }).is_none());
        let rows = rows(&[machine("laptop", true, load())]);
        assert!(rows.starts_with("laptop  4 cores") && rows.lines().count() == 1, "{rows}");
    }

    #[test]
    fn a_silent_machine_is_never_advised_nor_its_figures_shown() {
        let old = Machine { age: 200, ..machine("office", false, load()) };
        let none = Machine { load: None, ..machine("studio", false, load()) };
        let here = machine("laptop", true, Load { free_mb: Some(1), ..load() });
        let (text, status) = shown(&[here, old, none], Work::Build, false);
        assert!(status == 4 && text.contains("office  no word for 4 min\n") && text.contains("studio  gives no figures"), "{text}");
        let (json, _) = shown(&[Machine { age: 200, ..machine("office", false, load()) }], Work::Build, true);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(v["machines"][0]["load"].is_null() && v["advice"]["do"] == "wait", "{json}");
        // the window's lines
        let all = read_machines(&format!("here laptop {}\nfar studio\n", packed(&load(), 3)));
        assert!(all.len() == 2 && all[0].here && all[0].age == 3 && all[1].load.is_none() && !all[1].here);
    }

    #[test]
    fn windows_busy_share_is_averaged() {
        assert_eq!(average(None, 5.0, 25, 100), (0.75, 0.75));
        let (one, five) = average(Some((0.0, 0.0)), 60.0, 0, 100);
        assert!((0.6..0.7).contains(&one) && (0.1..0.2).contains(&five), "{one} {five}");
    }
}
