// SPDX-License-Identifier: GPL-2.0-or-later
//! What a Claude Code agent costs and how full it is, from its session's own transcript
//! (`~/.claude/projects/<folder>/<session>.jsonl`): how much of the context its last reply used, the
//! tokens it has written since the session began, and how long it has worked today.
//!
//! The transcript only grows, so each read takes what's new since the last one (an offset kept per
//! session): the whole file is read once, then only its tail.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The context window assumed, since the transcript doesn't say (it names the model, not its window):
/// the setting's, when one is given; a million for a session run with the 1M window, or one whose
/// context has gone past 200k (`million`); else 200k.
pub fn limit_for(model: &str, million: bool, setting: u64) -> u64 {
    if setting > 0 {
        setting
    } else if million || model.contains("[1m]") {
        1_000_000
    } else {
        200_000
    }
}

/// One agent's figures, as `pingpong status` and the window show them.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Usage {
    /// Tokens the last reply was given (its input, cached or not): how full the context is.
    pub context: u64,
    /// The window it's measured against (see limit_for).
    pub limit: u64,
    /// Tokens written since the session began.
    pub out: u64,
    /// Seconds spent working today (the turns' own durations).
    pub working: u64,
}

impl Usage {
    pub fn percent(&self) -> u64 {
        (self.context * 100).checked_div(self.limit).unwrap_or(0)
    }

    /// "62% full of 200k, 1.2M out, 3 h 10 min working today"
    pub fn shown(&self) -> String {
        format!("{}% full of {}, {} out, {} working today", self.percent(), tokens(self.limit), tokens(self.out), crate::chat::age(self.working))
    }
}

/// A token count in few characters: 950, 12k, 1.2M.
pub fn tokens(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{}k", n / 1000),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

/// Each agent's figures as one word for the chat's sync line, so the other machine has them:
/// "name:context:limit:out:working" joined by commas ("-": none).
pub fn packed(all: &[(String, Usage)]) -> String {
    let words: Vec<String> = all.iter().map(|(n, u)| format!("{n}:{}:{}:{}:{}", u.context, u.limit, u.out, u.working)).collect();
    if words.is_empty() { "-".into() } else { words.join(",") }
}

/// The other side of packed: a part that isn't one is passed over.
pub fn unpacked(word: &str) -> Vec<(String, Usage)> {
    word.split(',')
        .filter_map(|w| {
            let mut f = w.split(':');
            let name = f.next()?.trim();
            let mut n = || f.next()?.parse::<u64>().ok();
            let u = Usage { context: n()?, limit: n()?, out: n()?, working: n()? };
            (crate::chat::good_name(name) && u.limit > 0).then(|| (name.to_string(), u))
        })
        .collect()
}

/// What has been read of one session's transcript so far.
#[derive(Clone, Debug, Default)]
pub struct Tally {
    /// How many bytes of the file have been read (only whole lines).
    pub offset: u64,
    /// The replies counted: one reply is written as several lines, each with the same usage.
    seen: HashSet<String>,
    out: u64,
    context: u64,
    model: String,
    million: bool,
    /// The model it has now was asked for with the 1M window.
    wide: bool,
    /// The fullest the context has been: past 200k, the window must be bigger.
    peak: u64,
    /// Milliseconds worked, by local date ("2026-12-04").
    worked: BTreeMap<String, u64>,
}

impl Tally {
    /// Takes in what follows `offset`: the whole lines of it (a line still being written waits for
    /// the next read). A line that isn't what's expected is passed over.
    pub fn feed(&mut self, bytes: &[u8]) {
        let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else { return };
        for line in bytes[..end].split(|&b| b == b'\n') {
            self.line(&String::from_utf8_lossy(line));
        }
        self.offset += end as u64 + 1;
    }

    /// Only whole lines advance offset. Keep an unfinished line across pieces
    /// (including a split UTF-8 character), but reread it after EOF or failure.
    fn read_pieces(&mut self, mut read: impl FnMut(u64) -> Option<Vec<u8>>) {
        let mut pending = Vec::new();
        while let Some(bytes) = read(self.offset + pending.len() as u64) {
            let full = bytes.len() == PIECE;
            if let Some(end) = bytes.iter().rposition(|&b| b == b'\n') {
                pending.extend_from_slice(&bytes[..=end]);
                self.feed(&pending);
                pending.clear();
                pending.extend_from_slice(&bytes[end + 1..]);
            } else {
                pending.extend_from_slice(&bytes);
            }
            if !full { break }
        }
    }

    fn line(&mut self, l: &str) {
        // (keys are found with their quotes: inside a string value a quote is escaped, so text the
        // agent wrote can't pass for one)
        if l.contains("\"type\":\"assistant\"") {
            let Some(usage) = l.find("\"usage\":{").map(|i| &l[i..]) else { return };
            // (a line cut short, without its output count, is passed over whole)
            let Some(out) = number_after(usage, "\"output_tokens\":") else { return };
            if let Some(id) = text_after(l, "\"id\":\"msg_") {
                if !self.seen.insert(id.to_string()) {
                    return;
                }
            }
            self.out += out;
            if !l.contains("\"isSidechain\":true") {
                self.context = ["\"input_tokens\":", "\"cache_creation_input_tokens\":", "\"cache_read_input_tokens\":"].iter().filter_map(|k| number_after(usage, k)).sum();
                self.peak = self.peak.max(self.context);
                // (what Claude Code says itself, an error, has no model)
                if let Some(m) = text_after(l, "\"model\":\"").filter(|m| *m != "<synthetic>") {
                    // (another model than before: the window asked for was that one's)
                    self.wide &= self.model.is_empty() || self.model == m;
                    self.model = m.to_string();
                }
            }
        } else if l.contains("\"subtype\":\"turn_duration\"") {
            if let (Some(ms), Some(day)) = (number_after(l, "\"durationMs\":"), text_after(l, "\"timestamp\":\"").and_then(local_day)) {
                *self.worked.entry(day).or_default() += ms;
            }
        } else if l.contains("\"type\":\"api-request\"") && l.contains("\"context-1m-") {
            (self.million, self.wide) = (true, true);
        }
    }

    /// The model of its last reply, as Claude Code's --model takes it.
    pub fn model(&self) -> Option<String> {
        self.model.starts_with("claude-").then(|| format!("{}{}", self.model, if self.wide && !self.model.contains("[1m]") { "[1m]" } else { "" }))
    }

    /// The figures, measured against `setting` (0: see limit_for); None before any reply.
    pub fn usage(&self, setting: u64, today: &str) -> Option<Usage> {
        (!self.model.is_empty()).then(|| Usage {
            context: self.context,
            limit: limit_for(&self.model, self.million || self.peak > 200_000, setting),
            out: self.out,
            working: self.worked.get(today).copied().unwrap_or(0) / 1000,
        })
    }
}

fn number_after(s: &str, key: &str) -> Option<u64> {
    let rest = &s[s.find(key)? + key.len()..];
    rest[..rest.find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len())].parse().ok()
}

fn text_after<'a>(s: &'a str, key: &str) -> Option<&'a str> {
    let rest = &s[s.find(key)? + key.len()..];
    Some(&rest[..rest.find('"')?])
}

/// The local date of a transcript's timestamp ("2026-12-04T19:51:33.841Z").
fn local_day(stamp: &str) -> Option<String> {
    let t = chrono::DateTime::parse_from_rfc3339(stamp).ok()?;
    Some(t.with_timezone(&chrono::Local).format("%Y-%m-%d").to_string())
}

/// Today's local date, as local_day gives it.
pub fn today() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

const PIECE: usize = 8 << 20;

/// Up to one piece following byte `offset` of session `session`'s transcript, wherever Claude Code put it (as the
/// agent's launch finds it); on Windows, in WSL, where the agents run. None: no such transcript.
pub fn read_after(session: &str, offset: u64) -> Option<Vec<u8>> {
    // (a session id is a uuid: anything else isn't looked for; it goes in as an argument, never as code)
    if session.len() != 36 || !session.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return None;
    }
    const SCRIPT: &str = r#"for f in "${CLAUDE_CONFIG_DIR:-$HOME/.claude}"/projects/*/"$1".jsonl; do [ -f "$f" ] || continue; tail -c +"$2" "$f" | head -c "$3"; exit; done; exit 3"#;
    let start = (offset + 1).to_string();
    let size = PIECE.to_string();
    #[cfg(windows)]
    {
        let mut c = crate::chat::wsl();
        c.args(["--exec", "sh", "-c", SCRIPT, "sh", session, &start, &size]);
        crate::wsl_read::read(c)?.ok()
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new("sh").args(["-c", SCRIPT, "sh", session, &start, &size]).output().ok().filter(|o| o.status.success()).map(|o| o.stdout)
    }
}

/// How often transcripts are read at most.
pub const EVERY_SECS: u64 = 30;

/// This machine's agents' figures, kept up to date by reads in the background (one at a time, at most
/// every EVERY_SECS), each read taking only what the transcripts gained since the last.
#[derive(Clone, Default)]
pub struct Watch(Arc<Mutex<Watched>>);

#[derive(Default)]
struct Watched {
    tallies: HashMap<String, Tally>,
    figures: Vec<(String, Usage)>,
    /// The model each last answered with.
    models: Vec<(String, String)>,
    reading: bool,
    at: Option<Instant>,
}

impl Watch {
    /// Whether a read is due: none running, and the last began EVERY_SECS ago or more.
    pub fn due(&self) -> bool {
        self.0.lock().is_ok_and(|w| !w.reading && w.at.is_none_or(|t| t.elapsed() >= Duration::from_secs(EVERY_SECS)))
    }

    /// Reads these agents' transcripts ((name, session id): Claude Code agents only) in the
    /// background; `setting`: the context window setting (see limit_for).
    pub fn start(&self, agents: Vec<(String, String)>, setting: u64) {
        let mut tallies = {
            let Ok(mut w) = self.0.lock() else { return };
            if w.reading {
                return;
            }
            w.reading = true;
            w.at = Some(Instant::now());
            std::mem::take(&mut w.tallies)
        };
        let me = self.clone();
        std::thread::spawn(move || {
            let today = today();
            let (mut figures, mut models) = (Vec::new(), Vec::new());
            let mut kept = HashMap::new();
            for (name, session) in agents {
                let mut t = tallies.remove(&session).unwrap_or_default();
                t.read_pieces(|offset| read_after(&session, offset));
                models.extend(t.model().map(|m| (name.clone(), m)));
                if let Some(u) = t.usage(setting, &today) {
                    figures.push((name, u));
                }
                kept.insert(session, t);
            }
            if let Ok(mut w) = me.0.lock() {
                w.tallies = kept;
                w.figures = figures;
                w.models = models;
                w.reading = false;
            }
        });
    }

    /// The model each agent last answered with, at the last read (see Tally::model).
    pub fn models(&self) -> Vec<(String, String)> {
        self.0.lock().map(|w| w.models.clone()).unwrap_or_default()
    }

    /// The figures of the last read, by agent.
    pub fn figures(&self) -> Vec<(String, Usage)> {
        self.0.lock().map(|w| w.figures.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(id: &str, input: u64, created: u64, read: u64, out: u64, side: bool) -> String {
        format!(
            "{{\"parentUuid\":\"x\",\"isSidechain\":{side},\"message\":{{\"model\":\"claude-opus-5-5\",\"id\":\"msg_{id}\",\"type\":\"message\",\"role\":\"assistant\",\"content\":[{{\"type\":\"text\",\"text\":\"a quoted \\\"usage\\\":{{\\\"output_tokens\\\":999999}}\"}}],\"usage\":{{\"input_tokens\":{input},\"cache_creation_input_tokens\":{created},\"cache_read_input_tokens\":{read},\"output_tokens\":{out},\"output_tokens_details\":{{\"thinking_tokens\":1}},\"iterations\":[{{\"input_tokens\":7,\"output_tokens\":7}}]}}}},\"type\":\"assistant\",\"timestamp\":\"2026-12-04T19:51:25.624Z\"}}\n"
        )
    }

    fn turn(stamp: &str, ms: u64) -> String {
        format!("{{\"isSidechain\":false,\"type\":\"system\",\"subtype\":\"turn_duration\",\"durationMs\":{ms},\"timestamp\":\"{stamp}\"}}\n")
    }

    #[test]
    fn large_transcript_crosses_the_pipe_in_pieces() {
        let first = reply("first", 1, 2, 3, 4, false);
        let last = reply("last", 5, 6, 7, 8, false);
        let text = format!("{first}{}é{}{last}partial", " ".repeat(PIECE - first.len() - 1), " ".repeat(PIECE));
        let mut whole = Tally::default();
        whole.feed(text.as_bytes());
        let mut split = Tally::default();
        #[cfg(not(windows))]
        split.read_pieces(|at| {
            let rest = &text.as_bytes()[at as usize..];
            Some(rest[..rest.len().min(PIECE)].to_vec())
        });
        #[cfg(windows)]
        {
            // No real transcript. Emit the same bytes in WSL and require the
            // helper itself (no one-shot fallback) to carry all three pieces.
            let script = "import sys; a,b,n,i=sys.argv[1:]; n=int(n); i=int(i); data=a.encode()+b' '*(n-len(a)-1)+bytes([195,169])+b' '*n+b.encode()+b'partial'; sys.stdout.buffer.write(data[i:i+n])";
            let reader = crate::wsl_read::Reader::default();
            split.read_pieces(|at| Some(reader.ask(&["python3", "-I", "-c", script, &first, &last, &PIECE.to_string(), &at.to_string()], std::time::Duration::from_secs(3)).unwrap().unwrap()));
        }
        assert_eq!(split.offset, (text.len() - 7) as u64);
        assert_eq!(split.out, 12);
        assert_eq!(split.usage(0, "today"), whole.usage(0, "today"));
    }

    #[test]
    fn the_model_is_kept_with_the_window_it_was_asked_for() {
        let mut t = Tally::default();
        t.feed(b"{\"type\":\"api-request\",\"betas\":[\"context-1m-2025-08-07\"]}\n");
        t.feed(reply("a", 1, 1, 1, 1, false).as_bytes());
        assert_eq!(t.model().as_deref(), Some("claude-opus-5-5[1m]"));
        t.feed(reply("b", 1, 1, 1, 1, false).replace("claude-opus-5-5", "<synthetic>").as_bytes());
        assert_eq!(t.model().as_deref(), Some("claude-opus-5-5[1m]"), "Claude Code's own words, not a model's");
        t.feed(reply("c", 1, 1, 1, 1, false).replace("claude-opus-5-5", "claude-sonnet-5-6").as_bytes());
        assert_eq!(t.model().as_deref(), Some("claude-sonnet-5-6"));
    }

    #[test]
    fn a_transcript_read_in_parts_counts_each_reply_once() {
        let mut t = Tally::default();
        assert_eq!((t.usage(0, "2026-12-04"), t.model()), (None, None));
        // one reply written as three lines, a broken line, a subagent's reply, a turn today and one long ago
        let a = reply("a", 2, 254, 190_341, 144, false);
        let now = chrono::Local::now().to_rfc3339();
        let text = format!("{a}{a}{a}{{\"type\":\"assistant\",\"usage\":{{\"input_tok\n{}{}{}", reply("s", 9, 9, 9, 50, true), turn(&now, 61_500), turn("2020-01-01T10:00:00Z", 999_000));
        // (read in two parts, the cut in the middle of a line: that line waits for the next read)
        let cut = text.len() - 40;
        t.feed(text[..cut].as_bytes());
        assert!(t.offset < cut as u64);
        let rest = &text.as_bytes()[t.offset as usize..];
        t.feed(rest);
        assert_eq!(t.offset, text.len() as u64);
        let u = t.usage(0, &today()).unwrap();
        // (the subagent's output counts, its context doesn't; the text that looks like usage doesn't)
        assert_eq!(u, Usage { context: 190_597, limit: 200_000, out: 194, working: 61 });
        assert_eq!(u.percent(), 95);
        assert_eq!(u.shown(), "95% full of 200k, 194 out, 1 min working today");
        // a new reply: the context is the newest's, the output adds up
        t.feed(reply("b", 4, 19, 191_677, 107, false).as_bytes());
        assert_eq!(t.usage(0, &today()).unwrap().out, 301);
        // past 200k: the window is taken to be a million (on that session only)
        t.feed(reply("c", 4, 19, 222_650, 10, false).as_bytes());
        assert_eq!((t.usage(0, &today()).unwrap().limit, t.usage(0, &today()).unwrap().percent()), (1_000_000, 22));
        assert_eq!(t.usage(500_000, &today()).unwrap().limit, 500_000);
    }

    #[test]
    fn figures_go_to_the_other_machine_as_one_word() {
        let u = Usage { context: 120_000, limit: 200_000, out: 5_000, working: 600 };
        let all = vec![("eevee".to_string(), u.clone()), ("mew".to_string(), Usage { limit: 1_000_000, ..u.clone() })];
        assert_eq!(packed(&all), "eevee:120000:200000:5000:600,mew:120000:1000000:5000:600");
        assert_eq!(unpacked(&packed(&all)), all);
        assert_eq!(packed(&[]), "-");
        assert!(unpacked("-").is_empty() && unpacked("bad name:1:2:3:4,x:1:0:1:1,y:1:2").is_empty());
    }

    #[test]
    fn the_window_assumed() {
        assert_eq!(limit_for("claude-opus-5-5", false, 0), 200_000);
        assert_eq!(limit_for("claude-opus-5-5[1m]", false, 0), 1_000_000);
        assert_eq!(limit_for("claude-sonnet-5-5", true, 0), 1_000_000);
        assert_eq!(limit_for("anything", true, 300_000), 300_000);
        assert_eq!((tokens(950), tokens(12_400), tokens(1_234_567)), ("950".to_string(), "12k".to_string(), "1.2M".to_string()));
    }
}

#[cfg(test)]
mod real {
    /// A real session's transcript, by hand: PINGPONG_USAGE_SESSION=<id> cargo test --lib usage::real -- --ignored --nocapture
    #[test]
    #[ignore]
    fn a_real_session() {
        let id = std::env::var("PINGPONG_USAGE_SESSION").unwrap();
        let mut t = super::Tally::default();
        let start = std::time::Instant::now();
        t.read_pieces(|offset| super::read_after(&id, offset));
        let first = start.elapsed();
        t.read_pieces(|offset| super::read_after(&id, offset));
        println!("{:?} (first read {first:?}, then {:?}; {} bytes)", t.usage(0, &super::today()), start.elapsed() - first, t.offset);
    }
}
