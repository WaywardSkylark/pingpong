// SPDX-License-Identifier: GPL-2.0-or-later
//! What differs between the kinds of agent, behind one interface: how one is started, stopped and
//! ended, how a message reaches it, whether it's working, and what it can do. The rest of pingpong
//! asks the agent's `Adapter` and doesn't look at which program it is.
//!
//! A new kind is one `impl Adapter` (in a file of its own) with its tests, and a line in `KINDS`.
//! Only `kind` and `starts` have to be written: the rest is what any program in a terminal gets.

use crate::caps::{Caps, Field};
use crate::chat::{self, Kind, Launch, Line, Pumped, Remembered};
use crate::limits::Limits;
use std::path::Path;
use std::time::Duration;

/// What an agent is doing, as far as its kind can tell.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum State {
    /// Waiting for something to do, or its terminal can't be read.
    Idle,
    Working,
    /// A dialog in its terminal waits for a key.
    Dialog,
}

/// An agent about to be started.
pub struct Start<'a> {
    pub name: &'a str,
    pub launch: &'a Launch,
    /// The session it had when it last ran; empty: none.
    pub session: &'a str,
    /// The model it last used, where pingpong keeps it; empty: its program's own choice.
    pub model: &'a str,
}

/// What its tmux session runs: a script for sh, with $0, $1 and so on; and the session it's
/// remembered with (empty when its kind has none).
pub struct Begin {
    pub script: String,
    pub args: Vec<String>,
    pub session: String,
}

pub trait Adapter: Sync {
    /// The kind, in a word.
    fn kind(&self) -> &'static str;

    /// Whether this command (empty: Claude Code) starts an agent of this kind.
    fn starts(&self, command: &str) -> bool;

    /// Whether a running agent is of this kind: `command` is what it was started with (empty:
    /// nothing of its own), `pane` the program its terminal shows (None: it couldn't be asked).
    fn runs(&self, command: &str, _pane: Option<&str>) -> bool {
        self.starts(command)
    }

    /// What `pingpong agent check` says an agent started this way runs.
    fn shown(&self, launch: &Launch) -> String {
        format!("{} (not Claude Code: messages are typed in when its screen has been still a moment)", launch.program_line())
    }

    /// Variables of the environment it's always given though their names say secret (by commas).
    fn own_secrets(&self) -> &'static str {
        ""
    }

    fn begin(&self, start: &Start) -> Begin {
        Begin { script: start.launch.program_line().to_string(), args: Vec::new(), session: String::new() }
    }

    /// Called once its session is there: gives it the model it last used (one whose model pingpong can
    /// only type in), and tells it who it is.
    fn begun(&self, start: &Start, _begin: &Begin) {
        if let (Some(command), false) = (model_command(start.name), start.model.is_empty()) {
            to_inbox(start.name, "model", format!("{command} {}", start.model));
        }
        welcome(start.name);
    }

    /// Ends what it's doing now; it stays, and waits for what to do instead.
    fn stop(&self, name: &str) -> Result<(), String> {
        chat::press_esc(name)
    }

    /// Ends the agent.
    fn kill(&self, name: &str) -> Result<(), String> {
        chat::end_session(name)
    }

    /// Hands over what's due of the messages waiting in its inbox (`unread`, never empty), if it can
    /// take them now. There's no prompt to recognise in a program pingpong doesn't know, so the honest
    /// guess is that it waits for input once its screen has stopped changing; then the oldest message
    /// is typed in full, and the next when it's still again.
    fn deliver(&self, dir: &Path, name: &str, unread: &[Line]) -> Pumped {
        chat::set_nudged(name, None);
        if !chat::pane(name).is_ok_and(|screen| chat::quiet(name, &screen)) {
            return Pumped::Waiting;
        }
        // (out of the inbox first, so `pingpong inbox` meanwhile can't show it too; back if typing fails)
        let Ok(claimed) = chat::inbox_take_one(dir, name, &unread[0].id) else {
            return Pumped::Waiting;
        };
        if chat::deliver_pasted(name, &self.typed(&claimed)).is_err() {
            if let Err(e) = chat::inbox_put_back(dir, name, &claimed) { eprintln!("could not restore {name}’s message: {e}"); }
            return Pumped::Waiting;
        }
        // (what was typed changes the screen: the next waits for it to settle)
        chat::forget_screen(name);
        Pumped::Typed
    }

    /// A message as it's typed in.
    fn typed(&self, line: &Line) -> String {
        chat::as_typed(line)
    }

    /// Whether a message can reach it while it works. One that can't is a program that answers what
    /// it's given: it isn't told that tasks were closed or merged.
    fn mid_job(&self) -> bool {
        false
    }

    /// One whose screen is still moving counts as working.
    fn state(&self, name: &str) -> State {
        if chat::pane(name).is_ok_and(|screen| !chat::quiet(name, &screen)) { State::Working } else { State::Idle }
    }

    /// Whether `state` can be relied on, so that the health check asks after it when it goes quiet.
    fn watched(&self) -> bool {
        false
    }

    /// Switches the model it runs on, and returns the new one's name; Err says why it didn't. It may
    /// take minutes: a working agent is waited for. A program pingpong doesn't know has no way to, unless
    /// whoever started it said what to type (`--model-command`).
    fn set_model(&self, name: &str, model: &str) -> Result<String, String> {
        let command = model_command(name).ok_or(SETS_ITSELF)?;
        chat::type_when(name, &format!("{command} {model}"), PATIENCE, |screen| chat::quiet(name, screen), || {
            chat::forget_screen(name);
            chat::remember_extra(name, "model", model);
            Ok(model.into())
        })
    }

    /// Looked at every few seconds: whether the model it was started with is refused. It's put on its
    /// program's default then, and this is what the chat says of it.
    fn refused(&self, _name: &str) -> Option<String> {
        None
    }

    /// What the kind settles by itself, whatever program it is (see caps.rs for the rest): what
    /// isn't sure stays unknown.
    fn caps(&self) -> Caps {
        Caps { kind: Field::known(self.kind().into()), streaming: Field::known(true), midjob: Field::known(self.mid_job()), ..Caps::default() }
    }

    /// The Claude Code session whose transcript says what it used (see usage.rs); None: not known.
    fn transcript(&self, _agent: &Remembered) -> Option<String> {
        None
    }

    /// How long it may take over one message; None: as long as it likes.
    fn timeout(&self, _limits: &Limits) -> Option<Duration> {
        None
    }
}

impl PartialEq for dyn Adapter {
    fn eq(&self, other: &Self) -> bool {
        self.kind() == other.kind()
    }
}

impl std::fmt::Debug for dyn Adapter {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.kind())
    }
}

/// A line from pingpong itself for an agent's inbox, typed as it is. It takes the place of an earlier
/// one of the same sort that still waits there (an agent started twice is welcomed once).
fn to_inbox(name: &str, what: &str, text: String) {
    let _ = chat::inbox_drop(&chat::inbox_dir(), name, &format!("{what}-{name}-"));
    let l = Line { id: format!("{what}-{name}-{}", chat::now()), time: chat::now(), from: "pingpong".into(), human: false, kind: Kind::Say, to: name.into(), text };
    let _ = chat::inbox_add(&chat::inbox_dir(), name, &l);
}

/// Tells another program who it is. It has no hooks, so its notebook, if it kept one before, comes with it.
fn welcome(name: &str) {
    chat::set_told(name, Some(crate::instructions::INSTRUCTIONS_VERSION));
    let notes: String = chat::notes_shown(&chat::notes_dir(), name, true).lines().map(|l| format!(" {l}")).collect();
    to_inbox(name, "welcome", crate::instructions::welcome(name, false) + &notes);
}

/// How long a model switch waits for an agent to be done with what it's doing.
const PATIENCE: Duration = Duration::from_secs(600);

const SETS_ITSELF: &str = "this program sets its model itself (pingpong agent start NAME --model-command \"COMMAND\" says how pingpong can)";

/// What the agent's person said switches its model (`--model-command`).
fn model_command(name: &str) -> Option<String> {
    chat::remembered().iter().find(|a| a.name == name).map(|a| a.extra("model-command").to_string()).filter(|c| !c.is_empty())
}

/// Every kind started in a terminal. The first that says yes is the agent's, and Interactive takes any program.
const KINDS: &[&dyn Adapter] = &[
    #[cfg(test)]
    &tests::Kite,
    &ClaudeCode,
    &Turns,
    &Interactive,
];

/// The kind of agent this command starts (empty: Claude Code).
pub fn started_by(command: &str) -> &'static dyn Adapter {
    KINDS.iter().copied().find(|k| k.starts(command)).unwrap_or(&Interactive)
}

/// The kind of a running agent (see `Adapter::runs`).
fn running(command: &str, pane: Option<&str>) -> &'static dyn Adapter {
    KINDS.iter().copied().find(|k| k.runs(command, pane)).unwrap_or(&Interactive)
}

/// The kind of the agent `name` on this machine.
pub fn of(name: &str) -> &'static dyn Adapter {
    let pane = chat::pane_command(name).filter(|p| !p.is_empty());
    if pane.is_none() && !chat::agents().iter().any(|a| a == name) {
        return &Listen;
    }
    let command = chat::remembered().into_iter().find(|a| a.name == name).map(|a| a.command).unwrap_or_default();
    running(&command, pane.as_deref())
}

/// Claude Code: its prompt, its dialogs and its hooks are known.
pub struct ClaudeCode;

impl Adapter for ClaudeCode {
    fn kind(&self) -> &'static str {
        "claude-code"
    }

    fn starts(&self, command: &str) -> bool {
        command.is_empty()
    }

    /// (told by its pane alone: one started as a command of the person's own has the same prompt)
    fn runs(&self, _command: &str, pane: Option<&str>) -> bool {
        chat::is_claude_code(pane)
    }

    fn shown(&self, launch: &Launch) -> String {
        if launch.bypass() { "Claude Code, permission checks bypassed" } else { "Claude Code, asking for permissions" }.into()
    }

    fn own_secrets(&self) -> &'static str {
        crate::redact::CLAUDE_SIGN_IN
    }

    /// An agent is a Remote Control session (it can be reached from claude.ai/code and the phone app
    /// too), with permission checks bypassed (it acts on an order without asking) unless the person
    /// chose otherwise. Its session is kept with its name: a restart goes on with that conversation.
    fn begin(&self, start: &Start) -> Begin {
        let name = start.name;
        let session = if start.session.is_empty() { chat::new_session_id() } else { start.session.to_string() };
        let bypass = if start.launch.bypass() { chat::BYPASS_FLAG } else { "" };
        let args = [name, &session, &chat::restarted(name), &crate::instructions::welcome(name, true), bypass, chat::NOTES_HOOK, start.model].map(String::from).to_vec();
        Begin { script: chat::LAUNCH.into(), args, session }
    }

    fn begun(&self, start: &Start, _begin: &Begin) {
        // (a resumed agent already has its conversation: it keeps the version it had and hears the changes)
        if start.session.is_empty() {
            chat::set_told(start.name, Some(crate::instructions::INSTRUCTIONS_VERSION));
        }
        chat::answer_trust(start.name);
    }

    /// A lone short message is typed in full, otherwise a note of how many wait (once for each batch).
    fn deliver(&self, dir: &Path, name: &str, unread: &[Line]) -> Pumped {
        chat::deliver_at_prompt(dir, name, unread)
    }

    fn mid_job(&self) -> bool {
        true
    }

    /// By its own list of models, for this session only: "/model NAME" would also make it the default
    /// of every new session on this machine. Kept for its next start.
    fn set_model(&self, name: &str, model: &str) -> Result<String, String> {
        let now = Self::choose(name, model, PATIENCE)?;
        chat::remember_extra(name, "model", &Self::id_of(&now));
        Ok(now)
    }

    /// (only a model pingpong gave it, and once: what's kept is forgotten first)
    fn refused(&self, name: &str) -> Option<String> {
        let model = chat::remembered().iter().find(|a| a.name == name)?.extra("model").to_string();
        if model.is_empty() || !Self::refuses(&chat::pane(name).ok()?, &model) {
            return None;
        }
        chat::remember_extra(name, "model", "");
        Some(match Self::choose(name, "default", Duration::from_secs(10)) {
            Ok(now) => {
                to_inbox(name, "model", format!("[chat: from pingpong] The model you ran on ({model}) was refused, so what you were last told went unanswered. You run on {now} now. Run pingpong inbox, and go on with what you were doing."));
                format!("{name}'s model {model} is refused (gone, or not for this account): it runs on the default, {now}, now")
            }
            Err(why) => format!("{name}'s model {model} is refused (gone, or not for this account), and it couldn't be put on the default: {why}. Look at its terminal"),
        })
    }

    fn state(&self, name: &str) -> State {
        match chat::pane(name) {
            Ok(screen) if screen.contains("esc to interrupt") => State::Working,
            Ok(screen) if chat::at_dialog(&screen) => State::Dialog,
            _ => State::Idle,
        }
    }

    fn watched(&self) -> bool {
        true
    }

    fn caps(&self) -> Caps {
        let yes = || Field::known(true);
        Caps { kind: Field::known(self.kind().into()), edits: yes(), runs: yes(), network: yes(), streaming: yes(), midjob: yes(), ..Caps::default() }
    }

    /// (one started as a command of the person's own has a session pingpong doesn't know)
    fn transcript(&self, agent: &Remembered) -> Option<String> {
        agent.command.is_empty().then(|| agent.session.clone())
    }
}

impl ClaudeCode {
    /// The rows of its list of models: whether each is the marked one, its name, and what's said of it.
    fn models(screen: &str) -> Vec<(bool, &str, &str)> {
        let row = |line: &'_ str| -> Option<(bool, usize, usize)> {
            let t = line.trim_start();
            let marked = t.starts_with('❯');
            let t = t.trim_start_matches('❯').trim_start();
            let (number, rest) = t.split_once(". ")?;
            number.parse::<u32>().ok()?;
            let from = line.len() - rest.len();
            // (the columns are apart by two spaces at least)
            Some((marked, from, from + rest.find("  ")?))
        };
        let Some(at) = screen.rfind("Select model") else { return Vec::new() };
        screen[at..].lines().filter_map(|l| row(l).map(|(marked, a, b)| (marked, l[a..b].trim_end_matches([' ', '✔']), l[b..].trim()))).collect()
    }

    /// The row that is `model`: by its name there ("opus"), its version ("Opus 5.6"), or its id
    /// ("claude-opus-5-6").
    fn row_of(rows: &[(bool, &str, &str)], model: &str) -> Option<usize> {
        let plain = |s: &str| s.to_lowercase().chars().filter(char::is_ascii_alphanumeric).collect::<String>();
        let wanted = plain(model);
        let wanted = wanted.strip_prefix("claude").unwrap_or(&wanted);
        rows.iter().position(|(_, name, about)| plain(name) == wanted || (wanted == "default" && plain(name).starts_with(wanted)) || plain(about.split(" · ").next().unwrap_or("")) == wanted)
    }

    /// Its "Switch model?" question, with yes marked (it asks when the conversation is cached for the
    /// model it had): the only question that's answered here.
    fn asks_to_switch(screen: &str) -> bool {
        screen.rfind("Switch model?").is_some_and(|at| screen[at..].lines().any(|l| l.trim_start().starts_with("❯ 1. Yes, switch to")))
    }

    /// Switches to `model`, once it's idle at an empty prompt (`wait` at most).
    fn choose(name: &str, model: &str, wait: Duration) -> Result<String, String> {
        let empty = |screen: &str| chat::ready_prompt(&chat::strip_codes(screen)) && chat::prompt_input(screen).is_some_and(|typed| typed.is_empty());
        chat::type_when(name, "/model", wait, empty, || {
            Self::pick(name, model).inspect_err(|_| {
                // (whatever is open is closed: no choice is made)
                if chat::pane(name).is_ok_and(|s| !chat::ready_prompt(&s)) {
                    let _ = chat::press_esc(name);
                }
            })
        })
    }

    /// A version's id, as --model takes it: "Opus 5.6" is "claude-opus-5-6".
    fn id_of(version: &str) -> String {
        let words: Vec<String> = version.split(|c: char| !c.is_ascii_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_lowercase).collect();
        format!("claude-{}", words.join("-"))
    }

    /// Whether it says that `model` is refused.
    fn refuses(screen: &str, model: &str) -> bool {
        // (the line is wrapped where the terminal ends)
        screen.split_whitespace().collect::<String>().contains(&format!("issuewiththeselectedmodel({model})"))
    }

    /// Looks at its terminal until `done` finds what it looks for there.
    fn see<T>(name: &str, what: &str, mut done: impl FnMut(&str) -> Option<T>) -> Result<T, String> {
        for _ in 0..50 {
            if let Some(found) = done(&chat::pane(name)?) {
                return Ok(found);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err(format!("{what} didn't show in its terminal"))
    }

    /// In its list of models, just opened: marks `model` and takes it for this session only.
    fn pick(name: &str, model: &str) -> Result<String, String> {
        const HERE: &str = "s to use this session only";
        let rows = |screen: &str| Self::models(screen).iter().map(|(marked, name, _)| (*marked, name.to_string())).collect::<Vec<_>>();
        let (listed, target) = Self::see(name, "its list of models", |screen| screen.contains(HERE).then(|| (rows(screen), Self::row_of(&Self::models(screen), model))))?;
        let names = listed.iter().map(|(_, n)| n.as_str()).collect::<Vec<_>>().join(", ");
        let target = target.ok_or_else(|| format!("{model} isn't in its list ({names})"))?;
        let marked = listed.iter().position(|(m, _)| *m).ok_or("no model is marked in its list")?;
        for _ in 0..target.abs_diff(marked) {
            chat::press(name, &[if target > marked { "Down" } else { "Up" }])?;
        }
        Self::see(name, "the model, marked in its list,", |screen| (screen.contains(HERE) && rows(screen).get(target).is_some_and(|(m, _)| *m)).then_some(()))?;
        chat::press(name, &["s"])?;
        let asked = Self::see(name, "its prompt", |screen| if Self::asks_to_switch(screen) { Some(true) } else { chat::ready_prompt(screen).then_some(false) })?;
        if asked {
            chat::press(name, &["Enter"])?;
        }
        Self::see(name, "the switch", |screen| chat::ready_prompt(screen).then(|| Self::switched(screen))?)
    }

    /// The model it says it was switched to, last of all.
    fn switched(screen: &str) -> Option<String> {
        let said = &screen[screen.rfind("Set model to ")? + "Set model to ".len()..];
        Some(said.lines().next()?.split(" for this").next()?.split(" (").next()?.trim().to_string())
    }
}

/// Another program that takes what's typed into its terminal (`--run`).
pub struct Interactive;

impl Adapter for Interactive {
    fn kind(&self) -> &'static str {
        "interactive"
    }

    fn starts(&self, _command: &str) -> bool {
        true
    }
}

/// A program run once for each message (`--turns`): `pingpong turns` runs in its terminal (see
/// turns.rs), takes what's typed there, and ends the run that's going when Esc comes in.
pub struct Turns;

impl Turns {
    const COMMAND: &'static str = "pingpong turns ";

    /// The command an agent of this kind is started with, to run `program` once for each message.
    pub fn command(name: &str, program: &str) -> String {
        format!("{}{name} {program}", Self::COMMAND)
    }

    /// pingpong's own helpers that switch their agent's model: run as `HELPER ask NAME` for a message,
    /// and `HELPER model NAME MODEL` for that.
    const SWITCHING: &[&str] = &["pingpong-api", "pingpong-codex"];

    /// The shell command that switches the model of what `command` runs, the model as its $0, when
    /// that's one of these helpers.
    fn helper_model(command: &str) -> Option<String> {
        let (_, program) = command.strip_prefix(Self::COMMAND)?.split_once(' ')?;
        let (helper, name) = program.strip_prefix(crate::turns::STAY).unwrap_or(program).trim_start().rsplit_once(" ask ")?;
        let file = helper.trim_end_matches(['"', '\'']).rsplit('/').next()?;
        Self::SWITCHING.contains(&file).then(|| format!("{helper} model {name} \"$0\""))
    }

    /// Runs what switches a model, in the agent's folder, as its message runs are.
    fn switch(script: &str, model: &str, dir: &str) -> Result<String, String> {
        let mut c = chat::agent_shell(&format!("cd \"$1\" || exit 1\n{script}"));
        c.args([model, dir]);
        let ran = crate::limits::run(c, Some(Duration::from_secs(60)), 1000, &Default::default()).map_err(|e| e.to_string())?;
        let said = if ran.err.trim().is_empty() { ran.out } else { ran.err };
        if ran.ok { Ok(model.into()) } else { Err(if ran.late { "its command didn't end within a minute".into() } else { said.trim().to_string() }) }
    }
}

impl Adapter for Turns {
    fn kind(&self) -> &'static str {
        "turns"
    }

    fn starts(&self, command: &str) -> bool {
        command.starts_with(Self::COMMAND)
    }

    /// (what its model is, its program keeps)
    fn begun(&self, start: &Start, _begin: &Begin) {
        welcome(start.name);
    }

    /// Its session says so itself; one from an older version is judged by whether its screen moves.
    fn state(&self, name: &str) -> State {
        let Ok(screen) = chat::pane(name) else { return State::Idle };
        if crate::turns::at_work(&screen).unwrap_or_else(|| !chat::quiet(name, &screen)) { State::Working } else { State::Idle }
    }

    /// (the id lets it know a message it was run for already)
    fn typed(&self, line: &Line) -> String {
        chat::with_id(&chat::as_typed(line), &line.id)
    }

    /// By a command, run beside it: the next message's run finds the new model.
    fn set_model(&self, name: &str, model: &str) -> Result<String, String> {
        let (command, dir) = chat::remembered().into_iter().find(|a| a.name == name).map(|a| (a.command, a.dir)).unwrap_or_default();
        let script = model_command(name).map(|c| format!("{c} \"$0\"")).or_else(|| Turns::helper_model(&command)).ok_or(SETS_ITSELF)?;
        Turns::switch(&script, model, &dir)
    }

    /// (what it does is said when a run is over)
    fn caps(&self) -> Caps {
        Caps { kind: Field::known(self.kind().into()), streaming: Field::known(false), midjob: Field::known(false), ..Caps::default() }
    }

    fn timeout(&self, limits: &Limits) -> Option<Duration> {
        limits.minutes.filter(|m| *m > 0).map(|m| Duration::from_secs(m * 60))
    }
}

/// A session pingpong didn't start (`pingpong listen NAME`): it fetches its messages itself, and
/// there's no terminal to type into or to end.
pub struct Listen;

impl Adapter for Listen {
    fn kind(&self) -> &'static str {
        "listen"
    }

    fn starts(&self, _command: &str) -> bool {
        false
    }

    fn stop(&self, name: &str) -> Result<(), String> {
        Err(format!("pingpong didn't start {name}'s session, so it can't stop it"))
    }

    fn kill(&self, name: &str) -> Result<(), String> {
        Err(format!("pingpong didn't start {name}'s session, so it can't end it"))
    }

    fn set_model(&self, _name: &str, _model: &str) -> Result<String, String> {
        Err("pingpong didn't start its session: its model is set there".into())
    }

    fn deliver(&self, _dir: &Path, _name: &str, _unread: &[Line]) -> Pumped {
        Pumped::Waiting
    }

    fn state(&self, _name: &str) -> State {
        State::Idle
    }

    fn caps(&self) -> Caps {
        Caps { kind: Field::known(self.kind().into()), ..Caps::default() }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kind only the tests know: this is all a new one takes (and its line in KINDS).
    pub struct Kite;

    impl Adapter for Kite {
        fn kind(&self) -> &'static str {
            "kite"
        }

        fn starts(&self, command: &str) -> bool {
            command.starts_with("kite-agent ")
        }

        fn typed(&self, line: &Line) -> String {
            format!("kite: {}", chat::as_typed(line))
        }

        fn mid_job(&self) -> bool {
            true
        }
    }

    fn line(text: &str) -> Line {
        Line { id: "desk-18f385d590fc1201-9".into(), time: 0, from: "sam".into(), human: false, kind: Kind::Order, to: "robin".into(), text: text.into() }
    }

    fn agent(command: &str) -> Remembered {
        Remembered { name: "robin".into(), dir: String::new(), session: "abc".into(), command: command.into(), extra: Vec::new() }
    }

    #[test]
    fn each_kind_is_known_by_its_command_and_its_pane() {
        for (command, kind) in [("", "claude-code"), ("aider --yes", "interactive"), ("claude --model x", "interactive"), ("pingpong turns robin cat", "turns"), ("kite-agent fast", "kite")] {
            assert_eq!(started_by(command).kind(), kind, "{command}");
        }
        for (command, pane, kind) in [
            ("", Some("claude"), "claude-code"),
            ("", Some("2.1.0"), "claude-code"),
            // (the person's own command, or the settings' program, which isn't kept with the agent)
            ("claude --model x", Some("claude"), "claude-code"),
            ("", Some("aider"), "interactive"),
            ("aider --yes", Some("aider"), "interactive"),
            ("pingpong turns robin cat", Some("pingpong"), "turns"),
            // (couldn't be asked: wait for a prompt, rather than type into a dialog)
            ("pingpong turns robin cat", None, "claude-code"),
            ("kite-agent fast", Some("node"), "kite"),
        ] {
            assert_eq!(running(command, pane).kind(), kind, "{command} in {pane:?}");
        }
        assert_eq!(started_by(&Turns::command("robin", "python3 bot.py")).kind(), "turns");
    }

    #[test]
    fn claude_code_is_started_with_its_session_and_its_hooks() {
        let launch = Launch::Claude { bypass: false };
        let new = ClaudeCode.begin(&Start { name: "robin", launch: &launch, session: "", model: "" });
        assert_eq!((new.args[0].as_str(), new.args[1] == new.session, new.args[4].as_str(), new.args[5].as_str()), ("robin", true, "", chat::NOTES_HOOK));
        assert_eq!(new.session.len(), 36);
        let again = ClaudeCode.begin(&Start { name: "robin", launch: &Launch::Claude { bypass: true }, session: &new.session, model: "claude-haiku-5-5" });
        assert_eq!((again.session, again.args[4].as_str()), (new.session, chat::BYPASS_FLAG));
        assert_eq!((new.args[6].as_str(), again.args[6].as_str()), ("", "claude-haiku-5-5"));
        assert!(ClaudeCode.mid_job() && ClaudeCode.watched());
        assert_eq!(ClaudeCode.transcript(&agent("")), Some("abc".into()));
        assert_eq!(ClaudeCode.transcript(&agent("claude --model x")), None);
        assert!(launch.keeps("X").starts_with(crate::redact::CLAUDE_SIGN_IN));
    }

    const LIST: &str = "❯ hi\n● hello there\n  1. a list. of its own  here\n▔▔▔▔▔▔▔▔\n  Select model\n  Your pick is the default for new sessions. For other models, use --model.\n
    1. Default (recommended)  Use the default model (currently Opus 5.6) · $4/$20 per Mtok
  ❯ 2. Opus ✔                 Opus 5.6 · For complex work and everyday tasks · $4/$20 per Mtok
    3. Fable                  Fable 5.2 · For your toughest challenges · $8/$40 per Mtok
    4. Sonnet                 Sonnet 5.6 · Most efficient for simpler tasks · $2/$10 per Mtok

  ◐ Medium effort (default) ←/→ to adjust\n\n  ↑/↓ to navigate · s to use this session only · enter to save · esc to cancel\n";

    #[test]
    fn claude_codes_list_of_models_is_read() {
        let rows = ClaudeCode::models(LIST);
        assert_eq!(rows.iter().map(|(m, n, _)| (*m, *n)).collect::<Vec<_>>(), [(false, "Default (recommended)"), (true, "Opus"), (false, "Fable"), (false, "Sonnet")]);
        for (model, row) in [("opus", Some(1)), ("Sonnet", Some(3)), ("claude-sonnet-5-6", Some(3)), ("sonnet-5.6", Some(3)), ("claude-sonnet-5", None), ("opus[1m]", None), ("gpt-4o", None), ("default", Some(0))] {
            assert_eq!(ClaudeCode::row_of(&rows, model), row, "{model}");
        }
        assert!(ClaudeCode::models("❯ 1. Yes, switch to it  now").is_empty());
    }

    #[test]
    fn only_the_question_about_the_switch_is_answered() {
        let ask = "  Switch model?\n  Your next response will be slower and use more tokens\n\n  ❯ 1. Yes, switch to Sonnet 5.6\n    2. No, go back\n\n  enter to confirm · esc to cancel\n";
        assert!(ClaudeCode::asks_to_switch(ask));
        assert!(!ClaudeCode::asks_to_switch(&ask.replace("❯ 1. Yes", "  1. Yes").replace("  2. No", "❯ 2. No")));
        assert!(!ClaudeCode::asks_to_switch("Do you want to proceed?\n ❯ 1. Yes\n   2. No\n") && !ClaudeCode::asks_to_switch(LIST));
        let said = "❯ /model\n  ⎿  Set model to Opus 5.6 for this session only\n❯ /model\n  ⎿  Set model to Sonnet 5.6 for this session only\n";
        assert_eq!(ClaudeCode::switched(said).as_deref(), Some("Sonnet 5.6"));
        assert_eq!(ClaudeCode::id_of("Sonnet 5.6"), "claude-sonnet-5-6");
        let refusal = "∷ There's an issue with the selected model (claude-opus-4\n  -1). It may not exist or you may not have access to it.\n";
        assert!(ClaudeCode::refuses(refusal, "claude-opus-4-1") && !ClaudeCode::refuses(refusal, "claude-opus-4") && !ClaudeCode::refuses(refusal, "claude-opus-5-6"));
    }

    /// Against a real Claude Code, in the tmux session pp-NAME: run only when PINGPONG_TEST_CLAUDE is
    /// that NAME (with a TMUX_TMPDIR of its own, and an API stand-in behind it).
    #[test]
    fn a_real_claude_code_is_switched() {
        let Ok(name) = std::env::var("PINGPONG_TEST_CLAUDE") else { return };
        assert!(ClaudeCode.set_model(&name, "no-such-model").unwrap_err().contains("isn't in its list (Default"));
        for model in ["sonnet", "haiku", "claude-opus-5-6"] {
            let now = ClaudeCode.set_model(&name, model).unwrap();
            assert_eq!(ClaudeCode::row_of(&[(false, "", now.as_str())], &format!("claude-{}", now.replace(' ', "-"))), Some(0));
            assert!(now.to_lowercase().contains(model.trim_start_matches("claude-").split('-').next().unwrap()), "{now}");
        }
        assert_eq!(ClaudeCode.state(&name), State::Idle);
        assert_eq!(chat::remembered().iter().find(|a| a.name == name).unwrap().extra("model"), "claude-opus-5-6");
        assert_eq!(ClaudeCode.refused(&name), None);
    }

    /// The same, for a session (PINGPONG_TEST_REFUSED) started with a model that's refused, which is
    /// what the agents file has for it.
    #[test]
    fn a_real_claude_code_with_a_refused_model_gets_the_default() {
        let Ok(name) = std::env::var("PINGPONG_TEST_REFUSED") else { return };
        let said = ClaudeCode.refused(&name).unwrap();
        assert!(said.contains("is refused") && said.contains("it runs on the default, "), "{said}");
        assert_eq!(ClaudeCode.refused(&name), None, "once");
        assert!(chat::inbox_unread(&chat::inbox_dir(), &name)[0].text.contains("was refused"));
    }

    #[test]
    fn another_program_is_started_as_it_is_and_typed_to() {
        let launch = Launch::Other("aider --yes".into());
        let begin = Interactive.begin(&Start { name: "robin", launch: &launch, session: "abc", model: "" });
        assert_eq!((begin.script.as_str(), begin.args.len(), begin.session.as_str()), ("aider --yes", 0, ""));
        assert_eq!(Interactive.typed(&line("build it")), chat::as_typed(&line("build it")));
        assert!(!Interactive.mid_job() && !Interactive.watched() && Interactive.transcript(&agent("")).is_none());
        assert_eq!(launch.keeps("X"), "X");
    }

    #[test]
    fn a_turns_agent_gets_the_id_and_a_time_limit() {
        let typed = Turns.typed(&line("build it"));
        assert_eq!(chat::split_id(&typed), (chat::as_typed(&line("build it")).as_str(), Some("desk-18f385d590fc1201-9")));
        let limits = |minutes| Limits { minutes, ..Limits::default() };
        assert_eq!([Some(2), Some(0), None].map(|m| Turns.timeout(&limits(m))), [Some(Duration::from_secs(120)), None, None]);
        assert_eq!(Interactive.timeout(&limits(Some(2))), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_turns_agents_model_is_switched_by_a_command() {
        assert_eq!(Turns::helper_model("pingpong turns robin /home/you/.local/bin/pingpong-api ask robin").unwrap(), "/home/you/.local/bin/pingpong-api model robin \"$0\"");
        assert_eq!(Turns::helper_model("pingpong turns robin --stay pingpong-codex ask robin").unwrap(), "pingpong-codex model robin \"$0\"");
        assert_eq!(Turns::helper_model("pingpong turns robin python3 bot.py"), None);
        assert_eq!(Turns::helper_model("pingpong turns robin my-pingpong-api ask robin"), None);
        assert_eq!(Turns.set_model("nobody-by-this-name", "x"), Err(SETS_ITSELF.into()));
        // (the model is one word to it, whatever is in it)
        assert_eq!(Turns::switch("[ \"$0\" = 'a b' ]", "a b", "/"), Ok("a b".into()));
        assert_eq!(Turns::switch("echo no such model >&2; exit 1", "x", "/"), Err("no such model".into()));
        // (where the agent is, not where the window was started)
        assert_eq!(Turns::switch("[ \"$PWD\" = / ]", "x", "/"), Ok("x".into()));
        assert_eq!(Interactive.set_model("nobody-by-this-name", "x"), Err(SETS_ITSELF.into()));
        assert!(Listen.set_model("robin", "x").is_err());
    }

    #[test]
    fn a_listener_is_left_to_fetch_its_messages() {
        assert_eq!(Listen.deliver(Path::new("/nowhere"), "robin", &[line("build it")]), Pumped::Waiting);
        assert_eq!(Listen.state("robin"), State::Idle);
        assert_eq!(Listen.caps(), Caps { kind: Field::known("listen".into()), ..Caps::default() });
        assert!(Listen.stop("robin").is_err() && Listen.kill("robin").is_err());
        assert!(!KINDS.iter().any(|k| k.kind() == "listen"), "nothing starts one");
    }

    #[test]
    fn a_new_kind_is_one_impl() {
        let kite = Launch::from("kite-agent fast", "", None).unwrap();
        assert_eq!(kite.adapter().kind(), "kite");
        assert_eq!(kite.adapter().begin(&Start { name: "robin", launch: &kite, session: "", model: "" }).script, "kite-agent fast");
        assert!(running("kite-agent fast", Some("kite-agent")).typed(&line("build it")).starts_with("kite: "));
        assert_eq!((kite.adapter().caps().kind.value.as_deref(), kite.adapter().caps().midjob.value), (Some("kite"), Some(true)));
        assert!(kite.adapter().mid_job() && !kite.adapter().watched());
    }
}
