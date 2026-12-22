// SPDX-License-Identifier: GPL-2.0-or-later
//! What the agents of this machine used, and what it cost (`pingpong cost`): by task, agent, project or
//! model. Read when asked, from Claude Code's session files, pingpong-api's usage files and what other
//! programs say of themselves (`pingpong cost add`). A cost is reported (the provider said it),
//! estimated (from the prices in assets/models.toml, or the person's own `prices.toml`), covered by a
//! subscription, or unknown; the four are never added together.
//!
//! The files only grow, and get big: what was read of each is kept (`cost-read.json` in the settings
//! folder), and the next call reads what's new in them.
use crate::changes::{ask, window};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// How an answer is paid for.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub enum Paid {
    /// By the token.
    Tokens,
    /// By a subscription: there's no bill for one answer.
    Subscription,
    /// Its program doesn't say.
    Unknown,
    /// This much (US dollars), says the provider.
    Said(f64),
}

/// One answer of a model.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Turn {
    pub time: u64,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    pub model: String,
    /// Tokens in that no cache held.
    pub input: u64,
    pub cache_read: u64,
    /// Written to a cache for 5 minutes, and for an hour (dearer).
    pub cache_write: u64,
    pub cache_write_1h: u64,
    pub output: u64,
    pub paid: Paid,
}

/// A row of prices: US dollars for a million tokens.
#[derive(Clone, Debug, serde::Deserialize)]
struct Price {
    names: Vec<String>,
    input: f64,
    output: f64,
    /// (without one, a cached token costs what any other does)
    cache_read: Option<f64>,
    cache_write: Option<f64>,
    cache_write_1h: Option<f64>,
    /// Only for an answer given more tokens than this.
    #[serde(default)]
    above: u64,
}

#[derive(Default, serde::Deserialize)]
struct Prices {
    #[serde(default)]
    price: Vec<Price>,
}

impl Prices {
    fn known() -> &'static Prices {
        static KNOWN: OnceLock<Prices> = OnceLock::new();
        KNOWN.get_or_init(|| toml::from_str(include_str!("../assets/models.toml")).unwrap_or_default())
    }

    /// The person's own, which go before the known ones, and price a subscription's answers too.
    fn own() -> Result<Prices, String> {
        let file = crate::config::path().with_file_name("prices.toml");
        match std::fs::read_to_string(&file) {
            Ok(text) => toml::from_str(&text).map_err(|e| format!("{}: {}", file.display(), e.message())),
            Err(_) => Ok(Prices::default()),
        }
    }

    /// What an answer costs by this table; None: its model isn't in it.
    fn of(&self, t: &Turn) -> Option<f64> {
        let given = t.input + t.cache_read + t.cache_write + t.cache_write_1h;
        let said = crate::caps::plain_model(&t.model);
        let rows = self.price.iter().filter(|p| given > p.above || p.above == 0);
        let (_, p) = rows.flat_map(|p| p.names.iter().map(move |n| (n, p))).filter(|(n, _)| crate::caps::names_model(&said, n)).max_by_key(|(n, p)| (n.len(), p.above))?;
        let write = p.cache_write.unwrap_or(p.input);
        let parts = [(t.input, p.input), (t.cache_read, p.cache_read.unwrap_or(p.input)), (t.cache_write, write), (t.cache_write_1h, p.cache_write_1h.unwrap_or(write)), (t.output, p.output)];
        Some(parts.iter().map(|(n, price)| *n as f64 * price / 1e6).sum())
    }
}

fn number(v: &Value) -> u64 {
    v.as_u64().unwrap_or(0)
}

/// What has been read of one file so far.
#[derive(Clone, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
struct Read {
    /// Which file it was: another in its place is read from the start.
    inode: u64,
    /// How many bytes of it have been read (only whole lines).
    offset: u64,
    /// How its session is signed in, by the first and the last line that says.
    first: Option<Paid>,
    last: Option<Paid>,
    /// Its answers, each once, with the answer's id. One before any line that says how it's paid: None.
    answers: Vec<(String, Option<Paid>, Turn)>,
}

impl Read {
    /// Takes in the whole lines of what follows `offset` (one still being written waits for the next time).
    fn feed(&mut self, mut from: impl BufRead, line: impl Fn(&mut Read, &mut HashSet<String>, &str)) {
        let mut seen: HashSet<String> = self.answers.iter().map(|(id, ..)| id.clone()).collect();
        let mut buf = Vec::new();
        while from.read_until(b'\n', &mut buf).is_ok_and(|n| n > 0) && buf.ends_with(b"\n") {
            // (a machine that stopped suddenly can leave zero bytes before a line)
            line(self, &mut seen, String::from_utf8_lossy(&buf).trim_start_matches('\0'));
            self.offset += buf.len() as u64;
            buf.clear();
        }
    }

    /// A line of a Claude Code session: an answer is written as several, and a resumed session
    /// repeats old ones.
    fn session_line(&mut self, seen: &mut HashSet<String>, l: &str) {
        let (answer, route) = (l.contains("\"type\":\"assistant\""), l.contains("\"type\":\"api-request-route\""));
        let Some(v) = (answer || route).then(|| serde_json::from_str::<Value>(l).ok()).flatten() else { return };
        // (how it's signed in is a line of its own, before the answers it goes for; older versions have none)
        if v["type"] == "api-request-route" {
            let paid = match v["credential"].as_str() {
                Some("login") => Paid::Subscription,
                None | Some("unrecorded") => return,
                _ => Paid::Tokens,
            };
            self.first = self.first.or(Some(paid));
            self.last = Some(paid);
            return;
        }
        let (m, u) = (&v["message"], &v["message"]["usage"]);
        let id = m["id"].as_str().unwrap_or("");
        if v["type"] != "assistant" || !u.is_object() || seen.contains(id) {
            return;
        }
        let Some(time) = v["timestamp"].as_str().and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok()) else { return };
        let written = number(&u["cache_creation_input_tokens"]);
        let hour = number(&u["cache_creation"]["ephemeral_1h_input_tokens"]).min(written);
        let t = Turn {
            time: time.timestamp().max(0) as u64,
            agent: String::new(),
            model: m["model"].as_str().unwrap_or("").into(),
            input: number(&u["input_tokens"]),
            cache_read: number(&u["cache_read_input_tokens"]),
            cache_write: written - hour,
            cache_write_1h: hour,
            output: number(&u["output_tokens"]),
            paid: Paid::Unknown,
        };
        // (a line Claude Code wrote itself, such as an error's, is no answer and used nothing)
        if t.input + t.cache_read + written + t.output > 0 {
            seen.insert(id.into());
            self.answers.push((id.into(), self.last, t));
        }
    }

    /// A line of a usage file (see from_lines).
    fn usage_line(&mut self, l: &str) {
        self.answers.extend(from_lines("", l).into_iter().map(|t| (String::new(), Some(t.paid), t)));
    }
}

/// An agent's answers from its files, a session's own before its subagents': each once, and one with
/// nothing before it that says how it's paid goes as the file before ended, or as the first that says.
fn together(agent: &str, files: &[&Read]) -> Vec<Turn> {
    let mut paid = files.iter().find_map(|f| f.first).unwrap_or(Paid::Unknown);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for f in files {
        let new = f.answers.iter().filter(|(id, ..)| id.is_empty() || seen.insert(id.as_str()));
        out.extend(new.map(|(_, p, t)| Turn { agent: agent.into(), paid: p.unwrap_or(paid), ..t.clone() }));
        paid = f.last.unwrap_or(paid);
    }
    out
}

/// The answers in a file of JSON lines, as pingpong-api and `pingpong cost add` write them:
/// {"time", "model", "input", "output"} and, where known, "cache_read" (part of the input) and "usd".
pub fn from_lines(agent: &str, text: &str) -> Vec<Turn> {
    let turn = |v: Value| {
        let (input, read) = (number(&v["input"]), number(&v["cache_read"]));
        Some(Turn {
            time: v["time"].as_u64()?,
            agent: v["agent"].as_str().unwrap_or(agent).into(),
            model: v["model"].as_str().unwrap_or("").into(),
            input: input.saturating_sub(read),
            cache_read: read.min(input),
            cache_write: 0,
            cache_write_1h: 0,
            output: number(&v["output"]),
            paid: v["usd"].as_f64().map_or(Paid::Tokens, Paid::Said),
        })
    };
    text.lines().filter_map(|l| turn(serde_json::from_str(l).ok()?)).collect()
}

/// A script run where the agents are (on Windows in WSL).
fn sh(script: &str, args: &[String]) -> std::process::Command {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = std::process::Command::new("wsl");
        c.args(["--exec", "sh"]).creation_flags(0x0800_0000); // no console window flashing up
        c
    };
    #[cfg(not(windows))]
    let mut c = std::process::Command::new("sh");
    c.args(["-c", script, "sh"]).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    c
}

/// The files of each session (its own, then its subagents') and of each "api/NAME": a line each, the
/// word asked for, the file's inode, its size and its path.
const LIST: &str = r#"d="${CLAUDE_CONFIG_DIR:-$HOME/.claude}"/projects; t=$(printf '\t')
for w; do
  case "$w" in
  api/*) set -- "${XDG_CONFIG_HOME:-$HOME/.config}/pingpong/$w/usage" ;;
  *) set -- "$d"/*/"$w".jsonl "$d"/*/"$w"/subagents/*.jsonl "$d"/*/"$w"/subagents/*/*/*.jsonl ;;
  esac
  for f; do
    [ -f "$f" ] || continue
    printf '%s\t' "$w"
    stat -c "%i$t%s$t%n" -- "$f" 2>/dev/null || stat -f "%i$t%z$t%N" "$f"
  done
done; true"#;

/// What was read of every file so far, by path.
#[derive(Default, serde::Serialize, serde::Deserialize)]
struct Kept {
    /// (one written by a version that reads files another way isn't used)
    version: u32,
    files: BTreeMap<String, Read>,
}
const VERSION: u32 = 1;

fn kept_file() -> std::path::PathBuf {
    crate::config::path().with_file_name("cost-read.json")
}

/// What there is in these words' files (see LIST), reading only what's new in them since the last time.
fn read_files(words: &[String]) -> Result<Vec<(String, Read)>, String> {
    let listed = sh(LIST, words).output().ok().filter(|o| o.status.success()).ok_or("can't look at the agents' files")?;
    let file = kept_file();
    let kept = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice::<Kept>(&b).ok()).filter(|k| k.version == VERSION);
    let mut before = kept.unwrap_or_default().files;
    let (mut now, mut out, mut changed) = (Kept { version: VERSION, ..Kept::default() }, Vec::new(), false);
    for row in String::from_utf8_lossy(&listed.stdout).lines() {
        let mut f = row.splitn(4, '\t');
        let (Some(word), Some(Ok(inode)), Some(Ok(size)), Some(path)) = (f.next(), f.next().map(str::parse::<u64>), f.next().map(str::parse::<u64>), f.next()) else { continue };
        // shortcut: a file rewritten in place and longer than before isn't noticed; keep a sum of its start if one ever is
        let mut read = before.remove(path).filter(|r| r.inode == inode && r.offset <= size).unwrap_or(Read { inode, ..Read::default() });
        if read.offset < size {
            let mut tail = sh(r#"exec tail -c +"$1" -- "$2""#, &[(read.offset + 1).to_string(), path.into()]);
            let mut child = tail.stdout(std::process::Stdio::piped()).spawn().map_err(|e| format!("can't read {path}: {e}"))?;
            if let Some(o) = child.stdout.take() {
                let api = word.starts_with("api/");
                read.feed(std::io::BufReader::with_capacity(1 << 16, o), |r, seen, l| if api { r.usage_line(l) } else { r.session_line(seen, l) });
            }
            let _ = child.wait();
            changed = true;
        }
        now.files.insert(path.into(), read.clone());
        out.push((word.into(), read));
    }
    // (whole or not at all: another call may be reading it. Not kept: the next call reads more, no worse)
    if changed || !before.is_empty() {
        let part = file.with_extension(format!("{}.part", std::process::id()));
        let _ = serde_json::to_vec(&now).map_err(std::io::Error::other).and_then(|b| std::fs::write(&part, b)).and_then(|_| std::fs::rename(&part, &file));
    }
    Ok(out)
}

fn added_file() -> std::path::PathBuf {
    crate::config::path().with_file_name("cost-added")
}

/// Every answer of this machine's agents since `from`.
fn turns(agents: &[crate::chat::Remembered], from: u64) -> Result<Vec<Turn>, String> {
    let agents: Vec<_> = agents.iter().filter(|a| crate::chat::good_name(&a.name)).collect();
    // (a session id is a uuid: anything else, a pattern say, isn't looked for)
    let session = |s: &str| s.len() == 36 && s.chars().all(|c| c.is_ascii_hexdigit() || c == '-');
    // (its usage file whatever command it has: the settings can name another program for all of them)
    let words: Vec<String> = agents.iter().flat_map(|a| [a.session.clone(), format!("api/{}", a.name)]).filter(|w| w.starts_with("api/") || session(w)).collect();
    let files = read_files(&words)?;
    let mut all = from_lines("", &std::fs::read_to_string(added_file()).unwrap_or_default());
    for a in agents {
        for word in [a.session.clone(), format!("api/{}", a.name)] {
            all.extend(together(&a.name, &files.iter().filter(|(w, _)| *w == word).map(|(_, r)| r).collect::<Vec<_>>()));
        }
    }
    all.retain(|t| t.time >= from);
    Ok(all)
}

/// What each of this machine's agents used in the last `secs` seconds. It reads files (all of them the
/// first time, which can take a while): not for the window's own thread.
pub fn by_agent(secs: u64) -> Result<HashMap<String, Sum>, String> {
    let own = Prices::own()?;
    let mut out: HashMap<String, Sum> = HashMap::new();
    for t in turns(&crate::chat::remembered(), crate::chat::now().saturating_sub(secs))? {
        out.entry(t.agent.clone()).or_default().add(&t, &own);
    }
    Ok(out)
}

/// When a task was some agent's to do.
#[derive(Clone, Debug)]
struct Span {
    id: String,
    agent: String,
    given: u64,
    closed: Option<u64>,
    text: String,
}

/// Every task there is, for `spans` (the window's side of it).
pub fn tasks_json(all: &[crate::chat::Task]) -> String {
    use crate::chat::TaskState::{Done, Failed};
    let row = |t: &crate::chat::Task| {
        let closed = if let Done(_, at) | Failed(_, at) = &t.state { Some(*at) } else { None };
        json!({ "id": t.id, "agent": t.agent, "given": t.time, "closed": closed, "text": crate::chat::task_gist(&t.text, 100) })
    };
    json!({ "tasks": all.iter().map(row).collect::<Vec<_>>() }).to_string()
}

fn spans(v: &Value) -> Vec<Span> {
    let word = |v: &Value| v.as_str().unwrap_or("").to_string();
    v["tasks"].as_array().into_iter().flatten().map(|t| Span { id: word(&t["id"]), agent: word(&t["agent"]), given: number(&t["given"]), closed: t["closed"].as_u64(), text: word(&t["text"]) }).collect()
}

/// The task an answer was for: the newest its agent had open then (as the audit log has it).
fn task_at<'a>(tasks: &'a [Span], t: &Turn) -> Option<&'a Span> {
    tasks.iter().filter(|s| s.agent == t.agent && s.given <= t.time && s.closed.is_none_or(|c| t.time <= c)).max_by_key(|s| s.given)
}

/// What a group of answers used.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sum {
    turns: u64,
    input: u64,
    cache_read: u64,
    cache_write: u64,
    output: u64,
    reported: f64,
    estimated: f64,
    /// How many of the answers were paid for each way.
    by_said: u64,
    by_table: u64,
    subscription: u64,
    unknown: u64,
}

impl Sum {
    fn add(&mut self, t: &Turn, own: &Prices) {
        self.turns += 1;
        self.input += t.input;
        self.cache_read += t.cache_read;
        self.cache_write += t.cache_write + t.cache_write_1h;
        self.output += t.output;
        let price = match t.paid {
            Paid::Said(usd) => {
                self.by_said += 1;
                self.reported += usd;
                return;
            }
            Paid::Tokens => own.of(t).or_else(|| Prices::known().of(t)),
            Paid::Subscription | Paid::Unknown => own.of(t),
        };
        match price {
            Some(usd) => {
                self.by_table += 1;
                self.estimated += usd;
            }
            None if t.paid == Paid::Subscription => self.subscription += 1,
            None => self.unknown += 1,
        }
    }

    /// "$0.12 reported, about $1.30 estimated, unknown for 3 of 20 answers"
    fn cost(&self) -> String {
        let usd = |n: f64| if n > 0.0 && n < 0.01 { format!("${n:.4}") } else { format!("${n:.2}") };
        let of = |n: u64, what: &str| if n == self.turns { what.to_string() } else { format!("{what} for {n} of {} answers", self.turns) };
        let mut parts = Vec::new();
        if self.by_said > 0 {
            parts.push(format!("{} reported", usd(self.reported)));
        }
        if self.by_table > 0 {
            parts.push(format!("about {} estimated", usd(self.estimated)));
        }
        if self.subscription > 0 {
            parts.push(of(self.subscription, "subscription"));
        }
        if self.unknown > 0 {
            parts.push(of(self.unknown, "unknown"));
        }
        parts.join(", ")
    }

    /// The same in few characters, for a table: "$0.12, ~$1.30, sub, ?" (reported, estimated, some by
    /// subscription, some unknown).
    pub fn short(&self) -> String {
        let parts = [
            (self.by_said, format!("${:.2}", self.reported)),
            (self.by_table, format!("~${:.2}", self.estimated)),
            (self.subscription, "sub".into()),
            (self.unknown, "?".into()),
        ];
        let some: Vec<String> = parts.into_iter().filter(|(n, _)| *n > 0).map(|(_, s)| s).collect();
        if some.is_empty() { "-".into() } else { some.join(", ") }
    }

    /// One answer that cost this much, says its provider.
    #[cfg(test)]
    pub fn said(usd: f64) -> Sum {
        Sum { turns: 1, by_said: 1, reported: usd, ..Sum::default() }
    }

    pub fn merge(&mut self, o: &Sum) {
        for (mine, more) in [
            (&mut self.turns, o.turns),
            (&mut self.input, o.input),
            (&mut self.cache_read, o.cache_read),
            (&mut self.cache_write, o.cache_write),
            (&mut self.output, o.output),
            (&mut self.by_said, o.by_said),
            (&mut self.by_table, o.by_table),
            (&mut self.subscription, o.subscription),
            (&mut self.unknown, o.unknown),
        ] {
            *mine += more;
        }
        self.reported += o.reported;
        self.estimated += o.estimated;
    }

    pub fn json(&self) -> Value {
        json!({
            "answers": self.turns, "input": self.input, "cache_read": self.cache_read, "cache_write": self.cache_write, "output": self.output,
            "reported_usd": (self.by_said > 0).then_some(self.reported), "estimated_usd": (self.by_table > 0).then_some(self.estimated),
            "answers_reported": self.by_said, "answers_estimated": self.by_table, "answers_subscription": self.subscription, "answers_unknown": self.unknown,
        })
    }
}

/// A group: its name, what more there is to say of it, and what it used.
type Group = (String, String, Sum);

/// The answers put together by `key` (a group's name, and what more to say of it), the dearest first,
/// and of those without a price the ones that used the most.
fn grouped(turns: &[Turn], own: &Prices, key: impl Fn(&Turn) -> (String, String)) -> Vec<Group> {
    let mut all: BTreeMap<(String, String), Sum> = BTreeMap::new();
    for t in turns {
        all.entry(key(t)).or_default().add(t, own);
    }
    let mut out: Vec<Group> = all.into_iter().map(|((name, more), s)| (name, more, s)).collect();
    let used = |s: &Sum| s.input + s.cache_read + s.cache_write + s.output;
    out.sort_by(|(.., a), (.., b)| (b.reported + b.estimated).total_cmp(&(a.reported + a.estimated)).then(used(b).cmp(&used(a))));
    out
}

/// Shown at most, as text.
const ROWS: usize = 30;

fn shown(groups: &[Group], total: &Sum, by: &str, span: &str) -> String {
    use crate::usage::tokens;
    if groups.is_empty() {
        return format!("nothing used by this machine's agents in {span}\n");
    }
    let row = |name: &str, more: &str, s: &Sum| {
        let cached = if s.cache_read + s.cache_write > 0 { format!(" (cache: {} read, {} written)", tokens(s.cache_read), tokens(s.cache_write)) } else { String::new() };
        let more = if more.is_empty() { String::new() } else { format!("    {more}\n") };
        format!("{name}\n{more}    {} in{cached}, {} out, {} answers: {}\n", tokens(s.input), tokens(s.output), s.turns, s.cost())
    };
    let mut out = format!("by {by}, {span}, this machine's agents\n");
    out.extend(groups.iter().take(ROWS).map(|(n, more, s)| row(n, more, s)));
    if groups.len() > ROWS {
        out += &format!("and {} more (--json has them all)\n", groups.len() - ROWS);
    }
    out + &row("in all", "", total)
}

const USAGE: &str = "pingpong cost [--by task|agent|project|model] [--since 1d] [--json], or pingpong cost add NAME in=1200 out=300 [cached=900] [model=NAME] [usd=0.004]";

/// `pingpong cost add NAME in=.. out=..`: what a program says it used, a line of JSON.
fn added(words: &[String], from: &str, now: u64) -> Result<String, String> {
    let name = words.first().map(|n| n.trim_start_matches('@').to_lowercase()).filter(|n| crate::chat::good_name(n)).ok_or(USAGE)?;
    if !from.is_empty() && from != name {
        return Err(format!("an agent says what it used itself, not what {name} did"));
    }
    let mut row = json!({ "time": now, "agent": name });
    for w in &words[1..] {
        let (key, value) = w.split_once('=').ok_or(USAGE)?;
        let count = || value.parse::<u64>().map(Value::from).map_err(|_| format!("{key}= wants a number of tokens, not '{value}'"));
        match key {
            "in" => row["input"] = count()?,
            "out" => row["output"] = count()?,
            "cached" => row["cache_read"] = count()?,
            "model" => row["model"] = crate::redact::redact(value).into(),
            "usd" => row["usd"] = value.trim_start_matches('$').parse::<f64>().ok().filter(|n| n.is_finite() && *n >= 0.0).ok_or(format!("usd= wants US dollars, like 0.004, not '{value}'"))?.into(),
            _ => return Err(USAGE.into()),
        }
    }
    if row["input"].is_null() && row["output"].is_null() && row["usd"].is_null() {
        return Err(USAGE.into());
    }
    if number(&row["cache_read"]) > number(&row["input"]) {
        return Err("cached= is the part of in= that came from a cache: it can't be more".into());
    }
    Ok(row.to_string() + "\n")
}

pub fn client(words: &[String], from: &str, json: bool) -> Result<String, String> {
    let now = crate::chat::now();
    if words.first().is_some_and(|w| w == "add") {
        let row = added(&words[1..], from, now)?;
        let file = added_file();
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        // (one write to its end: several at once don't mix)
        let put = std::fs::OpenOptions::new().create(true).append(true).open(&file).and_then(|mut f| f.write_all(row.as_bytes()));
        return put.map(|_| "noted\n".into()).map_err(|e| format!("can't write {}: {e}", file.display()));
    }
    let (mut by, mut since, mut span, mut json) = ("task".to_string(), 7 * 86400, "7d", json);
    let mut it = words.iter();
    while let Some(w) = it.next() {
        match w.as_str() {
            "--by" => by = it.next().filter(|b| ["task", "agent", "project", "model"].contains(&b.as_str())).ok_or(USAGE)?.clone(),
            "--since" => {
                span = it.next().map_or("", |s| s);
                since = crate::chat::parse_span(span).ok_or("--since wants a span like 1d, 12h or 90m")?;
            }
            "--json" => json = true,
            _ => return Err(USAGE.into()),
        }
    }
    let own = Prices::own()?;
    let agents = crate::chat::remembered();
    let turns = turns(&agents, now.saturating_sub(since))?;
    let groups = match by.as_str() {
        "task" => {
            let tasks = spans(&window("tasks", "times")?);
            grouped(&turns, &own, |t| task_at(&tasks, t).map_or_else(|| (format!("{}, on no task", t.agent), String::new()), |s| (s.id.clone(), format!("{}: {}", s.agent, s.text))))
        }
        "project" => {
            let end = Instant::now() + Duration::from_secs(15);
            let top = |dir: &str| ask(dir, &["git", "rev-parse", "--show-toplevel"], end).ok().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).unwrap_or(dir.into());
            let tops: HashMap<&str, String> = agents.iter().map(|a| (a.name.as_str(), top(&a.dir))).collect();
            grouped(&turns, &own, |t| (tops.get(t.agent.as_str()).cloned().unwrap_or("folder not known".into()), String::new()))
        }
        "model" => grouped(&turns, &own, |t| (if t.model.is_empty() { "model not said".into() } else { t.model.clone() }, String::new())),
        _ => grouped(&turns, &own, |t| (t.agent.clone(), String::new())),
    };
    let mut total = Sum::default();
    turns.iter().for_each(|t| total.add(t, &own));
    if json {
        let rows: Vec<Value> = groups.iter().map(|(name, more, s)| { let mut v = s.json(); v[&by] = name.as_str().into(); v["about"] = more.as_str().into(); v }).collect();
        return Ok(json!({ "by": by, "since": now.saturating_sub(since), "rows": rows, "total": total.json() }).to_string() + "\n");
    }
    Ok(shown(&groups, &total, &by, &format!("the last {span}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turn(time: u64, agent: &str, model: &str, input: u64, output: u64, paid: Paid) -> Turn {
        Turn { time, agent: agent.into(), model: model.into(), input, cache_read: 0, cache_write: 0, cache_write_1h: 0, output, paid }
    }

    fn read(text: &str) -> Read {
        let mut r = Read::default();
        r.feed(text.as_bytes(), Read::session_line);
        r
    }

    fn from_session(agent: &str, text: &str) -> Vec<Turn> {
        together(agent, &[&read(text)])
    }

    #[test]
    fn a_file_read_in_parts_is_the_same_as_at_once() {
        let route = "{\"type\":\"api-request-route\",\"credential\":\"login\"}\n";
        let (a, b) = (reply("a", 0, "\"input_tokens\":1,\"output_tokens\":2"), reply("b", 1, "\"input_tokens\":3,\"output_tokens\":4"));
        let text = format!("{a}{a}{route}\0\0\0{b}not json\n{a}{b}");
        let whole = read(&text);
        assert_eq!((whole.offset, whole.answers.len()), (text.len() as u64, 2));
        for cut in 0..text.len() {
            let mut r = read(&text[..cut]);
            assert!(r.offset <= cut as u64);
            r = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
            let rest = &text.as_bytes()[r.offset as usize..];
            r.feed(rest, Read::session_line);
            assert_eq!(r, whole, "cut at {cut}");
        }
        // a subagent's file: an answer of the session's again, and how that one ended signed in
        let turns = together("kite", &[&whole, &read(&format!("{b}{}", reply("c", 2, "\"output_tokens\":9")))]);
        assert_eq!(turns.iter().map(|t| (t.output, t.paid)).collect::<Vec<_>>(), [(2, Paid::Subscription), (4, Paid::Subscription), (9, Paid::Subscription)]);
    }

    fn reply(id: &str, second: u32, usage: &str) -> String {
        format!("{{\"type\":\"assistant\",\"timestamp\":\"2027-01-15T08:00:{second:02}.500Z\",\"message\":{{\"id\":\"msg_{id}\",\"model\":\"claude-opus-5-6\",\"content\":[{{\"type\":\"text\",\"text\":\"\\\"type\\\":\\\"api-request-route\\\"\"}}],\"usage\":{{{usage}}}}}}}\n")
    }

    #[test]
    fn a_sessions_answers_each_once_and_how_they_are_paid() {
        let route = |c: &str| format!("{{\"type\":\"api-request-route\",\"provider\":\"anthropic\",\"credential\":\"{c}\"}}\n");
        let a = reply("a", 0, "\"input_tokens\":2,\"cache_creation_input_tokens\":300,\"cache_read_input_tokens\":1000,\"output_tokens\":50,\"cache_creation\":{\"ephemeral_1h_input_tokens\":200,\"ephemeral_5m_input_tokens\":100}");
        let b = reply("b", 5, "\"input_tokens\":7,\"cache_creation_input_tokens\":30,\"output_tokens\":5");
        let none = reply("c", 6, "\"input_tokens\":0,\"output_tokens\":0");
        let text = format!("{a}{}{a}{a}{}{b}{none}half a li{}", route("login"), route("unrecorded"), "");
        let got = from_session("kite", &text);
        assert_eq!(got.len(), 2);
        assert_eq!((got[0].time, got[0].input, got[0].cache_read, got[0].cache_write, got[0].cache_write_1h, got[0].output), (1_800_000_000, 2, 1000, 100, 200, 50));
        assert_eq!((got[1].cache_write, got[1].cache_write_1h), (30, 0));
        assert!(got.iter().all(|t| t.paid == Paid::Subscription), "the one before the first such line too");
        assert_eq!(from_session("kite", &format!("{}{a}{}{b}", route("api-key"), route("login"))).iter().map(|t| t.paid).collect::<Vec<_>>(), [Paid::Tokens, Paid::Subscription]);
        assert_eq!(from_session("kite", &a)[0].paid, Paid::Unknown);
    }

    #[test]
    fn prices_by_model_and_size() {
        let known = Prices::known();
        assert!(known.price.len() > 5, "assets/models.toml has its prices");
        let t = Turn { cache_read: 1_000_000, cache_write: 100_000, cache_write_1h: 10_000, ..turn(0, "a", "claude-opus-5-6", 100_000, 10_000, Paid::Tokens) };
        assert!((known.of(&t).unwrap() - (0.4 + 0.2 + 0.5 + 0.08 + 0.2)).abs() < 1e-9);
        // (a size of prompt can have a price of its own; a version not listed has none)
        let haiku = |n| known.of(&turn(0, "a", "anthropic/claude-haiku-5.5", n, 0, Paid::Tokens)).unwrap();
        assert!((haiku(100_000) - 0.01).abs() < 1e-9 && (haiku(200_000) - 0.1).abs() < 1e-9);
        assert_eq!(known.of(&turn(0, "a", "claude-opus-5-9", 1, 1, Paid::Tokens)), None);
        assert_eq!(known.of(&turn(0, "a", "", 1, 1, Paid::Tokens)), None);
        // no price for a cache: as any other token
        let own: Prices = toml::from_str("[[price]]\nnames = [\"local\"]\ninput = 1\noutput = 2.5\n").unwrap();
        assert_eq!(own.of(&Turn { cache_read: 1_000_000, ..turn(0, "a", "Local", 1_000_000, 0, Paid::Tokens) }), Some(2.0));
    }

    #[test]
    fn answers_go_to_the_task_open_then_and_costs_stay_apart() {
        let task = |id: &str, agent: &str, given, closed: Option<u64>| json!({ "id": id, "agent": agent, "given": given, "closed": closed, "text": "do" });
        let tasks = spans(&json!({ "tasks": [task("t-1", "kite", 100, Some(200)), task("t-2", "kite", 150, None), task("t-3", "wren", 100, None)] }));
        let turns = [
            turn(120, "kite", "deepseek-flash", 1_000_000, 0, Paid::Tokens),
            turn(160, "kite", "deepseek-flash", 0, 10, Paid::Said(0.25)),
            turn(170, "kite", "nobody-knows", 5, 5, Paid::Tokens),
            turn(50, "kite", "claude-opus-5-6", 5, 5, Paid::Subscription),
            turn(130, "wren", "claude-opus-5-6", 500, 5, Paid::Subscription),
            turn(131, "wren", "claude-opus-5-6", 5, 5, Paid::Unknown),
        ];
        let of = |t: &Turn| task_at(&tasks, t).map(|s| s.id.as_str());
        assert_eq!(turns.iter().map(of).collect::<Vec<_>>(), [Some("t-1"), Some("t-2"), Some("t-2"), None, Some("t-3"), Some("t-3")]);
        let groups = grouped(&turns, &Prices::default(), |t| (of(t).unwrap_or("none").into(), String::new()));
        let costs: Vec<(&str, String)> = groups.iter().map(|(n, _, s)| (n.as_str(), s.cost())).collect();
        assert_eq!(costs, [
            ("t-1", "about $0.30 estimated".to_string()),
            ("t-2", "$0.25 reported, unknown for 1 of 2 answers".into()),
            ("t-3", "subscription for 1 of 2 answers, unknown for 1 of 2 answers".into()),
            ("none", "subscription".into()),
        ]);
        assert_eq!((groups[0].2.json()["reported_usd"].clone(), groups[1].2.json()["answers_unknown"].clone()), (Value::Null, json!(1)));
        // the person's own price goes for a subscription too
        let own: Prices = toml::from_str("[[price]]\nnames = [\"opus-5-6\"]\ninput = 1000\noutput = 0\n").unwrap();
        let mut s = Sum::default();
        s.add(&turns[4], &own);
        assert_eq!(s.cost(), "about $0.50 estimated");
        let mut both = groups[1].2.clone();
        both.merge(&groups[2].2);
        both.merge(&s);
        assert_eq!((both.turns, both.output, both.short().as_str()), (5, 30, "$0.25, ~$0.50, sub, ?"));
        assert_eq!(Sum::default().short(), "-");
        let text = shown(&groups, &s, "task", "the last 7 d");
        assert!(text.starts_with("by task, the last 7 d, this machine's agents\nt-1\n    1.0M in, 0 out, 1 answers: about $0.30 estimated\n") && text.contains("\nin all\n"), "{text}");
    }

    #[test]
    fn what_a_program_says_it_used() {
        let add = |w: &[&str], from: &str| added(&w.iter().map(|w| w.to_string()).collect::<Vec<_>>(), from, 9);
        let row = add(&["@kite", "in=1200", "out=300", "cached=200", "model=some/model", "usd=0.004"], "kite").unwrap();
        assert_eq!(from_lines("", &row), [Turn { cache_read: 200, ..turn(9, "kite", "some/model", 1000, 300, Paid::Said(0.004)) }]);
        assert_eq!(from_lines("", &add(&["kite", "in=1", "out=2"], "").unwrap())[0].paid, Paid::Tokens);
        assert!(add(&["kite", "in=1"], "wren").unwrap_err().contains("itself"));
        for bad in [&["kite"][..], &[], &["kite", "in=x"], &["kite", "in=-1"], &["kite", "usd=NaN"], &["kite", "usd=-1"], &["kite", "in=1", "cached=2"], &["kite", "what=1"], &["a b", "in=1"], &["kite", "model=x"]] {
            assert!(add(bad, "").is_err(), "{bad:?}");
        }
        // pingpong-api's lines, and a broken one between them
        assert_eq!(from_lines("api", "{\"time\":5,\"model\":\"m\",\"input\":3,\"output\":4}\nnot json\n{\"model\":\"no time\"}\n"), [turn(5, "api", "m", 3, 4, Paid::Tokens)]);
    }
}
