// SPDX-License-Identifier: GPL-2.0-or-later
//! When an order is handed over, and to whom. A small machine freezes when too much runs at once, so
//! Settings can cap how many agents are at work together, on this machine and on one provider's
//! models, and say how much memory stays free. An order that would go over waits as "queued", by
//! priority and then age, until there is a slot.
//!
//! An agent's own machine decides (`decide`), and marks what waits with a `Kind::Got` line, which no
//! version shows and older ones pass over. The queue is read back from the chat, so it survives a restart.

use crate::caps::{Caps, Source};
use crate::chat::{self, Kind, Line, TaskState};
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Priority {
    High,
    Normal,
    Low,
}

const HIGH: &str = "(high) ";
const LOW: &str = "(low) ";

impl Priority {
    pub fn read(word: &str) -> Option<Priority> {
        match word {
            "high" => Some(Priority::High),
            "normal" => Some(Priority::Normal),
            "low" => Some(Priority::Low),
            _ => None,
        }
    }

    /// An order's text with this priority on its front (normal: as it is).
    pub fn text(self, text: &str) -> String {
        match self {
            Priority::High => format!("{HIGH}{text}"),
            Priority::Normal => text.to_string(),
            Priority::Low => format!("{LOW}{text}"),
        }
    }

    /// The priority an order was given (after its "(after ID) ", if it has one).
    pub fn of(text: &str) -> Priority {
        let text = chat::after_of(text).and_then(|_| text.split_once(") ")).map_or(text, |(_, rest)| rest);
        if text.starts_with(HIGH) {
            Priority::High
        } else if text.starts_with(LOW) {
            Priority::Low
        } else {
            Priority::Normal
        }
    }
}

/// An order on its way to an agent of this machine.
#[derive(Clone, Debug)]
pub struct Want {
    pub id: String,
    pub to: String,
    pub provider: Option<String>,
    pub priority: Priority,
    pub time: u64,
}

/// An agent at work, here or on another machine.
#[derive(Clone, Debug)]
pub struct AtWork {
    pub name: String,
    pub provider: Option<String>,
    pub here: bool,
}

/// What this machine has room for. The two limits: 0 is none.
#[derive(Clone, Debug, Default)]
pub struct Room {
    pub working: Vec<AtWork>,
    pub per_machine: u64,
    pub per_provider: u64,
    /// Memory free now (None: this system doesn't say, and nothing waits for it), and what's to stay free.
    pub free_mb: Option<u64>,
    pub headroom_mb: u64,
}

/// Why an order waits.
#[derive(Clone, Debug, PartialEq)]
pub enum Why {
    Memory(u64),
    Machine(u64),
    Provider(String, u64),
}

impl Why {
    pub fn words(&self) -> String {
        let agents = |n: &u64| if *n == 1 { "1 agent".to_string() } else { format!("{n} agents") };
        match self {
            Why::Memory(mb) => format!("{MEMORY}{mb} MB of memory free on its machine"),
            Why::Machine(n) => format!("its machine runs {} at once", agents(n)),
            Why::Provider(p, n) => format!("{} at once on {p}", agents(n)),
        }
    }
}

const MEMORY: &str = "under ";

/// Which orders go now (None) and which wait, and why: the highest priority first, then the oldest.
/// An agent that's at work already takes one more order as ever: it starts nothing new.
pub fn decide(mut wants: Vec<Want>, mut room: Room) -> Vec<(String, Option<Why>)> {
    wants.sort_by_key(|w| (w.priority, w.time)); // (a stable sort: as given, within a second)
    let mut out = Vec::new();
    for w in wants {
        let on = |p: &String| room.working.iter().filter(|a| a.provider.as_ref() == Some(p)).count() as u64;
        let why = if room.working.iter().any(|a| a.name == w.to) {
            None
        } else if room.free_mb.is_some_and(|free| free < room.headroom_mb) {
            Some(Why::Memory(room.headroom_mb))
        } else if room.per_machine > 0 && room.working.iter().filter(|a| a.here).count() as u64 >= room.per_machine {
            Some(Why::Machine(room.per_machine))
        } else {
            // (a provider that isn't known is counted nowhere)
            w.provider.as_ref().filter(|p| room.per_provider > 0 && on(p) >= room.per_provider).map(|p| Why::Provider(p.clone(), room.per_provider))
        };
        if why.is_none() {
            room.working.push(AtWork { name: w.to, provider: w.provider, here: true });
        }
        out.push((w.id, why));
    }
    out
}

/// How long an agent just given an order holds its slot without being seen at work.
const STARTING_SECS: u64 = 30;

/// Agents given an order a moment ago: they hold a slot before they show as working.
#[derive(Default)]
pub struct Starting(HashMap<String, (u64, bool)>);

impl Starting {
    pub fn handed(&mut self, name: &str, now: u64) {
        self.0.insert(name.to_string(), (now, false));
    }

    /// Those still to be counted, given who is seen working: until one is seen to start, and then
    /// for as long as it works.
    pub fn still(&mut self, working: &[String], now: u64) -> Vec<String> {
        self.0.retain(|name, (at, seen)| {
            let works = working.contains(name);
            *seen |= works;
            works || (!*seen && now.saturating_sub(*at) < STARTING_SECS)
        });
        self.0.keys().cloned().collect()
    }
}

// ---- the queue, as the chat has it ----

const MARK: &str = "queued\n";

/// The line that marks an order as queued.
pub fn mark_text(id: &str, why: &Why) -> String {
    format!("{MARK}{id}\n{}", why.words())
}

/// The order a line marks as queued, and why.
pub fn read_mark(l: &Line) -> Option<(&str, &str)> {
    if l.kind != Kind::Got || l.human || l.from != "pingpong" {
        return None;
    }
    l.text.strip_prefix(MARK)?.split_once('\n')
}

/// The orders that wait for a slot, oldest first, each with why.
pub fn queued(lines: &[Line]) -> Vec<(&Line, &str)> {
    let marks: HashMap<&str, &str> = lines.iter().filter_map(read_mark).collect();
    if marks.is_empty() {
        return Vec::new();
    }
    let got: HashSet<&str> = lines.iter().filter(|l| l.kind == Kind::Got).map(|l| l.text.as_str()).collect();
    let waiting: Vec<(&Line, &str)> = lines.iter().filter(|l| l.kind == Kind::Order && !got.contains(l.id.as_str())).filter_map(|l| Some((l, *marks.get(l.id.as_str())?))).collect();
    if waiting.is_empty() {
        return waiting;
    }
    // (one dropped, closed or expired meanwhile isn't handed over any more)
    let tasks: HashMap<String, TaskState> = chat::tasks(lines).into_iter().map(|t| (t.id, t.state)).collect();
    waiting.into_iter().filter(|(l, _)| tasks.get(&l.id).is_none_or(|s| matches!(s, TaskState::Queued(..)))).collect()
}

/// Whether the chat was told already that this order waits for memory.
pub fn told_of_memory(lines: &[Line], id: &str) -> bool {
    lines.iter().filter_map(read_mark).any(|(of, why)| of == id && why.starts_with(MEMORY))
}

/// The queue for `pingpong status`.
pub fn shown(queued: &[(&Line, &str)], now: u64) -> String {
    if queued.is_empty() {
        return String::new();
    }
    let mut list: Vec<_> = queued.iter().map(|(l, why)| (Priority::of(&l.text), l, why)).collect();
    list.sort_by_key(|(p, l, _)| (*p, l.time));
    let mut out = format!("queued ({}):\n", list.len());
    for (_, l, why) in list {
        out += &format!("  {}  {} from {}, {} ago: {why}  \"{}\"\n", l.id, l.to, l.from, chat::age(now.saturating_sub(l.time)), chat::task_gist(&l.text, 60));
    }
    out
}

// ---- pingpong order any --needs ... ----

/// What an order may need of an agent: the yes-or-no ones of its `Caps`.
const NEEDS: [&str; 7] = ["edits", "runs", "network", "images", "tools", "streaming", "midjob"];

pub fn read_needs(words: &str) -> Result<Vec<String>, String> {
    let needs: Vec<String> = words.split(',').map(|w| w.trim().to_lowercase()).filter(|w| !w.is_empty()).collect();
    match needs.iter().find(|n| !NEEDS.contains(&n.as_str())) {
        _ if needs.is_empty() => Err(format!("--needs what? One or more of {}, a comma between", NEEDS.join(", "))),
        Some(n) => Err(format!("--needs knows no \"{n}\": there are {}", NEEDS.join(", "))),
        None => Ok(needs),
    }
}

/// An agent that could be picked.
pub struct Candidate {
    pub name: String,
    pub caps: Caps,
    pub working: bool,
    /// How many open tasks it has.
    pub open: usize,
}

/// The least busy agent that's known (or says) to do all of `needs`; one of which that's unknown isn't picked.
pub fn pick<'a>(all: &'a [Candidate], needs: &[String]) -> Option<&'a str> {
    let meets = |c: &Candidate| {
        let can: Vec<&str> = c.caps.each().into_iter().filter(|(_, value, from)| value.as_deref() == Some("yes") && matches!(from, Source::Known | Source::Declared)).map(|(key, ..)| key).collect();
        needs.iter().all(|n| can.contains(&n.as_str()))
    };
    all.iter().filter(|c| meets(c)).min_by_key(|c| (c.working, c.open, c.name.as_str())).map(|c| c.name.as_str())
}

// ---- free memory ----

/// WSL's free memory as last read, and when (Windows only, where the agents run in WSL).
static IN_WSL: Mutex<Option<(u64, Instant)>> = Mutex::new(None);

/// How long that reading counts: past it WSL has stopped answering, and only Windows' is known.
const READING_KEPT: Duration = Duration::from_secs(60);

/// Reads WSL's free memory for `free_mb`. It can take seconds, so not on the window's own thread.
pub fn look_in_wsl() {
    let mut c = chat::wsl();
    c.args(["--exec", "cat", "/proc/meminfo"]);
    if let Some(mb) = chat::run(c).ok().and_then(|text| read_meminfo(&text)) {
        *IN_WSL.lock().unwrap_or_else(|e| e.into_inner()) = Some((mb, Instant::now()));
    }
}

/// Memory the agents here could still be given, in MB; None where the system doesn't say. WSL has a
/// cap of its own and takes what it uses from Windows: the lower of the two is what's left.
pub fn free_mb() -> Option<u64> {
    let wsl = *IN_WSL.lock().unwrap_or_else(|e| e.into_inner());
    lower(system_free_mb(), wsl.map(|(mb, at)| (mb, at.elapsed())))
}

fn lower(system: Option<u64>, wsl: Option<(u64, Duration)>) -> Option<u64> {
    let wsl = wsl.filter(|(_, age)| *age < READING_KEPT).map(|(mb, _)| mb);
    system.into_iter().chain(wsl).min()
}

#[cfg(not(windows))]
fn system_free_mb() -> Option<u64> {
    read_meminfo(&std::fs::read_to_string("/proc/meminfo").ok()?)
}

#[cfg(windows)]
fn system_free_mb() -> Option<u64> {
    #[repr(C)]
    #[derive(Default)]
    struct MemoryStatus {
        length: u32,
        load: u32,
        total: u64,
        available: u64,
        rest: [u64; 5],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(status: *mut MemoryStatus) -> i32;
    }
    let mut status = MemoryStatus { length: std::mem::size_of::<MemoryStatus>() as u32, ..Default::default() };
    // SAFETY: the structure is laid out as MEMORYSTATUSEX, and says its own size
    (unsafe { GlobalMemoryStatusEx(&mut status) } != 0).then_some(status.available >> 20)
}

fn read_meminfo(text: &str) -> Option<u64> {
    text.lines().find_map(|l| l.strip_prefix("MemAvailable:")?.split_whitespace().next()?.parse::<u64>().ok()).map(|kb| kb >> 10)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caps::Field;

    fn want(id: &str, to: &str, priority: Priority, time: u64) -> Want {
        Want { id: id.into(), to: to.into(), provider: Some("anthropic".into()), priority, time }
    }

    fn at_work(name: &str, here: bool) -> AtWork {
        AtWork { name: name.into(), provider: Some("anthropic".into()), here }
    }

    fn goes(out: &[(String, Option<Why>)]) -> Vec<&str> {
        out.iter().filter(|(_, why)| why.is_none()).map(|(id, _)| id.as_str()).collect()
    }

    #[test]
    fn without_limits_every_order_goes() {
        let wants = vec![want("1", "ann", Priority::Normal, 1), want("2", "ben", Priority::Low, 2)];
        assert_eq!(goes(&decide(wants, Room { free_mb: Some(10), ..Room::default() })), ["1", "2"]);
    }

    #[test]
    fn three_orders_to_a_machine_limited_to_one_run_one_after_another() {
        let (mut starting, mut left) = (Starting::default(), vec![want("1", "ann", Priority::Normal, 1), want("2", "ben", Priority::Normal, 2), want("3", "cat", Priority::Normal, 3)]);
        // (one step: who is seen working, at what time; what's handed over)
        let mut step = |working: &[&str], now: u64| {
            let seen: Vec<String> = working.iter().map(|w| w.to_string()).collect();
            let mut names = seen.clone();
            names.extend(starting.still(&seen, now).into_iter().filter(|n| !seen.contains(n)));
            let out = decide(left.clone(), Room { working: names.iter().map(|n| at_work(n, true)).collect(), per_machine: 1, ..Room::default() });
            let gone: Vec<String> = goes(&out).iter().map(|s| s.to_string()).collect();
            for w in left.iter().filter(|w| gone.contains(&w.id)) {
                starting.handed(&w.to, now);
            }
            left.retain(|w| !gone.contains(&w.id));
            gone
        };
        assert_eq!(step(&[], 100), ["1"]);
        assert!(step(&[], 101).is_empty(), "ann has it, and isn't seen at work yet");
        assert!(step(&["ann"], 105).is_empty());
        assert_eq!(step(&[], 160), ["2"], "ann is done");
        // ben never shows as working (over between two looks): its slot is free again after a while
        assert!(step(&[], 160 + STARTING_SECS - 1).is_empty());
        assert_eq!(step(&[], 160 + STARTING_SECS), ["3"]);
    }

    #[test]
    fn priority_goes_before_age() {
        let wants = vec![want("old", "ann", Priority::Normal, 1), want("low", "ben", Priority::Low, 0), want("high", "cat", Priority::High, 9)];
        let out = decide(wants, Room { per_machine: 1, ..Room::default() });
        assert_eq!(out.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>(), ["high", "old", "low"]);
        assert_eq!(goes(&out), ["high"]);
        assert_eq!(out[1].1, Some(Why::Machine(1)));
    }

    #[test]
    fn an_agent_at_work_takes_one_more() {
        let room = Room { working: vec![at_work("ann", true)], per_machine: 1, free_mb: Some(10), headroom_mb: 500, ..Room::default() };
        assert_eq!(goes(&decide(vec![want("1", "ann", Priority::Normal, 1)], room)), ["1"]);
    }

    #[test]
    fn a_provider_is_counted_on_every_machine_and_an_unknown_one_nowhere() {
        let room = Room { working: vec![at_work("far", false)], per_provider: 1, per_machine: 2, ..Room::default() };
        let mut local = want("2", "ben", Priority::Normal, 2);
        local.provider = None;
        let out = decide(vec![want("1", "ann", Priority::Normal, 1), local], room);
        assert_eq!(out[0].1, Some(Why::Provider("anthropic".into(), 1)));
        assert_eq!(goes(&out), ["2"]);
    }

    #[test]
    fn a_machine_low_on_memory_holds_an_order_and_says_why() {
        let one = || vec![want("1", "ann", Priority::High, 1)];
        let room = |free_mb| Room { free_mb, headroom_mb: 500, ..Room::default() };
        let why = decide(one(), room(Some(499))).remove(0).1.expect("it waits");
        assert_eq!(why.words(), "under 500 MB of memory free on its machine");
        assert_eq!(goes(&decide(one(), room(Some(500)))), ["1"]);
        assert_eq!(goes(&decide(one(), room(None))), ["1"], "a system that doesn't say holds nothing");
        assert_eq!(read_meminfo("MemTotal:  8000000 kB\nMemFree: 1 kB\nMemAvailable:  512000 kB\n"), Some(500));
        assert_eq!(read_meminfo("MemTotal: 1 kB\n"), None);
        if cfg!(any(target_os = "linux", windows)) {
            assert!(free_mb().is_some_and(|mb| mb > 0));
        }
    }

    #[test]
    fn the_lower_of_windows_and_wsls_memory_counts() {
        let now = Duration::ZERO;
        assert_eq!(lower(Some(6000), Some((300, now))), Some(300), "WSL is at its cap");
        assert_eq!(lower(Some(300), Some((6000, now))), Some(300), "Windows is short");
        assert_eq!(lower(Some(6000), Some((300, READING_KEPT))), Some(6000), "an old reading says nothing");
        assert_eq!(lower(Some(6000), None), Some(6000));
        assert_eq!(lower(None, None), None);
    }

    /// Needs Windows with WSL: cargo test --target x86_64-pc-windows-gnullvm --lib in_wsl -- --ignored
    #[test]
    #[ignore]
    fn the_memory_in_wsl_is_read() {
        look_in_wsl();
        let (mb, _) = IN_WSL.lock().unwrap().expect("WSL answers");
        println!("WSL {mb} MB, the system {:?} MB, counted {:?} MB", system_free_mb(), free_mb());
        assert!(mb > 0 && free_mb().is_some_and(|free| free <= mb));
    }

    #[test]
    fn a_priority_is_read_from_an_orders_text() {
        for (word, p) in [("high", Priority::High), ("normal", Priority::Normal), ("low", Priority::Low)] {
            assert_eq!(Priority::read(word), Some(p));
            assert_eq!(Priority::of(&p.text("build it")), p);
            assert_eq!(Priority::of(&chat::after_text("desk-18ee235d490f54cc-77", &p.text("build it"))), p);
        }
        assert_eq!(Priority::read("urgent"), None);
    }

    #[test]
    fn a_queued_order_is_a_task_that_waits_until_its_handed_over_or_dropped() {
        let mut chat = chat::Chat::load(None);
        let mut say = |from: &str, human: bool, kind: Kind, to: &str, text: &str| {
            let l = chat.line("desk", from, human, kind, to, text);
            chat.add(l.clone());
            (l, chat.lines.clone())
        };
        let (a, _) = say("you@desk", true, Kind::Order, "ann", "(high) build it");
        let (b, _) = say("you@desk", true, Kind::Order, "ben", "test it");
        say("pingpong", false, Kind::Got, "", &mark_text(&a.id, &Why::Machine(1)));
        let (_, lines) = say("pingpong", false, Kind::Got, "", &mark_text(&b.id, &Why::Memory(500)));
        let state = |lines: &[Line], id: &str| chat::tasks(lines).into_iter().find(|t| t.id == id).map(|t| t.state);
        assert_eq!(state(&lines, &a.id), Some(TaskState::Queued("its machine runs 1 agent at once".into())));
        assert_eq!(queued(&lines).iter().map(|(l, _)| l.id.as_str()).collect::<Vec<_>>(), [a.id.as_str(), b.id.as_str()]);
        assert!(told_of_memory(&lines, &b.id) && !told_of_memory(&lines, &a.id));
        assert!(shown(&queued(&lines), chat::now()).starts_with("queued (2):\n"));
        // waiting its turn isn't being stuck, however long
        let task = chat::tasks(&lines).into_iter().find(|t| t.id == a.id).unwrap();
        assert_eq!(chat::stuck_reason(&task, task.time, task.time + 100_000, false, 600), None);
        // an agent can't mark one
        let (_, lines) = say("ann", false, Kind::Got, "", &mark_text(&b.id, &Why::Machine(9)));
        assert_eq!(state(&lines, &b.id), Some(TaskState::Queued(Why::Memory(500).words())));
        // handed over; and the other taken back
        let (_, lines) = say("pingpong", false, Kind::Got, "ann", &a.id);
        assert_eq!(state(&lines, &a.id), Some(TaskState::Taken));
        let (_, lines) = say("you@desk", true, Kind::Done, "ben", &chat::drop_text(&b.id, ""));
        assert!(queued(&lines).is_empty());
    }

    #[test]
    fn any_goes_to_the_least_busy_agent_known_to_do_it() {
        let one = |name: &str, images: Field<bool>, working: bool, open: usize| Candidate { name: name.into(), caps: Caps { edits: Field::known(true), images, ..Caps::default() }, working, open };
        let all = [
            one("busy", Field::known(true), true, 0),
            one("loaded", Field::known(true), false, 3),
            one("free", Field::new(true, Source::Declared), false, 1),
            one("unknown", Field::default(), false, 0),
            one("blind", Field::known(false), false, 0),
        ];
        let needs = |w: &str| read_needs(w).unwrap();
        assert_eq!(pick(&all, &needs("edits,images")), Some("free"));
        assert_eq!(pick(&all, &needs("edits")), Some("blind"), "as idle as unknown: by name");
        assert_eq!(pick(&all, &needs("runs")), None, "never one of which it isn't known");
        assert!(read_needs("").is_err() && read_needs("edits,wings").unwrap_err().contains("wings"));
    }
}
