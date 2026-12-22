// SPDX-License-Identifier: GPL-2.0-or-later
//! How the work went (`pingpong stats`, the window's Stats tab, the phone's /stats): for a period, how
//! tasks ended, how long they took, what was done again, what waited, and what needed the person. All of
//! it is worked out from the chat's lines when asked; nothing is kept.
use crate::chat::{self, Kind, Line, TaskState};
use crate::cost::Sum;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The period when none is given: 7 days.
pub const PERIOD: u64 = 7 * 86400;
/// An order repeats an earlier one from this many words on ("go on" twice is no repeat)...
const REPEAT_WORDS: usize = 4;
/// ...given at least so long before (one order to several agents at once is no repeat either).
const REPEAT_SECS: u64 = 60;

/// What the rows are.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum By {
    #[default]
    Agent,
    Kind,
    Provider,
}

impl By {
    pub const ALL: [(By, &'static str); 3] = [(By::Agent, "agent"), (By::Kind, "kind"), (By::Provider, "provider")];

    pub fn read(word: &str) -> Option<By> {
        By::ALL.iter().find(|(_, w)| *w == word).map(|(b, _)| *b)
    }

    pub fn word(self) -> &'static str {
        By::ALL.iter().find(|(b, _)| *b == self).map(|(_, w)| *w).unwrap_or_default()
    }
}

/// One agent's (or kind's, or provider's) figures. Tasks are those given in the period; the rest is what
/// happened in it. Lists are seconds, one for each time it happened.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub name: String,
    pub given: usize,
    pub done: usize,
    pub failed: usize,
    pub expired: usize,
    /// Dropped by whoever gave them, or dismissed.
    pub taken_back: usize,
    pub open: usize,
    /// Runs of a `--turns` program that gave no answer, and those stopped at their time limit.
    pub runs_failed: usize,
    pub runs_late: usize,
    /// From given (or from when it no longer waited for another task) to when it reached its agent.
    pub pickup: Vec<u64>,
    /// From there to done.
    pub work: Vec<u64>,
    pub sent_back: usize,
    pub again: usize,
    /// Waits for another task (`--after`).
    pub after: Vec<u64>,
    /// Waits for a slot (see schedule).
    pub queued: Vec<u64>,
    /// Tasks that were blocked, and for how long.
    pub blocked: Vec<u64>,
    pub questions: usize,
    /// Commands that waited for a yes: as root, or a destructive step.
    pub approvals: usize,
    /// How long the person took to answer either.
    pub answered: Vec<u64>,
    pub unanswered: usize,
    /// Tasks the person dismissed.
    pub dismissed: usize,
    /// None: not known, or it answered nothing.
    pub cost: Option<Sum>,
}

impl Row {
    fn add(&mut self, o: &Row) {
        for (mine, more) in [
            (&mut self.given, o.given),
            (&mut self.done, o.done),
            (&mut self.failed, o.failed),
            (&mut self.expired, o.expired),
            (&mut self.taken_back, o.taken_back),
            (&mut self.open, o.open),
            (&mut self.runs_failed, o.runs_failed),
            (&mut self.runs_late, o.runs_late),
            (&mut self.sent_back, o.sent_back),
            (&mut self.again, o.again),
            (&mut self.questions, o.questions),
            (&mut self.approvals, o.approvals),
            (&mut self.unanswered, o.unanswered),
            (&mut self.dismissed, o.dismissed),
        ] {
            *mine += more;
        }
        for (mine, more) in [(&mut self.pickup, &o.pickup), (&mut self.work, &o.work), (&mut self.after, &o.after), (&mut self.queued, &o.queued), (&mut self.blocked, &o.blocked), (&mut self.answered, &o.answered)] {
            mine.extend(more);
        }
        if let Some(cost) = &o.cost {
            self.cost.get_or_insert_default().merge(cost);
        }
    }
}

/// What each agent of this machine cost, by its name, or why that can't be told.
pub type Cost = Result<HashMap<String, Sum>, String>;

/// How long what was read stays good, and how long a period nobody asks for any more is kept.
const COST_FRESH: Duration = Duration::from_secs(60);
const COST_KEPT: Duration = Duration::from_secs(600);

/// What the agents cost, read on a thread of its own (it reads files, for seconds the first time) and
/// kept for each period asked for.
#[derive(Clone, Default)]
pub struct Costs(Arc<Mutex<Read>>);

#[derive(Default)]
struct Read {
    kept: HashMap<u64, (Instant, Cost)>,
    reading: bool,
    /// How many times it was read: when it changes, there is something new.
    times: u64,
}

impl Costs {
    /// What's known for the last `since` seconds (None: nothing yet), and how many times it was read.
    /// When that's old or nothing, it's read again meanwhile, and `done` is called after.
    pub fn of(&self, since: u64, done: impl FnOnce() + Send + 'static) -> (Option<Cost>, u64) {
        self.read_by(since, crate::cost::by_agent, done)
    }

    fn read_by(&self, since: u64, read: impl FnOnce(u64) -> Cost + Send + 'static, done: impl FnOnce() + Send + 'static) -> (Option<Cost>, u64) {
        let Ok(mut r) = self.0.lock() else { return (None, 0) };
        let known = r.kept.get(&since);
        let old = known.is_none_or(|(at, _)| at.elapsed() >= COST_FRESH);
        let out = (known.map(|(_, c)| c.clone()), r.times);
        if old && !r.reading {
            r.reading = true;
            let me = self.clone();
            std::thread::spawn(move || {
                // (a panic in there must not leave it "reading" for ever)
                let cost = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| read(since))).unwrap_or_else(|_| Err("reading it failed".into()));
                if let Ok(mut r) = me.0.lock() {
                    r.kept.retain(|_, (at, _)| at.elapsed() < COST_KEPT);
                    r.kept.insert(since, (Instant::now(), cost));
                    r.times += 1;
                    r.reading = false;
                }
                done();
            });
        }
        out
    }
}

/// The figures for a period: a row each, the busiest first, and all of them together.
#[derive(Clone, Debug, PartialEq)]
pub struct Stats {
    pub since: u64,
    pub by: By,
    pub rows: Vec<Row>,
    pub all: Row,
    /// What to know about the cost column, or why there's none.
    pub note: String,
}

/// The middle one, and the longest.
fn middle(times: &[u64]) -> Option<(u64, u64)> {
    let mut t = times.to_vec();
    t.sort_unstable();
    Some((t[t.len().checked_sub(1)? / 2], *t.last()?))
}

/// The figures of the last `since` seconds. `cost`: what the agents here cost in it; None: not read yet.
pub fn of(lines: &[Line], since: u64, by: By, now: u64, cost: Option<Cost>) -> Stats {
    let from = now.saturating_sub(since);
    let renames = chat::renames(lines);
    let tasks = chat::tasks(lines);
    let at: HashMap<&str, usize> = tasks.iter().enumerate().map(|(i, t)| (t.id.as_str(), i)).collect();
    let mut rows: HashMap<String, Row> = HashMap::new();

    // what the lines say of each task (when it reached its agent, how long it was blocked), and the rest
    let mut taken: HashMap<&str, u64> = HashMap::new();
    let mut held: HashMap<&str, u64> = HashMap::new();
    let mut stuck: HashMap<&str, u64> = HashMap::new();
    let mut blocked: HashMap<&str, u64> = HashMap::new();
    let mut readies: HashMap<&str, String> = HashMap::new();
    let mut asks: Vec<(&Line, String)> = Vec::new();
    let mut answers: HashMap<String, &Line> = HashMap::new();
    let mut jobs: HashSet<String> = HashSet::new();
    for l in lines {
        let who = chat::now_named(&renames, &l.from, l.time);
        let fresh = l.time >= from;
        if matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask) {
            stuck.retain(|id, since| {
                let theirs = tasks[at[*id]].agent == who;
                if theirs {
                    *blocked.entry(id).or_default() += l.time.saturating_sub(*since);
                }
                !theirs
            });
        }
        match l.kind {
            Kind::Got if at.contains_key(l.text.as_str()) => {
                taken.entry(l.text.as_str()).or_insert(l.time);
            }
            Kind::Got => {
                if let Some((id, _)) = crate::schedule::read_mark(l) {
                    held.entry(id).or_insert(l.time);
                }
            }
            Kind::Read => {
                for id in l.text.split_whitespace().filter(|id| at.get(id).is_some_and(|i| tasks[*i].agent == who)) {
                    taken.entry(id).or_insert(l.time);
                }
            }
            Kind::Blocked => {
                let id = l.text.split('\n').next().unwrap_or("");
                if at.get(id).is_some_and(|i| tasks[*i].agent == who) {
                    stuck.entry(id).or_insert(l.time);
                }
            }
            Kind::Say if fresh && !l.human && l.text.starts_with("(no answer: ") => rows.entry(who).or_default().runs_failed += 1,
            Kind::Say if fresh && !l.human && l.text.starts_with("(the run was stopped: it passed its time limit") => rows.entry(who).or_default().runs_late += 1,
            Kind::Queue => match chat::read_queue(&l.text) {
                Some(chat::QueueLine::Ready { .. }) => {
                    readies.insert(l.id.as_str(), who);
                }
                Some(chat::QueueLine::Back { ready, .. }) if fresh => {
                    if let Some(agent) = readies.get(ready.as_str()) {
                        rows.entry(agent.clone()).or_default().sent_back += 1;
                    }
                }
                _ => {}
            },
            Kind::Ask if fresh => asks.push((l, who)),
            Kind::Answer => {
                if let Some((id, _)) = chat::read_answer(&l.text) {
                    answers.entry(id).or_insert(l);
                }
            }
            Kind::Every => jobs.extend(chat::read_every(&l.text).map(|(_, what)| same_words(&what))),
            Kind::Done if fresh && l.human && chat::taken_back(&l.text) == Some("dismissed") => {
                if let Some(i) = l.text.split('\n').next().and_then(|id| at.get(id)) {
                    rows.entry(tasks[*i].agent.clone()).or_default().dismissed += 1;
                }
            }
            _ => {}
        }
    }

    let open_asks: HashSet<&str> = chat::open_asks(lines).iter().map(|l| l.id.as_str()).collect();
    for (ask, who) in asks {
        let row = rows.entry(who).or_default();
        if ask.to == "you" { row.questions += 1 } else { row.approvals += 1 }
        match answers.get(&ask.id) {
            // (one that nobody answered in time is refused by pingpong itself)
            Some(a) if a.from != "pingpong" => row.answered.push(a.time.saturating_sub(ask.time)),
            None if open_asks.contains(ask.id.as_str()) => {}
            _ => row.unanswered += 1,
        }
    }

    let mut said: HashMap<String, u64> = HashMap::new();
    for t in &tasks {
        let words = same_words(&t.text);
        let first = *said.entry(words.clone()).or_insert(t.time);
        if t.time < from {
            continue;
        }
        let row = rows.entry(t.agent.clone()).or_default();
        row.given += 1;
        if t.time >= first + REPEAT_SECS && words.split(' ').count() >= REPEAT_WORDS && !jobs.contains(&words) {
            row.again += 1;
        }
        let closed = match &t.state {
            TaskState::Done(_, at) | TaskState::Failed(_, at) => Some(*at),
            _ => None,
        };
        // (its clock starts when the task it waited for was done)
        let mut start = t.time;
        if let Some(on) = chat::after_of(&t.text) {
            let released = at.get(on).and_then(|i| if let TaskState::Done(_, at) = &tasks[*i].state { Some(*at) } else { None });
            start = released.or(closed).unwrap_or(now).max(t.time);
            row.after.push(start - t.time);
        }
        let reached = taken.get(t.id.as_str()).map(|at| (*at).max(start));
        // (held back for a slot: that wait is counted apart, and isn't time to reach it)
        let slot = held.get(t.id.as_str()).map(|since| reached.or(closed).unwrap_or(now).saturating_sub(*since));
        row.queued.extend(slot);
        row.pickup.extend(reached.map(|at| (at - start).saturating_sub(slot.unwrap_or(0))));
        match &t.state {
            _ if t.expired() => row.expired += 1,
            TaskState::Done(s, _) if s.starts_with("dropped: ") || s.starts_with("dismissed: ") => row.taken_back += 1,
            TaskState::Done(_, at) => {
                row.done += 1;
                row.work.push(at.saturating_sub(reached.unwrap_or(start)));
            }
            TaskState::Failed(..) => row.failed += 1,
            _ => row.open += 1,
        }
        let still = stuck.get(t.id.as_str()).map(|since| closed.unwrap_or(now).saturating_sub(*since));
        let before = blocked.get(t.id.as_str());
        if still.is_some() || before.is_some() {
            row.blocked.push(still.unwrap_or(0) + before.unwrap_or(&0));
        }
    }

    let note = match cost {
        None => "What it cost is still being read: look again in a moment.".into(),
        Some(Err(why)) => format!("What it cost isn't known: {why}"),
        Some(Ok(cost)) if cost.is_empty() => String::new(),
        Some(Ok(cost)) => {
            for (agent, sum) in cost {
                rows.entry(agent).or_default().cost = Some(sum);
            }
            "Cost: this machine's agents only. ~ is estimated, sub: covered by a subscription, ?: not known.".into()
        }
    };

    let mut all = Row { name: "all".into(), ..Row::default() };
    let mut grouped: HashMap<String, Row> = HashMap::new();
    for (agent, row) in rows {
        all.add(&row);
        let word = |f: crate::caps::Field<String>| f.value.unwrap_or_else(|| "unknown".into());
        let name = match by {
            By::Agent => agent,
            By::Kind => word(crate::caps::of(lines, &agent).kind),
            By::Provider => word(crate::caps::of(lines, &agent).provider),
        };
        grouped.entry(name).or_default().add(&row);
    }
    let mut rows: Vec<Row> = grouped.into_iter().map(|(name, row)| Row { name, ..row }).collect();
    rows.sort_by(|a, b| b.given.cmp(&a.given).then(a.name.cmp(&b.name)));
    Stats { since, by, rows, all, note }
}

/// An order's words, to tell whether it was given before: without the task it waits for.
fn same_words(text: &str) -> String {
    let text = chat::after_of(text).and_then(|_| text.split_once(')')).map_or(text, |(_, rest)| rest);
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// One table: what it's about, its columns, and a row for each name.
pub struct Table {
    pub title: &'static str,
    pub columns: Vec<&'static str>,
    pub rows: Vec<Vec<String>>,
}

impl Stats {
    /// "last 7 days, by agent".
    pub fn head(&self) -> String {
        let span = match self.since {
            s if s % 86400 == 0 && s > 86400 => format!("{} days", s / 86400),
            s if s % 3600 == 0 => format!("{} h", s / 3600),
            s => chat::age(s),
        };
        format!("last {span}, by {}", self.by.word())
    }

    /// The figures as tables: the same in a terminal, in the window and on the phone.
    pub fn tables(&self) -> Vec<Table> {
        let n = |n: usize| if n == 0 { "-".to_string() } else { n.to_string() };
        let mid = |t: &[u64]| middle(t).map_or("-".to_string(), |(m, _)| chat::age(m));
        let most = |t: &[u64]| middle(t).map_or("-".to_string(), |(_, s)| chat::age(s));
        let sum = |t: &[u64]| if t.is_empty() { "-".to_string() } else { format!("{} ({})", t.len(), chat::age(t.iter().sum())) };
        let table = |title, columns: &[&'static str], cells: &dyn Fn(&Row) -> Vec<String>| Table {
            title,
            columns: std::iter::once(self.by.word()).chain(columns.iter().copied()).collect(),
            rows: self.rows.iter().chain((self.rows.len() > 1).then_some(&self.all)).map(|r| std::iter::once(r.name.clone()).chain(cells(r)).collect()).collect(),
        };
        let mut out = vec![
            table("Tasks given", &["given", "done", "failed", "expired", "taken back", "open", "runs failed", "runs timed out"], &|r| {
                [r.given, r.done, r.failed, r.expired, r.taken_back, r.open, r.runs_failed, r.runs_late].map(n).to_vec()
            }),
            table("How long they took", &["to reach it: middle", "longest", "to done: middle", "longest"], &|r| vec![mid(&r.pickup), most(&r.pickup), mid(&r.work), most(&r.work)]),
            table("Done again, and waiting", &["sent back", "ordered again", "waited for a task", "waited for a slot", "blocked"], &|r| vec![n(r.sent_back), n(r.again), sum(&r.after), sum(&r.queued), sum(&r.blocked)]),
            table("What needed you", &["questions", "approvals", "answered in: middle", "longest", "not answered", "dismissed"], &|r| {
                vec![n(r.questions), n(r.approvals), mid(&r.answered), most(&r.answered), n(r.unanswered), n(r.dismissed)]
            }),
        ];
        if self.all.cost.is_some() {
            out[0].columns.push("cost");
            for (cells, r) in out[0].rows.iter_mut().zip(self.rows.iter().chain([&self.all])) {
                cells.push(r.cost.as_ref().map_or("-".into(), Sum::short));
            }
        }
        out
    }

    pub fn shown(&self) -> String {
        if self.rows.is_empty() {
            return format!("{}: no tasks\n", self.head());
        }
        let mut out = format!("{}\n", self.head());
        for t in self.tables() {
            let width = |c: usize| t.rows.iter().map(|r| r[c].chars().count()).chain([t.columns[c].chars().count()]).max().unwrap_or(0);
            let widths: Vec<usize> = (0..t.columns.len()).map(width).collect();
            let line = |cells: Vec<&str>| cells.iter().zip(&widths).map(|(c, w)| format!("{c:<w$}")).collect::<Vec<_>>().join("  ").trim_end().to_string();
            out += &format!("\n{}\n  {}\n", t.title, line(t.columns.clone()));
            for r in &t.rows {
                out += &format!("  {}\n", line(r.iter().map(String::as_str).collect()));
            }
        }
        if !self.note.is_empty() {
            out += &format!("\n{}\n", self.note);
        }
        out
    }

    pub fn json(&self) -> String {
        let times = |t: &[u64]| middle(t).map_or(json!({ "count": 0 }), |(m, s)| json!({ "count": t.len(), "middle": m, "longest": s, "total": t.iter().sum::<u64>() }));
        let row = |r: &Row| -> Value {
            json!({
                "name": r.name, "given": r.given, "done": r.done, "failed": r.failed, "expired": r.expired, "taken_back": r.taken_back, "open": r.open,
                "runs_failed": r.runs_failed, "runs_timed_out": r.runs_late, "reached": times(&r.pickup), "work": times(&r.work),
                "sent_back": r.sent_back, "ordered_again": r.again, "waited_for_task": times(&r.after), "waited_for_slot": times(&r.queued), "blocked": times(&r.blocked),
                "questions": r.questions, "approvals": r.approvals, "answered": times(&r.answered), "unanswered": r.unanswered, "dismissed": r.dismissed,
                "cost": r.cost.as_ref().map(Sum::json),
            })
        };
        json!({ "since": self.since, "by": self.by.word(), "rows": self.rows.iter().map(row).collect::<Vec<_>>(), "all": row(&self.all), "note": self.note }).to_string() + "\n"
    }

    /// The phone's page: the same tables, and links to other periods and rows. It only reads.
    pub fn page(&self) -> String {
        let esc = |s: &str| s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let link = |on: bool, since: u64, by: By, text: &str| if on { format!("<b>{text}</b> ") } else { format!("<a href=\"stats?since={since}s&amp;by={}\">{text}</a> ", by.word()) };
        let periods: String = PERIODS.iter().map(|(s, text)| link(*s == self.since, *s, self.by, text)).collect();
        let bys: String = By::ALL.iter().map(|(b, text)| link(*b == self.by, self.since, *b, text)).collect();
        let mut tables = String::new();
        for t in self.tables() {
            let cells = |tag: &str, r: Vec<&str>| r.iter().map(|c| format!("<{tag}>{}</{tag}>", esc(c))).collect::<String>();
            let rows: String = t.rows.iter().map(|r| format!("<tr>{}</tr>", cells("td", r.iter().map(String::as_str).collect()))).collect();
            tables += &format!("<h2>{}</h2><div><table><tr>{}</tr>{rows}</table></div>", t.title, cells("th", t.columns.clone()));
        }
        if self.rows.is_empty() {
            tables = "<p>No tasks.</p>".into();
        }
        tables += &format!("<p>{}</p>", esc(&self.note));
        format!(
            "<!DOCTYPE html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width,initial-scale=1\"><title>Stats</title><style>\
             :root{{color-scheme:light dark}}body{{font:16px system-ui,sans-serif;margin:1em}}h2{{font-size:1.05em;margin:1.2em 0 .3em}}div{{overflow-x:auto}}\
             table{{border-collapse:collapse;white-space:nowrap}}th,td{{text-align:left;padding:.35em .8em .35em 0;border-bottom:1px solid #8884}}a,b{{display:inline-block;padding:.5em .6em .5em 0}}\
             </style></head><body><a href=\"./\">Back</a><h1>Stats</h1><p>{periods}<br>{bys}</p>{tables}</body></html>"
        )
    }
}

/// The periods to choose from in the window and on the phone.
pub const PERIODS: [(u64, &str); 3] = [(86400, "1 day"), (PERIOD, "7 days"), (30 * 86400, "30 days")];

/// `--since` and `--by` as given (empty: not given).
pub fn asked(since: &str, by: &str) -> Result<(u64, By), String> {
    let since = if since.is_empty() { PERIOD } else { chat::parse_span(since).filter(|s| *s > 0).ok_or_else(|| format!("--since takes a span like 7d, 12h or 30m, not '{since}'"))? };
    let by = if by.is_empty() { By::Agent } else { By::read(by).ok_or_else(|| format!("--by takes agent, kind or provider, not '{by}'"))? };
    Ok((since, by))
}

/// `pingpong stats [--since 7d] [--by agent|kind|provider] [--json]`
pub fn client(words: &[String], json: bool) -> Result<String, String> {
    let (mut since, mut by, mut json) = ("", "", json);
    let mut it = words.iter();
    while let Some(w) = it.next() {
        match w.as_str() {
            "--since" => since = it.next().ok_or("--since takes a span like 7d, 12h or 30m")?,
            "--by" => by = it.next().ok_or("--by takes agent, kind or provider")?,
            "--json" => json = true,
            _ => return Err("pingpong stats [--since 7d] [--by agent|kind|provider] [--json]".into()),
        }
    }
    asked(since, by)?;
    // (the first time, what it cost takes a while to read: waited for, but not for ever)
    let end = Instant::now() + Duration::from_secs(20);
    while crate::control::call("stats", "cost", format!("{since}\n{by}").as_bytes())?.trim() == "reading" && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(300));
    }
    crate::control::call("stats", if json { "json" } else { "" }, format!("{since}\n{by}").as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    const START: u64 = 1_000_000;

    #[derive(Default)]
    struct Log(Vec<Line>);

    impl Log {
        /// A line `at` seconds after the start; gives its id.
        fn put(&mut self, at: u64, from: &str, kind: Kind, to: &str, text: &str) -> String {
            let id = format!("desk-18ee235d490f54cc-{}", self.0.len());
            self.0.push(Line { id: id.clone(), time: START + at, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() });
            id
        }

        fn row(&self, now: u64, name: &str) -> Row {
            of(&self.0, 10_000, By::Agent, START + now, Some(Ok(HashMap::new()))).rows.into_iter().find(|r| r.name == name).unwrap_or_default()
        }
    }

    fn log() -> Log {
        let mut log = Log::default();
        log.put(0, "x", Kind::Done, "y", &chat::done_text("before", true, ""));
        log
    }

    #[test]
    fn tasks_by_how_they_ended_and_how_long_they_took() {
        let mut log = log();
        let a = log.put(100, "you@desk", Kind::Order, "sam", "build the first page");
        log.put(110, "pingpong", Kind::Got, "sam", &a);
        // (its next waits for it: that wait isn't time to reach it)
        let b = log.put(120, "you@desk", Kind::Order, "sam", &chat::after_text(&a, "test the first page"));
        log.put(150, "sam", Kind::Blocked, "you@desk", &chat::blocked_text(&a, "no key"));
        log.put(180, "sam", Kind::Say, "", "got the key");
        log.put(410, "sam", Kind::Done, "you@desk", &chat::done_text(&a, true, "built"));
        log.put(415, "sam", Kind::Read, "", &b);
        log.put(500, "sam", Kind::Done, "you@desk", &chat::done_text(&b, false, "it broke"));
        let c = log.put(600, "you@desk", Kind::Order, "sam", "write it all down");
        log.put(610, "you@desk", Kind::Done, "sam", &chat::drop_text(&c, "no need"));
        let d = log.put(620, "you@desk", Kind::Order, "sam", "read it all again");
        log.put(630, "you@desk", Kind::Done, "sam", &chat::dismiss_text(&d, "never mind"));
        let e = log.put(700, "you@desk", Kind::Order, "sam", "look after the shop");
        log.put(720, "sam", Kind::Read, "", &e);
        log.put(800, "sam", Kind::Blocked, "you@desk", &chat::blocked_text(&e, "it's shut"));
        let r = log.row(1000, "sam");
        assert_eq!((r.given, r.done, r.failed, r.taken_back, r.open, r.expired, r.dismissed), (5, 1, 1, 2, 1, 0, 1));
        assert_eq!((r.pickup, r.work), (vec![10, 5, 20], vec![300]));
        assert_eq!((r.after, r.blocked), (vec![290], vec![30, 200]), "still blocked counts up to now");
        assert_eq!(of(&log.0, 350, By::Agent, START + 1000, Some(Ok(HashMap::new()))).all.given, 1, "only those given in the period");
    }

    #[test]
    fn a_wait_for_a_slot_is_counted_apart() {
        let mut log = log();
        let a = log.put(100, "you@desk", Kind::Order, "sam", "build it now please");
        let why = crate::schedule::Why::Machine(2);
        log.put(103, "pingpong", Kind::Got, "sam", &crate::schedule::mark_text(&a, &why));
        log.put(200, "pingpong", Kind::Got, "sam", &crate::schedule::mark_text(&a, &why));
        assert_eq!(log.row(300, "sam").queued, [197], "still waiting: up to now, from the first mark");
        log.put(403, "pingpong", Kind::Got, "sam", &a);
        let r = log.row(500, "sam");
        assert_eq!((r.queued, r.pickup), (vec![300], vec![3]));
    }

    #[test]
    fn a_renamed_agents_work_is_one_row() {
        let mut log = log();
        let a = log.put(100, "you@desk", Kind::Order, "sam", "build it now please");
        log.put(110, "sam", Kind::Read, "", &a);
        log.put(120, "you@desk", Kind::Rename, "sam", "kite");
        log.put(210, "kite", Kind::Done, "you@desk", &chat::done_text(&a, true, "x"));
        let s = of(&log.0, 10_000, By::Agent, START + 300, Some(Ok(HashMap::new())));
        assert_eq!((s.rows.len(), s.rows[0].name.as_str(), &s.rows[0].work), (1, "kite", &vec![100]));
    }

    #[test]
    fn repeats_and_failed_runs() {
        let mut log = log();
        log.put(100, "you@desk", Kind::Order, "sam", "build the page again");
        log.put(101, "you@desk", Kind::Order, "kite", "build the page again");
        log.put(500, "you@desk", Kind::Order, "kite", "build  the page\nagain");
        log.put(510, "you@desk", Kind::Order, "kite", "go on");
        log.put(900, "you@desk", Kind::Order, "kite", "go on");
        log.put(910, "you@desk", Kind::Every, "kite", &chat::every_text(600, "run all the tests"));
        log.put(1510, "you@desk", Kind::Order, "kite", "run all the tests");
        log.put(2110, "you@desk", Kind::Order, "kite", "run all the tests");
        let ready = log.put(2200, "kite", Kind::Queue, "claude", &chat::queue_text(&chat::QueueLine::Ready { branch: "b".into(), commit: "c".into(), tests: "t".into(), repo: String::new() }));
        log.put(2300, "claude", Kind::Queue, "kite", &chat::queue_text(&chat::QueueLine::Back { ready, why: "no".into() }));
        log.put(2400, "kite", Kind::Say, "", &crate::turns::answer(false, "", "boom").unwrap());
        log.put(2500, "kite", Kind::Say, "", "(the run was stopped: it passed its time limit of 5 min)");
        let r = log.row(3000, "kite");
        assert_eq!((r.again, r.sent_back, r.runs_failed, r.runs_late), (1, 1, 1, 1));
        assert_eq!(log.row(3000, "sam").again, 0);
    }

    #[test]
    fn what_needed_the_person() {
        let mut log = log();
        let ask = |log: &mut Log, at: u64, to: &str| log.put(at, "sam", Kind::Ask, to, &chat::ask_text("Ship it?", &["yes".to_string()]));
        let q = ask(&mut log, 100, "you");
        log.put(160, "you@desk", Kind::Answer, "sam", &chat::answer_text(&q, "yes"));
        let step = ask(&mut log, 200, chat::STEP_TO);
        log.put(500, "pingpong", Kind::Answer, "sam", &chat::answer_text(&step, chat::ROOT_REFUSE));
        ask(&mut log, 600, "you");
        let r = log.row(700, "sam");
        assert_eq!((r.questions, r.approvals, r.answered, r.unanswered), (2, 1, vec![60], 1), "the last one is still open");
    }

    #[test]
    fn middle_and_longest() {
        assert_eq!(middle(&[]), None);
        assert_eq!(middle(&[5]), Some((5, 5)));
        assert_eq!(middle(&[9, 1, 5]), Some((5, 9)));
        assert_eq!(middle(&[9, 1, 5, 7]), Some((5, 9)));
    }

    #[test]
    fn the_same_figures_as_text_json_and_a_page() {
        let mut log = log();
        let a = log.put(100, "you@desk", Kind::Order, "sam", "build the first page");
        log.put(100, "you@desk", Kind::Order, "kite", "build the second page");
        log.put(160, "sam", Kind::Done, "you@desk", &chat::done_text(&a, true, "x"));
        log.put(170, "kite", Kind::Got, "", &crate::caps::declared_text(&["provider=<b>mine".into()]).unwrap());
        let s = of(&log.0, PERIOD, By::Agent, START + 300, Some(Ok(HashMap::new())));
        let text = s.shown();
        assert!(text.starts_with("last 7 days, by agent\n\nTasks given\n  agent  given  done"), "{text}");
        assert!(text.contains("\n  sam    1      1     -") && text.contains("\n  all    2      1     -"), "{text}");
        assert!(!text.contains("cost"));
        let v: Value = serde_json::from_str(&s.json()).unwrap();
        assert_eq!((&v["all"]["given"], &v["rows"][1]["work"]["middle"]), (&json!(2), &json!(60)));
        let page = of(&log.0, PERIOD, By::Provider, START + 300, Some(Ok(HashMap::new()))).page();
        assert!(page.contains("&lt;b&gt;mine") && !page.contains("<b>mine"), "{page}");
        assert!(page.contains("<b>7 days</b>") && page.contains("stats?since=86400s&amp;by=provider"));
        assert_eq!(of(&[], PERIOD, By::Kind, START, Some(Ok(HashMap::new()))).shown(), "last 7 days, by kind: no tasks\n");
    }

    #[test]
    fn what_it_cost_by_agent_and_by_provider() {
        let mut log = log();
        for name in ["sam", "kite", "wren"] {
            log.put(100, "you@desk", Kind::Order, name, &format!("build the page for {name}"));
        }
        for name in ["sam", "kite"] {
            log.put(110, name, Kind::Got, "", &crate::caps::declared_text(&["provider=acme".into()]).unwrap());
        }
        let cost: HashMap<String, Sum> = [("sam", 1.0), ("kite", 0.5), ("lark", 2.0)].map(|(agent, usd)| (agent.to_string(), Sum::said(usd))).into();
        let s = of(&log.0, PERIOD, By::Agent, START + 300, Some(Ok(cost.clone())));
        let cells = |s: &Stats| s.tables()[0].rows.iter().map(|r| (r[0].clone(), r[1].clone(), r.last().unwrap().clone())).collect::<Vec<_>>();
        let row = |a: &str, n: &str, c: &str| (a.to_string(), n.to_string(), c.to_string());
        assert_eq!(cells(&s), [row("kite", "1", "$0.50"), row("sam", "1", "$1.00"), row("wren", "1", "-"), row("lark", "-", "$2.00"), row("all", "3", "$3.50")]);
        assert!(s.shown().ends_with(": not known.\n"));
        let s = of(&log.0, PERIOD, By::Provider, START + 300, Some(Ok(cost)));
        assert_eq!(cells(&s)[0], row("acme", "2", "$1.50"));
        // (not read yet, or it can't be: no column, and a word on why)
        for (cost, why) in [(None, "still being read"), (Some(Err("no <b>".into())), "isn't known: no <b>")] {
            let s = of(&log.0, PERIOD, By::Agent, START + 300, cost);
            assert!(!s.tables()[0].columns.contains(&"cost") && s.shown().contains(why), "{}", s.shown());
            assert!(!s.page().contains("no <b>"));
        }
    }

    #[test]
    fn costs_are_read_once_and_kept() {
        let costs = Costs::default();
        let (tx, rx) = std::sync::mpsc::channel();
        let (go, wait) = std::sync::mpsc::channel::<()>();
        let done = tx.clone();
        let slow = move |_| {
            let _ = wait.recv();
            Ok(HashMap::from([("sam".to_string(), Sum::default())]))
        };
        assert_eq!(costs.read_by(60, slow, move || done.send(1).unwrap()), (None, 0));
        // (asked again meanwhile: one read at a time)
        assert_eq!(costs.read_by(60, |_| panic!("a second read"), || {}), (None, 0));
        go.send(()).unwrap();
        assert_eq!(rx.recv(), Ok(1));
        let (known, times) = costs.read_by(60, |_| panic!("read though it's fresh"), || {});
        assert_eq!((known.unwrap().unwrap().len(), times), (1, 1));
        // (one that breaks off is an error, and the next can be read)
        let done = tx.clone();
        costs.read_by(90, |_| panic!("as this test means to"), move || done.send(2).unwrap());
        assert_eq!(rx.recv(), Ok(2));
        assert!(matches!(costs.read_by(90, |_| Ok(HashMap::new()), || {}), (Some(Err(_)), 2)));
    }

    #[test]
    fn what_is_asked_for() {
        assert_eq!(asked("", ""), Ok((PERIOD, By::Agent)));
        assert_eq!(asked("12h", "kind"), Ok((43_200, By::Kind)));
        assert!(asked("0", "").is_err() && asked("soon", "").is_err() && asked("", "colour").is_err());
    }
}
