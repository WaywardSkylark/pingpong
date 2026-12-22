// SPDX-License-Identifier: GPL-2.0-or-later
//! What each agent can do, and how pingpong came to know it. Any program can be an agent, so most of
//! it may be unknown: a field says so, and is never guessed.
//!
//! An agent's `Caps` are put together from several, the surest first (`or` fills in only what's still
//! unknown): what its kind and its sandbox settle, what was measured, what it declared itself
//! (`pingpong caps set`), and what's known of the model it runs on (assets/models.toml).
//!
//! Both machines work it out from the chat (`of`), so they agree. What only an agent's own machine
//! knows, its window writes there (`facts`); what an agent declares is a line of its own. Both are
//! `Kind::Got` lines, which no version shows and older ones pass over.

use crate::adapter::{Adapter, ClaudeCode, Interactive, Listen};
use crate::chat::{self, Kind, Line};
use std::sync::OnceLock;

/// Where a field's value came from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Source {
    /// pingpong knows it: from how it started the agent, or from its table of models.
    Known,
    /// The agent said so itself.
    Declared,
    /// Seen in what the agent did.
    Measured,
    #[default]
    Unknown,
}

impl Source {
    pub fn word(self) -> &'static str {
        match self {
            Source::Known => "known",
            Source::Declared => "declared",
            Source::Measured => "measured",
            Source::Unknown => "unknown",
        }
    }
}

/// One thing about an agent. No value goes with `Source::Unknown`, and only with it.
#[derive(Clone, Debug, PartialEq)]
pub struct Field<T> {
    pub value: Option<T>,
    pub from: Source,
}

impl<T> Default for Field<T> {
    fn default() -> Self {
        Field { value: None, from: Source::Unknown }
    }
}

impl<T> Field<T> {
    pub fn new(value: T, from: Source) -> Self {
        Field { value: Some(value), from }
    }

    pub fn known(value: T) -> Self {
        Field::new(value, Source::Known)
    }
}

/// What an agent can do. `Caps::default()` knows nothing. A new field goes here, in `each` and in `set`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Caps {
    /// How pingpong reaches it: claude-code, interactive (`--run`), turns (`--turns`), listen.
    pub kind: Field<String>,
    /// Who runs its model ("anthropic", "openai", "local").
    pub provider: Field<String>,
    pub model: Field<String>,
    /// It changes files.
    pub edits: Field<bool>,
    /// It runs commands.
    pub runs: Field<bool>,
    /// Its commands reach the network.
    pub network: Field<bool>,
    /// It can be shown pictures.
    pub images: Field<bool>,
    /// Its model can call tools.
    pub tools: Field<bool>,
    /// Its context window, in tokens.
    pub context: Field<u64>,
    /// What it does shows as it does it, not only at the end.
    pub streaming: Field<bool>,
    /// A message reaches it while it's working, not only between jobs.
    pub midjob: Field<bool>,
    /// Its sandbox profile ("edit,no-net"); "none" without one.
    pub sandbox: Field<String>,
    /// What it may use ("memory 4 GB, 512 processes").
    pub limits: Field<String>,
}

/// The longest a value given in words may be.
const LONGEST: usize = 120;

impl Caps {
    /// Every field: its key, its value in words (None: unknown) and where that came from.
    pub fn each(&self) -> Vec<(&'static str, Option<String>, Source)> {
        let text = |f: &Field<String>| (f.value.clone(), f.from);
        let flag = |f: &Field<bool>| (f.value.map(|v| if v { "yes" } else { "no" }.to_string()), f.from);
        [
            ("kind", text(&self.kind)),
            ("provider", text(&self.provider)),
            ("model", text(&self.model)),
            ("edits", flag(&self.edits)),
            ("runs", flag(&self.runs)),
            ("network", flag(&self.network)),
            ("images", flag(&self.images)),
            ("tools", flag(&self.tools)),
            ("context", (self.context.value.map(|n| n.to_string()), self.context.from)),
            ("streaming", flag(&self.streaming)),
            ("midjob", flag(&self.midjob)),
            ("sandbox", text(&self.sandbox)),
            ("limits", text(&self.limits)),
        ]
        .into_iter()
        .map(|(key, (value, from))| (key, value, from))
        .collect()
    }

    /// Sets the field called `key` from words. Err says what's wrong with them.
    pub fn set(&mut self, key: &str, value: &str, from: Source) -> Result<(), String> {
        let value = value.trim();
        let text = || match value {
            "" => Err(format!("{key} needs a value")),
            v if v.chars().count() > LONGEST || v.chars().any(char::is_control) => Err(format!("{key} is one line of up to {LONGEST} characters")),
            v => Ok(Field::new(v.to_string(), from)),
        };
        let flag = || match value {
            "yes" => Ok(Field::new(true, from)),
            "no" => Ok(Field::new(false, from)),
            _ => Err(format!("{key} is yes or no, not \"{value}\"")),
        };
        match key {
            "kind" => self.kind = text()?,
            "provider" => self.provider = text()?,
            "model" => self.model = text()?,
            "edits" => self.edits = flag()?,
            "runs" => self.runs = flag()?,
            "network" => self.network = flag()?,
            "images" => self.images = flag()?,
            "tools" => self.tools = flag()?,
            "context" => self.context = Field::new(count(value).ok_or("context is a number of tokens: 200000, 200k or 1M")?, from),
            "streaming" => self.streaming = flag()?,
            "midjob" => self.midjob = flag()?,
            "sandbox" => self.sandbox = text()?,
            "limits" => self.limits = text()?,
            _ => return Err(format!("there's no \"{key}\"; there are {}", Caps::default().each().iter().map(|(k, ..)| *k).collect::<Vec<_>>().join(", "))),
        }
        Ok(())
    }

    /// Makes the field called `key` unknown again.
    fn clear(&mut self, key: &str) {
        let mut left = Caps::default();
        for (k, value, from) in self.each() {
            if let Some(value) = value.filter(|_| k != key) {
                let _ = left.set(k, &value, from);
            }
        }
        *self = left;
    }

    /// These, and for each field still unknown, what `other` says of it.
    pub fn or(mut self, other: &Caps) -> Caps {
        let unknown: Vec<&str> = self.each().into_iter().filter(|(_, value, _)| value.is_none()).map(|(key, ..)| key).collect();
        for (key, value, from) in other.each() {
            if let (true, Some(value)) = (unknown.contains(&key), value) {
                let _ = self.set(key, &value, from); // (its own words for it always read back)
            }
        }
        self
    }
}

/// What an agent can't declare: pingpong knows it, or it isn't so.
const OURS: [&str; 3] = ["kind", "sandbox", "limits"];

/// What this machine knows of an agent of its own. `running`: its kind as its terminal shows it;
/// `started`: how pingpong started it (None: it didn't); `window`: the context its last figures are
/// measured against (see usage::limit_for).
pub fn facts(running: &'static dyn Adapter, started: Option<&chat::Remembered>, window: Option<u64>, settings: &crate::config::Settings) -> Caps {
    let started = started.filter(|_| running.kind() != Listen.kind());
    // (how it was started is surer: its terminal shows a shell while it's starting)
    let by_command = started.map(|s| crate::adapter::started_by(if s.command.is_empty() { settings.agent_command.trim() } else { &s.command }));
    let kind = by_command.filter(|k| k.kind() != Interactive.kind()).unwrap_or(running);
    let mut caps = kind.caps();
    if let Some(s) = started {
        if let Ok(profile) = crate::sandbox::Profile::read(s.extra("sandbox")) {
            caps.sandbox = Field::known(profile.map_or("none".into(), |p| p.write()));
            if profile.is_some_and(|p| !p.edit) {
                caps.edits = Field::known(false);
            }
            if profile.is_some_and(|p| !p.net) {
                caps.network = Field::known(false);
            }
        }
        // shortcut: the settings' limits as they are now, not as when it started; keep them with the
        // agent when something decides by them
        let mut limits = crate::limits::Limits::parse(s.extra("caps")).over(crate::limits::Limits::from_settings(settings));
        // (a time limit is said only of a kind that has one)
        if kind.timeout(&crate::limits::Limits { minutes: Some(1), ..limits }).is_none() {
            limits.minutes = None;
            limits.retries = None;
        }
        let _ = caps.set("limits", &limits.shown(), Source::Known);
    }
    // (200k is only what's assumed while nothing says otherwise)
    if kind.kind() == ClaudeCode.kind() && settings.context_limit > 0 {
        caps.context = Field::known(settings.context_limit);
    } else if let Some(n) = window.filter(|n| kind.kind() == ClaudeCode.kind() && *n > 200_000) {
        caps.context = Field::new(n, Source::Measured);
    }
    caps
}

const DECLARED: &str = "caps\n";
const FACTS: &str = "caps-of\n";

/// The words of `pingpong caps set` as a line's text. "KEY=" takes back what was declared.
pub fn declared_text(words: &[String]) -> Result<String, String> {
    if words.is_empty() {
        return Err("pingpong caps set KEY=VALUE... (images=yes context=200k); KEY= takes one back".into());
    }
    let mut text = String::from(DECLARED);
    for w in words {
        let (key, value) = w.split_once('=').ok_or_else(|| format!("\"{w}\" isn't KEY=VALUE"))?;
        if OURS.contains(&key) {
            return Err(format!("{key} isn't declared: pingpong works it out"));
        }
        let known = Caps::default().each().iter().any(|(k, ..)| *k == key);
        if !(known && value.is_empty()) {
            Caps::default().set(key, value, Source::Declared)?;
        }
        text.push_str(&format!("{key}={}\n", value.trim()));
    }
    Ok(text)
}

/// The line text for what's known of this machine's agent `name`, when it isn't what the chat has.
pub fn facts_text(lines: &[Line], name: &str, mut facts: Caps) -> Option<String> {
    let before = parts(lines, name).0;
    // (a window just started hasn't read the agent's figures yet: what was measured still holds)
    if facts.context.value.is_none() && before.context.from == Source::Measured && before.kind == facts.kind {
        facts.context = before.context.clone();
    }
    let words = |c: &Caps| c.each().into_iter().filter_map(|(key, value, from)| value.map(|v| format!("{key} {} {v}\n", from.word()))).collect::<String>();
    (facts != before).then(|| format!("{FACTS}{}", words(&facts)))
}

/// What the chat has of an agent: the facts from its machine, and what it declared.
fn parts(lines: &[Line], name: &str) -> (Caps, Caps) {
    let renames = chat::renames(lines);
    let is = |who: &str, time: u64| chat::now_named(&renames, who, time) == name;
    let (mut facts, mut declared) = (Caps::default(), Caps::default());
    for l in lines.iter().filter(|l| !l.human) {
        match l.kind {
            Kind::Model if is(&l.from, l.time) && l.text != chat::PROGRAM_MODEL && l.text != "Claude Code" => {
                let words: String = l.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST).collect();
                let _ = declared.set("model", &words, Source::Declared);
            }
            Kind::Got if l.from == "pingpong" && l.text.starts_with(FACTS) && is(&l.to, l.time) => {
                facts = Caps::default();
                for f in l.text.lines().skip(1) {
                    let mut f = f.splitn(3, ' ');
                    if let (Some(key), Some(from), Some(value)) = (f.next(), f.next(), f.next()) {
                        let _ = facts.set(key, value, if from == Source::Measured.word() { Source::Measured } else { Source::Known });
                    }
                }
            }
            Kind::Got if l.text.starts_with(DECLARED) && is(&l.from, l.time) => {
                for (key, value) in l.text.lines().skip(1).filter_map(|d| d.split_once('=')).filter(|(key, _)| !OURS.contains(key)) {
                    if value.is_empty() {
                        declared.clear(key);
                    } else {
                        let _ = declared.set(key, value, Source::Declared);
                    }
                }
            }
            _ => {}
        }
    }
    (facts, declared)
}

/// What the agent `name` can do, from the chat.
pub fn of(lines: &[Line], name: &str) -> Caps {
    let (facts, declared) = parts(lines, name);
    let caps = facts.or(&declared);
    let model = caps.model.value.as_deref().map(of_model).unwrap_or_default();
    caps.or(&model)
}

#[derive(serde::Deserialize)]
struct Models {
    model: Vec<Model>,
}

#[derive(serde::Deserialize)]
struct Model {
    names: Vec<String>,
    provider: String,
    context: u64,
    images: bool,
    tools: bool,
}

/// A model's name as the table's names are written: lowercase, "-" for anything else.
pub(crate) fn plain_model(said: &str) -> String {
    said.to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
}

/// Whether what was said (see plain_model) has this name of the table in it: as whole words, and
/// "opus-5" isn't what "opus-5-9" says (a short number after it is a version).
pub(crate) fn names_model(said: &str, name: &str) -> bool {
    said.match_indices(name).any(|(i, _)| {
        let after = &said[i + name.len()..];
        let version = after.strip_prefix('-').map_or(0, |a| a.chars().take_while(char::is_ascii_digit).count());
        (i == 0 || said[..i].ends_with('-')) && (after.is_empty() || after.starts_with('-')) && !(1..=2).contains(&version)
    })
}

/// What's known of the model an agent says it runs on (see assets/models.toml).
fn of_model(said: &str) -> Caps {
    static MODELS: OnceLock<Vec<Model>> = OnceLock::new();
    let models = MODELS.get_or_init(|| toml::from_str::<Models>(include_str!("../assets/models.toml")).map(|m| m.model).unwrap_or_default());
    let said = plain_model(said);
    let best = models.iter().flat_map(|m| m.names.iter().map(move |n| (n, m))).filter(|(n, _)| names_model(&said, n)).max_by_key(|(n, _)| n.len());
    best.map_or_else(Caps::default, |(_, m)| Caps {
        provider: Field::known(m.provider.clone()),
        images: Field::known(m.images),
        tools: Field::known(m.tools),
        context: Field::known(m.context),
        ..Caps::default()
    })
}

/// One agent, a line per field, for a terminal.
pub fn shown(name: &str, machine: &str, caps: &Caps) -> String {
    let mut out = format!("{name} (on {machine})\n");
    for (key, value, from) in caps.each() {
        out += &match value {
            Some(v) => format!("  {key:<10} {v}  ({})\n", from.word()),
            None => format!("  {key:<10} unknown\n"),
        };
    }
    out
}

/// What matters of it in one line; what's unknown is left out.
pub fn short(caps: &Caps) -> String {
    let mut out: Vec<String> = [caps.kind.value.clone(), caps.model.value.clone(), caps.context.value.map(|n| format!("{} context", crate::usage::tokens(n)))].into_iter().flatten().collect();
    for (what, flag) in [("edits files", &caps.edits), ("runs commands", &caps.runs), ("network", &caps.network), ("images", &caps.images)] {
        out.extend(flag.value.map(|yes| if yes { what.to_string() } else if what.contains(' ') { format!("never {what}") } else { format!("no {what}") }));
    }
    out.extend(caps.sandbox.value.as_ref().filter(|s| *s != "none").map(|s| format!("sandbox {s}")));
    if out.is_empty() { "nothing known".into() } else { out.join(", ") }
}

/// The agents as JSON: [{"name", "machine", "caps": {KEY: {"value", "from"}}}]; unknown: null.
pub fn json(all: &[(String, String, Caps)]) -> String {
    let field = |key: &str, value: Option<String>| match (key, value) {
        (_, None) => serde_json::Value::Null,
        ("context", Some(v)) => v.parse::<u64>().unwrap_or(0).into(),
        ("kind" | "provider" | "model" | "sandbox" | "limits", Some(v)) => v.into(),
        (_, Some(v)) => (v == "yes").into(),
    };
    let one = |(name, machine, caps): &(String, String, Caps)| {
        let caps: serde_json::Map<String, serde_json::Value> = caps.each().into_iter().map(|(key, value, from)| (key.to_string(), serde_json::json!({ "value": field(key, value), "from": from.word() }))).collect();
        serde_json::json!({ "name": name, "machine": machine, "caps": caps })
    };
    serde_json::Value::from(all.iter().map(one).collect::<Vec<_>>()).to_string() + "\n"
}

/// A number of tokens: "200000", "200k", "1M". None: it isn't one, or it's none at all.
fn count(words: &str) -> Option<u64> {
    let (digits, times) = match words.strip_suffix(['k', 'K']) {
        Some(d) => (d, 1_000),
        None => words.strip_suffix(['m', 'M']).map_or((words, 1), |d| (d, 1_000_000)),
    };
    digits.parse::<u64>().ok()?.checked_mul(times).filter(|n| *n > 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A value for each key that isn't what any other source below says.
    fn full(from: Source) -> Caps {
        let mut caps = Caps::default();
        for (key, value) in [
            ("kind", "turns"), ("provider", "local"), ("model", "small one"), ("edits", "no"), ("runs", "yes"), ("network", "no"), ("images", "yes"),
            ("tools", "yes"), ("context", "32k"), ("streaming", "no"), ("midjob", "no"), ("sandbox", "edit,no-net"), ("limits", "mem 2G"),
        ] {
            caps.set(key, value, from).unwrap();
        }
        caps
    }

    #[test]
    fn every_field_is_listed_and_can_be_set() {
        assert!(Caps::default().each().iter().all(|(_, value, from)| value.is_none() && *from == Source::Unknown));
        let caps = full(Source::Declared);
        assert!(caps.each().iter().all(|(_, value, from)| value.is_some() && *from == Source::Declared));
        assert_eq!(Caps::default().or(&caps), caps, "each value's words read back as the same value");
        assert_eq!(caps.context.value, Some(32_000));
    }

    #[test]
    fn the_surer_source_wins_and_the_rest_is_filled_in() {
        let mut sure = Caps { edits: Field::known(true), ..Caps::default() };
        sure.set("context", "1M", Source::Measured).unwrap();
        let both = sure.or(&full(Source::Declared));
        assert_eq!((both.edits, both.context), (Field::known(true), Field::new(1_000_000, Source::Measured)));
        assert_eq!(both.runs, Field::new(true, Source::Declared));
    }

    #[test]
    fn what_isnt_a_value_is_refused_and_changes_nothing() {
        let mut caps = full(Source::Known);
        for (key, value) in [("edits", "maybe"), ("context", "0"), ("context", "lots"), ("context", "99999999999999999999M"), ("model", " "), ("model", "a\tb"), ("colour", "red")] {
            assert!(caps.set(key, value, Source::Declared).is_err(), "{key}={value}");
        }
        assert!(caps.set("model", &"x".repeat(LONGEST + 1), Source::Declared).is_err());
        assert_eq!(caps, full(Source::Known));
    }

    fn line(from: &str, kind: Kind, to: &str, text: &str, time: u64) -> Line {
        Line { id: format!("desk-18ee235d490f54cc-{time}"), time, from: from.into(), human: false, kind, to: to.into(), text: text.into() }
    }

    fn started(command: &str, sandbox: &str) -> chat::Remembered {
        let mut r = chat::Remembered { name: "sam".into(), dir: "/w".into(), session: String::new(), command: command.into(), extra: Vec::new() };
        r.set_extra("sandbox", sandbox);
        r
    }

    #[test]
    fn what_a_start_settles() {
        let s = crate::config::Settings::default();
        let claude = facts(&ClaudeCode, Some(&started("", "read,no-net")), Some(200_000), &s);
        assert_eq!(claude.kind, Field::known("claude-code".into()));
        assert_eq!((claude.edits, claude.network, claude.midjob), (Field::known(false), Field::known(false), Field::known(true)));
        assert_eq!(claude.context, Field::default(), "200k is only assumed");
        assert_eq!(facts(&ClaudeCode, Some(&started("", "")), Some(1_000_000), &s).context, Field::new(1_000_000, Source::Measured));
        let turns = facts(&Interactive, Some(&started("pingpong turns sam ./bot", "edit")), None, &s);
        assert_eq!((turns.kind.value.as_deref(), turns.sandbox.value.as_deref(), turns.edits, turns.midjob), (Some("turns"), Some("edit"), Field::default(), Field::known(false)));
        assert!(turns.limits.value.is_some());
        // a session pingpong didn't start: no word on its sandbox or limits
        let own = facts(&Interactive, None, None, &s);
        assert_eq!((own.kind.value.as_deref(), own.sandbox.value, own.limits.value), (Some("interactive"), None, None));
        assert_eq!(facts(&Listen, None, None, &s), Listen.caps());
        // while it's starting its terminal shows a shell: it's still what it was started as
        assert_eq!(facts(&Interactive, Some(&started("", "")), None, &s).kind, Field::known("claude-code".into()));
        assert_eq!(facts(&ClaudeCode, Some(&started("claude --model x", "")), None, &s).kind, Field::known("claude-code".into()));
    }

    #[test]
    fn both_machines_read_it_from_the_chat() {
        let s = crate::config::Settings::default();
        let known = facts(&Interactive, Some(&started("pingpong turns sam ./bot", "edit,no-net")), None, &s);
        let mut lines = vec![line("pingpong", Kind::Got, "sam", &facts_text(&[], "sam", known.clone()).unwrap(), 1)];
        assert_eq!(of(&lines, "sam"), known);
        assert_eq!(facts_text(&lines, "sam", known.clone()), None, "written once");
        assert_eq!(of(&lines, "robin"), Caps::default());

        // what it says of itself fills in the rest, and never what's known
        let words = |w: &[&str]| declared_text(&w.iter().map(|w| w.to_string()).collect::<Vec<_>>());
        lines.push(line("sam", Kind::Model, "sam", "openrouter: deepseek-v4-pro", 2));
        lines.push(line("sam", Kind::Got, "", &words(&["edits=yes", "context=64k", "provider=openrouter"]).unwrap(), 3));
        lines.push(line("sam", Kind::Got, "", "caps\nsandbox=none\nnetwork=yes\n", 4));
        let caps = of(&lines, "sam");
        assert_eq!((caps.sandbox.value.as_deref(), caps.network.value), (Some("edit,no-net"), Some(false)));
        assert_eq!((caps.edits, caps.context, caps.provider.value.as_deref()), (Field::new(true, Source::Declared), Field::new(64_000, Source::Declared), Some("openrouter")));
        assert_eq!(caps.images, Field::known(false), "from the table of models");
        lines.push(line("sam", Kind::Got, "", &words(&["context="]).unwrap(), 5));
        assert_eq!(of(&lines, "sam").context, Field::known(1_048_576), "taken back: the table's");

        // under its new name it keeps them; only pingpong's word counts as known
        lines.push(line("pingpong", Kind::Rename, "sam", "robin", 6));
        assert_eq!((of(&lines, "robin").kind, of(&lines, "sam")), (known.kind.clone(), Caps::default()));
        lines.push(line("robin", Kind::Got, "robin", "caps-of\nkind known claude-code\n", 7));
        assert_eq!(of(&lines, "robin").kind, known.kind);
        for bad in [&["kind=turns"][..], &["sandbox="], &["images"], &["images=perhaps"], &["colour="], &[]] {
            assert!(words(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn a_measured_context_outlives_a_restart_of_the_window() {
        let s = crate::config::Settings::default();
        let agent = started("", "");
        let facts = |window| facts(&ClaudeCode, Some(&agent), window, &s);
        let lines = [line("pingpong", Kind::Got, "sam", &facts_text(&[], "sam", facts(Some(1_000_000))).unwrap(), 1)];
        assert_eq!(facts_text(&lines, "sam", facts(None)), None);
    }

    #[test]
    fn a_model_is_known_by_any_of_its_names_and_a_newer_one_isnt_taken_for_it() {
        for said in ["Opus 5.6", "claude-opus-5-6", "anthropic/claude-opus-5.6", "Claude Opus 5.6 (1M context)"] {
            assert_eq!(of_model(said).context.value, Some(1_000_000), "{said}");
        }
        assert_eq!(of_model("claude-opus-4-20250514").context.value, Some(200_000), "a date isn't a version");
        assert_eq!(of_model("openai/gpt-4o-mini").provider.value.as_deref(), Some("openai"));
        for said in ["Opus 5.9", "octopus 5", "gpt-4o", "", "a small local one"] {
            assert_eq!(of_model(said), Caps::default(), "{said}");
        }
    }

    #[test]
    fn it_is_shown_in_full_in_a_line_and_as_json() {
        let caps = full(Source::Declared);
        let all = shown("sam", "desk", &caps);
        assert!(all.contains("context    32000  (declared)") && shown("sam", "desk", &Caps::default()).contains("images     unknown"), "{all}");
        assert_eq!(short(&caps), "turns, small one, 32k context, never edits files, runs commands, no network, images, sandbox edit,no-net");
        assert_eq!(short(&Caps::default()), "nothing known");
        let v: serde_json::Value = serde_json::from_str(&json(&[("sam".into(), "desk".into(), caps), ("robin".into(), "desk".into(), Caps::default())])).unwrap();
        assert_eq!(v[0]["caps"]["images"], serde_json::json!({ "value": true, "from": "declared" }));
        assert_eq!((&v[0]["caps"]["context"]["value"], &v[1]["caps"]["context"]["value"]), (&serde_json::json!(32000), &serde_json::Value::Null));
    }
}
