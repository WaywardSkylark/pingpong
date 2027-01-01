// SPDX-License-Identifier: GPL-2.0-or-later
//! The chat: one conversation shared by the pingpong windows on both machines, and the way to talk
//! to the agents (Claude Code sessions) running on them.
//!
//! Each machine keeps the conversation in a text file, one line per message. Whichever side holds an
//! SSH connection swaps new lines with the other over it (`pingpong chat-sync`, see app.rs), so one
//! connection in either direction is enough; a message's id keeps it from being taken twice. Each
//! line has a number in the log it's in, and each side remembers how far it has the other's (see Swap).
//!
//! An agent called NAME is a `claude` running in the tmux session `pp-NAME` on either machine. An
//! order goes first into the agent's inbox (a file), and then, once its prompt is ready for typing
//! (no dialog showing, not in the middle of something), either the order itself is typed there (a
//! short one, alone) or a note saying how many are waiting: `pingpong inbox` prints them. A stop
//! presses Esc there. Plain messages are only shown.
use crate::adapter::{Adapter, Start, State};
use std::collections::HashSet;
use std::io::Write;
use std::path::PathBuf;
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// Shown to everyone, typed into nobody's prompt.
    Say,
    /// Typed into the prompt of the agent it's `to`.
    Order,
    /// Esc in the agent's session: what it's doing stops.
    Stop,
    /// The agent's session ends.
    Kill,
    /// An agent saying which model it runs on (the text): shown, and it decides who gets the star.
    /// From the person: switch the agent it's `to` to that model (see Adapter::set_model).
    Model,
    /// The board (a notepad everyone shares) was changed: the text is all of it, and the newest wins.
    Board,
    /// An order reached its agent (the text is the order's id): shown as a tick on the order, not as a line.
    Got,
    /// The agent it's `to` gets a new name (the text), and is told so.
    Rename,
    /// The agent it's `to` is the lead (nobody, when that's empty): it may hand work on while on
    /// another agent's order. Only the person can say so.
    Lead,
    /// An agent (`from`) read its inbox: the text is the ids of the messages it read, space-separated.
    /// Shown as a second tick on each, not as a line.
    Read,
    /// An agent asks the person something (the text: the question and its choices, see `ask_text`):
    /// both windows chime and show it with a button per choice until it's answered.
    Ask,
    /// The person's answer to an ask (the text: the ask's id and the choice, see `answer_text`), `to`
    /// the agent that asked: typed into its prompt.
    Answer,
    /// A file shared in the chat (the text: its stored name, size and caption, see `file_text`). It's
    /// carried to the other machine's `files` folder by whichever window holds the connection.
    File,
    /// An agent (`from`) closes a task, `to` whoever gave it: the text is the task's id, "ok" or
    /// "failed", and a summary (see `done_text`).
    Done,
    /// An agent (`from`) can't go on with a task, `to` whoever gave it: the text is the task's id and
    /// why (see `blocked_text`). The task stays open, marked blocked, until the agent next says
    /// something or closes it. From pingpong itself, the same kind carries the health check's notes
    /// about a task (to the agent, or to whoever gave it); those don't mark it blocked.
    Blocked,
    /// The board (a forum): a new category, its name in the text.
    Category,
    /// The board: a new thread, `to` its category; the text is its title, then its first post (see
    /// `topic_text`). Its id is the thread's.
    Topic,
    /// The board: a reply, `to` the thread's id; the text is the post.
    Post,
    /// The board: the person pins, unpins, closes or opens a thread (`to` its id; the text says which).
    Mark,
    /// The board: a post edited (`to` its id: a thread's own id for its first post); the text is the
    /// post as it is now. The person may edit any post, an agent only its own.
    Edit,
    /// The clipboard both machines share is now this (the text: see clip::clip_text). Not shown.
    Clip,
    /// Open this on the machine `to` (the text: a link, or a shared file's mark; see clip::open_text).
    /// It opens there by itself only when the person wrote it; an agent's is a button there.
    Open,
    /// An agent (`from`) claims a part of the work, or lets it go (the text: see `claim_text`), so
    /// others see it before starting on the same thing.
    Claim,
    /// The merge queue (the text: see `queue_text`): an agent's branch is ready to merge (`to` the
    /// lead), or the lead merged it or sent it back (`to` whoever said it was ready).
    Queue,
    /// A reminder (`to` the agent, usually its own): the text is when it's due and what to say (see
    /// `remind_text`). Its agent's window hands it over when it's due, and marks it with a Got line.
    Remind,
    /// A standing job (`to` the agent it orders): the text is how often, then the order (see
    /// `every_text`). The window it was made on gives the order on remind's clock; a Got line ends it.
    Every,
}

impl Kind {
    /// Bookkeeping lines (ticks): kept and swapped like the others, but not shown as lines.
    pub fn hidden(self) -> bool {
        matches!(self, Kind::Got | Kind::Read | Kind::Category | Kind::Topic | Kind::Post | Kind::Mark | Kind::Edit | Kind::Clip | Kind::Remind | Kind::Every)
    }

    /// The board's own lines (the forum's), shown on the board, not in the chat.
    pub fn forum(self) -> bool {
        matches!(self, Kind::Category | Kind::Topic | Kind::Post | Kind::Mark | Kind::Edit)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub id: String,
    /// Seconds since 1970.
    pub time: u64,
    pub from: String,
    /// Written by the person (the chat box, or the command typed in a terminal), not by an agent.
    pub human: bool,
    pub kind: Kind,
    /// An agent's name, or "all"; empty for a plain message.
    pub to: String,
    pub text: String,
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('\n', "\\n").replace('\r', "").replace('\t', "\\t")
}

fn unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('t') => out.push('\t'),
            Some(other) => out.push(other),
            None => {}
        }
    }
    out
}

impl Line {
    /// The line without the secrets in its text. The shared clipboard and a link to open on the other
    /// machine keep theirs: they'd be of no use without.
    pub fn redacted(self) -> Line {
        match self.kind {
            Kind::Clip | Kind::Open => self,
            _ => Line { text: crate::redact::redact(&self.text), ..self },
        }
    }

    pub fn write(&self) -> String {
        let kind = match self.kind {
            Kind::Say => "say",
            Kind::Order => "order",
            Kind::Stop => "stop",
            Kind::Kill => "kill",
            Kind::Model => "model",
            Kind::Board => "board",
            Kind::Got => "got",
            Kind::Rename => "rename",
            Kind::Lead => "lead",
            Kind::Read => "read",
            Kind::Ask => "ask",
            Kind::Answer => "answer",
            Kind::File => "file",
            Kind::Done => "done",
            Kind::Blocked => "blocked",
            Kind::Category => "category",
            Kind::Topic => "topic",
            Kind::Post => "post",
            Kind::Mark => "mark",
            Kind::Edit => "edit",
            Kind::Clip => "clip",
            Kind::Open => "open",
            Kind::Claim => "claim",
            Kind::Queue => "queue",
            Kind::Remind => "remind",
            Kind::Every => "every",
        };
        format!("{}\t{}\t{}\t{}\t{}\t{}\t{}", escape(&self.id), self.time, escape(&self.from), if self.human { "H" } else { "A" }, kind, escape(&self.to), escape(&self.text))
    }

    pub fn read(line: &str) -> Option<Line> {
        let f: Vec<&str> = line.trim_end_matches(['\r', '\n']).splitn(7, '\t').collect();
        if f.len() != 7 || f[0].is_empty() {
            return None;
        }
        let kind = match f[4] {
            "say" => Kind::Say,
            "order" => Kind::Order,
            "stop" => Kind::Stop,
            "kill" => Kind::Kill,
            "model" => Kind::Model,
            "board" => Kind::Board,
            "got" => Kind::Got,
            "rename" => Kind::Rename,
            "lead" => Kind::Lead,
            "read" => Kind::Read,
            "ask" => Kind::Ask,
            "answer" => Kind::Answer,
            "file" => Kind::File,
            "done" => Kind::Done,
            "blocked" => Kind::Blocked,
            "category" => Kind::Category,
            "topic" => Kind::Topic,
            "post" => Kind::Post,
            "mark" => Kind::Mark,
            "edit" => Kind::Edit,
            "clip" => Kind::Clip,
            "open" => Kind::Open,
            "claim" => Kind::Claim,
            "queue" => Kind::Queue,
            "remind" => Kind::Remind,
            "every" => Kind::Every,
            _ => return None,
        };
        // (no escapes or other control characters: a line is typed to agents and printed in terminals)
        let clean = |s: &str| unescape(s).chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect::<String>();
        Some(Line { id: clean(f[0]), time: f[1].parse().ok()?, from: clean(f[2]), human: f[3] == "H", kind, to: clean(f[5]), text: clean(f[6]) })
    }

    /// As the chat shows it (without the time).
    pub fn shown(&self) -> String {
        match self.kind {
            Kind::Say => self.text.clone(),
            // (a message that names the agent somewhere in it is shown as it was written)
            Kind::Order if mentions(&self.text).contains(&self.to) => self.text.clone(),
            Kind::Order => format!("@{} {}", self.to, self.text),
            Kind::Stop => format!("/stop @{}", self.to),
            Kind::Kill => format!("/kill @{}", self.to),
            Kind::Model if self.human => format!("/model @{} {}", self.to, self.text),
            Kind::Model => format!("runs on {}", self.text),
            Kind::Board => "changed the board".to_string(),
            Kind::Got => format!("(the order reached {})", self.to),
            Kind::Rename => format!("/rename @{} {}", self.to, self.text),
            Kind::Lead if self.to.is_empty() => "no agent is the lead now".to_string(),
            Kind::Lead => format!("made {} the lead: it can hand work to the other agents without waiting for you", self.to),
            Kind::Read => format!("(read {} message{})", self.text.split_whitespace().count(), if self.text.split_whitespace().count() == 1 { "" } else { "s" }),
            Kind::Ask => {
                let (question, choices) = read_ask(&self.text);
                if choices.is_empty() { format!("asks you: {question}  (answer in the chat: @{} and your answer)", self.from) } else { format!("asks you: {question}  [{}]", choices.join(" / ")) }
            }
            Kind::Answer => format!("@{} {}", self.to, read_answer(&self.text).map(|(_, choice)| choice).unwrap_or_default()),
            Kind::File => match read_file_text(&self.text) {
                Some((stored, size, caption)) => {
                    let name = original_name(&stored);
                    if caption.is_empty() { format!("sent a file: {name} ({})", file_size(size)) } else { format!("{caption}  [file: {name}, {}]", file_size(size)) }
                }
                None => "sent a file".to_string(),
            },
            Kind::Done => match read_done(&self.text) {
                Some((_, true, summary)) => format!("done: {summary}"),
                Some((_, false, why)) => format!("failed: {why}"),
                None => "closed a task".to_string(),
            },
            Kind::Blocked => match read_blocked(&self.text) {
                Some((_, why)) if self.from == "pingpong" => why,
                Some((_, why)) => format!("blocked: {why}"),
                None => "is blocked".to_string(),
            },
            Kind::Category => format!("added the board category {}", self.text),
            Kind::Topic => format!("started \"{}\" in {} on the board", read_topic(&self.text).0, self.to),
            Kind::Post => "replied on the board".to_string(),
            Kind::Mark => format!("{} on the board", self.text.lines().next().unwrap_or("")),
            Kind::Edit => "edited a post on the board".to_string(),
            Kind::Clip => "shared the clipboard".to_string(),
            Kind::Open => match crate::clip::read_open(&self.text) {
                Some(crate::clip::Target::Url(u)) => format!("open on {}: {u}", self.to),
                Some(crate::clip::Target::File(stored)) => format!("open on {}: {}", self.to, mark(&stored)),
                None => format!("asked to open something on {}", self.to),
            },
            Kind::Claim => match read_claim(&self.text) {
                Some((true, area, note)) if note.is_empty() => format!("claims {area}"),
                Some((true, area, note)) => format!("claims {area}: {note}"),
                Some((false, area, _)) if area.is_empty() => "lets go of all its claims".to_string(),
                Some((false, area, _)) => format!("lets go of {area}"),
                None => "claims something".to_string(),
            },
            Kind::Queue => match read_queue(&self.text) {
                Some(QueueLine::Ready { branch, commit, tests, .. }) => format!("ready to merge: {branch} at {commit} ({tests})"),
                Some(QueueLine::Merged { note, .. }) => format!("merged{}", if note.is_empty() { String::new() } else { format!(": {note}") }),
                Some(QueueLine::Back { why, .. }) => format!("sent back to @{}: {why}", self.to),
                None => "the merge queue".to_string(),
            },
            Kind::Remind => format!("(a reminder for {})", self.to),
            Kind::Every => format!("(a standing job for {})", self.to),
        }
    }
}

// ---- the board: a forum of categories, holding threads, holding posts ----

/// The categories every board has, in this order; more can be added (Kind::Category).
pub const CATEGORIES: [&str; 5] = ["Rules", "Projects", "Reference", "Tasks", "General"];
/// A post longer than this is kept in a shared file: the board has its first sentence and the file.
pub const POST_MAX: usize = 1500;
/// A thread's title, at most.
pub const TITLE_MAX: usize = 120;

/// A Topic line's text: the title, then the first post.
pub fn topic_text(title: &str, body: &str) -> String {
    format!("{}\n{}", title.split_whitespace().collect::<Vec<_>>().join(" "), body.trim())
}

/// A Topic line's title and first post.
pub fn read_topic(text: &str) -> (String, String) {
    let (title, body) = text.split_once('\n').unwrap_or((text, ""));
    (title.to_string(), body.to_string())
}

/// A category's name as it's kept: words, with no line breaks, and found again whatever the case.
pub fn category_name(name: &str) -> String {
    name.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[derive(Clone, Debug, PartialEq)]
pub struct Post {
    pub id: String,
    pub from: String,
    pub time: u64,
    pub text: String,
    /// When it was last edited, if it was.
    pub edited: Option<u64>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Thread {
    /// The Topic line's id.
    pub id: String,
    pub category: String,
    pub title: String,
    pub author: String,
    /// The first post (the topic's own) and the replies, in order.
    pub posts: Vec<Post>,
    pub pinned: bool,
    pub closed: bool,
    /// The thread it sits under (its id), or None at the top of its category. A thread under another
    /// is shown in its parent's category, folded under it.
    pub parent: Option<String>,
}

impl Thread {
    /// When anything was last posted in it.
    pub fn last(&self) -> u64 {
        self.posts.iter().map(|p| p.time).max().unwrap_or(0)
    }

    /// A short name for it that's the same on both machines: five hex digits from its id.
    pub fn short(&self) -> String {
        short_ref(&self.id)
    }
}

pub fn short_ref(id: &str) -> String {
    // FNV-1a: the same everywhere, unlike the standard hasher
    let mut h: u32 = 0x811c9dc5;
    for b in id.bytes() {
        h = (h ^ b as u32).wrapping_mul(0x01000193);
    }
    format!("{:05x}", h & 0xfffff)
}

/// A Category line that renames one: to "rename", the text the old name and the new, a line each.
pub fn category_rename_text(old: &str, new: &str) -> String {
    format!("{}\n{}", category_name(old), category_name(new))
}

/// The board's categories: the four every board has, then those added, in the order they were; a
/// rename (the person's) changes a name where it stands, a delete (the person's) takes one away.
/// Also, what each name a category has had is called now (lowercase -> current).
pub fn categories_and_names(lines: &[Line]) -> (Vec<String>, std::collections::HashMap<String, String>) {
    let mut out: Vec<String> = CATEGORIES.iter().map(|c| c.to_string()).collect();
    let mut now_called: std::collections::HashMap<String, String> = out.iter().map(|c| (c.to_lowercase(), c.clone())).collect();
    for l in lines.iter().filter(|l| l.kind == Kind::Category) {
        match l.to.as_str() {
            "rename" if l.human => {
                let (old, new) = l.text.split_once('\n').unwrap_or((l.text.as_str(), ""));
                let (old, new) = (category_name(old), category_name(new));
                let taken = out.iter().any(|c| c.eq_ignore_ascii_case(&new) && !c.eq_ignore_ascii_case(&old));
                if let Some(c) = out.iter_mut().find(|c| c.eq_ignore_ascii_case(&old)) {
                    if !new.is_empty() && !taken {
                        *c = new.clone();
                        for v in now_called.values_mut().filter(|v| v.eq_ignore_ascii_case(&old)) {
                            *v = new.clone();
                        }
                        now_called.insert(new.to_lowercase(), new.clone());
                    }
                }
            }
            "delete" if l.human => {
                let name = category_name(&l.text);
                out.retain(|c| !c.eq_ignore_ascii_case(&name));
                now_called.retain(|_, v| !v.eq_ignore_ascii_case(&name));
            }
            "" => {
                let name = category_name(&l.text);
                if !name.is_empty() && !out.iter().any(|c| c.eq_ignore_ascii_case(&name)) {
                    now_called.insert(name.to_lowercase(), name.clone());
                    out.push(name);
                }
            }
            _ => {}
        }
    }
    (out, now_called)
}

pub fn categories(lines: &[Line]) -> Vec<String> {
    categories_and_names(lines).0
}

/// The board's threads: pinned ones first, then the newest activity first. A post to a thread that
/// isn't here (yet) is left out. Pins, closes, renames, moves and deletes count only when the person
/// made them; an edit counts from the person, or from the agent whose post it is; an agent may delete
/// its own replies. A deleted thread or post is hidden (its lines stay in the conversation).
pub fn threads(lines: &[Line]) -> Vec<Thread> {
    let (cats, called) = categories_and_names(lines);
    let place = |name: &str| called.get(&category_name(name).to_lowercase()).cloned().filter(|c| cats.contains(c)).unwrap_or_else(|| "General".to_string());
    let mut out: Vec<Thread> = Vec::new();
    let mut gone: Vec<String> = Vec::new();
    // (the lead as it stood at each line: it may put threads under others)
    let mut lead = String::new();
    for l in lines {
        match l.kind {
            Kind::Lead if l.human => lead = l.to.clone(),
            Kind::Mark if l.text.starts_with("under\n") || l.text == "under" => {
                // a thread put under another (or, with no parent, back on top): by the person, the
                // thread's author or the lead; never under itself or one of its own children
                let parent = l.text.strip_prefix("under").unwrap_or("").trim().to_string();
                let Some(i) = out.iter().position(|t| t.id == l.to) else { continue };
                if !(l.human || l.from == out[i].author || (!lead.is_empty() && l.from == lead)) {
                    continue;
                }
                if parent.is_empty() {
                    out[i].parent = None;
                } else if out.iter().any(|t| t.id == parent) && !under_or_is(&out, &parent, &l.to) {
                    out[i].parent = Some(parent);
                }
            }
            Kind::Topic => {
                let (title, body) = read_topic(&l.text);
                out.push(Thread { id: l.id.clone(), category: l.to.clone(), title, author: l.from.clone(), posts: vec![Post { id: l.id.clone(), from: l.from.clone(), time: l.time, text: body, edited: None }], pinned: false, closed: false, parent: None });
            }
            Kind::Post => {
                if let Some(t) = out.iter_mut().find(|t| t.id == l.to) {
                    t.posts.push(Post { id: l.id.clone(), from: l.from.clone(), time: l.time, text: l.text.clone(), edited: None });
                }
            }
            Kind::Edit => {
                for t in out.iter_mut() {
                    if let Some(p) = t.posts.iter_mut().find(|p| p.id == l.to && (l.human || p.from == l.from)) {
                        p.text = l.text.clone();
                        p.edited = Some(l.time);
                    }
                }
            }
            Kind::Mark => {
                let (what, arg) = l.text.split_once('\n').unwrap_or((l.text.as_str(), ""));
                if let Some(t) = out.iter_mut().find(|t| t.id == l.to).filter(|_| l.human) {
                    match what {
                        "pin" => t.pinned = true,
                        "unpin" => t.pinned = false,
                        "close" => t.closed = true,
                        "open" => t.closed = false,
                        "rename" if !arg.trim().is_empty() => t.title = arg.split_whitespace().collect::<Vec<_>>().join(" "),
                        "move" if !arg.trim().is_empty() => t.category = arg.to_string(),
                        "delete" => gone.push(t.id.clone()),
                        _ => {}
                    }
                } else if what == "delete" {
                    // a reply: the person's to delete, or its author's
                    for t in out.iter_mut() {
                        t.posts.retain(|p| !(p.id == l.to && p.id != t.id && (l.human || p.from == l.from)));
                    }
                }
            }
            _ => {}
        }
    }
    out.retain(|t| !gone.contains(&t.id));
    // (a thread whose parent was deleted is back on top)
    let ids: Vec<String> = out.iter().map(|t| t.id.clone()).collect();
    for t in out.iter_mut() {
        if t.parent.as_ref().is_some_and(|p| !ids.contains(p)) {
            t.parent = None;
        }
    }
    for t in out.iter_mut() {
        t.category = place(&t.category);
    }
    // a thread under another is in its top thread's category
    let tops: Vec<String> = out.iter().map(|t| out.iter().find(|r| r.id == top_of(&out, &t.id)).map(|r| r.category.clone()).unwrap_or_else(|| t.category.clone())).collect();
    for (t, c) in out.iter_mut().zip(tops) {
        t.category = c;
    }
    // (a parent's activity counts what's under it)
    let lasts: std::collections::HashMap<String, u64> = out.iter().map(|t| (t.id.clone(), tree_last(&out, t))).collect();
    out.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(lasts[&b.id].cmp(&lasts[&a.id])));
    out
}

/// Whether thread `id` is `ancestor` or sits (at any depth) under it.
pub fn is_under(all: &[Thread], id: &str, ancestor: &str) -> bool {
    under_or_is(all, id, ancestor)
}

fn under_or_is(all: &[Thread], id: &str, ancestor: &str) -> bool {
    let mut at = id.to_string();
    for _ in 0..=all.len() {
        if at == ancestor {
            return true;
        }
        match all.iter().find(|t| t.id == at).and_then(|t| t.parent.clone()) {
            Some(p) => at = p,
            None => return false,
        }
    }
    false
}

/// The thread at the top of the branch `id` is on (itself, when it's on top).
fn top_of(all: &[Thread], id: &str) -> String {
    let mut at = id.to_string();
    for _ in 0..=all.len() {
        match all.iter().find(|t| t.id == at).and_then(|t| t.parent.clone()) {
            Some(p) => at = p,
            None => break,
        }
    }
    at
}

/// The newest post in a thread or anywhere under it.
pub fn tree_last(all: &[Thread], t: &Thread) -> u64 {
    all.iter().filter(|o| under_or_is(all, &o.id, &t.id)).map(|o| o.last()).max().unwrap_or(0)
}

/// The threads right under `id`, in the order they're given.
pub fn children<'a>(all: &[&'a Thread], id: &str) -> Vec<&'a Thread> {
    all.iter().filter(|t| t.parent.as_deref() == Some(id)).copied().collect()
}

/// How many threads are under `id`, at any depth.
pub fn under_count(all: &[Thread], id: &str) -> usize {
    all.iter().filter(|t| t.id != id && under_or_is(all, &t.id, id)).count()
}

/// Threads (in the order given) as a tree: each top one, then what's under it, indented one level
/// deeper (depth 0 at the top). A thread whose parent isn't among them is shown on top.
pub fn as_tree<'a>(list: &[&'a Thread]) -> Vec<(&'a Thread, usize)> {
    fn walk<'a>(list: &[&'a Thread], t: &'a Thread, depth: usize, out: &mut Vec<(&'a Thread, usize)>) {
        if out.iter().any(|(o, _)| o.id == t.id) {
            return;
        }
        out.push((t, depth));
        for c in children(list, &t.id) {
            walk(list, c, depth + 1, out);
        }
    }
    let mut out = Vec::new();
    for t in list.iter().filter(|t| t.parent.as_ref().is_none_or(|p| !list.iter().any(|o| &o.id == p))) {
        walk(list, t, 0, &mut out);
    }
    out
}

/// A post anywhere on the board by what someone typed: its id or its short name (#xxxxx); with the
/// thread it's in.
pub fn find_post<'a>(threads: &'a [Thread], what: &str) -> Option<(&'a Thread, &'a Post)> {
    let w = what.trim().trim_start_matches('#').to_lowercase();
    threads.iter().flat_map(|t| t.posts.iter().map(move |p| (t, p))).find(|(_, p)| p.id == w || short_ref(&p.id) == w)
}

/// A folded post's one line: the start of its text, on one line, cut at about `most` characters
/// (at a word, with an ellipsis).
pub fn post_preview(text: &str, most: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= most {
        return flat;
    }
    let cut: String = flat.chars().take(most).collect();
    let at_word = cut.rfind(' ').filter(|&i| i > most / 2).map(|i| cut[..i].to_string()).unwrap_or(cut);
    format!("{}…", at_word.trim_end_matches([',', ';', ':', '.', ' ']))
}

/// Whether a post shows open in its thread: as the person last left it (`toggled`: post id -> open),
/// else open when it's the thread's first post (the project's card) or its newest.
pub fn post_open(thread: &Thread, post: &str, toggled: &std::collections::HashMap<String, bool>) -> bool {
    if let Some(open) = toggled.get(post) {
        return *open;
    }
    thread.posts.first().is_some_and(|p| p.id == post) || thread.posts.last().is_some_and(|p| p.id == post)
}

/// A post as a quotation, for a reply (or the chat box): "> " before each of its lines, who wrote it first.
pub fn quoted(from: &str, text: &str) -> String {
    let body: String = text.trim().lines().map(|l| format!("> {l}\n")).collect();
    format!("> {from} wrote:\n{body}\n")
}

/// A thread by what someone typed: its id, its short name, or its title (whatever the case; or the
/// start of one title, when only one starts that way).
pub fn find_thread<'a>(threads: &'a [Thread], what: &str) -> Option<&'a Thread> {
    let w = what.trim().trim_start_matches('#');
    if w.is_empty() {
        return None;
    }
    threads.iter().find(|t| t.id == w || t.short() == w.to_lowercase()).or_else(|| threads.iter().find(|t| t.title.eq_ignore_ascii_case(w))).or_else(|| {
        let starts: Vec<&Thread> = threads.iter().filter(|t| t.title.to_lowercase().starts_with(&w.to_lowercase())).collect();
        (starts.len() == 1).then(|| starts[0])
    })
}

/// The thread `board add` writes to: the one called "Current project" in Projects, else the open one
/// there with the newest activity.
pub fn project_thread(threads: &[Thread]) -> Option<&Thread> {
    let open = |t: &&Thread| t.category == "Projects" && !t.closed;
    threads.iter().filter(open).find(|t| t.title.eq_ignore_ascii_case("Current project")).or_else(|| threads.iter().find(open))
}

/// The thread `board rule` writes to: the one called "General rules" in Rules, else the first there.
pub fn rules_thread(threads: &[Thread]) -> Option<&Thread> {
    let rules = |t: &&Thread| t.category == "Rules";
    threads.iter().filter(rules).find(|t| t.title.eq_ignore_ascii_case("General rules")).or_else(|| threads.iter().find(rules))
}

/// The old board (two text boxes, one Board line) as the forum: its general rules a pinned thread in
/// Rules, its current project a thread in Projects. The lines' ids come from the old board's, so both
/// machines making them make the same ones (and each is taken once). Nothing when there's no old board.
pub fn carried_over(lines: &[Line]) -> Vec<Line> {
    let Some(old) = lines.iter().rev().find(|l| l.kind == Kind::Board) else { return Vec::new() };
    let (rules, project) = board_parts(&old.text);
    let mut out = Vec::new();
    let line = |id: String, kind: Kind, to: &str, text: String| Line { id, time: old.time, from: old.from.clone(), human: old.human, kind, to: to.to_string(), text };
    if !rules.is_empty() {
        let id = format!("board-rules-{}", old.id);
        out.push(line(id.clone(), Kind::Topic, "Rules", topic_text("General rules", &rules)));
        // (pinned by the person: the old board's rules were theirs to set)
        out.push(Line { human: true, ..line(format!("board-rules-pin-{}", old.id), Kind::Mark, &id, "pin".to_string()) });
    }
    if !project.is_empty() {
        out.push(line(format!("board-project-{}", old.id), Kind::Topic, "Projects", topic_text("Current project", &project)));
    }
    out
}

/// What's been read on the board, by whom: (reader, thread id) -> posts read. Kept in a file a line
/// each (reader, thread, count).
pub fn read_seen(text: &str) -> std::collections::HashMap<(String, String), usize> {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            Some(((f.next()?.to_string(), f.next()?.to_string()), f.next()?.parse().ok()?))
        })
        .collect()
}

pub fn write_seen(seen: &std::collections::HashMap<(String, String), usize>) -> String {
    let mut rows: Vec<String> = seen.iter().map(|((who, t), n)| format!("{who}\t{t}\t{n}")).collect();
    rows.sort();
    rows.into_iter().map(|r| r + "\n").collect()
}

/// A thread's posts a reader hasn't seen (their own don't count).
pub fn unread_posts(thread: &Thread, seen: usize, reader: &str) -> usize {
    thread.posts.iter().skip(seen).filter(|p| p.from != reader).count()
}

/// `pingpong board`: the categories with their threads (short name, title, posts, unread), the task
/// list under Tasks, and the Rules threads in full (an agent that knew the old board finds its rules).
pub fn board_shown(lines: &[Line], seen: &std::collections::HashMap<(String, String), usize>, reader: &str, now: u64, running: Option<&[String]>) -> String {
    let all = threads(lines);
    let mut out = String::new();
    for cat in categories(lines) {
        let mine: Vec<&Thread> = all.iter().filter(|t| t.category == cat).collect();
        let unread: usize = mine.iter().map(|t| unread_posts(t, seen.get(&(reader.to_string(), t.id.clone())).copied().unwrap_or(0), reader)).sum();
        out += &format!("{cat}{}\n", if unread > 0 { format!("  ({unread} unread)") } else { String::new() });
        if cat == "Tasks" {
            let (list, old) = board_tasks(lines, now, running);
            for t in list {
                out += &format!("  task {}  {} from {}, {} ago, {}\n", t.id, t.agent, t.from, age(now.saturating_sub(t.time)), t.state.word());
            }
            for line in stale_shown(&old, now) {
                out += &format!("  {line}\n");
            }
        }
        // (a thread under another comes right after it, indented a level deeper)
        for (t, depth) in as_tree(&mine) {
            let n = unread_posts(t, seen.get(&(reader.to_string(), t.id.clone())).copied().unwrap_or(0), reader);
            let marks = format!("{}{}", if t.pinned { "pinned " } else { "" }, if t.closed { "closed " } else { "" });
            let under = under_count(&all, &t.id);
            let under = if under > 0 { format!(", {under} under it") } else { String::new() };
            out += &format!("  {}#{}  {}  ({}by {}, {} post{}, last {} ago{}{under})\n", "    ".repeat(depth), t.short(), t.title, marks, t.author, t.posts.len(), if t.posts.len() == 1 { "" } else { "s" }, age(now.saturating_sub(t.last())), if n > 0 { format!(", {n} unread") } else { String::new() });
        }
    }
    let rules: Vec<&Thread> = all.iter().filter(|t| t.category == "Rules").collect();
    if !rules.is_empty() {
        out += "\nThe rules, in full:\n";
        for t in rules {
            out += &format!("\n# {}\n", t.title);
            for p in &t.posts {
                out += &format!("{}\n", p.text.trim());
            }
        }
    }
    out += "\npingpong board read THREAD shows a thread (THREAD: its #name or its title)\n";
    out
}

/// A thread's posts as they're shown: the first (the card) at the top, then the replies newest first
/// (or oldest first).
pub fn posts_in_order(t: &Thread, newest_first: bool) -> Vec<&Post> {
    let mut replies: Vec<&Post> = t.posts.iter().skip(1).collect();
    if newest_first {
        replies.reverse();
    }
    t.posts.first().into_iter().chain(replies).collect()
}

/// The threads in the list: pinned ones on top, then by their newest post, newest first (or oldest
/// first). (threads() gives them newest first.)
pub fn threads_in_order(all: &[Thread], newest_first: bool) -> Vec<&Thread> {
    let (mut pinned, mut rest): (Vec<&Thread>, Vec<&Thread>) = all.iter().partition(|t| t.pinned);
    if !newest_first {
        pinned.reverse();
        rest.reverse();
    }
    pinned.into_iter().chain(rest).collect()
}

/// `pingpong board read THREAD`: the thread it's under, the threads under it (`all`: the board's), then
/// its posts, each with who and when: the card first, then the replies newest first (or oldest first).
pub fn thread_shown(t: &Thread, all: &[Thread], newest_first: bool) -> String {
    use chrono::{Local, TimeZone};
    let mut out = format!("#{}  {}  (in {}{}{}; replies {})\n", t.short(), t.title, t.category, if t.pinned { ", pinned" } else { "" }, if t.closed { ", closed: no more replies" } else { "" }, if newest_first { "newest first, --oldest for the other way" } else { "oldest first" });
    if let Some(p) = t.parent.as_ref().and_then(|p| all.iter().find(|o| &o.id == p)) {
        out += &format!("under #{}  {}\n", p.short(), p.title);
    }
    let refs: Vec<&Thread> = all.iter().collect();
    let kids = children(&refs, &t.id);
    if !kids.is_empty() {
        out += &format!("\n{} thread{} under it:\n", kids.len(), if kids.len() == 1 { "" } else { "s" });
        for k in kids {
            let more = under_count(all, &k.id);
            out += &format!("  #{}  {}  ({} post{}{})\n", k.short(), k.title, k.posts.len(), if k.posts.len() == 1 { "" } else { "s" }, if more > 0 { format!(", {more} under it") } else { String::new() });
        }
    }
    for p in posts_in_order(t, newest_first) {
        let at = Local.timestamp_opt(p.time as i64, 0).single().map(|t| t.format("%d %b %H:%M").to_string()).unwrap_or_default();
        let edited = p.edited.and_then(|e| Local.timestamp_opt(e as i64, 0).single()).map(|t| format!(", edited {}", t.format("%d %b %H:%M"))).unwrap_or_default();
        out += &format!("\n--- {}, {at}{edited}  (post #{})\n{}\n", p.from, short_ref(&p.id), p.text.trim());
    }
    out
}

// ---- tasks: every order to one agent is a task; its state comes from the conversation ----

/// A Done line's text: the task's id, "ok" or "failed", then the summary (on one line).
pub fn done_text(task: &str, ok: bool, summary: &str) -> String {
    format!("{task}\n{}\n{}", if ok { "ok" } else { "failed" }, summary.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The task a Done line closes, whether it went well, and the summary.
pub fn read_done(text: &str) -> Option<(String, bool, String)> {
    let mut parts = text.splitn(3, '\n');
    let (id, how, summary) = (parts.next()?, parts.next()?, parts.next().unwrap_or(""));
    match how {
        "ok" | "failed" if !id.is_empty() => Some((id.to_string(), how == "ok", summary.to_string())),
        "dropped" | "dismissed" if !id.is_empty() => Some((id.to_string(), true, format!("{how}: {summary}"))),
        _ => None,
    }
}

/// A Blocked line's text: the task's id, then why (on one line).
pub fn blocked_text(task: &str, why: &str) -> String {
    format!("{task}\n{}", why.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The task a Blocked line is about, and why.
pub fn read_blocked(text: &str) -> Option<(String, String)> {
    let (id, why) = text.split_once('\n')?;
    (!id.is_empty()).then(|| (id.to_string(), why.to_string()))
}

#[derive(Clone, Debug, PartialEq)]
pub enum TaskState {
    /// Given: it hasn't reached the agent yet.
    Given,
    /// It reached the agent (its Got line) or the agent read it (its Read line).
    Taken,
    /// The agent said it can't go on (why), and when: still open.
    Blocked(String, u64),
    /// The agent said it's done (the summary), and when.
    Done(String, u64),
    /// The agent said it failed (why), and when.
    Failed(String, u64),
    /// Given to wait on another task (its id: pingpong order --after), which isn't done: not handed over.
    Waiting(String),
    /// Waiting for a slot on its agent's machine, and why (see schedule.rs): not handed over.
    Queued(String),
}

impl TaskState {
    pub fn open(&self) -> bool {
        matches!(self, TaskState::Given | TaskState::Taken | TaskState::Blocked(..) | TaskState::Waiting(..) | TaskState::Queued(..))
    }

    pub fn word(&self) -> &'static str {
        match self {
            TaskState::Given => "given",
            TaskState::Taken => "taken",
            TaskState::Blocked(..) => "blocked",
            TaskState::Done(..) => "done",
            TaskState::Failed(..) => "failed",
            TaskState::Waiting(..) => "waiting",
            TaskState::Queued(..) => "queued",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    /// The order's line id.
    pub id: String,
    /// The agent doing it.
    pub agent: String,
    /// Who gave it.
    pub from: String,
    pub time: u64,
    pub text: String,
    pub state: TaskState,
    /// The task its giver was on when it gave this one (an agent handing on part of its work): the
    /// request it is part of goes up through these.
    pub parent: Option<String>,
}

impl Task {
    /// Closed by itself, after days with nothing on it (see `due_to_expire`).
    pub fn expired(&self) -> bool {
        matches!(&self.state, TaskState::Done(s, _) if s.starts_with("expired: "))
    }
}

/// How long after an agent's task from someone closes that what it says to them is still about it
/// (a report, a done, a question back), not a new task for them.
pub const REPORT_SECS: u64 = 3600;

/// Words in an agent's tag that say it isn't asking for anything.
fn says_no_reply(text: &str) -> bool {
    let t = text.to_lowercase();
    ["no reply needed", "no answer needed", "no reply is needed", "no need to reply", "no need to answer", "nothing to answer", "nothing more needed", "don't reply", "do not reply", "no reply necessary"].iter().any(|w| t.contains(w))
}

/// What a window says an agent runs on (a Model line, in the agent's name) when it isn't Claude Code
/// but a program that passes words on (the chatbot keeping the room): it talks, it takes no tasks.
pub const PROGRAM_MODEL: &str = "a program, not Claude Code: it talks and takes no tasks";

/// The agents that are programs, not Claude Code agents: their newest Model line says so. Written by
/// the window that runs them into the shared chat, so both machines agree.
pub fn programs(lines: &[Line]) -> HashSet<&str> {
    let mut newest: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    for l in lines.iter().filter(|l| l.kind == Kind::Model) {
        newest.insert(l.from.as_str(), l.text.as_str());
    }
    newest.into_iter().filter(|(_, m)| *m == PROGRAM_MODEL).map(|(a, _)| a).collect()
}

pub fn is_program(lines: &[Line], name: &str) -> bool {
    programs(lines).contains(name)
}

/// Whether the line with this id is a task (see `tasks`): the one rule for what an agent must close.
pub fn is_task(lines: &[Line], id: &str) -> bool {
    tasks(lines).iter().any(|t| t.id == id)
}

/// Every task in the conversation, oldest first: each order to one agent (an order to all isn't a
/// task: nobody in particular is to do it). A newer order to the same agent doesn't close an older one.
/// Orders from before tasks began (before the conversation's first Done line) aren't tasks, except
/// each agent's newest order: it may still be what that agent is on. Nor is an agent's tag that says
/// no reply is needed, or what an agent says to someone whose task it holds (or closed within
/// REPORT_SECS), or to the lead while it is on any task: a report, a done or a question back belongs
/// to that task. An agent's order to
/// another while it is on a task is a part of that task (its parent: the giver's newest open one).
pub fn tasks(lines: &[Line]) -> Vec<Task> {
    task_history(lines, |_, _| {})
}

fn task_history(lines: &[Line], mut report: impl FnMut(&str, &str)) -> Vec<Task> {
    // (each line's sender and addressee by the names they go by now: a task given before a rename is
    // the renamed agent's, to take, block and close)
    let renames = renames(lines);
    let programs = programs(lines);
    let names: Vec<(String, String)> = lines.iter().map(|l| (now_named(&renames, &l.from, l.time), now_named(&renames, &l.to, l.time))).collect();
    let began = lines.iter().position(|l| l.kind == Kind::Done).unwrap_or(lines.len());
    let mut newest: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, l) in lines.iter().enumerate().filter(|(_, l)| l.kind == Kind::Order) {
        newest.insert(l.to.as_str(), i);
    }
    let mut reached: HashSet<&str> = HashSet::new();
    let mut queued: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    // (every Done line for a task, in order: the first from someone who may close it counts)
    let mut closed: std::collections::HashMap<String, Vec<(String, bool, String, u64, Closer)>> = std::collections::HashMap::new();
    // (a task is blocked from its agent's Blocked line until that agent next says anything)
    let mut doer: std::collections::HashMap<&str, &str> = std::collections::HashMap::new();
    let mut blocked: std::collections::HashMap<String, (String, u64)> = std::collections::HashMap::new();
    let mut expired: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    // (which orders are tasks, and each one's parent; and each task as it stands so far: its id, doer,
    // giver, and when it closed)
    let mut parents: std::collections::HashMap<&str, Option<String>> = std::collections::HashMap::new();
    let mut held: Vec<(&str, &str, &str, Option<u64>)> = Vec::new();
    let mut lead = "";
    for (i, l) in lines.iter().enumerate() {
        if l.kind == Kind::Lead && l.human {
            lead = l.to.as_str();
        }
        let (from, to) = (names[i].0.as_str(), names[i].1.as_str());
        if matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask) {
            blocked.retain(|id, _| doer.get(id.as_str()) != Some(&from));
        }
        match l.kind {
            Kind::Order => {
                doer.insert(l.id.as_str(), to);
                let counts = l.to != "all" && !l.to.is_empty() && (i > began || newest.get(l.to.as_str()) == Some(&i));
                // (to the one who gave it the work, or to the lead, who hands all work out)
                let back = held.iter().find(|(_, d, g, closed)| !l.human && *d == from && (*g == to || to == lead) && closed.is_none_or(|c| l.time <= c + REPORT_SECS));
                if let Some((id, ..)) = back {
                    report(&l.id, id);
                } else if counts && !programs.contains(to) && (l.human || !says_no_reply(&l.text)) {
                    let parent = if l.human { None } else { held.iter().rev().find(|(_, d, _, closed)| *d == from && closed.is_none()).map(|(id, ..)| id.to_string()) };
                    parents.insert(l.id.as_str(), parent);
                    held.push((l.id.as_str(), to, from, None));
                }
            }
            Kind::Blocked => {
                if let Some((id, why)) = read_blocked(&l.text) {
                    if doer.get(id.as_str()) == Some(&from) {
                        blocked.insert(id, (why, l.time));
                    }
                }
            }
            Kind::Got => {
                reached.insert(l.text.as_str());
                queued.extend(crate::schedule::read_mark(l));
                for id in expired_in(l) {
                    expired.entry(id).or_insert(l.time);
                    if let Some(h) = held.iter_mut().find(|(t, .., closed)| *t == id && closed.is_none()) {
                        h.3 = Some(l.time);
                    }
                }
            }
            Kind::Read => reached.extend(l.text.split_whitespace()),
            Kind::Done => {
                if let Some((id, ok, summary)) = read_done(&l.text) {
                    let closer = match taken_back(&l.text) {
                        // (a dismissal counts only from the person or the lead of the time)
                        Some("dismissed") if l.human || (!lead.is_empty() && from == lead) => Closer::Anyone,
                        Some("dismissed") => continue,
                        Some(_) => Closer::Giver,
                        None => Closer::Agent,
                    };
                    if let Some(h) = held.iter_mut().find(|(t, d, g, closed)| *t == id && closed.is_none() && closer.may(from, d, g)) {
                        h.3 = Some(l.time);
                    }
                    closed.entry(id).or_default().push((from.to_string(), ok, summary, l.time, closer));
                }
            }
            _ => {}
        }
    }
    let mut out = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| l.kind == Kind::Order && parents.contains_key(l.id.as_str()))
        .map(|(i, l)| {
            let (from, to) = (&names[i].0, &names[i].1);
            // (only the agent doing it can close it; whoever gave it can drop it; the person or the lead can dismiss it)
            let close = closed.get(&l.id).and_then(|all| all.iter().find(|(by, _, _, _, closer)| closer.may(by, to, from)));
            let state = match close {
                Some((_, ok, summary, at, _)) => if *ok { TaskState::Done(summary.clone(), *at) } else { TaskState::Failed(summary.clone(), *at) },
                // (its agent's own close, even a late one, comes before this)
                None if expired.contains_key(l.id.as_str()) => TaskState::Done("expired: nothing was said of it for days".into(), expired[l.id.as_str()]),
                _ if blocked.contains_key(&l.id) => {
                    let (why, at) = &blocked[&l.id];
                    TaskState::Blocked(why.clone(), *at)
                }
                _ if reached.contains(l.id.as_str()) => TaskState::Taken,
                _ => TaskState::Given,
            };
            Task { id: l.id.clone(), agent: to.clone(), from: from.clone(), time: l.time, text: l.text.clone(), state, parent: parents[l.id.as_str()].clone() }
        })
        .collect::<Vec<Task>>();
    // (an order given to wait on another task stays waiting, and isn't handed over, until that one is done)
    let done: HashSet<String> = out.iter().filter(|t| matches!(&t.state, TaskState::Done(s, _) if !taken_back_shown(s))).map(|t| t.id.clone()).collect();
    for t in out.iter_mut().filter(|t| t.state == TaskState::Given) {
        if let Some(on) = after_of(&t.text).filter(|on| !done.contains(*on)) {
            t.state = TaskState::Waiting(on.to_string());
        } else if let Some(why) = queued.get(t.id.as_str()) {
            t.state = TaskState::Queued(why.to_string());
        }
    }
    out
}

/// An order that waits on another task (pingpong order NAME --after ID): its text starts "(after ID) ".
pub fn after_text(id: &str, text: &str) -> String {
    format!("(after {id}) {text}")
}

/// The task an order waits on, if it's one that does.
pub fn after_of(text: &str) -> Option<&str> {
    let id = text.strip_prefix("(after ")?.split_once(')')?.0;
    looks_like_id(id).then_some(id)
}

/// A closed task's summary that says it was taken back (dropped by its giver, or dismissed), not done.
fn taken_back_shown(summary: &str) -> bool {
    summary.starts_with("dropped: ") || summary.starts_with("dismissed: ") || summary.starts_with("expired: ")
}

/// Whether an order may wait on task `id`: it must be a task, and not one that failed or was taken back
/// (one that's done already: the order goes at once).
pub fn after_allowed(all: &[Task], id: &str) -> Result<(), String> {
    match all.iter().find(|t| t.id == id).map(|t| &t.state) {
        None => Err(format!("there's no task {id} to wait on: nothing was sent (pingpong tasks lists them)")),
        Some(TaskState::Failed(..)) => Err(format!("task {id} failed: nothing was sent (order it without --after, or after another task)")),
        Some(TaskState::Done(s, _)) if taken_back_shown(s) => Err(format!("task {id} was {}: nothing was sent", s.split(':').next().unwrap_or("taken back"))),
        _ => Ok(()),
    }
}

/// What task `closed`'s close does to the orders that wait on it: those it frees, to be handed over
/// now (it's done), and those it holds (it failed, or was dropped or dismissed), whose givers are told.
pub fn after_close<'a>(all: &'a [Task], closed: &str) -> (Vec<&'a Task>, Vec<&'a Task>) {
    all.iter().filter(|t| after_of(&t.text) == Some(closed) && matches!(t.state, TaskState::Given | TaskState::Waiting(..))).partition(|t| t.state == TaskState::Given)
}

/// The line for the giver of an order held by its task's failing (or being taken back).
pub fn held_words(all: &[Task], closed: &str, held: &Task) -> String {
    let how = match all.iter().find(|t| t.id == closed).map(|t| &t.state) {
        Some(TaskState::Done(s, _)) => format!("was {}", s.split(':').next().unwrap_or("taken back")),
        _ => "failed".to_string(),
    };
    format!("{closed} {how}, so the task for {} waiting on it stays held ({}): pingpong drop {}, or order it again", held.agent, task_gist(&held.text, 50), held.id)
}

/// When task `closed` was the last open part under a request: the request, and the line for its giver.
pub fn request_finished<'a>(all: &'a [Task], closed: &str) -> Option<(&'a Task, String)> {
    let top = request_of(all, closed).filter(|top| top.id != closed)?;
    let parts: Vec<&Task> = request_tree(all, top).into_iter().skip(1).map(|(_, t)| t).collect();
    if parts.iter().any(|t| t.state.open()) || !parts.iter().any(|t| t.id == closed) {
        return None;
    }
    let n = format!("{} part{}", parts.len(), if parts.len() == 1 { "" } else { "s" });
    let failed: Vec<String> = parts.iter().filter(|t| matches!(t.state, TaskState::Failed(..))).map(|t| format!("{} ({})", task_gist(&t.text, 40), t.agent)).collect();
    let back = parts.iter().filter(|t| matches!(&t.state, TaskState::Done(s, _) if taken_back_shown(s))).count();
    let name = task_gist(&top.text, 60);
    Some((top, if failed.is_empty() && back == 0 {
        format!("the whole of \"{name}\" is done: {n}")
    } else {
        let back = if back == 0 { String::new() } else { format!("; {back} taken back") };
        let failed = if failed.is_empty() { String::new() } else { format!("; failed: {}", failed.join(", ")) };
        format!("the whole of \"{name}\" is closed: {n}{failed}{back}")
    }))
}

/// The agent's newest open task: what `pingpong done` closes when no id is given.
pub fn open_task(lines: &[Line], agent: &str) -> Option<Task> {
    tasks(lines).into_iter().rev().find(|t| t.agent == agent && t.state.open())
}

/// Which task `pingpong done|failed|blocked` closes, and the summary: the one named by an id in front
/// of the words; with no id, the agent's only open task (stale ones aside, unless there's nothing
/// else). Two or more open with no id: none, and the error lists them with their ids, so the agent
/// says which (closing the newest by itself once closed the wrong one when a second order had come in).
pub fn task_to_close(lines: &[Line], agent: &str, words: &str, now: u64) -> Result<(Task, String), String> {
    let all = tasks(lines);
    let first = words.split_whitespace().next().unwrap_or("");
    let open: Vec<&Task> = all.iter().filter(|t| t.agent == agent && t.state.open()).collect();
    let listed = |open: &[&Task]| if open.is_empty() { "you have no open task".to_string() } else { format!("your open tasks: {}", open.iter().map(|t| t.id.as_str()).collect::<Vec<_>>().join(", ")) };
    if let Some(t) = all.iter().find(|t| t.id == first) {
        // an id first: that task, only if it's this agent's and still open (never another by mistake)
        if t.agent != agent {
            return Err(format!("task {first} is {}'s, not {agent}'s: nothing was closed ({})", t.agent, listed(&open)));
        }
        // (an expired one can still be reported on: its agent was slow, not gone)
        if !t.state.open() && !t.expired() {
            return Err(format!("task {first} is closed already: nothing was closed ({})", listed(&open)));
        }
        return Ok((t.clone(), words.trim_start()[first.len()..].trim().to_string()));
    }
    if looks_like_id(first) {
        return Err(format!("there's no task {first}: nothing was closed ({})", listed(&open)));
    }
    let last = last_words(lines);
    let fresh: Vec<&Task> = open.iter().copied().filter(|t| !stale_by(&last, t, now)).collect();
    let summary = words.trim().to_string();
    match (fresh.as_slice(), open.last()) {
        ([one], _) => Ok(((*one).clone(), summary)),
        ([], Some(newest)) => Ok(((*newest).clone(), summary)),
        ([], None) => Err(format!("{agent} has no open task to close (pingpong status shows the tasks)")),
        (several, _) => Err(format!(
            "{agent} has {} open tasks: say which, with its id first (pingpong done ID \"...\"): {}",
            several.len(),
            // (on one line: an error comes back to the command as one)
            several.iter().map(|t| format!("{} (from {}: {})", t.id, t.from, t.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(50).collect::<String>())).collect::<Vec<_>>().join("; ")
        )),
    }
}

/// A word shaped like a line's id ("desk-18ecbe3a92545d8a-66": a machine, 16 hex digits, a count), so a
/// mistyped or unknown id in front of a summary is refused rather than taken as part of it.
pub fn looks_like_id(word: &str) -> bool {
    let parts: Vec<&str> = word.rsplitn(3, '-').collect();
    parts.len() == 3 && !parts[0].is_empty() && parts[0].chars().all(|c| c.is_ascii_digit()) && parts[1].len() == 16 && parts[1].chars().all(|c| c.is_ascii_hexdigit()) && !parts[2].is_empty()
}

/// An open task older than this whose agent hasn't said a word since it was given is stale: it's
/// shown apart, at the bottom, and the health check leaves it alone.
pub const STALE_SECS: u64 = 12 * 3600;

pub fn stale(lines: &[Line], task: &Task, now: u64) -> bool {
    stale_by(&last_words(lines), task, now)
}

/// When each agent last said anything (said, ordered, asked, closed or blocked a task), by the name it
/// goes by now (renames followed, as `tasks` does): built once for a whole list, not a scan per task.
pub fn last_words(lines: &[Line]) -> std::collections::HashMap<String, u64> {
    let renames = renames(lines);
    let mut out: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    for l in lines.iter().filter(|l| matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask | Kind::Done | Kind::Blocked)) {
        let t = out.entry(now_named(&renames, &l.from, l.time)).or_insert(0);
        *t = (*t).max(l.time);
    }
    out
}

/// `stale`, with the agents' last words already worked out.
pub fn stale_by(last: &std::collections::HashMap<String, u64>, task: &Task, now: u64) -> bool {
    task.state.open() && !matches!(task.state, TaskState::Waiting(..) | TaskState::Queued(..)) && now.saturating_sub(task.time) > STALE_SECS && last.get(&task.agent).is_none_or(|t| *t < task.time)
}

/// The agent's newest open task that isn't stale: what `pingpong status` shows and the health check
/// watches.
pub fn current_task(lines: &[Line], agent: &str, now: u64) -> Option<Task> {
    current_tasks(lines, now).remove(agent)
}

/// Each agent's newest open task that isn't stale (see `current_task`), all from one pass.
pub fn current_tasks(lines: &[Line], now: u64) -> std::collections::HashMap<String, Task> {
    let last = last_words(lines);
    let mut out = std::collections::HashMap::new();
    for t in tasks(lines).into_iter().filter(|t| t.state.open() && !stale_by(&last, t, now)) {
        out.insert(t.agent.clone(), t);
    }
    out
}

/// How many stale tasks the list shows (the newest), before "... and N older".
pub const STALE_SHOWN: usize = 5;

/// How long a done task stays in the board's list.
pub const DONE_SHOWN_SECS: u64 = 600;

/// The board's task list: every open task; a done one for ten minutes after it's done; a failed one
/// until a later task for that agent is done. Oldest first. Then, apart, the stale ones (see `stale`),
/// newest first. A task for a name that isn't a running agent (when `running` is given) is left out.
pub fn board_tasks(lines: &[Line], now: u64, running: Option<&[String]>) -> (Vec<Task>, Vec<Task>) {
    let all: Vec<Task> = tasks(lines).into_iter().filter(|t| running.is_none_or(|r| r.contains(&t.agent))).collect();
    let last = last_words(lines);
    let (stale_ones, all): (Vec<Task>, Vec<Task>) = all.into_iter().partition(|t| stale_by(&last, t, now));
    let shown = all
        .iter()
        .filter(|t| match &t.state {
            TaskState::Given | TaskState::Taken | TaskState::Blocked(..) | TaskState::Waiting(..) | TaskState::Queued(..) => true,
            TaskState::Done(_, at) => now.saturating_sub(*at) <= DONE_SHOWN_SECS,
            TaskState::Failed(..) => !all.iter().any(|later| later.agent == t.agent && later.time > t.time && matches!(later.state, TaskState::Done(..))),
        })
        .cloned()
        .collect();
    (shown, stale_ones.into_iter().rev().collect())
}

/// Open tasks given longer ago than this, other than each agent's newest, fold away in the board's list.
pub const TASK_FOLD_SECS: u64 = 3600;

/// The board's task list split in two: what's shown (each agent's newest open task, anything blocked,
/// anything given in the last hour, and tasks closed lately) and the older open ones, folded under a
/// count (every tag of an agent is an order, and many are never closed: they filled the screen).
pub fn tasks_folded(list: &[Task], now: u64) -> (Vec<Task>, Vec<Task>) {
    let open = |t: &Task| matches!(t.state, TaskState::Given | TaskState::Taken);
    let newest = |t: &Task| !list.iter().any(|o| o.agent == t.agent && open(o) && o.time > t.time);
    list.iter().cloned().partition(|t| !open(t) || newest(t) || now.saturating_sub(t.time) <= TASK_FOLD_SECS)
}

/// The stale tasks as lines for the list: the newest STALE_SHOWN, then "... and N older".
pub fn stale_shown(stale: &[Task], now: u64) -> Vec<String> {
    let mut out: Vec<String> = stale.iter().take(STALE_SHOWN).map(|t| format!("abandoned: {} from {}, {} ago, no word since: close it or hand it on", t.agent, t.from, age(now.saturating_sub(t.time)))).collect();
    if stale.len() > STALE_SHOWN {
        out.push(format!("... and {} older", stale.len() - STALE_SHOWN));
    }
    out
}

// ---- claims: who is on which part of the work ----

/// A claim lapses after this long, unless its agent claims it again: a forgotten one doesn't hold
/// a part of the work for ever.
pub const CLAIM_SECS: u64 = STALE_SECS;

/// A Claim line's text: "on", the area and a note; or "off" and the area (empty: all of the agent's).
pub fn claim_text(on: bool, area: &str, note: &str) -> String {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    format!("{}\n{}\n{}", if on { "on" } else { "off" }, claim_area(area), flat(note))
}

/// Whether a Claim line claims or lets go, the area, and the note.
pub fn read_claim(text: &str) -> Option<(bool, String, String)> {
    let mut parts = text.splitn(3, '\n');
    let on = match parts.next()? {
        "on" => true,
        "off" => false,
        _ => return None,
    };
    Some((on, parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string()))
}

/// An area as it's kept and compared: a path or a name, without "./" in front or "/" behind.
pub fn claim_area(area: &str) -> String {
    let a = area.trim();
    let a = a.strip_prefix("./").unwrap_or(a);
    a.trim_end_matches('/').to_string()
}

/// Two areas overlap when they're the same (any case) or one is a folder the other is in: a claim on
/// "src" covers "src/app.rs", and the other way round.
pub fn areas_overlap(a: &str, b: &str) -> bool {
    let (a, b) = (claim_area(a).to_lowercase(), claim_area(b).to_lowercase());
    !a.is_empty() && !b.is_empty() && (a == b || b.starts_with(&format!("{a}/")) || a.starts_with(&format!("{b}/")))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub agent: String,
    pub area: String,
    pub note: String,
    pub time: u64,
}

/// The claims that hold now, oldest first: each agent's latest claim on an area, unless it let go of
/// it (or of all its claims) since, or it's over CLAIM_SECS old.
pub fn claims(lines: &[Line], now: u64) -> Vec<Claim> {
    let mut out: Vec<Claim> = Vec::new();
    // (a claim is its agent's by the name it goes by now: it follows a rename, as tasks do)
    let renamed = renames(lines);
    for l in lines.iter().filter(|l| l.kind == Kind::Claim) {
        let Some((on, area, note)) = read_claim(&l.text) else { continue };
        let who = now_named(&renamed, &l.from.to_lowercase(), l.time);
        out.retain(|c| !(c.agent == who && (area.is_empty() || c.area.to_lowercase() == area.to_lowercase())));
        if on && !area.is_empty() {
            out.push(Claim { agent: who, area, note, time: l.time });
        }
    }
    out.retain(|c| now.saturating_sub(c.time) <= CLAIM_SECS);
    out
}

/// Others' claims that overlap the area: what an agent is told before it starts on it.
pub fn claimed_by_others<'a>(held: &'a [Claim], agent: &str, area: &str) -> Vec<&'a Claim> {
    held.iter().filter(|c| c.agent != agent && areas_overlap(&c.area, area)).collect()
}

/// `pingpong claims`: a line each (who, what, how long ago, the note).
pub fn claims_shown(held: &[Claim], now: u64) -> String {
    if held.is_empty() {
        return "no claims\n".to_string();
    }
    held.iter().map(|c| format!("{}  {}, {} ago{}\n", c.area, c.agent, age(now.saturating_sub(c.time)), if c.note.is_empty() { String::new() } else { format!(": {}", c.note) })).collect()
}

// ---- the merge queue: branches ready for the lead ----

#[derive(Clone, Debug, PartialEq)]
pub enum QueueLine {
    /// A branch is ready to merge at a commit, with how its tests went, from the repository it's in.
    Ready { branch: String, commit: String, tests: String, repo: String },
    /// The lead merged it (the Ready line's id), with a note.
    Merged { ready: String, note: String },
    /// The lead sent it back (the Ready line's id), and why.
    Back { ready: String, why: String },
}

/// A Queue line's text: the word ("ready", "merged", "back") and its parts, a line each.
pub fn queue_text(q: &QueueLine) -> String {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    match q {
        QueueLine::Ready { branch, commit, tests, repo } => format!("ready\n{}\n{}\n{}\n{}", flat(branch), flat(commit), flat(tests), repo.trim()),
        QueueLine::Merged { ready, note } => format!("merged\n{ready}\n{}", flat(note)),
        // (a why keeps its lines: the review window sends a comment a line)
        QueueLine::Back { ready, why } => format!("back\n{ready}\n{}", why.lines().map(flat).filter(|l| !l.is_empty()).collect::<Vec<_>>().join("\n")),
    }
}

pub fn read_queue(text: &str) -> Option<QueueLine> {
    let p: Vec<&str> = text.splitn(5, '\n').collect();
    let at = |i: usize| p.get(i).copied().unwrap_or("").to_string();
    match p.first().copied()? {
        "ready" if !at(1).is_empty() => Some(QueueLine::Ready { branch: at(1), commit: at(2), tests: at(3), repo: at(4) }),
        "merged" if !at(1).is_empty() => Some(QueueLine::Merged { ready: at(1), note: at(2) }),
        "back" if !at(1).is_empty() => Some(QueueLine::Back { ready: at(1), why: text.splitn(3, '\n').nth(2).unwrap_or("").to_string() }),
        _ => None,
    }
}

/// A branch waiting in the merge queue.
#[derive(Clone, Debug, PartialEq)]
pub struct Ready {
    /// The Ready line's id.
    pub id: String,
    pub agent: String,
    pub branch: String,
    pub commit: String,
    pub tests: String,
    /// The repository the branch is in (empty: an old Ready line, or one sent without it).
    pub repo: String,
    pub time: u64,
}

/// The merge queue, oldest first: each Ready line not yet merged or sent back, and not followed by a
/// newer one for the same branch (that one stands in for it).
pub fn merge_queue(lines: &[Line]) -> Vec<Ready> {
    let mut out: Vec<Ready> = Vec::new();
    for l in lines {
        if l.kind != Kind::Queue {
            for id in expired_in(l) {
                out.retain(|r| r.id != id);
            }
            continue;
        }
        match read_queue(&l.text) {
            Some(QueueLine::Ready { branch, commit, tests, repo }) => {
                out.retain(|r| r.branch != branch);
                out.push(Ready { id: l.id.clone(), agent: l.from.clone(), branch, commit, tests, repo, time: l.time });
            }
            Some(QueueLine::Merged { ready, .. }) | Some(QueueLine::Back { ready, .. }) => out.retain(|r| r.id != ready),
            None => {}
        }
    }
    out
}

/// The queued branch a word names: a Ready line's id, or a branch's name.
pub fn queued<'a>(queue: &'a [Ready], word: &str) -> Option<&'a Ready> {
    queue.iter().find(|r| r.id == word).or_else(|| queue.iter().find(|r| r.branch == word))
}

/// `pingpong queue`: the waiting branches, oldest first, as text or JSON ({"queue":[{id, agent,
/// branch, commit, tests, age}]}).
pub fn queue_shown(queue: &[Ready], now: u64, json: bool) -> String {
    if json {
        let one = |r: &Ready| format!("{{\"id\":{},\"agent\":{},\"branch\":{},\"commit\":{},\"tests\":{},\"age\":{}}}", json_str(&r.id), json_str(&r.agent), json_str(&r.branch), json_str(&r.commit), json_str(&r.tests), now.saturating_sub(r.time));
        return format!("{{\"queue\":[{}]}}\n", queue.iter().map(one).collect::<Vec<_>>().join(","));
    }
    if queue.is_empty() {
        return "the merge queue is empty\n".to_string();
    }
    queue.iter().map(|r| format!("{}  {} at {}, from {}, {} ago: {}\n", r.id, r.branch, r.commit, r.agent, age(now.saturating_sub(r.time)), r.tests)).collect()
}

// ---- reminders ----

/// A time span as typed: 90s, 20m, 2h, 1h30m, 1d (a bare number: minutes). None when it isn't one.
pub fn parse_span(s: &str) -> Option<u64> {
    let s = s.trim().to_lowercase();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n * 60);
    }
    let (mut total, mut n, mut any) = (0u64, String::new(), false);
    for c in s.chars() {
        if c.is_ascii_digit() {
            n.push(c);
            continue;
        }
        let unit = match c {
            's' => 1,
            'm' => 60,
            'h' => 3600,
            'd' => 86400,
            _ => return None,
        };
        total += n.parse::<u64>().ok()? * unit;
        n.clear();
        any = true;
    }
    (any && n.is_empty() && total > 0).then_some(total)
}

/// A Remind line's text: when it's due (seconds since 1970), then what to say.
pub fn remind_text(due: u64, what: &str) -> String {
    format!("{due}\n{}", what.split_whitespace().collect::<Vec<_>>().join(" "))
}

pub fn read_remind(text: &str) -> Option<(u64, String)> {
    let (due, what) = text.split_once('\n')?;
    Some((due.parse().ok()?, what.to_string()))
}

/// A reminder not yet handed over (nor cancelled): its line, when it's due and what it says.
#[derive(Clone, Debug, PartialEq)]
pub struct Reminder {
    pub id: String,
    pub agent: String,
    pub set: u64,
    pub due: u64,
    pub text: String,
}

/// The reminders still to come, soonest first: Remind lines without a Got line for them (pingpong's
/// when it handed one over, the agent's when it cancelled one).
pub fn reminders(lines: &[Line]) -> Vec<Reminder> {
    let gone: HashSet<&str> = lines.iter().filter(|l| l.kind == Kind::Got).map(|l| l.text.as_str()).collect();
    // (one set before its agent was renamed is for the agent by its name now)
    let renames = renames(lines);
    let mut out: Vec<Reminder> = lines
        .iter()
        .filter(|l| l.kind == Kind::Remind && !gone.contains(l.id.as_str()))
        .filter_map(|l| read_remind(&l.text).map(|(due, text)| Reminder { id: l.id.clone(), agent: now_named(&renames, &l.to, l.time), set: l.time, due, text }))
        .collect();
    out.sort_by_key(|r| r.due);
    out
}

/// What the agent is handed when a reminder is due.
pub fn reminder_delivered(r: &Reminder, now: u64) -> String {
    format!("[chat: reminder you set {} ago] {}", age(now.saturating_sub(r.set)), r.text)
}

/// `pingpong remind` with nothing after it: the agent's reminders still to come.
pub fn reminders_shown(list: &[Reminder], agent: &str, now: u64) -> String {
    let mine: Vec<&Reminder> = list.iter().filter(|r| r.agent == agent).collect();
    if mine.is_empty() {
        return format!("no reminders for {agent}\n");
    }
    mine.iter().map(|r| format!("{}  in {}: {}\n", r.id, age(r.due.saturating_sub(now)), r.text)).collect()
}

// ---- standing jobs: an order given again at each WHEN (pingpong every) ----

/// The shortest WHEN a standing job may have.
pub const EVERY_MIN_SECS: u64 = 600;

/// An Every line's text: how often (seconds), then the order's words.
pub fn every_text(span: u64, what: &str) -> String {
    format!("{span}\n{}", what.trim())
}

pub fn read_every(text: &str) -> Option<(u64, String)> {
    let (span, what) = text.split_once('\n')?;
    Some((span.parse().ok().filter(|s| *s > 0)?, what.to_string()))
}

/// A standing job not cancelled: its line, who made it (and gives its orders), the agent, how often, the order.
#[derive(Clone, Debug, PartialEq)]
pub struct Job {
    pub id: String,
    pub from: String,
    pub human: bool,
    pub agent: String,
    pub set: u64,
    pub span: u64,
    pub text: String,
}

impl Job {
    /// How many WHENs have passed since it was made (0: none yet).
    pub fn slot(&self, now: u64) -> u64 {
        now.saturating_sub(self.set) / self.span
    }

    /// When it next fires.
    pub fn next(&self, now: u64) -> u64 {
        self.set + (self.slot(now) + 1) * self.span
    }

    /// The machine it was made on, which alone fires it (a line's id starts with its machine).
    pub fn machine(&self) -> &str {
        self.id.rsplitn(3, '-').nth(2).unwrap_or("")
    }
}

/// The standing jobs: Every lines without a Got line for them (the cancel).
pub fn every_jobs(lines: &[Line]) -> Vec<Job> {
    let gone: HashSet<&str> = lines.iter().filter(|l| l.kind == Kind::Got).map(|l| l.text.as_str()).collect();
    lines
        .iter()
        .filter(|l| l.kind == Kind::Every && !gone.contains(l.id.as_str()))
        .filter_map(|l| read_every(&l.text).map(|(span, text)| Job { id: l.id.clone(), from: l.from.clone(), human: l.human, agent: l.to.clone(), set: l.time, span, text }))
        .collect()
}

/// Whether a job gives its order now: a WHEN has passed, it hasn't given one since, and the last one it
/// gave (same giver, agent and words) isn't still open (that WHEN is skipped: nothing piles up).
pub fn job_due(lines: &[Line], job: &Job, now: u64) -> bool {
    let slot = job.slot(now);
    if slot == 0 {
        return false;
    }
    let given: Vec<&Line> = lines.iter().filter(|l| l.kind == Kind::Order && l.from == job.from && l.to == job.agent && l.text == job.text && l.time >= job.set).collect();
    if given.iter().any(|l| l.time >= job.set + slot * job.span) {
        return false;
    }
    given.last().is_none_or(|last| !tasks(lines).iter().any(|t| t.id == last.id && t.state.open()))
}

/// `pingpong every` with nothing after it: every standing job, with when it next fires.
pub fn jobs_shown(list: &[Job], now: u64) -> String {
    if list.is_empty() {
        return "no standing jobs (pingpong every 1h order NAME TEXT makes one)\n".to_string();
    }
    list.iter().map(|j| format!("{}  every {}: {} orders {} \"{}\", next in {} (fired on {})\n", j.id, age(j.span), j.from, j.agent, task_gist(&j.text, 60), age(j.next(now).saturating_sub(now)), j.machine())).collect()
}

// ---- roles: an agent's setup saved under a name (pingpong role save) ----

/// A saved role: the folder, the program (run: in place of Claude Code; turns: once per message),
/// how permission checks go ("bypass", "ask" or empty: the setting), and the brief it's ordered first.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Role {
    pub name: String,
    pub dir: String,
    pub run: String,
    pub turns: String,
    pub permissions: String,
    pub brief: String,
}

/// The roles file, in the settings folder: plain text, a block a role ("[NAME]", then "key = value"
/// lines; a value's newlines written as \n).
pub fn roles_path() -> PathBuf {
    crate::config::path().with_file_name("roles")
}

pub fn parse_roles(text: &str) -> Vec<Role> {
    let mut out: Vec<Role> = Vec::new();
    for line in text.lines() {
        if let Some(name) = line.trim().strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            out.push(Role { name: name.to_string(), ..Role::default() });
        } else if let (Some(r), Some((key, value))) = (out.last_mut(), line.split_once('=')) {
            let value = unescape(value.trim());
            match key.trim() {
                "dir" => r.dir = value,
                "run" => r.run = value,
                "turns" => r.turns = value,
                "permissions" => r.permissions = value,
                "brief" => r.brief = value,
                _ => {}
            }
        }
    }
    out
}

pub fn roles_text(all: &[Role]) -> String {
    let mut out = String::from("# pingpong's saved roles (pingpong role save / list / drop)\n");
    for r in all {
        out.push_str(&format!("\n[{}]\n", r.name));
        for (key, value) in [("dir", &r.dir), ("run", &r.run), ("turns", &r.turns), ("permissions", &r.permissions), ("brief", &r.brief)] {
            if !value.is_empty() {
                out.push_str(&format!("{key} = {}\n", escape(value)));
            }
        }
    }
    out
}

pub fn roles() -> Vec<Role> {
    parse_roles(&std::fs::read_to_string(roles_path()).unwrap_or_default())
}

/// Saves a role, over one of the same name.
pub fn role_save(role: Role) -> Result<(), String> {
    if !good_name(&role.name) {
        return Err("a role's name is lowercase letters, digits, - and _ (24 at most), as an agent's is".into());
    }
    let mut all: Vec<Role> = roles().into_iter().filter(|r| r.name != role.name).collect();
    all.push(role);
    std::fs::write(roles_path(), roles_text(&all)).map_err(|e| format!("the roles file can't be written: {e}"))
}

/// Removes a role; Err when there's none of that name.
pub fn role_drop(name: &str) -> Result<(), String> {
    let all = roles();
    if !all.iter().any(|r| r.name == name) {
        return Err(format!("there's no role {name} (pingpong role list shows them)"));
    }
    let rest: Vec<Role> = all.into_iter().filter(|r| r.name != name).collect();
    std::fs::write(roles_path(), roles_text(&rest)).map_err(|e| format!("the roles file can't be written: {e}"))
}

/// How an agent started as this role runs: its permission checks ("bypass", "ask", or None: the
/// setting), and its own program (turns: run once per message, as pingpong turns NAME; None: Claude Code).
pub fn role_launch(role: &Role, name: &str) -> (Option<String>, Option<String>) {
    let asked = (!role.permissions.is_empty()).then(|| role.permissions.clone());
    let command = if !role.turns.is_empty() { Some(crate::adapter::Turns::command(name, &role.turns)) } else { (!role.run.is_empty()).then(|| role.run.clone()) };
    (asked, command)
}

/// `pingpong role list`.
pub fn roles_shown(all: &[Role]) -> String {
    if all.is_empty() {
        return "no saved roles (pingpong role save ROLE --dir DIR ... makes one)\n".to_string();
    }
    all.iter()
        .map(|r| {
            let program = if !r.turns.is_empty() { format!(", turns: {}", r.turns) } else if !r.run.is_empty() { format!(", run: {}", r.run) } else { String::new() };
            let perm = if r.permissions.is_empty() { String::new() } else { format!(", {}", r.permissions) };
            let brief = if r.brief.is_empty() { String::new() } else { format!("\n    brief: {}", task_gist(&r.brief, 80)) };
            format!("{}  in {}{program}{perm}{brief}\n", r.name, if r.dir.is_empty() { "(the home folder)" } else { &r.dir })
        })
        .collect()
}

// ---- dropping a task: whoever gave it takes it back ----

/// A Done line's text for a task dropped by whoever gave it, and why.
pub fn drop_text(task: &str, why: &str) -> String {
    format!("{task}\ndropped\n{}", why.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// Whether a Done line drops a task (rather than its agent closing it).
pub fn is_drop(text: &str) -> bool {
    taken_back(text) == Some("dropped")
}

/// How a Done line takes a task out of its agent's hands: "dropped" (by whoever gave it) or
/// "dismissed" (by the person or the lead); None when its agent closed it.
pub fn taken_back(text: &str) -> Option<&str> {
    text.split('\n').nth(1).filter(|w| matches!(*w, "dropped" | "dismissed"))
}

/// Who a Done line must come from to close a task.
#[derive(Clone, Copy)]
enum Closer {
    Agent,
    Giver,
    Anyone,
}

impl Closer {
    /// Whether `by` may close a task that `agent` holds and `giver` gave.
    fn may(self, by: &str, agent: &str, giver: &str) -> bool {
        match self {
            Closer::Agent => by == agent,
            Closer::Giver => by == giver,
            Closer::Anyone => true,
        }
    }
}

// ---- dismissing a task: the person or the lead closes any open one ----

/// A Done line's text for a task dismissed by the person or the lead, and why.
pub fn dismiss_text(task: &str, why: &str) -> String {
    format!("{task}\ndismissed\n{}", why.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The task `pingpong dismiss ID` closes: any open one, but only for the person (`human`) or the lead.
pub fn task_to_dismiss(lines: &[Line], who: &str, human: bool, id: &str) -> Result<Task, String> {
    let lead = lines.iter().rev().find(|l| l.kind == Kind::Lead && l.human).map(|l| l.to.as_str()).unwrap_or("");
    if !human && (lead.is_empty() || who != lead) {
        return Err(format!("only the person or the lead dismisses a task, and {who} isn't the lead (pingpong drop takes back one you gave)"));
    }
    let Some(t) = tasks(lines).into_iter().find(|t| t.id == id) else {
        return Err(format!("there's no task {id} (pingpong tasks lists them)"));
    };
    if !t.state.open() {
        return Err(format!("task {id} is closed already"));
    }
    Ok(t)
}

/// The task `pingpong drop ID` takes back: only one `giver` gave that's still open.
pub fn task_to_drop(lines: &[Line], giver: &str, id: &str) -> Result<Task, String> {
    let Some(t) = tasks(lines).into_iter().find(|t| t.id == id) else {
        return Err(format!("there's no task {id} (pingpong tasks lists them)"));
    };
    if t.from != giver {
        return Err(format!("task {id} was given by {}, not {giver}: only whoever gave a task drops it", t.from));
    }
    if !t.state.open() {
        return Err(format!("task {id} is closed already"));
    }
    Ok(t)
}

// ---- mission control: every open task, when it last moved, and what's stuck ----

/// A task given this long ago that still hasn't reached its agent is stuck: "given, never taken".
pub const NEVER_TAKEN_SECS: u64 = 600;

/// The health check tells a giver its task never reached the agent only this soon after giving it.
pub const NOT_TAKEN_TOLD_SECS: u64 = 3600;

/// An open task as the overview shows it: when anything last happened on it, and why it's stuck
/// (None: it isn't).
#[derive(Clone, Debug, PartialEq)]
pub struct OpenTask {
    pub task: Task,
    /// The machine its agent runs on ("" when not known).
    pub machine: String,
    /// The newest of: its giving, its reaching the agent, and anything its agent said, ordered,
    /// asked, read or closed since.
    pub last: u64,
    pub stuck: Option<String>,
}

/// Why an open task is stuck, if it is: blocked (and why); given and never taken for
/// NEVER_TAKEN_SECS (its agent isn't picking anything up); taken, its agent idle and silent for
/// `quiet`; or abandoned: nothing at all on it for STALE_SECS (it isn't hidden: someone closes it).
pub fn stuck_reason(task: &Task, last: u64, now: u64, working: bool, quiet: u64) -> Option<String> {
    let silent = now.saturating_sub(last);
    match &task.state {
        _ if !task.state.open() => None,
        // (waiting on another task, or for a slot, is where it should be)
        TaskState::Waiting(..) | TaskState::Queued(..) => None,
        _ if (!working || task.state == TaskState::Given) && silent > STALE_SECS => Some("abandoned".to_string()),
        TaskState::Blocked(why, _) => Some(format!("blocked: {why}")),
        TaskState::Given if now.saturating_sub(task.time) >= NEVER_TAKEN_SECS => Some("given, never taken".to_string()),
        TaskState::Taken if !working && silent >= quiet => Some(format!("silent {}", age(silent))),
        _ => None,
    }
}

/// Every open task of the running agents (`running`: machine and name; empty machine when not known),
/// oldest first, with its last activity and whether it's stuck. `working`: the agents busy now;
/// `quiet`: how long an idle agent's silence makes a taken task stuck. (One pass over the lines.)
pub fn open_tasks(lines: &[Line], now: u64, running: &[(String, String)], working: &[String], quiet: u64) -> Vec<OpenTask> {
    open_from(lines, &tasks(lines), now, running, working, quiet)
}

pub(crate) fn open_from(lines: &[Line], all: &[Task], now: u64, running: &[(String, String)], working: &[String], quiet: u64) -> Vec<OpenTask> {
    let mut said: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    let mut got: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    for l in lines {
        match l.kind {
            Kind::Say | Kind::Order | Kind::Ask | Kind::Done | Kind::Blocked | Kind::Read => {
                let t = said.entry(l.from.as_str()).or_insert(0);
                *t = (*t).max(l.time);
            }
            _ => {}
        }
        if l.kind == Kind::Got {
            got.insert(l.text.as_str(), l.time);
        }
    }
    all.iter()
        .filter(|t| t.state.open())
        .filter_map(|task| {
            let machine = running.iter().find(|(_, a)| *a == task.agent)?.0.clone();
            // (what its agent says elsewhere doesn't move a task that never reached it: a given task
            // stays as old as its giving, and turns abandoned after STALE_SECS like any other)
            let last = match task.state {
                TaskState::Given => task.time,
                _ => [Some(task.time), said.get(task.agent.as_str()).copied(), got.get(task.id.as_str()).copied()].into_iter().flatten().max().unwrap_or(task.time),
            };
            let stuck = stuck_reason(task, last, now, working.contains(&task.agent), quiet);
            Some(OpenTask { task: task.clone(), machine, last, stuck })
        })
        .collect()
}

/// A task's text on one line, cut to `n` characters (with "…" when cut).
pub fn task_gist(text: &str, n: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() > n { format!("{}…", flat.chars().take(n).collect::<String>()) } else { flat }
}

/// The request a task is part of: up through its parents to the first (a task nobody handed on).
pub fn request_of<'a>(all: &'a [Task], id: &str) -> Option<&'a Task> {
    let mut t = all.iter().find(|t| t.id == id)?;
    while let Some(up) = t.parent.as_deref().and_then(|p| all.iter().find(|x| x.id == p)) {
        t = up;
    }
    Some(t)
}

/// A task and its parts all the way down, each with its depth (0: the task), parts oldest first.
pub fn request_tree<'a>(all: &'a [Task], top: &'a Task) -> Vec<(usize, &'a Task)> {
    let mut out = vec![(0, top)];
    let mut i = 0;
    while i < out.len() {
        let (d, t) = out[i];
        let parts: Vec<(usize, &Task)> = all.iter().filter(|c| c.parent.as_deref() == Some(t.id.as_str())).map(|c| (d + 1, c)).collect();
        out.splice(i + 1..i + 1, parts);
        i += 1;
    }
    out
}

/// A list of tasks as trees: each task whose parent is in the list right under it (deeper by one),
/// the rest in the list's order.
pub fn as_trees(list: &[Task]) -> Vec<(usize, &Task)> {
    list.iter().filter(|t| t.parent.as_deref().is_none_or(|p| !list.iter().any(|x| x.id == p))).flat_map(|top| request_tree(list, top)).collect()
}

/// How many of a task's parts, all the way down, are still open: a request is done only when they're none.
pub fn parts_open(all: &[Task], t: &Task) -> usize {
    request_tree(all, t).iter().skip(1).filter(|(_, p)| p.state.open()).count()
}

/// A task's state in words, closed ones with their summary, and the parts it still waits on.
fn state_shown(all: &[Task], t: &Task) -> String {
    let word = match &t.state {
        TaskState::Blocked(why, _) => format!("blocked: {}", task_gist(why, 60)),
        TaskState::Done(s, _) => format!("done: {}", task_gist(s, 60)),
        TaskState::Failed(s, _) => format!("failed: {}", task_gist(s, 60)),
        TaskState::Waiting(on) => format!("waiting on {on}"),
        TaskState::Queued(why) => format!("queued: {why}"),
        s => s.word().to_string(),
    };
    match parts_open(all, t) {
        0 => word,
        n if t.state.open() => format!("{word}; {n} part{} open", if n == 1 { "" } else { "s" }),
        n => format!("{word}, but {n} part{} still open", if n == 1 { "" } else { "s" }),
    }
}

/// How far the team is with the request it's on: the newest request handed on in parts with a part
/// still open (as the web page's Agents tab lists them), its parts done out of its parts known so far
/// (an estimate: more can be handed on later), and how many other such requests are open.
#[derive(Clone)]
pub struct Progress {
    pub id: String,
    pub text: String,
    pub from: String,
    pub done: usize,
    pub total: usize,
    /// Each part (below the request itself): its depth, its agent, its words, its state in words, and whether it's open.
    pub parts: Vec<(usize, String, String, String, bool)>,
    /// A part is blocked, or failed.
    pub trouble: bool,
    pub others: usize,
}

pub fn progress(all: &[Task]) -> Option<Progress> {
    let open: Vec<Vec<(usize, &Task)>> = all.iter().rev().filter(|t| t.parent.is_none()).map(|top| request_tree(all, top)).filter(|tree| tree.len() > 1 && tree.iter().any(|(_, t)| t.state.open())).collect();
    let tree = open.first()?;
    let (top, parts) = (tree[0].1, &tree[1..]);
    Some(Progress {
        id: top.id.clone(),
        text: top.text.clone(),
        from: top.from.clone(),
        done: parts.iter().filter(|(_, t)| !t.state.open()).count(),
        total: parts.len(),
        parts: parts.iter().map(|(d, t)| (*d, t.agent.clone(), task_gist(&t.text, 70), state_shown(all, t), t.state.open())).collect(),
        trouble: parts.iter().any(|(_, t)| matches!(t.state, TaskState::Blocked(..) | TaskState::Failed(..))),
        others: open.len() - 1,
    })
}

/// The web page's Agents tab: each request handed on in parts with a part still open, newest first
/// (at most 10), its tasks in tree order: {"requests":[{"id":ID,"parts":[{"depth":0,...},...]}]}.
pub fn requests_json(all: &[Task], now: u64) -> String {
    let trees: Vec<String> = all
        .iter()
        .rev()
        .filter(|t| t.parent.is_none())
        .map(|top| request_tree(all, top))
        .filter(|tree| tree.len() > 1 && tree.iter().any(|(_, t)| t.state.open()))
        .take(10)
        .map(|tree| {
            let parts: Vec<String> = tree.iter().map(|(d, t)| format!("{{\"depth\":{d},\"id\":{},\"agent\":{},\"from\":{},\"age\":{},\"open\":{},\"state\":{},\"text\":{}}}", json_str(&t.id), json_str(&t.agent), json_str(&t.from), now.saturating_sub(t.time), t.state.open(), json_str(&state_shown(all, t)), json_str(&task_gist(&t.text, 200)))).collect();
            format!("{{\"id\":{},\"parts\":[{}]}}", json_str(&tree[0].1.id), parts.join(","))
        })
        .collect();
    format!("{{\"requests\":[{}]}}\n", trees.join(","))
}

/// `pingpong tasks --request ID`: the whole request that task is part of, every part open or closed.
pub fn request_shown(all: &[Task], id: &str, now: u64) -> Result<String, String> {
    let top = request_of(all, id).ok_or_else(|| format!("{id} isn't a task (pingpong tasks lists the open ones with their ids)"))?;
    let mut out = String::new();
    for (d, t) in request_tree(all, top) {
        let pad = "    ".repeat(d);
        out += &format!("{pad}{}{}  {}  from {}, {} ago, {}
{pad}    {}
", if d > 0 { "└ " } else { "" }, t.id, t.agent, t.from, age(now.saturating_sub(t.time)), state_shown(all, t), task_gist(&t.text, 100));
    }
    Ok(out)
}

// ---- a task's story: everything about it, in time order, from the chat's own lines ----

/// One thing that happened on a task. `what`: given, taken, said, asked, told (an order to someone
/// that isn't a part), part (handed on: `part` is its own story), blocked, unblocked, ready, merged,
/// sent back, done, failed or dropped. `who`: whoever did it; `text`: its words.
#[derive(Clone, Debug, PartialEq)]
pub struct StoryEvent {
    pub time: u64,
    pub what: &'static str,
    pub who: String,
    pub text: String,
    pub part: Option<Story>,
}

/// A task and what happened on it, oldest first.
#[derive(Clone, Debug, PartialEq)]
pub struct Story {
    pub task: Task,
    pub events: Vec<StoryEvent>,
}

/// `pingpong task ID`: the task's story. What its agent said, asked or ordered counts from its giving
/// to its closing (all of it, even what was about another task open at the same time: the lines don't
/// say which); a branch it made ready in that time is followed to its merge or sending back, even
/// after the task closed. Read-only: it changes nothing.
pub fn task_story(lines: &[Line], id: &str) -> Option<Story> {
    let renames = renames(lines);
    let names: Vec<String> = lines.iter().map(|l| now_named(&renames, &l.from, l.time)).collect();
    story_of(lines, &names, &tasks(lines), id)
}

fn story_of(lines: &[Line], names: &[String], all: &[Task], id: &str) -> Option<Story> {
    let task = all.iter().find(|t| t.id == id)?.clone();
    let start = lines.iter().position(|l| l.id == id)?;
    let ev = |l: &Line, what: &'static str, who: &str, text: String| StoryEvent { time: l.time, what, who: who.to_string(), text, part: None };
    let mut events = vec![StoryEvent { time: task.time, what: "given", who: task.from.clone(), text: task.text.clone(), part: None }];
    let (mut open, mut taken, mut blocked) = (true, false, false);
    let mut readies: HashSet<&str> = HashSet::new();
    for (i, l) in lines.iter().enumerate().skip(start + 1) {
        let mine = names[i] == task.agent;
        if open && task.expired() && expired_in(l).any(|e| e == id) {
            open = false;
            events.push(ev(l, "expired", "", "nothing was said of it for days".into()));
        }
        match l.kind {
            Kind::Got if open && !taken && l.text == id => {
                taken = true;
                events.push(ev(l, "taken", &task.agent, "it reached its agent".into()));
            }
            Kind::Got if open && mine => {
                if let Some((_, report)) = crate::report::read(&l.text).filter(|(t, _)| *t == id) {
                    events.push(ev(l, "report", &task.agent, report));
                }
            }
            Kind::Read if open && !taken && mine && l.text.split_whitespace().any(|w| w == id) => {
                taken = true;
                events.push(ev(l, "taken", &task.agent, "read from its inbox".into()));
            }
            Kind::Say | Kind::Ask | Kind::Order if open && mine => {
                // (a blocked task opens again when its agent next speaks, as `tasks` has it)
                if blocked {
                    blocked = false;
                    events.push(ev(l, "unblocked", &task.agent, "its agent spoke again".into()));
                }
                let part = (l.kind == Kind::Order).then(|| all.iter().find(|t| t.id == l.id && t.parent.as_deref() == Some(id))).flatten();
                match part {
                    Some(p) => events.push(StoryEvent { part: story_of(lines, names, all, &p.id), ..ev(l, "part", &task.agent, l.text.clone()) }),
                    None if l.kind == Kind::Order => events.push(StoryEvent { who: format!("{} to {}", task.agent, l.to), ..ev(l, "told", "", l.text.clone()) }),
                    None => events.push(ev(l, if l.kind == Kind::Ask { "asked" } else { "said" }, &task.agent, l.text.clone())),
                }
            }
            Kind::Blocked if open && mine => {
                if let Some((_, why)) = read_blocked(&l.text).filter(|(t, _)| t == id) {
                    blocked = true;
                    events.push(ev(l, "blocked", &task.agent, why));
                }
            }
            Kind::Queue => match read_queue(&l.text) {
                Some(QueueLine::Ready { branch, commit, tests, .. }) if open && mine => {
                    readies.insert(l.id.as_str());
                    events.push(ev(l, "ready", &task.agent, format!("{branch} at {commit}: {tests}")));
                }
                Some(QueueLine::Merged { ready, note }) if readies.contains(ready.as_str()) => events.push(ev(l, "merged", &names[i], note)),
                Some(QueueLine::Back { ready, why }) if readies.contains(ready.as_str()) => events.push(ev(l, "sent back", &names[i], why)),
                _ => {}
            },
            // (closed by its agent, or dropped by whoever gave it: the first such line, as `tasks` has it)
            Kind::Done if open => {
                if let Some((t, ok, summary)) = read_done(&l.text) {
                    // (a dismissal: only the one that closed it, which tasks() has already judged)
                    let how = taken_back(&l.text);
                    let by_right = match how {
                        Some("dismissed") => matches!(&task.state, TaskState::Done(s, at) if s.starts_with("dismissed") && *at == l.time),
                        Some(_) => names[i] == task.from,
                        None => mine,
                    };
                    if t == id && by_right {
                        open = false;
                        let what = match how { Some("dismissed") => "dismissed", Some(_) => "dropped", None if ok => "done", None => "failed" };
                        let summary = summary.trim_start_matches("dropped: ").trim_start_matches("dismissed: ").to_string();
                        events.push(ev(l, what, &names[i], summary));
                    }
                }
            }
            _ => {}
        }
    }
    Some(Story { task, events })
}

fn story_time(t: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t as i64, 0).single().map(|t| t.format("%d %b %H:%M").to_string()).unwrap_or_default()
}

/// A task's state in words, for the story's head and its last line.
fn story_state(t: &Task) -> String {
    match &t.state {
        TaskState::Blocked(why, _) => format!("blocked: {why}"),
        TaskState::Done(..) if t.expired() => "expired".to_string(),
        TaskState::Done(..) => "done".to_string(),
        TaskState::Failed(..) => "failed".to_string(),
        s => s.word().to_string(),
    }
}

fn story_lines(s: &Story, pad: &str, out: &mut String) {
    // (a part's own "given" is its line in the story above it)
    let skip = if pad.is_empty() { 0 } else { 1 };
    for e in s.events.iter().skip(skip) {
        let head = match e.what {
            "given" => format!("given by {} to {}", e.who, s.task.agent),
            "part" => format!("{} handed on a part to {} ({})", e.who, e.part.as_ref().map(|p| p.task.agent.as_str()).unwrap_or("?"), e.part.as_ref().map(|p| p.task.id.as_str()).unwrap_or("?")),
            "told" => e.who.clone(),
            "said" | "asked" => format!("{} {}", e.who, e.what),
            "taken" | "unblocked" => format!("{}: {}", e.what, e.text),
            "ready" => format!("{} made a branch ready", e.who),
            "merged" | "sent back" => format!("{} by {}", e.what, e.who),
            "dropped" | "dismissed" => format!("{} by {}", e.what, e.who),
            other => other.to_string(),
        };
        out.push_str(&format!("{pad}{}  {head}\n", story_time(e.time)));
        if !matches!(e.what, "taken" | "unblocked") && !e.text.trim().is_empty() {
            for l in e.text.trim().lines() {
                out.push_str(&format!("{pad}              {l}\n"));
            }
        }
        if let Some(p) = &e.part {
            story_lines(p, &format!("{pad}    "), out);
        }
    }
    if s.task.state.open() {
        out.push_str(&format!("{pad}(still open: {})\n", story_state(&s.task)));
    }
}

/// `pingpong task ID`'s text: a head line, then each event with its time, its words indented under
/// it, and each part's own story indented under the line that handed it on.
pub fn story_shown(s: &Story) -> String {
    let mut out = format!("task {}: {}, from {}, {}\n", s.task.id, s.task.agent, s.task.from, story_state(&s.task));
    if let Some(p) = &s.task.parent {
        out += &format!("(a part of {p}: pingpong task {p})\n");
    }
    story_lines(s, "", &mut out);
    out
}

/// `pingpong task ID --json`: {"id","agent","from","state","parent","text","events":[{"time","what",
/// "who","text","part":{...}|null}]}; times in seconds since 1970.
pub fn story_json(s: &Story) -> String {
    let t = &s.task;
    let events: Vec<String> = s.events.iter().map(|e| format!("{{\"time\":{},\"what\":{},\"who\":{},\"text\":{},\"part\":{}}}", e.time, json_str(e.what), json_str(&e.who), json_str(&e.text), e.part.as_ref().map(story_json).unwrap_or_else(|| "null".into()))).collect();
    format!(
        "{{\"id\":{},\"agent\":{},\"from\":{},\"state\":{},\"parent\":{},\"text\":{},\"events\":[{}]}}",
        json_str(&t.id),
        json_str(&t.agent),
        json_str(&t.from),
        json_str(t.state.word()),
        t.parent.as_deref().map(json_str).unwrap_or_else(|| "null".into()),
        json_str(&t.text),
        events.join(",")
    )
}

/// `pingpong task ID [--json]`: the story, or why there's none.
pub fn task_story_shown(lines: &[Line], id: &str, json: bool) -> Result<String, String> {
    let s = task_story(lines, id).ok_or_else(|| format!("there's no task {id} (pingpong tasks lists the open ones with their ids; pingpong search finds older ones)"))?;
    Ok(if json { story_json(&s) + "\n" } else { story_shown(&s) })
}

/// One open task as JSON: the fields `pingpong status --json` gives a task, and its agent's; with
/// `all`, its parent and the request it is part of too.
fn open_task_json(o: &OpenTask, now: u64, all: &[Task]) -> String {
    let t = &o.task;
    let request = request_of(all, &t.id).map(|r| r.id.as_str()).unwrap_or(&t.id);
    format!(
        "{{\"id\":{},\"agent\":{},\"machine\":{},\"from\":{},\"age\":{},\"state\":{},\"text\":{},\"last\":{},\"stuck\":{},\"parent\":{},\"request\":{}}}",
        json_str(&t.id),
        json_str(&t.agent),
        json_str(&o.machine),
        json_str(&t.from),
        now.saturating_sub(t.time),
        json_str(t.state.word()),
        json_str(&t.text),
        now.saturating_sub(o.last),
        o.stuck.as_deref().map(json_str).unwrap_or_else(|| "null".to_string()),
        t.parent.as_deref().map(json_str).unwrap_or_else(|| "null".to_string()),
        json_str(request)
    )
}

/// `pingpong tasks`: the open tasks (only `agent`'s when given; only the stuck ones with `stuck_only`),
/// as text (a line each, then the count) or as JSON ({"tasks":[...]}, the fields of status's stuck list
/// plus state, last and stuck).
pub fn tasks_shown(all: &[Task], open: &[OpenTask], now: u64, agent: Option<&str>, stuck_only: bool, json: bool) -> String {
    let rows: Vec<&OpenTask> = open.iter().filter(|o| agent.is_none_or(|a| o.task.agent == a) && (!stuck_only || o.stuck.is_some())).collect();
    if json {
        return format!("{{\"tasks\":[{}]}}\n", rows.iter().map(|o| open_task_json(o, now, all)).collect::<Vec<_>>().join(","));
    }
    if rows.is_empty() {
        return format!("no {}open tasks{}\n", if stuck_only { "stuck " } else { "" }, agent.map(|a| format!(" for {a}")).unwrap_or_default());
    }
    let row = |o: &OpenTask, pad: &str, mark: &str| {
        let t = &o.task;
        let moved = if o.last > t.time { format!(", last moved {} ago", age(now.saturating_sub(o.last))) } else { String::new() };
        let stuck = o.stuck.as_deref().map(|s| format!("  STUCK: {s}")).unwrap_or_default();
        format!("{pad}{mark}{}  {} (on {})  from {}, {} ago, {}{moved}{stuck}\n{pad}    {}\n", t.id, t.agent, if o.machine.is_empty() { "?" } else { &o.machine }, t.from, age(now.saturating_sub(t.time)), state_shown(all, t), task_gist(&t.text, 100))
    };
    let mut out = String::new();
    if agent.is_some() || stuck_only {
        // (one agent's, or the stuck ones: a list, each part saying which request it belongs to)
        for o in &rows {
            out += &row(o, "", "");
            if let Some(top) = request_of(all, &o.task.id).filter(|r| r.id != o.task.id) {
                out += &format!("    part of {} ({}'s, from {})\n", top.id, top.agent, top.from);
            }
        }
    } else {
        // (by request: each open task under the one it is part of, closed ones above it kept as a line)
        let mut seen: HashSet<&str> = HashSet::new();
        for o in &rows {
            let top = request_of(all, &o.task.id).unwrap_or(&o.task);
            if !seen.insert(top.id.as_str()) {
                continue;
            }
            for (d, t) in request_tree(all, top) {
                let open_below = request_tree(all, t).iter().any(|(_, x)| rows.iter().any(|r| r.task.id == x.id));
                if !open_below {
                    continue;
                }
                let (pad, mark) = ("    ".repeat(d), if d > 0 { "└ " } else { "" });
                match rows.iter().find(|r| r.task.id == t.id) {
                    Some(o) => out += &row(o, &pad, mark),
                    None => out += &format!("{pad}{mark}{}  {}  from {}, {} ago, {}\n{pad}    {}\n", t.id, t.agent, t.from, age(now.saturating_sub(t.time)), state_shown(all, t), task_gist(&t.text, 100)),
                }
            }
        }
    }
    let stuck = rows.iter().filter(|o| o.stuck.is_some()).count();
    out += &format!("{} open, {} stuck\n", rows.len(), stuck);
    out
}

/// The messages handed to an agent since it last did anything in the chat (said, read, asked or
/// closed something): what an agent on another machine is taken to have unread.
pub fn waiting_for(lines: &[Line], agent: &str) -> usize {
    let since = lines.iter().rposition(|l| l.from == agent && matches!(l.kind, Kind::Say | Kind::Order | Kind::Read | Kind::Ask | Kind::Done | Kind::Blocked | Kind::Model)).map(|i| i + 1).unwrap_or(0);
    let handed: HashSet<&str> = lines.iter().filter(|l| l.kind == Kind::Got && l.to.split(", ").any(|n| n == agent)).map(|l| l.text.as_str()).collect();
    lines[since..].iter().filter(|l| matches!(l.kind, Kind::Order | Kind::Answer | Kind::Done | Kind::Blocked) && handed.contains(l.id.as_str())).count()
}

// ---- expiry: open tasks and ready branches nobody has touched for days close by themselves ----

/// How a Got line from pingpong begins when it says what expired: the ids of tasks and Ready lines
/// follow. (A Got line is hidden in every version, and one from before this takes the text for an
/// order's id it doesn't know. The words about it are lines of their own.)
const EXPIRED: &str = "expired\n";

/// The ids in one such line, at most: it must fit in one swap (see `sync_limits`).
const EXPIRED_IDS: usize = 50;

/// Up to this many at once are each said, their giver told; more (a first clean-up) are one line.
pub const EXPIRED_SAID: usize = 5;

const DAY: u64 = 24 * 3600;

/// The texts of the Got lines that expire these.
pub fn expired_texts(ids: &[String]) -> Vec<String> {
    ids.chunks(EXPIRED_IDS).map(|some| format!("{EXPIRED}{}", some.join(" "))).collect()
}

/// What a line expires (nothing, for most).
fn expired_in(l: &Line) -> impl Iterator<Item = &str> {
    let ids = if l.kind == Kind::Got && l.from == "pingpong" && !l.human { l.text.strip_prefix(EXPIRED) } else { None };
    ids.unwrap_or("").split_whitespace()
}

/// When anything last happened on each open task. On an agent's newest: anything the agent said counts.
/// On its older ones only what's about them (its talk is of something else by then): their reaching
/// it, or a line that names their id. A part's counts for the task it's part of too.
fn last_on(lines: &[Line], all: &[Task]) -> std::collections::HashMap<String, u64> {
    let mut named: std::collections::HashMap<&str, u64> = std::collections::HashMap::new();
    for l in lines.iter().filter(|l| (l.from != "pingpong" || l.kind == Kind::Got) && l.kind != Kind::Clip) {
        for w in l.text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).filter(|w| w.len() > 18 && looks_like_id(w)) {
            let t = named.entry(w).or_insert(0);
            *t = (*t).max(l.time);
        }
    }
    let words = last_words(lines);
    let mut newest: HashSet<&str> = HashSet::new();
    let mut out: std::collections::HashMap<String, u64> = std::collections::HashMap::new();
    // (newest first, so a task's parts, given after it, come before it)
    for t in all.iter().rev() {
        if let (TaskState::Done(_, at) | TaskState::Failed(_, at), Some(p)) = (&t.state, &t.parent) {
            let up = out.entry(p.clone()).or_insert(0);
            *up = (*up).max(*at);
        }
        if !t.state.open() {
            continue;
        }
        let said = if newest.insert(t.agent.as_str()) && t.state != TaskState::Given { words.get(&t.agent).copied() } else { None };
        let last = [Some(t.time), said, named.get(t.id.as_str()).copied(), out.get(&t.id).copied()].into_iter().flatten().max().unwrap_or(t.time);
        out.insert(t.id.clone(), last);
        if let Some(p) = &t.parent {
            let up = out.entry(p.clone()).or_insert(0);
            *up = (*up).max(last);
        }
    }
    out
}

/// Long enough for another machine's window to clear up its own lines, and for that to reach this one.
pub const OTHERS_WAIT_SECS: u64 = 300;

/// Who is around, for `due_to_expire`.
pub struct Around<'a> {
    /// This machine's name: a line's id says which machine it was made on, and that one expires it;
    /// another does only a day later (that machine may be off for good).
    pub machine: &'a str,
    /// This window has been up for OTHERS_WAIT_SECS: until then other machines' lines are left alone.
    /// (Two windows started together, each with weeks of old tasks, would both clear up all of them.)
    pub settled: bool,
    /// The agents at work now.
    pub working: &'a [String],
    /// Agents on a machine out of sight, and since when: what they've said since isn't known here.
    pub away: &'a [(String, u64)],
}

/// The open tasks with nothing on them for `task_days`, and the ready branches waiting longer than
/// `queue_days` (0: never), for this machine to expire now.
pub fn due_to_expire(lines: &[Line], now: u64, task_days: u64, queue_days: u64, around: &Around) -> (Vec<Task>, Vec<Ready>) {
    let past = |id: &str, last: u64, days: u64| {
        let ours = id.strip_prefix(around.machine).is_some_and(|rest| rest.starts_with('-'));
        days > 0 && (ours || around.settled) && now.saturating_sub(last) >= days.saturating_mul(DAY) + if ours { 0 } else { DAY }
    };
    let all = if task_days > 0 { tasks(lines) } else { Vec::new() };
    let last = last_on(lines, &all);
    let open: HashSet<&str> = all.iter().filter(|t| t.state.open()).map(|t| t.id.as_str()).collect();
    let due = all.iter().filter(|t| {
        let waits = matches!(&t.state, TaskState::Waiting(on) if open.contains(on.as_str()));
        let busy = t.state != TaskState::Given && around.working.contains(&t.agent) && !all.iter().any(|o| o.agent == t.agent && o.state.open() && o.time > t.time);
        let away = around.away.iter().find(|(a, _)| *a == t.agent).map(|(_, since)| *since).unwrap_or(0);
        t.state.open() && !waits && !busy && past(&t.id, last.get(&t.id).copied().unwrap_or(t.time).max(away), task_days)
    });
    (due.cloned().collect(), merge_queue(lines).into_iter().filter(|r| past(&r.id, r.time, queue_days)).collect())
}

/// What's said of what has just expired: for a few, whom to tell and about which id, a line each; for
/// more, the one line about them all.
pub fn expired_words(tasks: &[Task], queue: &[Ready], task_days: u64, queue_days: u64) -> Result<Vec<(String, String, String)>, String> {
    let days = |n: u64| if n == 1 { "a day".to_string() } else { format!("{n} days") };
    let some = |n: usize, one: &str, more: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {more}") };
    if tasks.len() + queue.len() > EXPIRED_SAID {
        let mut what = Vec::new();
        if !tasks.is_empty() {
            what.push(format!("{} with nothing on {} for {}", some(tasks.len(), "open task", "open tasks"), if tasks.len() == 1 { "it" } else { "them" }, days(task_days)));
        }
        if !queue.is_empty() {
            what.push(format!("{} waiting over {}", some(queue.len(), "ready-to-merge branch", "ready-to-merge branches"), days(queue_days)));
        }
        return Err(format!("cleared up: {}. They're closed as expired; Settings > Chat and agents says after how long", what.join(", and ")));
    }
    let mut out: Vec<(String, String, String)> = tasks.iter().map(|t| (t.from.clone(), t.id.clone(), format!("task {} for {} (\"{}\") expired: nothing was said of it for {}. Order it again if it still matters", t.id, t.agent, task_gist(&t.text, 60), days(task_days)))).collect();
    out.extend(queue.iter().map(|r| (r.agent.clone(), r.id.clone(), format!("{} at {} left the merge queue: it waited over {}. pingpong ready puts it back", r.branch, r.commit, days(queue_days)))));
    Ok(out)
}

// ---- free tasks: taken by an agent that's gone, for another to have ----

/// The taken tasks whose agent isn't running anywhere (`gone`: each such agent, and since when) for
/// `wait` seconds: free for another. Once it's abandoned, a task isn't listed for this any more.
pub fn free_tasks(lines: &[Line], now: u64, gone: &std::collections::HashMap<String, u64>, wait: u64) -> Vec<OpenTask> {
    if gone.is_empty() { return Vec::new(); }
    free_from(lines, &tasks(lines), now, gone, wait)
}

pub(crate) fn free_from(lines: &[Line], all: &[Task], now: u64, gone: &std::collections::HashMap<String, u64>, wait: u64) -> Vec<OpenTask> {
    if gone.is_empty() {
        return Vec::new();
    }
    let last = last_on(lines, all);
    all.iter()
        .filter(|t| matches!(t.state, TaskState::Taken | TaskState::Blocked(..)) && gone.get(&t.agent).is_some_and(|since| now.saturating_sub(*since) >= wait))
        .map(|task| OpenTask { machine: String::new(), last: last.get(&task.id).copied().unwrap_or(task.time), stuck: Some(format!("free: {} isn't running (pingpong reassign {} NAME)", task.agent, task.id)), task: task.clone() })
        .filter(|o| now.saturating_sub(o.last) <= STALE_SECS)
        .collect()
}

/// The note to a free task's giver, unless it has been told.
pub fn free_note(lines: &[Line], task: &Task) -> Option<String> {
    let how = format!("pingpong reassign {} NAME", task.id);
    let told = lines.iter().any(|l| l.kind == Kind::Blocked && l.from == "pingpong" && l.text.contains(&how));
    (!told).then(|| format!("[chat] {} isn't running any more, so its task (\"{}\") is free: {how} gives it to another agent", task.agent, task_gist(&task.text, 60)))
}

/// The task `pingpong reassign ID` hands on, for `who`: only for whoever gave it, the person or the lead.
/// `free`: the tasks that are (see `free_tasks`), or whose agent has gone.
pub fn task_to_reassign(lines: &[Line], who: &str, human: bool, id: &str, gone: &dyn Fn(&str) -> bool) -> Result<Task, String> {
    let task = task_to_drop(lines, who, id).or_else(|why| if why.contains("only whoever gave") { task_to_dismiss(lines, who, human, id).map_err(|_| format!("task {id} is for whoever gave it, the person or the lead to reassign")) } else { Err(why) })?;
    if !gone(&task.agent) {
        return Err(format!("{} still has task {id} (it's running, or its machine is out of sight): pingpong drop {id} takes it back first", task.agent));
    }
    Ok(task)
}

// ---- the health check: an agent sitting on a task without a word ----

/// What the health check does about a task (see `health`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Health {
    Fine,
    /// The agent is told it has gone quiet (the first note).
    Nudge,
    /// Whoever gave the task is told the agent has gone quiet (the second, and last).
    Quiet,
    /// Whoever gave the task is told the agent waits at a dialog, which nobody else can see.
    Dialog,
    /// Whoever gave the task is told it never reached the agent (the one note).
    NotTaken,
}

/// pingpong's notes about a task so far: when the agent was nudged, and when the giver was told.
fn health_notes(lines: &[Line], task: &Task) -> (Option<u64>, Option<u64>) {
    let notes = lines.iter().filter(|l| l.from == "pingpong" && l.kind == Kind::Blocked && read_blocked(&l.text).is_some_and(|(id, _)| id == task.id));
    let (mut nudged, mut told) = (None, None);
    for l in notes {
        if l.to == task.agent { nudged = Some(l.time) } else { told = Some(l.time) }
    }
    (nudged, told)
}

/// The health check's decision for one task, given whether its agent is working now (its pane says
/// "esc to interrupt") or waiting at a dialog, and how long counts as quiet. A task given
/// NEVER_TAKEN_SECS ago that hasn't reached its agent: whoever gave it is told, once. A taken task whose agent
/// has said nothing and closed nothing for that long, and isn't working, gets a nudge to the agent;
/// the same again after the nudge, and whoever gave it is told. Two notes a task at most, ever (they
/// are lines in the chat, so a restart of the window doesn't send them again).
pub fn health(lines: &[Line], task: &Task, now: u64, working: bool, at_dialog: bool, quiet: u64) -> Health {
    let (nudged, told) = health_notes(lines, task);
    if told.is_some() {
        return Health::Fine;
    }
    // given NEVER_TAKEN_SECS ago and it hasn't reached the agent: the giver is told, once; only
    // within NOT_TAKEN_TOLD_SECS of its giving (older ones, from before this check, aren't news:
    // they'd all be told at once; they're in the Stuck list)
    if task.state == TaskState::Given {
        let given = now.saturating_sub(task.time);
        return if (NEVER_TAKEN_SECS..NOT_TAKEN_TOLD_SECS).contains(&given) { Health::NotTaken } else { Health::Fine };
    }
    if task.state != TaskState::Taken {
        return Health::Fine;
    }
    if at_dialog {
        return Health::Dialog;
    }
    if working {
        return Health::Fine;
    }
    let said = lines.iter().filter(|l| l.from == task.agent && matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask | Kind::Done | Kind::Blocked)).map(|l| l.time).max();
    let last = [Some(task.time), said, nudged].into_iter().flatten().max().unwrap_or(task.time);
    match (now.saturating_sub(last) >= quiet, nudged) {
        (false, _) => Health::Fine,
        (true, None) => Health::Nudge,
        (true, Some(_)) => Health::Quiet,
    }
}

/// The note the health check sends for its decision: who it goes to, and the text (as typed).
pub fn health_note(health: Health, task: &Task, now: u64) -> Option<(String, String)> {
    let what: String = task.text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(60).collect();
    let task_named = format!("task {} (\"{what}\")", task.id);
    let mins = now.saturating_sub(task.time) / 60;
    match health {
        Health::Fine => None,
        Health::Nudge => Some((task.agent.clone(), format!("[chat] you have had {task_named} for {mins} min without a word: say where it stands, or pingpong blocked / done / failed"))),
        Health::Quiet => Some((task.from.clone(), format!("[chat] {} has gone quiet on {task_named}", task.agent))),
        Health::Dialog => Some((task.from.clone(), format!("[chat] {} is waiting at a dialog in its terminal, on {task_named}: nobody can see that from the chat", task.agent))),
        Health::NotTaken => Some((task.from.clone(), format!("[chat] {task_named} hasn't reached {} in {mins} min: it may be at a dialog, or not reading its inbox (pingpong tasks --stuck)", task.agent))),
    }
}

/// What's in a pane is a dialog waiting for a key (a choice, a confirmation, a trust question), not
/// Claude Code's prompt and not work going on.
pub fn at_dialog(screen: &str) -> bool {
    const DIALOG: [&str; 8] = ["Enter to confirm", "Enter to select", "Esc to cancel", "to navigate", "trust this folder", "Press Enter", "(y/n)", "[Y/n]"];
    let lines: Vec<&str> = screen.lines().filter(|l| !l.trim().is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(12)..].join("\n");
    !screen.contains("esc to interrupt") && !ready_prompt(screen) && DIALOG.iter().any(|w| tail.contains(w))
}

/// An agent as `pingpong status` reports it.
#[derive(Clone, Debug, PartialEq)]
pub struct AgentStatus {
    pub name: String,
    pub machine: String,
    pub working: bool,
    pub task: Option<Task>,
    pub unread: usize,
    /// Its machine is out of sight: since when (it was last seen then).
    pub offline: Option<u64>,
    /// How full its context is, what it has written and worked (a Claude Code agent's only).
    pub usage: Option<crate::usage::Usage>,
}

// ---- other machines' agents as last seen: still listed while their machine is offline ----

/// What this window last saw of each other machine: its agents, and when it was last in sight.
pub type FarSeen = std::collections::BTreeMap<String, (Vec<String>, u64)>;

/// A machine counts as offline once it has been out of sight this long (a dropped connection is
/// usually back well within it).
pub const OFFLINE_SECS: u64 = 90;

/// A machine out of sight this long is forgotten (its connection deleted, or gone for good).
pub const FORGET_SECS: u64 = 7 * 24 * 3600;

/// The far-agents file: a machine a line, "MACHINE\tLAST SEEN\tNAME NAME ...".
pub fn far_seen_read(text: &str) -> FarSeen {
    text.lines()
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (m, t) = (f.next()?.trim(), f.next()?.trim().parse().ok()?);
            (!m.is_empty()).then(|| (m.to_string(), (f.next().unwrap_or("").split_whitespace().filter(|n| good_name(n)).map(str::to_string).collect(), t)))
        })
        .collect()
}

pub fn far_seen_text(seen: &FarSeen) -> String {
    seen.iter().map(|(m, (agents, t))| format!("{m}\t{t}\t{}\n", agents.join(" "))).collect()
}

/// A first record when there is none, from the chat: each agent that spoke in the last STALE_SECS,
/// on the machine its newest line was written on (a line's id starts with its machine's name), and
/// when that machine last wrote. (A window started while the other machine was down has seen nothing.)
pub fn far_seen_from_chat(lines: &[Line], here: &str, now: u64) -> FarSeen {
    let mut newest: std::collections::BTreeMap<&str, (&str, u64)> = std::collections::BTreeMap::new();
    let mut last: std::collections::BTreeMap<&str, u64> = std::collections::BTreeMap::new();
    for l in lines.iter().filter(|l| now.saturating_sub(l.time) < STALE_SECS) {
        let Some(m) = l.id.rsplitn(3, '-').nth(2) else { continue };
        let t = last.entry(m).or_insert(0);
        *t = (*t).max(l.time);
        if !l.human && l.from != "pingpong" && good_name(&l.from) && matches!(l.kind, Kind::Say | Kind::Order | Kind::Done | Kind::Read) {
            newest.insert(l.from.as_str(), (m, l.time));
        }
    }
    let mut seen = FarSeen::new();
    for (agent, (m, at)) in newest.into_iter().filter(|(_, (m, _))| *m != here) {
        // (an agent renamed since is listed once, by its name now)
        let agents = &mut seen.entry(m.to_string()).or_insert_with(|| (Vec::new(), last[m])).0;
        let name = current_name(lines, agent, at);
        if !agents.contains(&name) {
            agents.push(name);
        }
    }
    seen
}

/// Brings `seen` up to date with the machines in sight now (each with its agents, perhaps none),
/// and says which machines have just gone offline and which have just come back. `offline`: the
/// machines already said to be offline.
pub fn far_seen_update(seen: &mut FarSeen, offline: &mut std::collections::BTreeSet<String>, in_sight: &[(String, Vec<String>)], now: u64) -> (Vec<String>, Vec<String>) {
    let mut back = Vec::new();
    for (m, agents) in in_sight {
        seen.insert(m.clone(), (agents.clone(), now));
        if offline.remove(m) {
            back.push(m.clone());
        }
    }
    seen.retain(|_, (_, t)| now.saturating_sub(*t) < FORGET_SECS);
    offline.retain(|m| seen.contains_key(m));
    let gone: Vec<String> = seen.iter().filter(|(m, (_, t))| !offline.contains(*m) && now.saturating_sub(*t) >= OFFLINE_SECS).map(|(m, _)| m.clone()).collect();
    offline.extend(gone.iter().cloned());
    (gone, back)
}

/// The chat's line when a machine drops out of sight, or comes back.
pub fn far_seen_note(machine: &str, agents: &[String], since: u64, gone: bool) -> String {
    let who = if agents.is_empty() { String::new() } else { format!(": {} ", and_list(agents)) };
    if gone {
        format!("{machine} is offline (last seen {}){who}{}", chat_time(since), if agents.is_empty() { "" } else { "can't be reached until it's back" })
    } else {
        format!("{machine} is back{who}{}", if agents.is_empty() { "" } else { "can be reached again" })
    }
}

/// "a", "a and b", "a, b and c".
fn and_list(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

fn chat_time(t: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(t as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default()
}

pub fn json_str(s: &str) -> String {
    let mut out = String::from("\"");
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// `pingpong status`'s agents, as text (a line each, its task's text under it, then the stuck tasks)
/// or as JSON: {"agents":[{name, machine, working, task: {id, from, age, state, text, last, stuck},
/// unread, open}], "stuck":[{id, agent, machine, from, age, reason, text}]}, with ages and `last` in
/// seconds ago, `stuck` null or why, and `open` the agent's count of open tasks. `open`: every open
/// task (see `open_tasks`), for the counts, the last activity and the stuck list.
pub fn status_shown(agents: &[AgentStatus], open: &[OpenTask], now: u64, json: bool) -> String {
    let count = |a: &AgentStatus| open.iter().filter(|o| o.task.agent == a.name).count();
    let of = |t: &Task| open.iter().find(|o| o.task.id == t.id);
    let stuck: Vec<&OpenTask> = open.iter().filter(|o| o.stuck.is_some()).collect();
    if json {
        let one = |a: &AgentStatus| {
            let task = match &a.task {
                Some(t) => {
                    let (last, why) = of(t).map(|o| (o.last, o.stuck.clone())).unwrap_or((t.time, None));
                    format!(
                        "{{\"id\":{},\"from\":{},\"age\":{},\"state\":{},\"text\":{},\"last\":{},\"stuck\":{}}}",
                        json_str(&t.id),
                        json_str(&t.from),
                        now.saturating_sub(t.time),
                        json_str(t.state.word()),
                        json_str(&t.text),
                        now.saturating_sub(last),
                        why.as_deref().map(json_str).unwrap_or_else(|| "null".to_string())
                    )
                }
                None => "null".to_string(),
            };
            let offline = a.offline.map(|t| json_str(&chat_time(t))).unwrap_or_else(|| "null".to_string());
            let usage = a.usage.as_ref().map(|u| format!("{{\"context\":{},\"limit\":{},\"percent\":{},\"out\":{},\"working\":{}}}", u.context, u.limit, u.percent(), u.out, u.working)).unwrap_or_else(|| "null".to_string());
            format!("{{\"name\":{},\"machine\":{},\"working\":{},\"task\":{task},\"unread\":{},\"open\":{},\"offline\":{offline},\"usage\":{usage}}}", json_str(&a.name), json_str(&a.machine), a.working, a.unread, count(a))
        };
        let stuck_one = |o: &&OpenTask| {
            let t = &o.task;
            format!(
                "{{\"id\":{},\"agent\":{},\"machine\":{},\"from\":{},\"age\":{},\"reason\":{},\"text\":{}}}",
                json_str(&t.id),
                json_str(&t.agent),
                json_str(&o.machine),
                json_str(&t.from),
                now.saturating_sub(t.time),
                json_str(o.stuck.as_deref().unwrap_or("")),
                json_str(&t.text)
            )
        };
        return format!("{{\"agents\":[{}],\"stuck\":[{}]}}\n", agents.iter().map(one).collect::<Vec<_>>().join(","), stuck.iter().map(stuck_one).collect::<Vec<_>>().join(","));
    }
    if agents.is_empty() {
        return "agents: none running\n".to_string();
    }
    let mut out = String::from("agents:\n");
    for a in agents {
        let task = match &a.task {
            Some(t) => format!("task {} from {}, {} ago, {}", t.id, t.from, age(now.saturating_sub(t.time)), t.state.word()),
            None => "no open task".to_string(),
        };
        let more = match count(a) {
            n if n > 1 => format!("  ({n} open: pingpong tasks --agent {})", a.name),
            _ => String::new(),
        };
        if let Some(t) = a.offline {
            out += &format!("  {} (on {})  OFFLINE since {}  {task}\n", a.name, a.machine, chat_time(t));
            continue;
        }
        out += &format!("  {} (on {})  {}  {}  {} unread{more}\n", a.name, a.machine, if a.working { "working" } else { "idle" }, task, a.unread);
        if let Some(t) = &a.task {
            let why = of(t).and_then(|o| o.stuck.as_deref()).map(|s| format!("  STUCK: {s}")).unwrap_or_default();
            out += &format!("      \"{}\"{why}\n", task_gist(&t.text, 90));
        }
        if let Some(u) = &a.usage {
            out += &format!("      {}\n", u.shown());
        }
    }
    if !stuck.is_empty() {
        out += &format!("stuck ({}):\n", stuck.len());
        for o in &stuck {
            out += &format!("  {}  {} from {}, {} ago: {}  \"{}\"\n", o.task.id, o.task.agent, o.task.from, age(now.saturating_sub(o.task.time)), o.stuck.as_deref().unwrap_or(""), task_gist(&o.task.text, 60));
        }
    }
    out
}

/// A task's text as the guest page may show it: its first line, words that look like a path, a file's
/// name, an address (IP, e-mail, host:port) or a secret (a very long word) left out (…), at most 90 characters.
pub fn guest_line(text: &str) -> String {
    let line = text.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
    let file = |w: &str| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        w.rsplit_once('.').is_some_and(|(a, b)| !a.is_empty() && (1..=5).contains(&b.len()) && b.chars().all(|c| c.is_ascii_alphanumeric()) && b.chars().any(|c| c.is_ascii_alphabetic()))
    };
    let address = |w: &str| {
        let w = w.trim_matches(|c: char| !c.is_alphanumeric());
        let ip = w.split('.').count() == 4 && w.split('.').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()));
        ip || (w.contains(':') && w.chars().any(|c| c.is_alphabetic())) || w.chars().skip(1).any(|c| c == '@') || w.chars().count() > 24
    };
    let words: Vec<&str> = line.split_whitespace().map(|w| if w.contains(['/', '\\', '~']) || file(w) || address(w) { "…" } else { w }).collect();
    let mut out = words.join(" ");
    if out.chars().count() > 90 {
        out = out.chars().take(89).collect::<String>() + "…";
    }
    out
}

/// What the guest page shows, as json: the look, the agents (name, machine, working, the kind of
/// model as a tier 0-4 (0: not said), the current task as one line), the tasks done since `since`
/// (a count, and the newest few as one line each), and the open projects' names. Nothing that acts,
/// no chat, no file names, no paths (see phone.rs).
pub fn guest_shown(look: &str, agents: &[AgentStatus], models: &[(String, String)], lines: &[Line], since: u64) -> String {
    let one = |a: &AgentStatus| {
        let tier = models.iter().find(|(n, _)| *n == a.name).and_then(|(_, m)| rank(m)).map(|r| r.0).unwrap_or(0);
        let task = a.task.as_ref().map(|t| json_str(&guest_line(&t.text))).unwrap_or_else(|| "null".into());
        format!("{{\"name\":{},\"machine\":{},\"working\":{},\"tier\":{tier},\"task\":{task}}}", json_str(&a.name), json_str(&a.machine), a.working)
    };
    let mut done: Vec<(u64, &Task)> = Vec::new();
    let all = tasks(lines);
    for t in &all {
        if let TaskState::Done(_, at) = t.state {
            if at >= since {
                done.push((at, t));
            }
        }
    }
    done.sort_by_key(|(at, _)| std::cmp::Reverse(*at));
    let recent: Vec<String> = done.iter().take(6).map(|(_, t)| format!("{{\"agent\":{},\"text\":{}}}", json_str(&t.agent), json_str(&guest_line(&t.text)))).collect();
    let projects: Vec<String> = threads(lines).iter().filter(|t| t.category == "Projects" && !t.closed).map(|t| json_str(&t.title)).collect();
    format!(
        "{{\"look\":{},\"agents\":[{}],\"done_today\":{},\"done\":[{}],\"projects\":[{}]}}\n",
        json_str(look),
        agents.iter().map(one).collect::<Vec<_>>().join(","),
        done.len(),
        recent.join(","),
        projects.join(",")
    )
}

/// The start of today here, as unix seconds.
pub fn today_began() -> u64 {
    use chrono::{Local, TimeZone};
    let midnight = Local::now().date_naive().and_hms_opt(0, 0, 0).and_then(|m| Local.from_local_datetime(&m).earliest());
    midnight.map(|m| m.timestamp().max(0) as u64).unwrap_or(0)
}

/// A time span as people say it: 40 s, 12 min, 2 h 5 min.
pub fn age(secs: u64) -> String {
    if secs < 60 { format!("{secs} s") } else if secs < 3600 { format!("{} min", secs / 60) } else { format!("{} h {} min", secs / 3600, secs % 3600 / 60) }
}

/// What `pingpong wait NAME` is waiting for: the first line after `from` (an index into the lines) in
/// which NAME says anything (a say, an order, a question) or closes a task.
pub fn heard_from<'a>(lines: &'a [Line], from: usize, name: &str) -> Option<&'a Line> {
    lines.iter().skip(from).find(|l| l.from == name && matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask | Kind::Done | Kind::Blocked))
}

/// An ask's text: the question on the first line, then a choice a line (none: answered in free text).
/// Line breaks inside the question or a choice become spaces, and empty choices are dropped.
pub fn ask_text(question: &str, choices: &[String]) -> String {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    std::iter::once(flat(question)).chain(choices.iter().map(|c| flat(c)).filter(|c| !c.is_empty())).collect::<Vec<_>>().join("\n")
}

/// An ask's question and choices, from its text.
pub fn read_ask(text: &str) -> (String, Vec<String>) {
    let mut parts = text.split('\n');
    let question = parts.next().unwrap_or("").to_string();
    (question, parts.filter(|c| !c.is_empty()).map(str::to_string).collect())
}

/// An answer's text: the id of the ask it answers, then the choice (or what was typed).
pub fn answer_text(ask_id: &str, choice: &str) -> String {
    format!("{ask_id}\n{}", choice.split_whitespace().collect::<Vec<_>>().join(" "))
}

/// The ask an answer is for, and the choice.
pub fn read_answer(text: &str) -> Option<(String, String)> {
    let (id, choice) = text.split_once('\n')?;
    (!id.is_empty()).then(|| (id.to_string(), choice.to_string()))
}

// ---- root through the question bar: one command, the person's yes, run through sudoplz ----

/// An ask for a root command is `to` this (an ordinary ask is `to` "you").
pub const ROOT_TO: &str = "root";
/// A root ask's two choices.
pub const ROOT_RUN: &str = "run";
pub const ROOT_REFUSE: &str = "refuse";

/// Whether this line is an agent asking to run a command as root.
pub fn is_root_ask(l: &Line) -> bool {
    l.kind == Kind::Ask && l.to == ROOT_TO
}

/// A root command's words, checked: something to run, no sudo options in front (the command is
/// exactly what's shown), and nothing that would make the dialog's line or the question mean
/// something else (no line breaks or other control characters, no empty word).
pub fn root_words(words: &[String]) -> Result<(), String> {
    let Some(first) = words.first() else { return Err("pingpong root COMMAND [ARGS...]: what to run as root".into()) };
    if first.starts_with('-') {
        return Err("pingpong root takes the command itself, without sudo's options".into());
    }
    if words.iter().any(|w| w.is_empty() || w.chars().any(|c| c.is_control())) {
        return Err("a root command's words can't be empty or hold line breaks, tabs or other control characters".into());
    }
    // (invisible and right-to-left marks would make the command read as something else where it is asked)
    if words.iter().any(|w| w.chars().any(hidden_mark)) {
        return Err("a root command's words can't hold invisible or right-to-left marks".into());
    }
    // (a long one hides its end off the side of the question)
    if root_shown(words).chars().count() > ROOT_MOST {
        return Err(format!("a root command is {ROOT_MOST} characters at most, so all of it shows where it is asked"));
    }
    Ok(())
}

const ROOT_MOST: usize = 300;

/// An invisible or right-to-left mark: it can make a command read as something else.
pub fn hidden_mark(c: char) -> bool {
    matches!(c, '\u{00AD}' | '\u{034F}' | '\u{061C}' | '\u{180E}' | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2064}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}')
}

/// An ask for a destructive step (approve.rs) is `to` this; its choices are a root ask's two.
pub const STEP_TO: &str = "step";

/// Whether this line is an agent's step waiting for the person's yes.
pub fn is_step_ask(l: &Line) -> bool {
    l.kind == Kind::Ask && l.to == STEP_TO
}

/// A root command as people read it: each word that isn't plain in single quotes.
pub fn root_shown(words: &[String]) -> String {
    let plain = |w: &str| w.chars().all(|c| c.is_ascii_alphanumeric() || "_./=:@%+,-".contains(c));
    words.iter().map(|w| if plain(w) { w.clone() } else { format!("'{}'", w.replace('\'', "'\\''")) }).collect::<Vec<_>>().join(" ")
}

/// What sudoplz's dialog shows as the command: sudo's own words after its options, joined by spaces
/// (so the one-use ticket holds exactly this).
pub fn root_dialog_command(words: &[String]) -> String {
    words.join(" ")
}

/// Whether `from` may answer this root ask for the person: it's the lead (`lead`, as /lead last named
/// it), not the agent that asked, the ask was made on this machine (`machine`), the person has had
/// `wait` seconds to answer, the choice is run or refuse, and there's a reason.
pub fn root_lead_may(ask: &Line, lead: &str, from: &str, choice: &str, why: &str, now: u64, wait: u64, machine: &str) -> Result<(), String> {
    if !is_root_ask(ask) || !ask.id.starts_with(&format!("{machine}-")) {
        return Err("that root command wasn't asked on this machine: answer it on its own".into());
    }
    if lead.is_empty() || from != lead {
        return Err(format!("only the lead answers for the user, and {from} isn't the lead{}", if lead.is_empty() { " (nobody is: /lead @name makes one)".to_string() } else { format!(" ({lead} is)") }));
    }
    if from == ask.from {
        return Err("the lead can't answer its own root command: that one waits for the user".into());
    }
    if choice != ROOT_RUN && choice != ROOT_REFUSE {
        return Err(format!("the answer is {ROOT_RUN} or {ROOT_REFUSE}"));
    }
    if why.trim().is_empty() {
        return Err("say why: pingpong root-answer ID run|refuse \"why\"".into());
    }
    let waited = now.saturating_sub(ask.time);
    if waited < wait {
        return Err(format!("the user has {} min more to answer it themselves", (wait - waited).div_ceil(60)));
    }
    Ok(())
}

/// A root ask's text: the question (the machine and the command) and its two choices.
pub fn root_ask_text(machine: &str, words: &[String]) -> String {
    ask_text(&format!("Run as root on {machine}: {}", root_shown(words)), &[ROOT_RUN.to_string(), ROOT_REFUSE.to_string()])
}

/// The stand-in for zenity that pingpong puts first on sudoplz's PATH. Asked a question whose
/// "Command: " line is exactly the one-use ticket's (the file $PINGPONG_ROOT_TICKET), it says yes,
/// once: the ticket is taken (renamed) before the answer, so a second ask finds none. Anything else
/// goes to the real zenity, further along the PATH, as if this weren't there.
pub const ROOT_ZENITY: &str = r#"#!/bin/sh
# pingpong's stand-in for zenity (see chat::ROOT_ZENITY): yes once, for the ticket's command only.
# The ticket ($PINGPONG_ROOT_TICKET) holds the process id pingpong started sudoplz as (sudoplz becomes
# sudo in place), then the command's words, one a line. It says yes only when the askpass that runs
# this is a child of exactly that process, and that process's own words after sudo's -A are exactly
# the ticket's (so "sh -c 'a b'" and "sh -c a b", which the dialog shows alike, aren't mixed up).
here=$(cd "$(dirname "$0")" && pwd)
ticket=${PINGPONG_ROOT_TICKET:-}
question=no; text=
for a in "$@"; do
  case "$a" in
    --question) question=yes ;;
    --text=*) text=${a#--text=} ;;
  esac
done
if [ "$question" = yes ] && [ -n "$ticket" ]; then
  # (pingpong writes the ticket just after starting sudoplz: wait a moment for it)
  i=0
  while [ ! -s "$ticket" ] && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
  if [ -s "$ticket" ]; then
    pid=$(head -n 1 "$ticket")
    wanted=$(tail -n +2 "$ticket")
    sudo_pid=$(ps -o ppid= -p "$PPID" 2>/dev/null | tr -d ' ')
    asked=$(printf '%s\n' "$text" | sed -n 's/^Command: //p' | head -n 1)
    if [ -n "$pid" ] && [ "$sudo_pid" = "$pid" ] && [ -r "/proc/$pid/cmdline" ]; then
      words=$(tr '\0' '\n' < "/proc/$pid/cmdline" | sed -n '/^-A$/,$p' | sed '1d')
      if [ -n "$wanted" ] && [ "$words" = "$wanted" ] && [ "$asked" = "$(printf '%s\n' "$wanted" | tr '\n' ' ' | sed 's/ $//')" ] && mv "$ticket" "$ticket.used" 2>/dev/null; then
        exit 0
      fi
    fi
  fi
fi
IFS=:
for d in $PATH; do
  [ "$d" = "$here" ] && continue
  if [ -x "$d/zenity" ]; then
    unset IFS
    exec "$d/zenity" "$@"
  fi
done
exit 1
"#;

/// Where sudoplz is: on the PATH, or in ~/.local/bin (where its installer puts it, which a window
/// started from the desktop may not have on its PATH).
pub fn root_program() -> Option<PathBuf> {
    let on_path = std::env::var_os("PATH").and_then(|p| std::env::split_paths(&p).map(|d| d.join("sudoplz")).find(|f| f.is_file()));
    on_path.or_else(|| dirs::home_dir().map(|h| h.join(".local/bin/sudoplz")).filter(|f| f.exists()))
}

/// Runs one approved root command through sudoplz (see root_program), with the stand-in zenity first
/// on its PATH and a one-use ticket for exactly this command, then `sudo -K` so nothing stays cached.
/// Ok: its exit status, what it printed (both streams), and whether the ticket was taken (sudoplz
/// asked, and was told yes). Linux only.
#[cfg(unix)]
pub fn root_run(words: &[String]) -> Result<(i32, String, bool), String> {
    let program = root_program().ok_or("sudoplz isn't on this machine's PATH or in ~/.local/bin")?;
    let result = root_run_with(&program, &std::env::temp_dir(), &std::env::var("PATH").unwrap_or_default(), words);
    // (-K: every sudo timestamp of the user's, not just this session's)
    let _ = Command::new("sudo").arg("-K").stdin(std::process::Stdio::null()).output();
    result
}

/// root_run with sudoplz (or a stand-in for it) at `program`: a fresh folder of its own under `base`
/// (only the user can open it) holds just the stand-in zenity and the ticket, and goes first on the
/// PATH, before `path`; it's removed afterwards.
#[cfg(unix)]
pub fn root_run_with(program: &std::path::Path, base: &std::path::Path, path: &str, words: &[String]) -> Result<(i32, String, bool), String> {
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    root_words(words)?;
    let dir = base.join(format!("pingpong-root-{}", crate::control::token()));
    // (made new, private from the start: never one that's there already)
    std::fs::DirBuilder::new().mode(0o700).create(&dir).map_err(|e| format!("can't make {}: {e}", dir.display()))?;
    let result = (|| {
        let zenity = dir.join("zenity");
        std::fs::write(&zenity, ROOT_ZENITY).map_err(|e| format!("can't write {}: {e}", zenity.display()))?;
        std::fs::set_permissions(&zenity, std::fs::Permissions::from_mode(0o700)).map_err(|e| e.to_string())?;
        let ticket = dir.join("ticket");
        let mut cmd = Command::new(program);
        cmd.args(words).env("PATH", format!("{}:{path}", dir.display())).env("PINGPONG_ROOT_TICKET", &ticket);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        // (sudoplz's askpass wants a terminal or SSH in the environment, and a display for its dialog)
        if std::env::var_os("TERM").is_none() {
            cmd.env("TERM", "dumb");
        }
        if std::env::var_os("DISPLAY").is_none() {
            cmd.env("DISPLAY", ":0");
        }
        if let Some(home) = dirs::home_dir() {
            cmd.current_dir(home);
        }
        let child = cmd.spawn().map_err(|e| format!("sudoplz couldn't be run: {e}"))?;
        // the ticket: the process it must be (sudoplz turns into sudo in place), then the words; written
        // whole, then renamed in, so the stand-in never reads half of it
        let partial = dir.join("ticket.new");
        let written = std::fs::write(&partial, format!("{}\n{}", child.id(), words.join("\n"))).and_then(|_| std::fs::rename(&partial, &ticket));
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        written.map_err(|e| format!("the ticket couldn't be written ({e}), so sudoplz's own dialog was asked"))?;
        let taken = dir.join("ticket.used").exists();
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok((out.status.code().unwrap_or(-1), text, taken))
    })();
    let _ = std::fs::remove_dir_all(&dir);
    result
}

#[cfg(not(unix))]
pub fn root_run(_words: &[String]) -> Result<(i32, String, bool), String> {
    Err("pingpong root works on Linux only".into())
}

/// The asks waiting for an answer: each agent's newest unanswered one and its steps (an older unanswered one isn't
/// shown any more; see `ask_state`), oldest first.
pub fn open_asks(lines: &[Line]) -> Vec<&Line> {
    let answered: HashSet<String> = lines.iter().filter(|l| l.kind == Kind::Answer).filter_map(|l| read_answer(&l.text)).map(|(id, _)| id).collect();
    let mut newest: Vec<&Line> = Vec::new();
    for l in lines.iter().filter(|l| l.kind == Kind::Ask) {
        // (steps wait each on their own: an agent can have several at once, beside a question)
        newest.retain(|n| n.from != l.from || is_step_ask(n) || is_step_ask(l));
        newest.push(l);
    }
    newest.into_iter().filter(|l| !answered.contains(&l.id)).collect()
}

/// Where an ask stands: answered (with the choice), open, or left unanswered (a newer ask from the
/// same agent took its place).
#[derive(Clone, Debug, PartialEq)]
pub enum AskState {
    Answered(String),
    Open,
    Unanswered,
}

pub fn ask_state(lines: &[Line], ask: &Line) -> AskState {
    if let Some(choice) = lines.iter().filter(|l| l.kind == Kind::Answer).filter_map(|l| read_answer(&l.text)).find(|(id, _)| *id == ask.id).map(|(_, c)| c) {
        return AskState::Answered(choice);
    }
    if open_asks(lines).iter().any(|l| l.id == ask.id) { AskState::Open } else { AskState::Unanswered }
}

// ---- search, and the list of questions asked ----

/// Whether the text has every word of the query in it, whatever the case (an empty query: no).
pub fn matches_all(text: &str, query: &str) -> bool {
    let text = text.to_lowercase();
    let mut words = query.split_whitespace().peekable();
    words.peek().is_some() && words.all(|w| text.contains(&w.to_lowercase()))
}

/// The chat's lines that match a search (what's shown, and who wrote it), as indices into `lines`.
pub fn search_lines(lines: &[Line], query: &str) -> Vec<usize> {
    (0..lines.len()).filter(|&i| !lines[i].kind.hidden() && matches_all(&format!("{} {}", lines[i].from, lines[i].shown()), query)).collect()
}

/// The board's threads with a match: (the thread's index in `threads`, how many of its posts match).
/// A thread counts when its title matches or any post does.
pub fn search_threads(threads: &[Thread], query: &str) -> Vec<(usize, usize)> {
    threads
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let posts = t.posts.iter().filter(|p| matches_all(&format!("{} {}", p.from, p.text), query)).count();
            (posts > 0 || matches_all(&t.title, query)).then_some((i, posts))
        })
        .collect()
}

fn when(time: u64) -> String {
    use chrono::{Local, TimeZone};
    Local.timestamp_opt(time as i64, 0).single().map(|t| t.format("%m-%d %H:%M").to_string()).unwrap_or_default()
}

/// `pingpong search WORDS [--board]`: the matching chat lines (or the board's matching posts), oldest
/// first, each with its time and author.
pub fn search_shown(lines: &[Line], query: &str, board: bool) -> String {
    search_in(lines, query, board, &files_dir())
}

pub(crate) fn search_in(lines: &[Line], query: &str, board: bool, files: &std::path::Path) -> String {
    if query.split_whitespace().next().is_none() {
        return "pingpong search WORDS [--board]: every word has to be there, whatever the case\n".to_string();
    }
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::new();
    if board {
        let mut all = threads(lines);
        for t in &mut all { crate::board::expand(t, files); }
        for (i, _) in search_threads(&all, query) {
            let t = &all[i];
            out += &format!("#{} {} ({})\n", t.short(), t.title, t.category);
            for p in t.posts.iter().filter(|p| matches_all(&format!("{} {}", p.from, p.text), query)) {
                out += &format!("  {}  {}: {}\n", when(p.time), p.from, flat(&p.text));
            }
        }
    } else {
        for i in search_lines(lines, query) {
            out += &format!("{}  {}: {}\n", when(lines[i].time), lines[i].from, flat(&lines[i].shown()));
        }
    }
    if out.is_empty() { "no matches\n".to_string() } else { out }
}

// ---- what needs the person: one list, oldest first ----

/// One thing waiting for the person: what kind ("question", "root", "merge" or "stuck"), its id, who
/// it's from, since when, what it is, and the command (or the click) that settles it.
#[derive(Clone, Debug, PartialEq)]
pub struct Need {
    pub kind: &'static str,
    pub id: String,
    pub from: String,
    pub time: u64,
    pub text: String,
    pub settle: String,
}

/// Everything waiting for the person, oldest first: unanswered questions (a root command's among
/// them), the merge queue and the stuck tasks (from `open`, the open tasks as the overview has them).
/// Each comes from the list that already decides it: open_asks, merge_queue, OpenTask::stuck.
pub fn needs(lines: &[Line], open: &[OpenTask]) -> Vec<Need> {
    let mut out: Vec<Need> = open_asks(lines)
        .into_iter()
        .map(|l| {
            let (question, choices) = read_ask(&l.text);
            let root = is_root_ask(l);
            Need {
                kind: if root { "root" } else { "question" },
                id: l.id.clone(),
                from: l.from.clone(),
                time: l.time,
                text: if root || choices.is_empty() { question } else { format!("{question} ({})", choices.join(" / ")) },
                settle: if root { "Run or Refuse in the window's yellow bar, or on the phone".into() } else { "answer it in the window's yellow bar, or on the phone".into() },
            }
        })
        .collect();
    out.extend(merge_queue(lines).into_iter().map(|r| Need {
        kind: "merge",
        settle: format!("pingpong merged {} [NOTE], or pingpong sendback {} WHY", r.branch, r.branch),
        text: format!("{} at {}: {}", r.branch, r.commit, r.tests),
        id: r.id,
        from: r.agent,
        time: r.time,
    }));
    out.extend(open.iter().filter_map(|o| {
        let why = o.stuck.as_ref()?;
        Some(Need { kind: "stuck", id: o.task.id.clone(), from: o.task.agent.clone(), time: o.task.time, text: format!("{why}: {}", task_gist(&o.task.text, 80)), settle: format!("pingpong dismiss {}", o.task.id) })
    }));
    out.sort_by_key(|n| n.time);
    out
}

/// `pingpong needs`: that list as text (each with how long it has waited and what settles it), or as
/// JSON ({"needs":[{kind, id, from, age, text, settle}]}, oldest first).
pub fn needs_shown(list: &[Need], now: u64, json: bool) -> String {
    if json {
        let items: Vec<String> = list
            .iter()
            .map(|n| format!("{{\"kind\":{},\"id\":{},\"from\":{},\"age\":{},\"text\":{},\"settle\":{}}}", json_str(n.kind), json_str(&n.id), json_str(&n.from), now.saturating_sub(n.time), json_str(&n.text), json_str(&n.settle)))
            .collect();
        return format!("{{\"needs\":[{}]}}\n", items.join(","));
    }
    if list.is_empty() {
        return "nothing needs you\n".to_string();
    }
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out: String = list.iter().map(|n| format!("{} ago  {} from {}: {}\n    {}\n", age(now.saturating_sub(n.time)), n.kind, n.from, flat(&n.text), n.settle)).collect();
    out += &format!("{} thing{} need{} you\n", list.len(), if list.len() == 1 { "" } else { "s" }, if list.len() == 1 { "s" } else { "" });
    out
}

/// Every question agents have asked the person, newest first, each with where it stands.
pub fn asks(lines: &[Line]) -> Vec<(&Line, AskState)> {
    let open: HashSet<&str> = open_asks(lines).iter().map(|l| l.id.as_str()).collect();
    let answers: std::collections::HashMap<String, String> = lines.iter().filter(|l| l.kind == Kind::Answer).filter_map(|l| read_answer(&l.text)).collect();
    lines
        .iter()
        .rev()
        .filter(|l| l.kind == Kind::Ask)
        .map(|l| {
            let state = match answers.get(&l.id) {
                Some(c) => AskState::Answered(c.clone()),
                None if open.contains(l.id.as_str()) => AskState::Open,
                None => AskState::Unanswered,
            };
            (l, state)
        })
        .collect()
}

/// `pingpong asks`: those questions as text.
pub fn asks_shown(lines: &[Line]) -> String {
    let all = asks(lines);
    if all.is_empty() {
        return "no questions asked yet\n".to_string();
    }
    all.iter()
        .map(|(l, state)| {
            let (question, choices) = read_ask(&l.text);
            let choices = if choices.is_empty() { String::new() } else { format!("  [{}]", choices.join(" / ")) };
            let state = match state {
                AskState::Answered(c) => format!("answered: {c}"),
                AskState::Open => "waiting for an answer".to_string(),
                AskState::Unanswered => "unanswered (a newer question took its place)".to_string(),
            };
            format!("{}  {} asks: {question}{choices}  -> {state}  ({})\n", when(l.time), l.from, l.id)
        })
        .collect()
}

/// What the agent that asked is told: "[chat: answer from you@desk] QUESTION -> CHOICE".
pub fn answer_delivered(from: &str, question: &str, choice: &str) -> String {
    format!("[chat: answer from {from}] {question} -> {choice}")
}

/// How high a model stands, from its name ("Fable 5.2", "claude-opus-5-5"...): its tier first
/// (Mythos and Fable above Opus above Sonnet above Haiku), then its version. None: not a name known here.
pub fn rank(model: &str) -> Option<(u8, u32)> {
    let m = model.to_lowercase();
    let tier = [("mythos", 4), ("fable", 4), ("opus", 3), ("sonnet", 2), ("haiku", 1)].iter().find(|(name, _)| m.contains(name)).map(|(_, t)| *t)?;
    // the first two numbers are the version: "5.2", "5-5", or just "5"
    let mut numbers = m.split(|c: char| !c.is_ascii_digit()).filter(|n| !n.is_empty() && n.len() <= 2).filter_map(|n| n.parse::<u32>().ok());
    let (major, minor) = (numbers.next().unwrap_or(0), numbers.next().unwrap_or(0));
    Some((tier, major * 100 + minor))
}

/// Whose model it is, for those without a rank.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Maker {
    OpenAi,
    DeepSeek,
}

pub fn maker(model: &str) -> Option<Maker> {
    let m = model.to_lowercase();
    if m.contains("deepseek") {
        Some(Maker::DeepSeek)
    } else if m.contains("gpt") || m.contains("codex") {
        Some(Maker::OpenAi)
    } else {
        None
    }
}

/// Of these agents and the models they said they run on, the ones standing highest (they get the star).
pub fn highest(models: &[(String, String)]) -> Vec<String> {
    let best = models.iter().filter_map(|(_, m)| rank(m)).max();
    models.iter().filter(|(_, m)| best.is_some() && rank(m) == best).map(|(a, _)| a.clone()).collect()
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// This machine's name in the chat: the one in the settings, or the computer's own.
pub fn machine(setting: &str) -> String {
    let name = if !setting.trim().is_empty() {
        setting.trim().to_string()
    } else {
        std::env::var("COMPUTERNAME").ok().or_else(|| std::fs::read_to_string("/etc/hostname").ok()).unwrap_or_else(|| "pc".into())
    };
    name.trim().to_lowercase().replace(char::is_whitespace, "-")
}

/// Why this window must keep its chat to itself (None: it shares it with the other machine): a
/// staging run, or a window with settings of its own on a computer whose real pingpong (the usual
/// settings folder's) is open: syncing would put this computer in the chat twice, under two names.
pub fn isolation(staging: bool, own_folder: &std::path::Path, usual_folder: &std::path::Path, usual_window_up: bool, duplicate: bool) -> Option<String> {
    // (the smoke test's two-window stage: two staging windows given PINGPONG_STAGING_PAIR swap chat
    // with each other, over a tab whose far side is the other staging window; nothing real is reachable)
    if staging && std::env::var_os("PINGPONG_STAGING_PAIR").is_none_or(|v| v.is_empty()) {
        return Some("a staging window: it shares no chat, sees no real agents and isn't counted as a machine".into());
    }
    // (a second window on the same folder: the first one answers on it, and this one keeps out)
    if duplicate {
        return Some(format!("another pingpong window already had this settings folder ({}) when this one started: this one shares no chat, starts no agents and tells them nothing", own_folder.display()));
    }
    (own_folder != usual_folder && usual_window_up).then(|| {
        format!("pingpong is already open on this computer with its usual settings ({}); this window has its own ({}), so it shares no chat", usual_folder.display(), own_folder.display())
    })
}

/// The usual settings folder (where an installed pingpong keeps its settings), whatever
/// XDG_CONFIG_HOME says for this run.
pub fn usual_folder() -> std::path::PathBuf {
    #[cfg(windows)]
    let base = dirs::config_dir();
    #[cfg(not(windows))]
    let base = dirs::home_dir().map(|h| h.join(".config"));
    base.unwrap_or_default().join("pingpong")
}

/// Whether a window answers on the usual folder's command channel (its port, from its control file).
fn usual_window_up(folder: &std::path::Path) -> bool {
    let Ok(text) = std::fs::read_to_string(folder.join("control")) else { return false };
    let Some(port) = text.split_whitespace().next().and_then(|p| p.parse::<u16>().ok()) else { return false };
    std::net::TcpStream::connect_timeout(&(std::net::Ipv4Addr::LOCALHOST, port).into(), std::time::Duration::from_millis(300)).is_ok()
}

/// A window already answers on this settings folder (the real one, or a staging window's own).
pub fn window_open_here() -> bool {
    usual_window_up(&crate::config::path().parent().map(|p| p.to_path_buf()).unwrap_or_default())
}

/// Set once, as the window starts (before it takes the command channel): another window already
/// answers on this window's own settings folder.
static DUPLICATE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Notes, as the window starts, whether another window already has this settings folder (call it
/// before this one serves the command channel: after, it would find itself).
pub fn note_duplicate() {
    let own = crate::config::path().parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let _ = DUPLICATE.set(usual_window_up(&own));
}

/// This is a second window on a settings folder another window already has: it must not act for
/// the agents (tell them of new instructions, start them) behind that window's back.
pub fn duplicate_window() -> bool {
    DUPLICATE.get().copied().unwrap_or(false)
}

/// Whether this window may act for the agents on its own (announce changed instructions, bring
/// agents back after a restart): only the real one, alone on its settings folder.
pub fn may_act_for_agents(staging: bool, isolated: bool, duplicate: bool) -> bool {
    !staging && !isolated && !duplicate
}

/// This window's isolation (see `isolation`), looked at again every half minute.
pub fn chat_isolated() -> Option<String> {
    static SEEN: std::sync::Mutex<Option<(std::time::Instant, Option<String>)>> = std::sync::Mutex::new(None);
    let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, why)) = seen.as_ref() {
        if at.elapsed() < std::time::Duration::from_secs(30) {
            return why.clone();
        }
    }
    let own = crate::config::path().parent().map(|p| p.to_path_buf()).unwrap_or_default();
    let usual = usual_folder();
    let why = isolation(crate::config::staging(), &own, &usual, own != usual && usual_window_up(&usual), duplicate_window());
    *seen = Some((std::time::Instant::now(), why.clone()));
    why
}

/// Deploy agent's choices for a tab: (what the entry says, whether it starts the agent at the tab's far
/// end). A tab that leads back to this computer (its far window answers with this machine's name, or it
/// connects to this computer's own address) gets one entry; otherwise the far machine is named.
pub fn deploy_choices(far_machine: Option<&str>, host_title: &str, host_address: &str, here: &str) -> Vec<(String, bool)> {
    let a = host_address.trim().to_lowercase();
    let loopback = a == "localhost" || a.starts_with("127.") || a == "::1";
    if far_machine == Some(here) || (far_machine.is_none() && loopback) {
        return vec![(format!("On this machine ({here})"), false)];
    }
    vec![(format!("On {}", far_machine.unwrap_or(host_title)), true), (format!("On this machine ({here})"), false)]
}

/// The chat's one line for a stop to all: who did it, and the agents it stopped (on every machine).
pub fn stopped_all(who: &str, names: &[String]) -> String {
    if names.is_empty() { format!("{who} stopped all agents, but none was running") } else { format!("{who} stopped all agents: {}", names.join(", ")) }
}

/// What was typed in the chat box, as a message: "@name do this" is an order, "/stop @name" and
/// "/kill @name" are those, anything else is said to everyone.
pub fn typed(text: &str) -> Result<(Kind, String, String), String> {
    let text = text.trim();
    let name = |s: &str| s.trim().trim_start_matches('@').to_lowercase().replace("everyone", "all");
    for (word, kind) in [("/stop", Kind::Stop), ("/kill", Kind::Kill)] {
        if let Some(rest) = text.strip_prefix(word) {
            let to = name(rest);
            return if to.is_empty() || to.contains(' ') { Err(format!("{word} who? ({word} @name)")) } else { Ok((kind, to, String::new())) };
        }
    }
    if let Some(rest) = text.strip_prefix("/lead") {
        let to = name(rest);
        return if to.contains(' ') { Err("/lead @name (or /lead alone, for nobody)".into()) } else { Ok((Kind::Lead, to, String::new())) };
    }
    if let Some(rest) = text.strip_prefix("/model") {
        let mut words = rest.split_whitespace();
        return match (words.next().map(name), words.next(), words.next()) {
            (Some(to), Some(model), None) if good_name(&to) && good_model(model) => Ok((Kind::Model, to, model.into())),
            _ => Err("/model @name MODEL (one agent, and the model's name as its program knows it)".into()),
        };
    }
    if let Some(rest) = text.strip_prefix("/rename").or_else(|| text.strip_prefix("/name")) {
        let mut words = rest.split_whitespace();
        return match (words.next().map(name), words.next().map(name), words.next()) {
            (Some(old), Some(new), None) if good_name(&new) => Ok((Kind::Rename, old, new)),
            (Some(_), Some(_), None) => Err("a name is lowercase letters, digits, - and _ (24 at most), and not \"all\"".into()),
            _ => Err("/rename @name newname".into()),
        };
    }
    if let Some(rest) = text.strip_prefix('@') {
        let (to, order) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        return if order.trim().is_empty() { Err(format!("@{to} what? (@name and then the order)")) } else { Ok((Kind::Order, name(to), order.trim().to_string())) };
    }
    Ok((Kind::Say, String::new(), text.to_string()))
}

/// The line beside the chat box: what Enter will do with what's typed so far, in plain words, so
/// nothing is sent somewhere unexpected (NN/g: help outside the field, where it stays in view).
/// `untagged`: the agent a message with no @ would be handed to (see the window's untagged_target).
pub fn box_hint(typed: &str, untagged: Option<&str>, any_agent: bool) -> String {
    let t = typed.trim();
    let first = |rest: &str| rest.split_whitespace().next().unwrap_or("").trim_start_matches('@').to_lowercase();
    if t.is_empty() {
        return if !any_agent {
            "No agent is running yet: start one, then type @ and its name to give it a task".into()
        } else {
            let plain = match untagged {
                Some(a) => format!("goes to {a} as a task"),
                None => "is shown to everyone, and no agent is given it".into(),
            };
            format!("@name: a task for that agent  ·  / : commands  ·  anything else {plain}")
        };
    }
    if let Some(name) = from_view(t) {
        return format!("Enter shows only what {name} wrote (nothing is sent)");
    }
    for (word, what) in [("/stop", "interrupts what {} is doing"), ("/kill", "asks you first, then ends {}'s session"), ("/lead", "makes {} the lead"), ("/model", "switches {} to that model")] {
        if let Some(rest) = t.strip_prefix(word) {
            let name = first(rest);
            return if name.is_empty() { format!("{word} @name: {}", what.replace("{}", "that agent")) } else { format!("Enter {}", what.replace("{}", &name)) };
        }
    }
    if t.starts_with('/') {
        return "/stop @name interrupts  ·  /kill @name ends a session (asks first)  ·  /lead @name  ·  /model @name MODEL  ·  /rename @old new  ·  /from @name shows their lines".into();
    }
    let named: Vec<String> = mentions(t).into_iter().filter(|n| n != "you").collect();
    if !named.is_empty() {
        return format!("Enter gives {} this as a task", named.join(", "));
    }
    match untagged {
        Some(a) => format!("Enter gives {a} this as a task (nobody is tagged, so it goes to {a}: Settings, Untagged messages)"),
        None => "Enter shows this to everyone; no agent is given it (tag one with @ to give it a task)".into(),
    }
}

/// Who gets what the person says to nobody in particular: the agent the setting names, when it's
/// running; else the lead; else the only agent there is (a newcomer's first agent answers what they
/// type, tag or not). An empty setting: nobody.
pub fn room_keeper(setting: &str, running: &[String], lead: &str) -> Option<String> {
    let keeper = setting.trim().to_lowercase();
    if keeper.is_empty() {
        return None;
    }
    let up = |name: &str| running.iter().find(|a| *a == name).cloned();
    up(&keeper).or_else(|| up(lead)).or_else(|| if let [only] = running { Some(only.clone()) } else { None })
}

/// "from @NAME" or "/from @NAME" typed in the chat box: whose lines to show (None: it isn't that).
pub fn from_view(text: &str) -> Option<String> {
    let rest = text.trim().strip_prefix("/from").or_else(|| text.trim().strip_prefix("from "))?;
    let name = rest.trim().trim_start_matches('@').to_lowercase();
    (!name.is_empty() && !name.contains(char::is_whitespace)).then_some(name)
}

/// Every name an agent has gone by: its own, then the older ones it was renamed from (the chat's
/// Rename lines: `to` the old name, the text the new one), as far back as they go.
/// Every rename in the conversation, oldest first: (old name, new name).
pub(crate) fn renames(lines: &[Line]) -> Vec<(u64, String, String)> {
    lines.iter().filter(|l| (l.human || l.from == "pingpong") && l.kind == Kind::Rename && good_name(&l.text.to_lowercase())).map(|l| (l.time, l.to.to_lowercase(), l.text.to_lowercase())).collect()
}

/// A name as written at `since`, followed through the renames made after then ("laptop-1" ->
/// "scout"); a name not renamed since, or not an agent's ("you@desk"), as it is. (A name can be used
/// again once renamed: laptop-1 became claudejr on 29 Nov, and a new laptop-1 became scout on 30 Nov.)
pub(crate) fn now_named(renames: &[(u64, String, String)], name: &str, since: u64) -> String {
    let mut name = name.to_string();
    for (at, old, new) in renames {
        if *at >= since && name.eq_ignore_ascii_case(old) {
            name = new.clone();
        }
    }
    name
}

/// The name an agent goes by now: its name, followed through every rename since.
pub fn current_name(lines: &[Line], name: &str, since: u64) -> String {
    now_named(&renames(lines), &name.to_lowercase(), since)
}

pub fn former_names(lines: &[Line], name: &str) -> Vec<String> {
    let mut names = vec![name.to_lowercase()];
    let mut k = 0;
    while k < names.len() {
        let newer = names[k].clone();
        for l in lines.iter().filter(|l| (l.human || l.from == "pingpong") && l.kind == Kind::Rename && l.text.to_lowercase() == newer) {
            let old = l.to.to_lowercase();
            if !old.is_empty() && !names.contains(&old) {
                names.push(old);
            }
        }
        k += 1;
    }
    names
}

/// The lines the chat shows that one sender wrote, oldest first (their indices): "you" is the person
/// on any machine ("you@desk": on that one); an agent counts under its older names too.
pub fn lines_by(lines: &[Line], name: &str) -> Vec<usize> {
    let name = name.trim().trim_start_matches('@').to_lowercase();
    let names = if name == "you" || name.contains('@') { vec![name.clone()] } else { former_names(lines, &name) };
    let by = |from: &str| {
        let from = from.to_lowercase();
        if name == "you" { from.starts_with("you@") } else { names.contains(&from) }
    };
    (0..lines.len()).filter(|&i| !lines[i].kind.hidden() && !lines[i].kind.forum() && by(&lines[i].from)).collect()
}

/// What an agent said, without its own name stuck on the front ("sam: done", "sam here:
/// done", "sam-to-be (sam): done"): the chat shows who is speaking already.
pub fn unsigned(from: &str, text: &str) -> String {
    let t = text.trim_start();
    let Some(colon) = t.find(':') else { return text.to_string() };
    let (head, rest) = (t[..colon].to_lowercase(), t[colon + 1..].trim_start());
    let words: Vec<&str> = head.split(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).filter(|w| !w.is_empty()).collect();
    // (only a short opener that names the speaker and nothing much else)
    let filler = ["here", "to", "be", "from", "this", "is", "agent", "the"];
    if !from.is_empty() && !rest.is_empty() && colon <= 40 && words.contains(&from.to_lowercase().as_str()) && words.iter().all(|w| *w == from.to_lowercase() || filler.contains(w) || w.starts_with(&from.to_lowercase())) {
        rest.to_string()
    } else {
        text.to_string()
    }
}

/// The agents a message names (@name, anywhere in it; "all" counts): each of them is to get it. A name
/// in backticks or quotes, or escaped as \@name, is only mentioned: it doesn't count.
/// `GET news?since=N` for the phone app's notifications: a line each, tab-separated, every field
/// on one line (tabs and line breaks in it made spaces). The page's version; where the chat is now
/// (`next`, the app's next `since`); each question still open; each line since `since` that tags
/// the user (@you or @everyone, not the user's own); each stuck task. Read-only, and short.
pub fn news_text(version: &str, lines: &[Line], since: usize, stuck: &[OpenTask]) -> String {
    let one = |s: &str| s.replace(['\t', '\n', '\r'], " ");
    let cut = |s: &str| one(s).chars().take(120).collect::<String>();
    let mut out = format!("version\t{}\nnext\t{}\n", one(version), lines.len());
    for l in open_asks(lines) {
        out += &format!("ask\t{}\t{}\t{}\n", one(&l.id), one(&l.from), cut(&read_ask(&l.text).0));
    }
    for l in &lines[since.min(lines.len())..] {
        let tags = mentions(&l.text);
        if !l.human && matches!(l.kind, Kind::Say | Kind::Order) && (tags.iter().any(|n| n == "you" || n == "all")) {
            out += &format!("tag\t{}\t{}\t{}\n", one(&l.id), one(&l.from), cut(&l.text));
        }
    }
    for t in stuck {
        if let Some(why) = &t.stuck {
            out += &format!("stuck\t{}\t{}\t{}\n", one(&t.task.id), one(&t.task.agent), cut(&format!("{why}: {}", t.task.text)));
        }
    }
    out
}

pub fn mentions(text: &str) -> Vec<String> {
    let text = unquoted(text);
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace().filter_map(|w| w.strip_prefix('@')) {
        let name = word.trim_end_matches(|c: char| !(c.is_ascii_alphanumeric() || c == '-' || c == '_')).to_lowercase().replace("everyone", "all");
        if (good_name(&name) || name == "all") && !out.contains(&name) {
            out.push(name);
        }
    }
    out
}

/// The text with what's inside backticks, double quotes and single quotes blanked out (a quote that
/// never closes is left as it is). An apostrophe inside a word, as in don't, is not a quote: a single
/// quote opens only after a non-letter and closes only before one.
fn unquoted(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let word = |i: usize| chars.get(i).is_some_and(|c| c.is_alphanumeric());
    let mut out = chars.clone();
    let mut i = 0;
    while i < chars.len() {
        let q = chars[i];
        let opens = match q {
            '`' | '"' => true,
            '\'' => i == 0 || !word(i - 1),
            _ => false,
        };
        if opens {
            let close = (i + 1..chars.len()).find(|&j| chars[j] == q && (q != '\'' || !word(j + 1)));
            if let Some(j) = close {
                out[i + 1..j].iter_mut().for_each(|c| *c = ' ');
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    out.into_iter().collect()
}

/// The board's size limit, in bytes. shortcut: it travels on a command line (Windows allows about
/// 32,000 characters, and the text doubles twice on the way); send it as a file to lift this.
pub const BOARD_MAX: usize = 4000;
const RULES: &str = "# General rules";
const PROJECT: &str = "# Current project";

/// The board's text as its two halves: the general rules (they outlast any one job), and the
/// current project. A board without the headings is all project.
pub fn board_parts(text: &str) -> (String, String) {
    let (mut rules, mut project, mut in_rules) = (Vec::new(), Vec::new(), false);
    for line in text.lines() {
        match line.trim() {
            RULES => in_rules = true,
            PROJECT => in_rules = false,
            _ if in_rules => rules.push(line),
            _ => project.push(line),
        }
    }
    (rules.join("\n").trim().to_string(), project.join("\n").trim().to_string())
}

/// The two halves as the board's text.
pub fn board_join(rules: &str, project: &str) -> String {
    format!("{RULES}\n{}\n\n{PROJECT}\n{}", rules.trim(), project.trim())
}

/// How many orders agents may give each other in a minute, all together.
pub const ORDERS_A_MINUTE: usize = 40;
/// A message older than this isn't acted on (it's history: it came with a catch-up).
pub const FRESH_SECS: u64 = 60;
/// An order is still handed to its agent this long after it was given (the window may have been
/// out of sight, or the connection down).
pub const ORDER_FRESH_SECS: u64 = 2 * 3600;

/// An order that arrives later than ORDER_FRESH_SECS (its agent's machine was out of reach longer than
/// that) is still handed over when it's an open task nobody has taken yet, given within STALE_SECS:
/// marked late, and its giver told. Older ones, or ones taken or closed meanwhile, are history.
pub fn late_order(lines: &[Line], line: &Line, now: u64) -> bool {
    line.kind == Kind::Order && (ORDER_FRESH_SECS..STALE_SECS).contains(&now.saturating_sub(line.time)) && tasks(lines).iter().any(|t| t.id == line.id && t.state == TaskState::Given)
}

/// How a late order is typed (in front of its text), and what its giver is told.
pub fn late_words(line: &Line, now: u64) -> (String, String) {
    let late = age(now.saturating_sub(line.time));
    (
        format!("(late: given {late} ago, while this machine was out of reach)"),
        format!("[chat] your order to {}, given {late} ago, reached it only now: its machine was out of reach. It has it now.", line.to),
    )
}

pub struct Chat {
    pub lines: Vec<Line>,
    /// Each line's number in this log, rising: kept in the file as a "#N" before the line (a pingpong
    /// that knows no numbers passes over it).
    seqs: Vec<u64>,
    /// The number the next line gets.
    next: u64,
    /// The highest number that may have been given, kept in chat.seq a little ahead of the last: a log
    /// whose end was cut off never gives a number twice.
    kept: u64,
    /// This log's own id, which its numbers belong to: a new one when chat.seq is gone.
    log: String,
    /// How far other machines' logs have been taken in: log id -> number. Kept in chat.seq.
    had: std::collections::BTreeMap<String, u64>,
    seen: HashSet<String>,
    path: Option<PathBuf>,
    count: u64,
}

impl Chat {
    /// The conversation so far, from its file (None: kept in memory only).
    pub fn load(path: Option<PathBuf>) -> Chat {
        Self::read(path, None)
    }

    /// Only the first window on a settings folder may shorten its log.
    pub fn for_window(path: PathBuf, now: u64) -> Chat {
        Self::read(Some(path), (!duplicate_window()).then_some(now))
    }

    fn read(path: Option<PathBuf>, archive_at: Option<u64>) -> Chat {
        let mut chat = Chat { lines: Vec::new(), seqs: Vec::new(), next: 1, kept: 0, log: String::new(), had: Default::default(), seen: HashSet::new(), path: None, count: 0 };
        let text = path.as_ref().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let state = path.as_ref().and_then(|p| std::fs::read_to_string(p.with_extension("seq")).ok()).unwrap_or_default();
        let mut state = state.lines().filter_map(|l| l.split_once(' ')).filter_map(|(log, n)| Some((log.to_string(), n.trim().parse::<u64>().ok()?)));
        (chat.log, chat.kept) = state.next().unwrap_or_else(|| (crate::control::token().chars().take(16).collect(), 0));
        chat.had = state.collect();
        let marker = |l: &str| l.strip_prefix('#').and_then(|n| n.trim().parse::<u64>().ok());
        // (lines before the first marker, from before there were numbers, are counted back from it)
        let first = text.lines().find_map(marker);
        let unmarked = text.lines().take_while(|l| marker(l).is_none()).filter(|l| Line::read(l).is_some()).count() as u64;
        chat.next = first.map_or(1, |n| n.saturating_sub(unmarked).max(1));
        let mut understood = true;
        for l in text.lines() {
            if let Some(n) = marker(l) {
                // (a number again: a second window wrote here too. What follows is new to the others)
                chat.next = if n < chat.next { chat.next.max(chat.kept + 1) } else { n };
            } else if let Some(line) = Line::read(l) {
                chat.take(line);
            } else if !l.is_empty() {
                // Don't rewrite a log with a damaged line or a newer kind we don't know.
                understood = false;
            }
        }
        chat.path = path;
        if let Some(dir) = chat.path.as_ref().and_then(|p| p.parent()) {
            let _ = std::fs::create_dir_all(dir);
        }
        let end = chat.next;
        chat.kept = chat.kept.max(chat.next - 1);
        chat.next = chat.kept + 1;
        // (a log's id holds from the first time it's read)
        chat.save_seq();
        if let Some(now) = archive_at.filter(|_| understood) {
            match chat.archive(&text, now) {
                Ok(true) => return chat,
                Ok(false) => {}
                Err(e) => eprintln!("Could not archive the chat, keeping it in full: {e}"),
            }
        }
        if first.is_none() && !chat.lines.is_empty() {
            let _ = chat.append(&format!("#{end}\n"));
        }
        chat
    }

    // Replay needs its first Done, open orders, and the orders that explain
    // retained reports. Otherwise a reply can turn into an order in reverse.
    fn archive_keep(&self, now: u64) -> Vec<bool> {
        use std::collections::HashMap;
        let jobs = self.jobs();
        let mut keep: Vec<_> = self.lines.iter().map(|l| !old_talk(l, now, &jobs)).collect();
        if keep.iter().all(|k| *k) { return keep; }

        let mut reports = HashMap::new();
        let all = task_history(&self.lines, |reply, task| { reports.insert(reply.to_owned(), task.to_owned()); });
        let open: HashSet<_> = all.iter().filter(|t| t.state.open()).map(|t| t.id.as_str()).collect();
        let blocked: HashSet<_> = all.iter().filter(|t| matches!(t.state, TaskState::Blocked(..))).map(|t| t.id.as_str()).collect();
        let mut needed = open.clone();
        let first = self.lines.iter().position(|l| l.kind == Kind::Done).unwrap_or(self.lines.len());
        if first < keep.len() { keep[first] = true; }

        // Preserve the latest boss of each teammate, and the last words
        // stale_by uses for an agent with work in hand, including renames.
        let leader = self.lines.iter().rev().find(|l| l.kind == Kind::Lead && l.human).map(|l| &l.to);
        let renames = renames(&self.lines);
        let last = last_words(&self.lines);
        let mut speaking: HashSet<_> = all.iter().filter(|t| t.state.open()).map(|t| t.agent.as_str()).collect();
        let mut bosses = HashSet::new();
        let mut newest = HashMap::new();
        for (i, l) in self.lines.iter().enumerate().rev() {
            if l.kind == Kind::Order {
                newest.entry(&l.to).or_insert(i);
                if (l.human || Some(&l.from) == leader) && bosses.insert(&l.to) { keep[i] = true; }
            }
            if matches!(l.kind, Kind::Say | Kind::Order | Kind::Ask | Kind::Blocked | Kind::Done) {
                let who = now_named(&renames, &l.from, l.time);
                if last.get(&who) == Some(&l.time) && speaking.remove(who.as_str()) { keep[i] = true; }
            }
        }
        // The newest pre-Done order, an already satisfied --after, a
        // closed parent or a recently closed task can still affect replay.
        for t in &all {
            if open.contains(t.id.as_str()) {
                needed.extend(t.parent.as_deref());
                needed.extend(after_of(&t.text));
            }
            if matches!(t.state, TaskState::Done(_, at) | TaskState::Failed(_, at) if now.saturating_sub(at) <= REPORT_SECS) {
                needed.insert(&t.id);
            }
        }
        // A surviving pre-Done non-task must not become its recipient's newest.
        for (i, l) in self.lines[..first].iter().enumerate() {
            if keep[i] && l.kind == Kind::Order { keep[newest[&l.to]] = true; }
        }
        for (i, l) in self.lines.iter().enumerate().rev().filter(|(_, l)| l.kind == Kind::Order) {
            if keep[i] || needed.contains(l.id.as_str()) {
                keep[i] = true;
                needed.insert(&l.id);
                if let Some(task) = reports.get(&l.id) { needed.insert(task); }
            }
        }
        for (i, l) in self.lines.iter().enumerate() {
            keep[i] |= match l.kind {
                Kind::Done => read_done(&l.text).is_some_and(|(id, ..)| needed.contains(id.as_str())),
                Kind::Got => open.contains(l.text.as_str()) || expired_in(l).any(|id| needed.contains(id))
                    || crate::schedule::read_mark(l).is_some_and(|(id, _)| open.contains(id)),
                Kind::Read => l.text.split_whitespace().any(|id| open.contains(id)),
                Kind::Blocked => read_blocked(&l.text).is_some_and(|(id, _)| blocked.contains(id.as_str())),
                _ => false,
            };
        }
        keep
    }

    // Only replace the live log once both the survivors and the departing lines are on disk.
    // Keep each surviving number and the high-water mark even if the last lines went.
    fn archive(&mut self, original: &str, now: u64) -> std::io::Result<bool> {
        use std::fs::{self, OpenOptions};
        use std::io::Read;
        let Some(path) = &self.path else { return Ok(false) };
        let keep = self.archive_keep(now);
        if keep.iter().all(|k| *k) { return Ok(false); }

        let mut log = fs::File::open(path)?;
        log.lock()?;
        let mut current = String::new();
        log.read_to_string(&mut current)?;
        if current != original { return Ok(false); }

        let part = path.with_extension(format!("log.{}.part", crate::control::token()));
        let mut options = OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut out = std::io::BufWriter::new(options.write(true).create_new(true).open(&part)?);
        let replace = || -> std::io::Result<()> {
            for ((n, l), stays) in self.seqs.iter().zip(&self.lines).zip(&keep) {
                if *stays { writeln!(out, "#{n}\n{}", l.write())?; }
            }
            writeln!(out, "#{}", self.next)?;
            out.flush()?;
            out.get_ref().sync_all()?;
            drop(out);

            let file = options.create_new(false).create(true).append(true).open(path.with_file_name("chat-archive.log"))?;
            let mut archive = std::io::BufWriter::new(file);
            for ((n, l), stays) in self.seqs.iter().zip(&self.lines).zip(&keep) {
                if !*stays { writeln!(archive, "#{n}\n{}", l.write())?; }
            }
            archive.flush()?;
            archive.get_ref().sync_all()?;
            fs::rename(&part, path)
        };
        if let Err(e) = replace() {
            let _ = fs::remove_file(part);
            return Err(e);
        }
        let mut stays = keep.iter();
        self.lines.retain(|_| *stays.next().unwrap());
        let mut stays = keep.iter();
        self.seqs.retain(|_| *stays.next().unwrap());
        Ok(true)
    }

    fn jobs(&self) -> HashSet<&str> {
        self.lines.iter().filter(|l| matches!(l.kind, Kind::Every | Kind::Remind)).map(|l| l.id.as_str()).collect()
    }

    fn append(&self, text: &str) -> std::io::Result<()> {
        let Some(p) = &self.path else { return Ok(()) };
        // Windows cannot lock an append-only handle.
        let mut f = std::fs::OpenOptions::new().create(true).read(cfg!(windows)).append(true).open(p)?;
        f.lock()?;
        let before = f.metadata()?.len();
        if let Err(e) = f.write_all(text.as_bytes()) {
            // Don't leave half a line joined to the next retry.
            let _ = f.set_len(before);
            return Err(e);
        }
        Ok(())
    }

    /// chat.seq: this log's id and highest number, then each other log's id and how far it's had.
    fn save_seq(&self) {
        let Some(p) = &self.path else { return };
        let rows: String = std::iter::once((&self.log, &self.kept)).chain(&self.had).map(|(log, n)| format!("{log} {n}\n")).collect();
        let part = p.with_extension("seq.part");
        let _ = std::fs::write(&part, rows).and_then(|_| std::fs::rename(&part, p.with_extension("seq")));
    }

    fn take(&mut self, line: Line) -> bool {
        if !self.seen.insert(line.id.clone()) {
            return false;
        }
        self.lines.push(line.redacted());
        self.seqs.push(self.next);
        self.next += 1;
        true
    }

    /// The index of the first line numbered past `seq`.
    pub fn after(&self, seq: u64) -> usize {
        self.seqs.partition_point(|s| *s <= seq)
    }

    /// How far the log called `log` has been taken in.
    pub fn had(&self, log: &str) -> u64 {
        self.had.get(log).copied().unwrap_or(0)
    }

    /// The lines of `log` numbered past `from`, up to `to`, are in here now. With a gap before them
    /// (`from` is past what was had) nothing is noted, so the other side is told the old number, and
    /// sends from there.
    pub fn took(&mut self, log: &str, from: u64, to: u64) {
        let had = self.had(log);
        if from <= had && to > had {
            self.had.insert(log.to_string(), to);
            self.save_seq();
        }
    }

    /// Two logs meeting for the first time (`theirs`: the other's lines, as `answer` lists them), so that
    /// neither sends the other what it has: which of this log's lines aren't to be sent there, how many
    /// of those it doesn't have, and how far its log is had here already. It isn't sent old talk: what is
    /// said or done, over FIRST_SECS old and not among the last FIRST_LINES. What still holds however old
    /// it is (the board, the lead, names, jobs, claims, the queue) is.
    pub fn meet(&self, theirs: &str, machine: &str, now: u64) -> (HashSet<String>, usize, u64) {
        let theirs: Vec<(u64, &str)> = theirs.lines().filter_map(|l| l.split_once(' ')).filter_map(|(n, id)| Some((n.parse().ok()?, id))).collect();
        let own = format!("{machine}-");
        let lacking = theirs.iter().find(|(_, id)| !self.seen.contains(*id) && !id.starts_with(&own));
        let had = lacking.map_or(theirs.last().map_or(0, |(n, _)| *n), |(n, _)| n - 1);
        let mut skip: HashSet<String> = theirs.iter().map(|(_, id)| id.to_string()).collect();
        let jobs = self.jobs();
        let mut left = 0;
        for l in &self.lines[..self.lines.len().saturating_sub(FIRST_LINES)] {
            if old_talk(l, now, &jobs) && skip.insert(l.id.clone()) {
                left += 1;
            }
        }
        (skip, left, had)
    }

    /// What goes with this log's lines up to index `end`, sent to the other machine: `has` is how far
    /// that one has this log, `far` its own log (None: not known yet) and how far that is had here.
    pub fn swap(&self, has: u64, end: usize, far: Option<(&str, u64)>) -> Swap {
        let to = end.checked_sub(1).map_or(0, |i| self.seqs[i]).max(has);
        let (of, had) = far.unwrap_or(("-", 0));
        Swap { log: self.log.clone(), from: has, to, of: of.to_string(), had }
    }

    /// The answer to a swap from `machine`, whose lines are in here already: they're noted as had, and
    /// it gets the ones it hasn't (but its own); the first time, a list of this log's lines instead, a
    /// number and an id each (see `meet`). None: it has this very log (its settings folder was
    /// copied from here), so numbers would tell nothing.
    pub fn answer(&mut self, asked: &Swap, machine: &str) -> Option<(Swap, String)> {
        if asked.log == self.log {
            return None;
        }
        self.took(&asked.log, asked.from, asked.to);
        let far = Some((asked.log.as_str(), self.had(&asked.log)));
        // (it doesn't know yet whose log this is: now it does, and says next time how far it has it)
        if asked.of == "-" {
            let first = self.had(&asked.log) == 0;
            let list = if first { self.seqs.iter().zip(&self.lines).map(|(n, l)| format!("{n} {}\n", l.id)).collect() } else { String::new() };
            return Some((self.swap(0, 0, far), list));
        }
        // (the log it knew is gone: all of this one)
        let has = if asked.of == self.log { asked.had } else { 0 };
        let theirs = format!("{machine}-");
        let lines: Vec<Line> = self.lines[self.after(has)..].iter().filter(|l| !l.id.starts_with(&theirs)).cloned().collect();
        Some((self.swap(has, self.lines.len(), far), pack(&lines)))
    }

    /// A new message from here.
    pub fn line(&mut self, machine: &str, from: &str, human: bool, kind: Kind, to: &str, text: &str) -> Line {
        self.count += 1;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        Line { id: format!("{machine}-{nanos:x}-{}", self.count), time: now(), from: from.to_string(), human, kind, to: to.to_string(), text: text.to_string() }.redacted()
    }

    /// True only for a newly stored line.
    pub fn add(&mut self, line: Line) -> bool {
        self.try_add(line).unwrap_or(false)
    }

    pub fn try_add(&mut self, line: Line) -> Result<bool, String> {
        if self.seen.contains(&line.id) {
            return Ok(false);
        }
        let seq = self.next;
        if seq > self.kept {
            self.kept = seq + 255;
            self.save_seq();
        }
        // (a clip or a link too: it's whole only for as long as the window is open)
        let kept = Line { text: crate::redact::redact(&line.text), ..line.clone() }.write();
        self.append(&format!("#{seq}\n{kept}\n")).map_err(|e| format!("Could not save the chat: {e}"))?;
        Ok(self.take(line))
    }

    /// The board as it stands: its newest version, with who wrote it.
    pub fn board(&self) -> Option<&Line> {
        self.lines.iter().rev().find(|l| l.kind == Kind::Board)
    }

    /// The board's two halves as they stand: the general rules, and the current project.
    pub fn board_parts(&self) -> (String, String) {
        board_parts(self.board().map(|l| l.text.as_str()).unwrap_or(""))
    }

    /// May this line stop every agent at once? The person's may, and the lead's (who the person had
    /// made the lead when it was written); any other agent's may not.
    pub fn may_stop_all(&self, l: &Line) -> bool {
        let at = self.lines.iter().position(|x| x.id == l.id).unwrap_or(self.lines.len());
        let lead = self.lines[..at].iter().rev().find(|x| x.kind == Kind::Lead && x.human).map(|x| x.to.as_str());
        l.kind == Kind::Stop && l.to == "all" && (l.human || lead == Some(l.from.as_str()))
    }

    /// Why an agent's order (already in the conversation) isn't carried out, if it isn't.
    pub fn refused(&self, order: &Line) -> Option<String> {
        self.refusal(order).map(|(why, _)| why)
    }

    /// The reason and whether to try again after a minute.
    pub(crate) fn refusal(&self, order: &Line) -> Option<(String, bool)> {
        if order.human || order.kind != Kind::Order {
            return None;
        }
        let at = self.lines.iter().position(|l| l.id == order.id).unwrap_or(self.lines.len());
        let before = &self.lines[..at];
        // an agent working on another agent's order doesn't hand work on: only the person's word frees it
        // (or their having made it the lead). Reporting to the lead never hands work on.
        let leader = before.iter().rev().find(|l| l.kind == Kind::Lead && l.human).map(|l| l.to.as_str()).unwrap_or("");
        let lead = !leader.is_empty() && (leader == order.from || leader == order.to);
        // (and two agents put to work by the same hand, the person's or the lead's, are a team:
        // they may talk to each other about it)
        let boss = |agent: &str| before.iter().rev().find(|l| l.kind == Kind::Order && l.to == agent && (l.human || (!leader.is_empty() && l.from == leader))).map(|l| l.from.clone());
        let team = boss(&order.from).is_some() && boss(&order.from) == boss(&order.to);
        // on an order: holding an open task that another agent gave (closing it frees the agent; before,
        // the newest order it had received held it even when done). A stale one doesn't hold it.
        // (a program, like the chatbot that passes the person's words on, takes no tasks: it isn't on
        // anyone's order, whatever was said to it; see `programs`)
        let holding: Vec<Task> = if lead || team || is_program(before, &order.from) { Vec::new() } else { {
            let last = last_words(before);
            tasks(before).into_iter().filter(|t| t.agent == order.from && t.state.open() && !t.from.contains('@') && t.from != order.from && !stale_by(&last, t, order.time)).collect()
        } };
        // (answering one who gave it an order isn't handing work on)
        if let Some(last) = holding.last().filter(|_| !holding.iter().any(|t| t.from == order.to)) {
            return Some((format!("{} is on an order from {}, so it can't give orders until you address it yourself", order.from, last.from), false));
        }
        let recent = before.iter().filter(|l| !l.human && l.kind == Kind::Order && l.time + 60 > order.time).count();
        if recent >= ORDERS_A_MINUTE {
            return Some((format!("more than {ORDERS_A_MINUTE} orders between agents in a minute: this one from {} wasn't passed on (don't send it again in a loop: wait a minute, once)", order.from), true));
        }
        None
    }
}

/// The numbers that go with the lines of a chat swap, either way, as its last word (a pingpong that
/// knows no numbers passes over it, and swaps by index): the lines are all there are of the sender's
/// log `log` past `from`, up to `to`; and of the other side's log `of`, the sender has all up to `had`.
#[derive(Clone, Debug, PartialEq)]
pub struct Swap {
    pub log: String,
    pub from: u64,
    pub to: u64,
    pub of: String,
    pub had: u64,
}

impl Swap {
    pub fn write(&self) -> String {
        format!("seq:{}:{}:{}:{}:{}", self.log, self.from, self.to, self.of, self.had)
    }

    /// The numbers among the words of a swap's first line, if they're there.
    pub fn find(words: &str) -> Option<Swap> {
        let f: Vec<&str> = words.split_whitespace().find_map(|w| w.strip_prefix("seq:"))?.split(':').collect();
        let [log, from, to, of, had] = f[..] else { return None };
        let id = |s: &str| (!s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| s.to_string());
        Some(Swap { log: id(log)?, from: from.parse().ok()?, to: to.parse().ok()?, of: id(of)?, had: had.parse().ok()? })
    }
}

/// The answer to a chat swap, out of what the command printed: its hex, decoded. Around it there can
/// be lines of the shell's own; and from Windows, where stderr comes mixed in with the output, a
/// PowerShell CLIXML record ("#< CLIXML", then "<Objs ...>...</Objs>") can land anywhere, even in
/// the middle of the hex of a long answer. Those are cut out first; the answer is then the longest
/// run of hex, if it reads as one ("TOTAL MACHINE ..." on its first line).
pub fn sync_answer(text: &str) -> Option<String> {
    let mut t = text.replace("#< CLIXML\r\n", "").replace("#< CLIXML\n", "").replace("#< CLIXML", "");
    while let Some(start) = t.find("<Objs") {
        match t[start..].find("</Objs>") {
            Some(end) => t.replace_range(start..start + end + "</Objs>".len(), ""),
            None => t.truncate(start),
        }
    }
    let run = t.split(|c: char| !c.is_ascii_hexdigit()).max_by_key(|r| r.len())?;
    let answer = String::from_utf8(unhex(run)?).ok()?;
    answer.split_whitespace().next()?.parse::<usize>().ok()?;
    Some(answer)
}

/// What one chat swap can carry: (most bytes of lines at once, most bytes of a single line). To a
/// Windows machine the lines go as hex inside `powershell -EncodedCommand` (UTF-16, then base64),
/// and Windows caps a command line at 32767 characters: about 5900 bytes of lines in all. Elsewhere the
/// shell gets the command as one word, of 128 KB at most on Linux.
pub fn sync_limits(windows: bool) -> (usize, usize) {
    if windows { (2800, 5000) } else { (40_000, usize::MAX) }
}

// Archiving and a first swap agree on what lasts. Keep each job's Got line
// with it, or a reminder could fire twice and a stopped job start again.
fn old_talk(l: &Line, now: u64, jobs: &HashSet<&str>) -> bool {
    now.saturating_sub(l.time) > FIRST_SECS && match l.kind {
        Kind::Got => !jobs.contains(l.text.trim()),
        Kind::Say | Kind::Order | Kind::Stop | Kind::Kill | Kind::Read | Kind::Ask | Kind::Answer
        | Kind::File | Kind::Done | Kind::Blocked | Kind::Clip | Kind::Open => true,
        _ => false,
    }
}

/// Talk older than this isn't sent to a machine met for the first time, but for the last FIRST_LINES lines.
const FIRST_SECS: u64 = 2 * 24 * 3600;
const FIRST_LINES: usize = 500;

/// Whether a line goes in the swap being put together.
#[derive(Debug, PartialEq)]
pub enum Fit {
    Add,
    /// Not this time: the swap is full.
    Stop,
    /// Never: alone it's too long to carry.
    Skip,
}

/// `batch`: the bytes in the swap so far; `line`: the next line's. The first line always goes,
/// unless it's past the single-line limit.
pub fn fit(batch: usize, line: usize, (most, longest): (usize, usize)) -> Fit {
    if batch == 0 {
        if line > longest { Fit::Skip } else { Fit::Add }
    } else if batch + line > most {
        Fit::Stop
    } else {
        Fit::Add
    }
}

/// The lines of a conversation, as text (for sending) and back.
pub fn pack(lines: &[Line]) -> String {
    lines.iter().map(|l| l.write() + "\n").collect()
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn unhex(text: &str) -> Option<Vec<u8>> {
    let t = text.trim().as_bytes();
    if t.len() % 2 != 0 {
        return None;
    }
    t.chunks(2).map(|c| u8::from_str_radix(std::str::from_utf8(c).ok()?, 16).ok()).collect()
}

// ---- the agents: tmux sessions called pp-NAME ----

/// The tmux sessions' names start with this: pp-NAME (a staging run's: pps-NAME, see config::staging).
pub(crate) fn prefix() -> &'static str {
    if crate::config::staging() { "pps-" } else { "pp-" }
}

/// A name an agent can have: short, and safe to hand to tmux and a shell.
pub fn good_name(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit()) && name.len() <= 24 && name != "all" && name.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_')
}

/// tmux, where it is on this machine: in Windows it's the one in WSL.
pub(crate) fn tmux() -> Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("wsl");
        c.args(["--exec", "tmux"]); // --exec: no shell in between to read the text as code
        c.creation_flags(0x0800_0000); // no console window flashing up
        c
    }
    #[cfg(not(windows))]
    {
        // a window started from the desktop may not have ~/.local/bin on its PATH
        let own = dirs::home_dir().map(|h| h.join(".local/bin/tmux")).filter(|p| p.exists());
        Command::new(own.unwrap_or_else(|| PathBuf::from("tmux")))
    }
}

/// On Windows, WSL shuts down (and takes the agents with it) a few seconds after the last program
/// from the Windows side lets go of it. This starts one that holds on for as long as there are tmux
/// sessions, on its own (it outlives this program); a second one sees the first's lock and leaves.
#[cfg(windows)]
pub fn keep_wsl_awake() {
    use std::os::windows::process::CommandExt;
    use std::time::Instant;
    static KEEPER: std::sync::Mutex<Option<(std::process::Child, Instant)>> = std::sync::Mutex::new(None);
    let mut keeper = KEEPER.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((child, started)) = keeper.as_mut() {
        match child.try_wait() {
            Ok(None) => return,
            // Another window already supplied the keeper. Check only occasionally.
            Ok(Some(status)) if status.code() == Some(73) && started.elapsed().as_secs() < 120 => return,
            _ => {}
        }
    }
    *keeper = Command::new("wsl")
        .args(["--exec", "flock", "-n", "-E", "73", "/tmp/pingpong-keeper.lock", "sh", "-c", "while tmux has-session 2>/dev/null; do sleep 10; done"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .creation_flags(0x0800_0000 | 0x0000_0200) // no window; a process group of its own
        .spawn().ok().map(|c| (c, Instant::now()));
}

#[cfg(not(windows))]
pub fn keep_wsl_awake() {}

/// Only the window's regular reads may share a pipe and be repeated on failure.
pub(crate) fn probe(c: Command) -> Option<Result<String, String>> {
    #[cfg(windows)]
    { crate::wsl_read::read(c).map(|answer| answer.map(|bytes| String::from_utf8_lossy(&bytes).into_owned())) }
    #[cfg(not(windows))]
    { Some(run(c)) }
}

pub(crate) fn question(c: Command) -> Result<String, String> {
    probe(c).unwrap_or_else(|| Err("No answer from WSL".into()))
}

pub(crate) fn run(mut c: Command) -> Result<String, String> {
    let out = c.stdin(std::process::Stdio::null()).output().map_err(|e| format!("tmux can't be started ({e})"))?;
    if out.status.success() { Ok(String::from_utf8_lossy(&out.stdout).to_string()) } else { Err(String::from_utf8_lossy(&out.stderr).trim().to_string()) }
}

/// The agents running on this machine.
pub fn agents() -> Vec<String> {
    // (a second window on this computer leaves the real agents to the real window: it sees none)
    if !crate::config::staging() && chat_isolated().is_some() {
        return Vec::new();
    }
    let mut c = tmux();
    c.args(["list-sessions", "-F", "#{session_name}"]);
    static LAST: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let answer = probe(c);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    agent_list(answer, &mut last)
}

fn agent_list(answer: Option<Result<String, String>>, last: &mut Vec<String>) -> Vec<String> {
    if let Some(reply) = answer {
        *last = reply.unwrap_or_default().lines().filter_map(|l| l.trim().strip_prefix(prefix())).map(str::to_string).collect();
        last.sort();
    }
    last.clone()
}

#[test]
fn a_timed_out_list_keeps_the_agents() {
    let mut last = Vec::new();
    let names = agent_list(Some(Ok(format!("{}bird", prefix()))), &mut last);
    assert_eq!(names, ["bird"]);
    assert_eq!(agent_list(None, &mut last), names);
    assert!(agent_list(Some(Err("no server".into())), &mut last).is_empty());
}

/// The agents running on this machine, which of them are in the middle of something, which wait at a
/// dialog, and the kind of each (as far as its kind can tell: see adapter::State).
pub fn agents_and_busy() -> (Vec<String>, Vec<String>, Vec<String>, Vec<(String, &'static dyn Adapter)>) {
    let names = agents();
    let (mut busy, mut dialog, mut kinds) = (Vec::new(), Vec::new(), Vec::new());
    for name in &names {
        let adapter = crate::adapter::of(name);
        match adapter.state(name) {
            State::Working => busy.push(name.clone()),
            State::Dialog => dialog.push(name.clone()),
            State::Idle => {}
        }
        kinds.push((name.clone(), adapter));
    }
    (names, busy, dialog, kinds)
}

/// Types a message into the agent's prompt and presses Enter.
pub fn deliver(name: &str, text: &str) -> Result<(), String> {
    let mut c = tmux();
    c.args(["send-keys", "-t", &format!("{}{name}", prefix()), "-l", "--", &text.replace(['\r', '\n'], " ")]);
    run(c)?;
    // (a moment, or the Enter lands in the middle of the paste)
    std::thread::sleep(std::time::Duration::from_millis(200));
    press(name, &["Enter"])
}

/// `deliver`, for a program pingpong doesn't know: as a paste, which says where it ends to a program
/// that asks for that. Typed fast, some (Codex) take the Enter after a long text for a part of it,
/// however long it's waited with.
pub(crate) fn deliver_pasted(name: &str, text: &str) -> Result<(), String> {
    let buffer = format!("{}{name}", prefix());
    let mut c = tmux();
    c.args(["set-buffer", "-b", &buffer, "--", &text.replace(['\r', '\n'], " ")]);
    run(c)?;
    let mut c = tmux();
    c.args(["paste-buffer", "-d", "-p", "-b", &buffer, "-t", &buffer]);
    run(c)?;
    std::thread::sleep(std::time::Duration::from_millis(500));
    press(name, &["Enter"])
}

// ---- files shared in the chat, and long reports ----

/// The biggest file the chat carries.
pub const FILE_MAX: u64 = 20 * 1024 * 1024;
/// A `pingpong say` longer than this goes as a report: its first sentence in the chat, all of it in a file.
pub const SAY_MAX: usize = 1500;
/// Shared files older than this are removed when pingpong starts.
pub const FILE_DAYS: u64 = 14;

/// The folder of shared files, on this machine.
pub fn files_dir() -> PathBuf {
    crate::config::path().with_file_name("files")
}

/// Where the other machine keeps its shared files, as a path from its home folder (where SFTP
/// starts): pingpong's config folder there, by its system.
pub fn far_files_dir(os: &str) -> &'static str {
    if os == "Windows" { "AppData/Roaming/pingpong/files" } else if os == "Darwin" { "Library/Application Support/pingpong/files" } else { ".config/pingpong/files" }
}

/// A name for a shared file that can't clash with another's, with its own name still in sight:
/// "19c2f0a1b2c3d-report.md" (the time in nanoseconds, in hex). Only letters, digits, '.', '-'
/// and '_' are kept of the original, so the name is safe on both systems and in a shell.
pub fn stored_name(original: &str, nanos: u128) -> String {
    let base = original.rsplit(['/', '\\']).next().unwrap_or(original);
    let mut clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    clean = clean.trim_start_matches('.').to_string();
    if clean.is_empty() {
        clean = "file".into();
    }
    if clean.chars().count() > 80 {
        // (the end kept: it has the extension)
        clean = clean.chars().skip(clean.chars().count() - 80).collect();
    }
    format!("{nanos:x}-{clean}")
}

/// The original name in a stored one.
pub fn original_name(stored: &str) -> String {
    stored.split_once('-').map(|(_, n)| n).unwrap_or(stored).to_string()
}

/// When a stored file was stored, in seconds since 1970, from its name (it starts with the time in
/// nanoseconds, in hex). None: not a name of ours.
pub fn stored_time(stored: &str) -> Option<u64> {
    let (hex, _) = stored.split_once('-')?;
    u128::from_str_radix(hex, 16).ok().map(|n| (n / 1_000_000_000) as u64)
}

/// What kind of file a name is, by its extension, as the phone page groups them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FileKind {
    Picture,
    Document,
    Package,
    Other,
}

impl FileKind {
    pub const ALL: [FileKind; 4] = [FileKind::Picture, FileKind::Document, FileKind::Package, FileKind::Other];

    pub fn title(self) -> &'static str {
        match self {
            FileKind::Picture => "Pictures",
            FileKind::Document => "Documents and text",
            FileKind::Package => "Archives and programs",
            FileKind::Other => "Other",
        }
    }
}

/// A file's kind from its name (the same lists as the phone page's Files tab).
pub fn file_kind(name: &str) -> FileKind {
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_lowercase()).unwrap_or_default();
    const PICTURES: [&str; 13] = ["png", "jpg", "jpeg", "gif", "webp", "bmp", "svg", "heic", "avif", "ico", "tif", "tiff", "jfif"];
    const DOCUMENTS: [&str; 34] = ["txt", "md", "log", "pdf", "doc", "docx", "odt", "rtf", "csv", "tsv", "json", "toml", "yml", "yaml", "xml", "html", "htm", "rs", "py", "js", "ts", "sh", "c", "h", "cpp", "java", "go", "diff", "patch", "pov", "inc", "ini", "cfg", "conf"];
    const PACKAGES: [&str; 18] = ["zip", "tar", "gz", "tgz", "xz", "bz2", "zst", "7z", "rar", "apk", "exe", "msi", "deb", "rpm", "appimage", "jar", "dmg", "iso"];
    let e = ext.as_str();
    if PICTURES.contains(&e) {
        FileKind::Picture
    } else if DOCUMENTS.contains(&e) {
        FileKind::Document
    } else if PACKAGES.contains(&e) {
        FileKind::Package
    } else {
        FileKind::Other
    }
}

/// A file in the shared files folder, as the window's Shared view lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct SharedFile {
    pub stored: String,
    pub name: String,
    pub size: u64,
    /// Who shared it in the chat; empty for a file that came without a chat line (a screenshot).
    pub from: String,
    pub time: u64,
    pub caption: String,
}

/// The shared files that are here (`present`: the stored names in the folder), newest first: each
/// file shared in the chat, then any other file of ours in the folder (screenshots, a page's
/// download), dated by its name.
pub fn shared_files(lines: &[Line], present: &[(String, u64)]) -> Vec<SharedFile> {
    let here: std::collections::HashMap<&str, u64> = present.iter().map(|(n, s)| (n.as_str(), *s)).collect();
    let mut out: Vec<SharedFile> = Vec::new();
    for l in lines.iter().filter(|l| l.kind == Kind::File) {
        let Some((stored, size, caption)) = read_file_text(&l.text) else { continue };
        if !here.contains_key(stored.as_str()) || out.iter().any(|f| f.stored == stored) {
            continue;
        }
        out.push(SharedFile { name: original_name(&stored), stored, size, from: l.from.clone(), time: l.time, caption });
    }
    for (stored, size) in present {
        if good_stored_name(stored) && !out.iter().any(|f| &f.stored == stored) {
            out.push(SharedFile { name: original_name(stored), stored: stored.clone(), size: *size, from: String::new(), time: stored_time(stored).unwrap_or(0), caption: String::new() });
        }
    }
    out.sort_by(|a, b| b.time.cmp(&a.time).then_with(|| b.stored.cmp(&a.stored)));
    out
}

/// The stored files in the shared folder, with their sizes.
pub fn files_present(dir: &std::path::Path) -> Vec<(String, u64)> {
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(Result::ok).filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| (e.file_name().to_string_lossy().to_string(), m.len()))).collect())
        .unwrap_or_default()
}

/// A stored name is one of ours: no path in it, nothing a shell or a folder would read differently.
pub fn good_stored_name(stored: &str) -> bool {
    !stored.is_empty() && stored.len() <= 120 && !stored.starts_with('.') && stored.contains('-') && stored.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// A File line's text: the stored name, the size in bytes, and the caption.
pub fn file_text(stored: &str, size: u64, caption: &str) -> String {
    format!("{stored} {size} {}", caption.trim())
}

pub fn read_file_text(text: &str) -> Option<(String, u64, String)> {
    let mut parts = text.splitn(3, ' ');
    let stored = parts.next()?.to_string();
    let size = parts.next()?.parse().ok()?;
    good_stored_name(&stored).then(|| (stored, size, parts.next().unwrap_or("").trim().to_string()))
}

pub fn file_size(bytes: u64) -> String {
    if bytes == 1 { "1 byte".to_string() } else if bytes < 1024 { format!("{bytes} bytes") } else if bytes < 1024 * 1024 { format!("{:.0} KB", bytes as f64 / 1024.0) } else { format!("{:.1} MB", bytes as f64 / 1048576.0) }
}

/// In a message's text, a shared file is named by this mark, which each machine shows as the file's
/// path there.
pub fn mark(stored: &str) -> String {
    format!("[file: {stored}]")
}

/// The shared files a line needs: a File line's own, and those its text names by mark.
pub fn files_in(line: &Line) -> Vec<String> {
    if line.kind == Kind::File {
        return read_file_text(&line.text).map(|(s, _, _)| vec![s]).unwrap_or_default();
    }
    if line.kind == Kind::Clip {
        return match crate::clip::read_clip(&line.text) {
            Some(crate::clip::Body::File(stored)) => vec![stored],
            _ => Vec::new(),
        };
    }
    let mut out = Vec::new();
    let mut rest = line.text.as_str();
    while let Some(i) = rest.find("[file: ") {
        rest = &rest[i + 7..];
        if let Some(end) = rest.find(']') {
            if good_stored_name(&rest[..end]) && !out.iter().any(|s| s == &rest[..end]) {
                out.push(rest[..end].to_string());
            }
            rest = &rest[end..];
        }
    }
    out
}

/// Only a board post's own text travels after ordinary attachments expire.
pub fn files_to_sync(line: &Line) -> Vec<String> {
    if !file_expired(line) { return files_in(line); }
    if matches!(line.kind, Kind::Topic | Kind::Post | Kind::Edit) {
        return crate::board::post_file(&line.text).map(str::to_owned).into_iter().collect();
    }
    Vec::new()
}

/// A line too old for its files to be kept (they're cleaned up after FILE_DAYS): not worth carrying.
pub fn file_expired(line: &Line) -> bool {
    now().saturating_sub(line.time) > FILE_DAYS * 24 * 3600
}

/// A Windows path as WSL sees it: "C:\\Users\\x" is "/mnt/c/Users/x", and a path inside WSL
/// ("\\\\wsl.localhost\\Arch\\home\\x" or "\\\\wsl$\\Arch\\home\\x") is "/home/x". Anything else is left as it is.
pub fn wsl_path(path: &str) -> String {
    let p = path.replace('\\', "/");
    let b = p.as_bytes();
    if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        return format!("/mnt/{}{}", (b[0] as char).to_ascii_lowercase(), &p[2..]);
    }
    for prefix in ["//wsl.localhost/", "//wsl$/"] {
        if let Some(rest) = p.strip_prefix(prefix) {
            return rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_else(|| "/".into());
        }
    }
    path.to_string()
}

/// A shared file's path on this machine, for the one reading it (`wsl`: an agent in WSL, whose
/// machine is Windows).
pub fn local_path(dir: &std::path::Path, stored: &str, wsl: bool) -> String {
    let p = dir.join(stored).display().to_string();
    if wsl { wsl_path(&p) } else { p }
}

/// The text with each file mark turned into the file's path here.
pub fn with_paths(text: &str, dir: &std::path::Path, wsl: bool) -> String {
    let mut out = text.to_string();
    for stored in files_in(&Line { id: "x".into(), time: 0, from: String::new(), human: false, kind: Kind::Say, to: String::new(), text: text.to_string() }) {
        out = out.replace(&mark(&stored), &local_path(dir, &stored, wsl));
    }
    out
}

/// A report's line in the chat: its summary (or, failing that, its first sentence), and where the
/// rest is.
pub fn report_text(summary: &str, body: &str, stored: &str) -> String {
    let summary = summary.trim();
    let summary = if summary.is_empty() { first_sentence(body) } else { summary.to_string() };
    format!("{summary} (the full report: {})", mark(stored))
}

/// The first sentence (or line) of a text, 300 characters at most.
pub fn first_sentence(text: &str) -> String {
    let text = text.trim_start();
    let line = text.lines().next().unwrap_or("").trim();
    let mut end = line.len();
    for (i, c) in line.char_indices() {
        if matches!(c, '.' | '!' | '?') && line[i + c.len_utf8()..].starts_with(char::is_whitespace) {
            end = i + c.len_utf8();
            break;
        }
    }
    let s = &line[..end];
    if s.chars().count() > 300 { s.chars().take(299).collect::<String>() + "…" } else { s.to_string() }
}

/// Copies a file into the shared files (`dir`), under a name that can't clash. Err: why not (too
/// big, not a file, can't be read).
pub fn store_file(dir: &std::path::Path, source: &std::path::Path) -> Result<(String, u64), String> {
    let meta = std::fs::metadata(source).map_err(|e| format!("{}: {e}", source.display()))?;
    if !meta.is_file() {
        return Err(format!("{} isn't a file", source.display()));
    }
    if meta.len() > FILE_MAX {
        return Err(format!("{} is {}: the chat carries files of {} at most", source.display(), file_size(meta.len()), file_size(FILE_MAX)));
    }
    let original = source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    store_bytes(dir, &original, &std::fs::read(source).map_err(|e| format!("{}: {e}", source.display()))?)
}

/// The same, for bytes in hand (a long say's text).
pub fn store_bytes(dir: &std::path::Path, original: &str, bytes: &[u8]) -> Result<(String, u64), String> {
    if bytes.len() as u64 > FILE_MAX {
        return Err(format!("that's {}: the chat carries files of {} at most", file_size(bytes.len() as u64), file_size(FILE_MAX)));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let stored = stored_name(original, nanos);
    std::fs::write(dir.join(&stored), bytes).map_err(|e| e.to_string())?;
    Ok((stored, bytes.len() as u64))
}

/// `store_bytes`, for a text of the chat's (a long say, a post, a report): without the secrets in it.
pub fn store_text(dir: &std::path::Path, original: &str, text: &str) -> Result<(String, u64), String> {
    store_bytes(dir, original, crate::redact::redact(text).as_bytes())
}

/// Takes a file that came from the other machine into the shared files. Err: a name that isn't one of ours.
pub fn receive_file(dir: &std::path::Path, stored: &str, bytes: &[u8]) -> Result<(), String> {
    if !good_stored_name(stored) {
        return Err(format!("{stored:?} isn't a shared file's name"));
    }
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let part = dir.join(format!("{stored}.part"));
    std::fs::write(&part, bytes).map_err(|e| e.to_string())?;
    std::fs::rename(part, dir.join(stored)).map_err(|e| e.to_string())
}

/// Removes shared files older than `days` (by when they were last changed). Returns how many went.
pub fn files_cleanup(dir: &std::path::Path, days: u64, lines: &[Line]) -> usize {
    let board = threads(lines);
    let keep: std::collections::HashSet<_> = board.iter().flat_map(|t| &t.posts)
        .filter_map(|p| crate::board::post_file(&p.text)).collect();
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let limit = std::time::Duration::from_secs(days * 24 * 3600);
    let mut gone = 0;
    for e in entries.flatten() {
        if e.file_name().to_str().is_some_and(|name| keep.contains(name)) { continue; }
        let old = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok()).is_some_and(|age| age > limit);
        if old && e.file_type().is_ok_and(|t| t.is_file()) && std::fs::remove_file(e.path()).is_ok() {
            gone += 1;
        }
    }
    gone
}

/// Opens a file with the system's own viewer.
pub fn open_with_system(path: &std::path::Path) {
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("cmd");
        c.args(["/c", "start", ""]).arg(path);
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut c = {
        let mut c = Command::new("xdg-open");
        c.arg(path);
        c
    };
    if let Ok(mut child) = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

// ---- the inbox: messages for an agent wait in a file until it reads them ----

/// A message this long or shorter, alone in the inbox, is typed in full (as before the inbox), so a
/// short exchange stays quick; anything longer, or several at once, waits for `pingpong inbox`.
pub const TYPED_IN_FULL: usize = 300;

/// The folder of inboxes: one file per agent, a line per message (as in the chat's own file).
// ---- an agent's notebook: a few lines it keeps for itself, handed back after a compaction or a restart ----

/// The most lines a notebook holds, and the most characters in one: it's for what must survive (the
/// task, the branch, a decision, what's next), not a log.
pub const NOTES_LINES: usize = 30;
pub const NOTE_CHARS: usize = 300;

pub fn notes_dir() -> PathBuf {
    crate::config::path().with_file_name("notes")
}

fn notes_file(dir: &std::path::Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.txt"))
}

/// The notebook's lines, oldest first.
pub fn notes(dir: &std::path::Path, name: &str) -> Vec<String> {
    std::fs::read_to_string(notes_file(dir, name)).unwrap_or_default().lines().filter(|l| !l.trim().is_empty()).map(str::to_string).collect()
}

fn notes_write(dir: &std::path::Path, name: &str, lines: &[String]) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
    std::fs::write(notes_file(dir, name), crate::redact::redact(&text)).map_err(|e| e.to_string())
}

/// `pingpong note`: what's after it, as `who` asked. TEXT adds a line (with the date); --drop N
/// takes line N out; --clear empties the notebook. Returns what to print.
pub fn note(dir: &std::path::Path, who: &str, args: &[String], today: &str) -> Result<String, String> {
    if who.is_empty() || !good_name(who) {
        return Err("a notebook is an agent's: run pingpong note in an agent's session (or with --from NAME)".into());
    }
    let mut lines = notes(dir, who);
    match args.first().map(String::as_str) {
        None => Err("pingpong note TEXT (add a line), pingpong note --drop N, pingpong note --clear; pingpong notes shows them".into()),
        Some("--clear") => {
            notes_write(dir, who, &[])?;
            Ok("Your notebook is empty now.\n".into())
        }
        Some("--drop") => {
            let n: usize = args.get(1).and_then(|n| n.parse().ok()).filter(|n| (1..=lines.len()).contains(n)).ok_or_else(|| format!("which line? 1 to {} (pingpong notes numbers them)", lines.len()))?;
            let gone = lines.remove(n - 1);
            notes_write(dir, who, &lines)?;
            Ok(format!("Dropped: {gone}\n"))
        }
        Some(_) => {
            let text = args.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
            if text.chars().count() > NOTE_CHARS {
                return Err(format!("a note is {NOTE_CHARS} characters at most (this is {}): keep the point, and put the rest in a file or on the board", text.chars().count()));
            }
            if lines.len() >= NOTES_LINES {
                return Err(format!("the notebook is full ({NOTES_LINES} lines): drop what's done first (pingpong notes, then pingpong note --drop N)"));
            }
            lines.push(format!("{today}  {text}"));
            notes_write(dir, who, &lines)?;
            Ok(format!("Noted ({} of {NOTES_LINES} lines).\n", lines.len()))
        }
    }
}

/// `pingpong notes`: the notebook, numbered. `handed`: the words it comes back in (after a
/// compaction or a restart), and nothing at all when it's empty.
pub fn notes_shown(dir: &std::path::Path, who: &str, handed: bool) -> String {
    let lines = notes(dir, who);
    if lines.is_empty() {
        return if handed { String::new() } else { "Your notebook is empty. pingpong note TEXT keeps a line in it: it's handed back to you after a compaction or a restart.\n".into() };
    }
    let list: String = lines.iter().enumerate().map(|(i, l)| format!("{}. {l}\n", i + 1)).collect();
    if handed {
        format!("[chat: from pingpong] Your notebook, kept for you by pingpong (\"{who}\"); your conversation was compacted or restarted, so read it before going on:\n{list}(pingpong note --drop N takes out what's done.)\n")
    } else {
        list
    }
}

/// What a Claude Code agent is started with (its --settings): its notebook comes back to it, by a
/// hook, after a compaction and when its session is resumed; and a shell command on the user's list
/// waits for their yes (approve.rs; the hook's own time is a minute over the wait). (Hooks add to the user's own; nothing is replaced.)
pub const NOTES_HOOK: &str = r#"{"hooks":{"PreToolUse":[{"matcher":"Bash|Monitor|Edit|Write|MultiEdit|NotebookEdit","hooks":[{"type":"command","command":"pingpong approve --check","timeout":660}]}],"PostToolUse":[{"hooks":[{"type":"command","command":"pingpong inbox --step"},{"type":"command","command":"pingpong audit --record"}]}],"PostToolUseFailure":[{"hooks":[{"type":"command","command":"pingpong inbox --step PostToolUseFailure"},{"type":"command","command":"pingpong audit --record"}]}],"SessionStart":[{"matcher":"compact","hooks":[{"type":"command","command":"pingpong notes --handed"}]},{"matcher":"resume","hooks":[{"type":"command","command":"pingpong notes --handed"}]}]}}"#;

pub fn inbox_dir() -> PathBuf {
    crate::config::path().with_file_name("inbox")
}

fn inbox_file(dir: &std::path::Path, name: &str) -> PathBuf {
    dir.join(name)
}

/// One lock for every inbox in this program: the window both fills them and empties them.
static INBOX: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// That lock, and one between programs: `pingpong build` writes to an inbox from a process of its own.
fn hold_inbox(dir: &std::path::Path) -> std::io::Result<(std::sync::MutexGuard<'static, ()>, std::fs::File)> {
    let local = INBOX.lock().unwrap_or_else(|e| e.into_inner());
    let file = hold(&had_dir(dir)).ok_or_else(|| std::io::Error::other("could not lock the inbox"))?;
    Ok((local, file))
}

/// Waits for, and holds, a folder's lock file (None: it can't be had, and the work goes on without).
fn hold(dir: &std::path::Path) -> Option<std::fs::File> {
    std::fs::create_dir_all(dir).ok()?;
    let lock = std::fs::File::create(dir.join(".lock")).ok()?;
    lock.lock().ok()?;
    Some(lock)
}

// ---- once: the ids of what an agent was handed already, a file an agent, an id a line ----

/// With the inboxes (no agent's name starts with a dot): what was ever put in each. (Not left to the
/// chat's log, which can be trimmed.)
fn had_dir(inbox: &std::path::Path) -> PathBuf {
    inbox.join(".had")
}

/// The messages a --turns agent was run for (written where it runs, by `pingpong turns`).
fn ran_dir() -> PathBuf {
    crate::config::path().with_file_name("turns-ran")
}

/// So many ids are kept, at most twice as many while the file grows. (An order is handed over for
/// 12 hours after it's given, late or not: many times fewer.)
const HAD_KEPT: usize = 2000;

/// (an id from another machine is one word on one line, whatever it holds)
fn one_word(id: &str) -> String {
    id.split_whitespace().collect::<Vec<_>>().join("_")
}

fn is_noted(file: &std::path::Path, id: &str) -> bool {
    let id = one_word(id);
    std::fs::read_to_string(file).unwrap_or_default().lines().any(|l| l == id)
}

fn note_id(file: &std::path::Path, id: &str) -> std::io::Result<()> {
    let text = std::fs::read_to_string(file).unwrap_or_default();
    let ids: Vec<&str> = text.lines().collect();
    if ids.len() >= HAD_KEPT * 2 {
        let aside = file.with_extension("new");
        std::fs::write(&aside, ids[ids.len() - HAD_KEPT..].iter().map(|l| format!("{l}\n")).collect::<String>())?;
        std::fs::rename(aside, file)?;
    }
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(file)?, "{}", one_word(id))
}

/// Whether the agent was handed this message before (it may have read it long ago).
pub fn inbox_had(dir: &std::path::Path, name: &str, id: &str) -> bool {
    is_noted(&had_dir(dir).join(name), id)
}

/// Whether a --turns agent hasn't been run for this message yet; it counts as run from now on.
pub fn first_run(name: &str, id: &str) -> bool {
    first_time(&ran_dir(), name, id)
}

fn first_time(dir: &std::path::Path, name: &str, id: &str) -> bool {
    let _held = hold(dir);
    let file = dir.join(name);
    if is_noted(&file, id) {
        return false;
    }
    let _ = note_id(&file, id);
    true
}

/// How a message is typed for `pingpong turns`: with its id at the end (an older `pingpong turns`,
/// still running from before an update, only passes it on), and read back.
pub fn with_id(text: &str, id: &str) -> String {
    if looks_like_id(id) { format!("{text} [id: {id}]") } else { text.to_string() }
}

pub fn split_id(typed: &str) -> (&str, Option<&str>) {
    typed
        .trim_end()
        .strip_suffix(']')
        .and_then(|t| t.rsplit_once(" [id: "))
        .filter(|(_, id)| looks_like_id(id))
        .map_or((typed, None), |(text, id)| (text, Some(id)))
}

/// Each agent's last "N new" note: how many messages were waiting, when it was typed, and how many
/// times (it's told once per batch, and again only while it sits idle without reading them).
static NUDGED: std::sync::Mutex<Option<std::collections::HashMap<String, Nudge>>> = std::sync::Mutex::new(None);

#[derive(Clone, Copy, Debug)]
pub(crate) struct Nudge {
    count: usize,
    at: std::time::Instant,
    tries: u32,
    /// The person was told that these sit unread after the last try (once).
    reported: bool,
}

/// An agent told TELL_TRIES times about the same messages, a minute after the last, that still hasn't
/// read them: how many wait (once per batch; the window says so in the chat). Else None.
pub fn unread_ignored(name: &str) -> Option<usize> {
    let mut nudged = NUDGED.lock().unwrap_or_else(|e| e.into_inner());
    let n = nudged.get_or_insert_with(Default::default).get_mut(name)?;
    if n.tries < TELL_TRIES || n.reported || n.at.elapsed() < RETELL_AFTER {
        return None;
    }
    n.reported = true;
    Some(n.count)
}

/// An agent still idle at an empty prompt this long after its "N new" note, with the same messages
/// unread, is told again (the note may not have been sent: Claude Code once kept it at the prompt).
pub const RETELL_AFTER: std::time::Duration = std::time::Duration::from_secs(60);
/// How many times in all an agent is told about the same messages.
pub const TELL_TRIES: u32 = 3;

/// What the agent is given: the line's text as it comes from the chat ("[chat: order from NAME] ...").
/// How an urgent order's text starts (pingpong order NAME --now, or the person's "!@NAME ..."): it's
/// typed into a working agent at once (see `pump`).
pub const URGENT: &str = "(now) ";

pub fn urgent_text(text: &str) -> String {
    format!("{URGENT}{}", text.trim())
}

pub fn is_urgent(line: &Line) -> bool {
    line.kind == Kind::Order && line.text.starts_with(URGENT)
}

pub fn as_typed(line: &Line) -> String {
    // (pingpong's own notes, and answers, are kept as they're to be typed)
    let typed = if line.kind == Kind::Done {
        done_delivered(line)
    } else if line.kind == Kind::Queue {
        match read_queue(&line.text) {
            Some(QueueLine::Ready { branch, commit, tests, .. }) => format!("[chat: ready to merge, from {}] {branch} at {commit} ({tests}). pingpong queue lists what waits; pingpong merged {branch} or pingpong sendback {branch} \"why\" when you've looked", line.from),
            Some(QueueLine::Merged { note, .. }) => format!("[chat: merged by {}] {note}", line.from),
            Some(QueueLine::Back { why, .. }) => format!("[chat: sent back by {}] {why}", line.from),
            None => line.text.clone(),
        }
    } else if line.kind == Kind::Blocked && line.from != "pingpong" {
        format!("[chat: blocked, {}] {}", line.from, read_blocked(&line.text).map(|(_, why)| why).unwrap_or_default())
    } else if line.kind == Kind::Blocked {
        read_blocked(&line.text).map(|(_, note)| note).unwrap_or_default()
    } else if line.from == "pingpong" || line.kind == Kind::Answer {
        line.text.clone()
    } else if is_urgent(line) {
        format!("[chat: urgent, from {}] {}", line.from, &line.text[URGENT.len()..])
    } else if line.human || line.kind != Kind::Order {
        format!("[chat: from {}] {}", line.from, line.text)
    } else {
        format!("[chat: order from {}] {}", line.from, line.text)
    };
    // a shared file is named by where it is on this machine (agents on Windows run in WSL: its form)
    with_paths(&typed, &files_dir(), cfg!(windows))
}

/// What whoever gave a task is told when it's closed: "[chat: done by NAME] SUMMARY" or
/// "[chat: failed by NAME] WHY". (Not an order: it doesn't put the one told on anything.)
pub fn done_delivered(line: &Line) -> String {
    if let Some(how) = taken_back(&line.text) {
        let (id, _, why) = read_done(&line.text).unwrap_or_default();
        let why = why.trim_start_matches(&format!("{how}: ")).to_string();
        let what = if how == "dropped" { "taken back" } else { "dismissed" };
        return format!("[chat: {how} by {}] task {id} is {what}: stop work on it, and don't close it{}", line.from, if why.is_empty() { String::new() } else { format!(" ({why})") });
    }
    match read_done(&line.text) {
        Some((_, true, summary)) => format!("[chat: done by {}] {summary}", line.from),
        Some((_, false, why)) => format!("[chat: failed by {}] {why}", line.from),
        None => format!("[chat: done by {}]", line.from),
    }
}

/// Puts a message in the agent's inbox (in `dir`), after what's there: once. One it was handed
/// before (replayed by another machine, or after a restart) isn't put there again.
pub fn inbox_add(dir: &std::path::Path, name: &str, line: &Line) -> std::io::Result<()> {
    let _held = hold_inbox(dir)?;
    if inbox_had(dir, name, &line.id) || read_inbox(dir, name)?.iter().any(|l| l.id == line.id) {
        return Ok(());
    }
    std::fs::create_dir_all(dir)?;
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(inbox_file(dir, name))?;
    writeln!(f, "{}", line.clone().redacted().write())?;
    // (it's there: a note that can't be written only means it isn't known again)
    let _ = note_id(&had_dir(dir).join(name), &line.id);
    Ok(())
}

/// The messages waiting in the agent's inbox, oldest first.
pub fn inbox_unread(dir: &std::path::Path, name: &str) -> Vec<Line> {
    let Ok(_held) = hold_inbox(dir) else { return Vec::new() };
    read_inbox(dir, name).unwrap_or_default()
}

// Caller holds the inbox lock. Keep unknown kinds and partial writes byte for
// byte before replacing the queue. A failed backup leaves the original intact.
fn read_inbox(dir: &std::path::Path, name: &str) -> std::io::Result<Vec<Line>> {
    let bytes = match std::fs::read(inbox_file(dir, name)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        other => other?,
    };
    let mut lines = Vec::new();
    let mut bad = Vec::new();
    for row in bytes.split_inclusive(|b| *b == b'\n') {
        match std::str::from_utf8(row).ok().and_then(|s| Line::read(s.trim_end_matches(['\r', '\n']))) {
            Some(line) => lines.push(line),
            None => bad.extend_from_slice(row),
        }
    }
    if !bad.is_empty() {
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(dir.join(format!(".{name}.unreadable")))?;
        file.write_all(&bad)?;
        if !bad.ends_with(b"\n") { file.write_all(b"\n")?; }
        file.sync_all()?;
        std::fs::write(dir.join(format!(".{name}.recovered")), [])?;
        inbox_write(dir, name, &lines)?;
    }
    Ok(lines)
}

fn inbox_write(dir: &std::path::Path, name: &str, lines: &[Line]) -> std::io::Result<()> {
    let file = inbox_file(dir, name);
    if lines.is_empty() {
        return match std::fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    // (written aside and moved over, so a crash halfway leaves the old file whole)
    let aside = dir.join(format!("{name}.new"));
    std::fs::write(&aside, pack(lines))?;
    std::fs::rename(aside, file)
}

/// Empties the agent's inbox and returns what was in it: they're read now.
pub fn inbox_take(dir: &std::path::Path, name: &str) -> std::io::Result<Vec<Line>> {
    let _held = hold_inbox(dir)?;
    let lines = read_inbox(dir, name)?;
    inbox_write(dir, name, &[])?;
    if let Ok(mut n) = NUDGED.lock() {
        n.get_or_insert_with(Default::default).remove(name);
    }
    Ok(lines)
}

/// A message that can wait until the agent is idle: pingpong's own notes (nudges, changed instructions),
/// reports back, and anything that says it needs no reply. The rest reaches a working agent at its next
/// step (`pingpong inbox --step`, run by its hook after each tool call).
pub fn waits_for_idle(l: &Line) -> bool {
    // (an agent's line that isn't a task, a report or an aside, is held as a plain Say: see `held_kind`)
    (l.from == "pingpong" && !l.text.starts_with("[board]") && !l.text.starts_with("[files]") && !l.text.starts_with("[step]")) || matches!(l.kind, Kind::Done | Kind::Queue) || (l.kind == Kind::Say && !l.human && l.from != "pingpong") || says_no_reply(&l.text)
}

/// How an agent's line is kept in an inbox: an order that isn't a task (see `tasks`: a report to the
/// giver or the lead, an aside, an order to a program) is kept as a plain Say, so it's shown as
/// "[chat: from X]" and waits until the agent is idle; the rest as it is.
pub fn held_kind(lines: &[Line], line: &Line) -> Kind {
    if line.kind == Kind::Order && !line.human && !is_task(lines, &line.id) { Kind::Say } else { line.kind }
}

/// Takes out of the agent's inbox what should reach it mid-job, leaving the rest for when it's idle.
pub fn inbox_take_step(dir: &std::path::Path, name: &str) -> std::io::Result<Vec<Line>> {
    let _held = hold_inbox(dir)?;
    let (later, now): (Vec<Line>, Vec<Line>) = read_inbox(dir, name)?.into_iter().partition(waits_for_idle);
    if !now.is_empty() {
        inbox_write(dir, name, &later)?;
    }
    Ok(now)
}

fn watch_file(dir: &std::path::Path, name: &str) -> PathBuf {
    dir.with_file_name("watch").join(name)
}

/// The board threads (ids) the agent has asked to hear about.
pub fn watching(dir: &std::path::Path, name: &str) -> Vec<String> {
    std::fs::read_to_string(watch_file(dir, name)).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.is_empty()).collect()
}

/// Starts or stops the agent's watch on a thread.
pub fn watch(dir: &std::path::Path, name: &str, thread: &str, on: bool) -> std::io::Result<()> {
    let mut ids = watching(dir, name);
    ids.retain(|i| i != thread);
    if on {
        ids.push(thread.to_string());
    }
    let file = watch_file(dir, name);
    std::fs::create_dir_all(file.parent().unwrap_or(dir))?;
    std::fs::write(file, ids.join("\n"))
}

/// The messages as `pingpong inbox` prints them: each with its id and time, then its text in full.
pub fn inbox_shown(lines: &[Line]) -> String {
    use chrono::{Local, TimeZone};
    if lines.is_empty() {
        return "No new messages.\n".to_string();
    }
    let mut out = format!("{} new message{}:\n", lines.len(), if lines.len() == 1 { "" } else { "s" });
    for l in lines {
        let at = Local.timestamp_opt(l.time as i64, 0).single().map(|t| t.format("%H:%M").to_string()).unwrap_or_default();
        out += &format!("\n--- {at}  ({})\n{}\n", l.id, as_typed(l));
    }
    out
}

/// A rule above or below Claude Code's prompt: a run of "─" (10 or more), which may carry a label
/// (a session renamed with /rename shows its name in the top one: "──── scout ─").
pub fn is_rule(line: &str) -> bool {
    let t = line.trim().trim_matches(|c| c == '╭' || c == '╮' || c == '╰' || c == '╯');
    let lead = t.chars().take_while(|&c| c == '─').count();
    lead >= 10 && t.chars().filter(|&c| c == '─').count() >= 10 && (lead == t.chars().count() || t.ends_with('─'))
}

/// What's in a pane looks like Claude Code waiting for something to be typed into its prompt: the
/// prompt line between its two rules, nothing running (no "esc to interrupt"), and no dialog asking
/// for a choice or a confirmation (there, typed text and Enter would answer it).
pub fn ready_prompt(screen: &str) -> bool {
    prompt_open(screen, false)
}

/// Whether the prompt is there to type into: idle, or (`working`) busy on a step ("esc to interrupt":
/// Claude Code reads what's typed at its next step); never with a dialog or a question below it.
pub fn prompt_open(screen: &str, working: bool) -> bool {
    let lines: Vec<&str> = screen.lines().map(str::trim_end).filter(|l| !l.trim().is_empty()).collect();
    let tail = &lines[lines.len().saturating_sub(12)..];
    const NOT_READY: [&str; 12] = [
        "esc to interrupt",
        "Enter to confirm",
        "Enter to select",
        "Esc to cancel",
        "Esc to exit",
        "to navigate",
        "Do you want",
        "Would you like",
        "trust this folder",
        "Press Enter",
        "(y/n)",
        "[Y/n]",
    ];
    let rule = |l: &str| is_rule(l);
    // the prompt: "❯" (or "> ", or "│ > " in older boxes) on a line of its own between two rules;
    // a numbered choice ("❯ 1. Yes") is a dialog's
    let prompt = |l: &str| {
        let t = l.trim_start().trim_start_matches('│').trim_start();
        let rest = t.strip_prefix('❯').or_else(|| t.strip_prefix('>'));
        // (Claude Code puts a no-break space after its ❯)
        rest.is_some_and(|r| r.is_empty() || r.starts_with(char::is_whitespace) && !r.trim_start().starts_with(|c: char| c.is_ascii_digit()))
    };
    // (only what's from the prompt's box down can make it not ready: above it is the agent's own
    // writing, which says "Would you like" and "Do you want" often enough)
    let Some(at) = (0..tail.len()).rev().find(|&i| prompt(tail[i]) && i > 0 && rule(tail[i - 1]) && tail.get(i + 1).is_some_and(|n| rule(n))) else { return false };
    let below = tail[at - 1..].join("\n");
    !NOT_READY.iter().filter(|w| !(working && **w == "esc to interrupt")).any(|w| below.contains(w))
}

/// Whether the program in an agent's pane (tmux's `pane_current_command`) is Claude Code, whose
/// prompt is waited for: `claude` or `node` (an npm install), or a bare version number (the native
/// installer runs a binary named after its version). Anything else (a `cat` writing to a file, a
/// script reading lines) has no prompt to wait for: every message is typed in full at once, as
/// before the inbox. None (the pane's program couldn't be asked) counts as Claude Code: waiting is
/// the safe way to be wrong.
pub fn is_claude_code(command: Option<&str>) -> bool {
    let Some(c) = command.map(str::trim) else { return true };
    let c = c.rsplit('/').next().unwrap_or(c);
    c.is_empty() || c == "claude" || c == "node" || (c.starts_with(|ch: char| ch.is_ascii_digit()) && c.chars().all(|ch| ch.is_ascii_digit() || ch == '.'))
}

/// How long the screen of an agent that isn't Claude Code has to stay the same before it counts as
/// waiting for input.
pub const QUIET: std::time::Duration = std::time::Duration::from_secs(2);

static SCREENS: std::sync::Mutex<Option<std::collections::HashMap<String, (u64, std::time::Instant)>>> = std::sync::Mutex::new(None);

/// Whether the agent's screen has looked like this for `QUIET` at least (noting what it shows now).
pub fn quiet(name: &str, screen: &str) -> bool {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    screen.hash(&mut h);
    let mut all = SCREENS.lock().unwrap_or_else(|e| e.into_inner());
    let all = all.get_or_insert_with(Default::default);
    let (still, seen) = settled(all.get(name).copied(), h.finish(), std::time::Instant::now());
    all.insert(name.to_string(), seen);
    still
}

/// Forgets what the agent's screen showed: it's not quiet until it has been still again.
pub(crate) fn forget_screen(name: &str) {
    if let Some(all) = SCREENS.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        all.remove(name);
    }
}

/// `quiet`'s rule: the same screen as before, first seen at least `QUIET` ago. Returns that, and
/// what to remember (when a changed screen was first seen).
pub fn settled(before: Option<(u64, std::time::Instant)>, now_hash: u64, now: std::time::Instant) -> (bool, (u64, std::time::Instant)) {
    match before {
        Some((h, since)) if h == now_hash => (now.duration_since(since) >= QUIET, (h, since)),
        _ => (false, (now_hash, now)),
    }
}

/// The program running in the agent's pane.
pub fn pane_command(name: &str) -> Option<String> {
    let mut c = tmux();
    c.args(["display-message", "-p", "-t", &format!("{}{name}", prefix()), "#{pane_current_command}"]);
    question(c).ok().map(|s| s.trim().to_string())
}

/// What the agent's terminal shows.
pub fn pane(name: &str) -> Result<String, String> {
    let mut c = tmux();
    c.args(["capture-pane", "-p", "-t", &format!("{}{name}", prefix())]);
    question(c)
}

/// The pane as `pane` gives it, with its colours and styles kept (capture-pane -e): what tells
/// Claude Code's dim prompt suggestion from text typed at the prompt.
pub fn pane_styled(name: &str) -> Result<String, String> {
    let mut c = tmux();
    c.args(["capture-pane", "-p", "-e", "-t", &format!("{}{name}", prefix())]);
    question(c)
}

/// A terminal's text without its escape sequences (colours, styles, titles).
pub fn strip_codes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\x1b' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters, then a final letter
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\x07' || (c == '\x1b' && chars.peek() == Some(&'\\')) {
                        if c == '\x1b' {
                            chars.next();
                        }
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// What's typed at Claude Code's prompt, from a pane captured with its styles (`pane_styled`): the
/// prompt line's text after "❯", leaving out what's dim (Claude Code's suggestion, which isn't typed:
/// it goes at the first key, and it often repeats the last line typed there). Empty: nothing typed.
/// None: no prompt line between its rules.
pub fn prompt_input(styled: &str) -> Option<String> {
    let lines: Vec<(&str, String)> = styled.lines().map(|l| (l, strip_codes(l))).filter(|(_, t)| !t.trim().is_empty()).collect();
    let rule = |t: &str| is_rule(t);
    let at = (1..lines.len()).rev().find(|&i| {
        let t = lines[i].1.trim_start().trim_start_matches('│').trim_start();
        (t.starts_with('❯') || t.starts_with('>')) && rule(&lines[i - 1].1) && lines.get(i + 1).is_some_and(|n| rule(&n.1))
    })?;
    // the line's characters, those in a dim stretch (SGR 2, until 0 or 22) left out; the cursor stands on a
    // suggestion's first letter (inverse, SGR 7), which goes with the dim ones after it
    let raw = lines[at].0;
    let (mut typed, mut dim, mut seen_prompt) = (String::new(), false, false);
    let (mut inverse, mut under_cursor) = (false, false);
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' && chars.peek() == Some(&'[') {
            chars.next();
            let mut params = String::new();
            let mut last = ' ';
            for c in chars.by_ref() {
                if ('@'..='~').contains(&c) {
                    last = c;
                    break;
                }
                params.push(c);
            }
            if last == 'm' {
                for p in params.split(';') {
                    match p {
                        "" | "0" => (dim, inverse) = (false, false),
                        "22" => dim = false,
                        "7" => inverse = true,
                        "27" => inverse = false,
                        "2" => {
                            dim = true;
                            if std::mem::take(&mut under_cursor) {
                                typed.pop();
                            }
                        }
                        _ => {}
                    }
                }
            }
            continue;
        }
        if !seen_prompt {
            seen_prompt = c == '❯' || c == '>';
            continue;
        }
        if !dim {
            typed.push(c);
            under_cursor = inverse;
        }
    }
    Some(typed.trim_matches(|c: char| c.is_whitespace() || c == '│').to_string())
}

/// Types the text and Enter, then looks again: when the text is still sitting at the prompt (the
/// Enter didn't take), Enter once more.
fn deliver_checked(name: &str, text: &str) -> Result<(), String> {
    deliver(name, text)?;
    std::thread::sleep(std::time::Duration::from_millis(800));
    let one_line = text.replace(['\r', '\n'], " ");
    // (only while the prompt is still idle: once Claude Code has taken the line it's working, and an
    // Enter then would send it a second time; robin saw a notice twice, the second for nothing)
    let styled = pane_styled(name).unwrap_or_default();
    // (an urgent line typed while it works: the same, its Enter checked while the prompt stays open)
    if prompt_open(&strip_codes(&styled), true) && prompt_input(&styled).is_some_and(|typed| !typed.is_empty() && one_line.starts_with(typed.trim_end_matches('…'))) {
        let mut c = tmux();
        c.args(["send-keys", "-t", &format!("{}{name}", prefix()), "Enter"]);
        run(c)?;
    }
    Ok(())
}

/// The note typed in place of the messages.
pub fn nudge_text(n: usize) -> String {
    format!("[chat] {n} new: run pingpong inbox")
}

/// What `pump` did.
#[derive(Debug, PartialEq)]
pub enum Pumped {
    /// The inbox is empty.
    Nothing,
    /// The prompt isn't ready (or the agent's terminal can't be read): nothing typed, tried again later.
    Waiting,
    /// The one short message was typed in full (and is out of the inbox); or, for a pane that isn't
    /// Claude Code, every message.
    Typed,
    /// The note was typed: this many wait.
    Nudged(usize),
    /// The note was typed already for what waits.
    Told,
}

/// Looks at the agent's inbox and prompt, and when the prompt is ready, types what's due: a lone
/// short message in full, otherwise the note (once for each batch). Called when a message arrives,
/// and every few seconds by the window's watcher.
/// One delivery at a time, so a message is never typed twice; the inbox's own lock is held only
/// while it's read or written, so the window (which fills inboxes) never waits on the typing.
static PUMPING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Takes one message out of the agent's inbox (by its id), before it's typed.
pub(crate) fn inbox_take_one(dir: &std::path::Path, name: &str, id: &str) -> std::io::Result<Line> {
    let _held = hold_inbox(dir)?;
    let mut lines = read_inbox(dir, name)?;
    let i = lines.iter().position(|l| l.id == id).ok_or_else(|| std::io::Error::new(std::io::ErrorKind::NotFound, "message already taken"))?;
    let line = lines.remove(i);
    inbox_write(dir, name, &lines)?;
    Ok(line)
}

/// Takes the waiting messages whose id starts so out of the agent's inbox.
pub(crate) fn inbox_drop(dir: &std::path::Path, name: &str, id: &str) -> std::io::Result<()> {
    let _held = hold_inbox(dir)?;
    let all = read_inbox(dir, name)?;
    let rest: Vec<Line> = all.iter().filter(|l| !l.id.starts_with(id)).cloned().collect();
    if rest.len() == all.len() { Ok(()) } else { inbox_write(dir, name, &rest) }
}

/// Puts a message back at the front of the agent's inbox (typing it didn't work).
pub(crate) fn inbox_put_back(dir: &std::path::Path, name: &str, line: &Line) -> std::io::Result<()> {
    let _held = hold_inbox(dir)?;
    let mut all = vec![line.clone()];
    all.extend(read_inbox(dir, name)?.into_iter().filter(|l| l.id != line.id));
    inbox_write(dir, name, &all)
}

fn nudged(name: &str) -> Option<Nudge> {
    NUDGED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).get(name).copied()
}

pub(crate) fn set_nudged(name: &str, nudge: Option<Nudge>) {
    let mut nudged = NUDGED.lock().unwrap_or_else(|e| e.into_inner());
    let told = nudged.get_or_insert_with(Default::default);
    match nudge {
        Some(n) => told.insert(name.to_string(), n),
        None => told.remove(name),
    };
}

pub fn pump(dir: &std::path::Path, name: &str) -> Pumped {
    let _one = PUMPING.lock();
    let unread = {
        let Ok(_held) = hold_inbox(dir) else { return Pumped::Waiting };
        let Ok(lines) = read_inbox(dir, name) else { return Pumped::Waiting };
        lines
    };
    if unread.is_empty() {
        set_nudged(name, None);
        return Pumped::Nothing;
    }
    crate::adapter::of(name).deliver(dir, name, &unread)
}

/// Claude Code's way of being handed what waits (see `pump`), at its prompt.
pub(crate) fn deliver_at_prompt(dir: &std::path::Path, name: &str, unread: &[Line]) -> Pumped {
    // an urgent order goes in at once, while the agent works too (Claude Code reads it at its next
    // step); never over a dialog or a question, where it waits like the rest
    if let Some(u) = unread.iter().find(|l| is_urgent(l)) {
        if pane_styled(name).is_ok_and(|s| prompt_open(&strip_codes(&s), true)) {
            let Ok(claimed) = inbox_take_one(dir, name, &u.id) else { return Pumped::Waiting };
            let u = &claimed;
            if deliver_checked(name, &as_typed(u).replace(['\r', '\n'], " ")).is_ok() {
                return Pumped::Typed;
            }
            if let Err(e) = inbox_put_back(dir, name, u) { eprintln!("could not restore {name}’s message: {e}"); }
            return Pumped::Waiting;
        }
    }
    let last = nudged(name);
    let before = last.map(|n| n.count).unwrap_or(0);
    // told about these already: again only when it still sits idle at an empty prompt a minute on
    // (a suggestion aside), a few times at most
    if let Some(n) = last.filter(|n| n.count == unread.len()) {
        if n.tries >= TELL_TRIES || n.at.elapsed() < RETELL_AFTER {
            return Pumped::Told;
        }
        let Ok(styled) = pane_styled(name) else { return Pumped::Told };
        if !ready_prompt(&strip_codes(&styled)) || prompt_input(&styled).is_none_or(|typed| !typed.is_empty()) {
            return Pumped::Told;
        }
        // (recorded before the typing, which takes most of a second: an agent that reads its inbox
        // meanwhile clears it, and it must stay cleared; put back as it was if the typing fails)
        set_nudged(name, Some(Nudge { count: n.count, at: std::time::Instant::now(), tries: n.tries + 1, reported: false }));
        if deliver_checked(name, &nudge_text(unread.len())).is_ok() {
            return Pumped::Nudged(unread.len());
        }
        set_nudged(name, Some(n));
        return Pumped::Told;
    }
    if !pane_styled(name).is_ok_and(|s| ready_prompt(&strip_codes(&s))) {
        return Pumped::Waiting;
    }
    let one = &unread[0];
    if unread.len() == 1 && before == 0 && as_typed(one).chars().count() <= TYPED_IN_FULL {
        let Ok(claimed) = inbox_take_one(dir, name, &one.id) else { return Pumped::Waiting };
        let one = &claimed;
        if deliver_checked(name, &as_typed(one)).is_ok() {
            return Pumped::Typed;
        }
        if let Err(e) = inbox_put_back(dir, name, one) { eprintln!("could not restore {name}’s message: {e}"); }
        return Pumped::Waiting;
    }
    // (recorded before typing, for the same reason as above)
    set_nudged(name, Some(Nudge { count: unread.len(), at: std::time::Instant::now(), tries: 1, reported: false }));
    if deliver_checked(name, &nudge_text(unread.len())).is_ok() {
        return Pumped::Nudged(unread.len());
    }
    set_nudged(name, last);
    Pumped::Waiting
}

/// Esc in the agent's session.
pub(crate) fn press_esc(name: &str) -> Result<(), String> {
    press(name, &["Escape"])
}

/// Ends the agent's session, and what runs in it.
pub(crate) fn end_session(name: &str) -> Result<(), String> {
    let mut c = tmux();
    c.args(["kill-session", "-t", &format!("{}{name}", prefix())]);
    run(c).map(|_| ())
}

/// Gives an agent a new name: its session's, which is where the name lives (the `pingpong` command
/// run inside it signs with the session's name), and a line in its prompt so that it knows.
pub fn rename(old: &str, new: &str) -> Result<Vec<String>, String> {
    if !good_name(old) || !good_name(new) || old == new {
        return Err("choose a different valid agent name".into());
    }
    let dir = inbox_dir();
    let agent = remembered().into_iter().find(|a| a.name == old);
    let adapter = agent.as_ref().map_or_else(|| crate::adapter::of(old), |a| crate::adapter::started_by(&a.command));
    if agent.as_ref().is_some_and(|a| a.command.contains(" ask ")) && adapter.kind() == "turns" && adapter.state(old) != crate::adapter::State::Idle {
        return Err(format!("{old} is busy. Rename it when it finishes."));
    }
    let held = hold_inbox(&dir).map_err(|e| e.to_string())?;
    let mut moves = vec![
        (inbox_file(&dir, old), inbox_file(&dir, new)),
        (notes_file(&notes_dir(), old), notes_file(&notes_dir(), new)),
        (crate::turns::pending_path(old), crate::turns::pending_path(new)),
    ];
    // The bundled helpers keep their own state under XDG_CONFIG_HOME. Match
    // pingpong-codex's thread_file exactly, including the physical directory.
    if let Some(a) = &agent {
        let root = std::env::var_os("XDG_CONFIG_HOME").filter(|p| !p.is_empty()).map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".config")).join("pingpong");
        if a.command.ends_with(&format!("pingpong-api ask {old}")) {
            moves.push((root.join("api").join(old), root.join("api").join(new)));
        }
        if a.command.ends_with(&format!("pingpong-codex ask {old}")) {
            let cwd = std::fs::canonicalize(&a.dir).map_err(|e| e.to_string())?;
            let codex = root.join("codex");
            let thread = |name: &str| {
                let mut h = ring::digest::Context::new(&ring::digest::SHA256);
                h.update(name.as_bytes());
                h.update(&[0]);
                h.update(cwd.as_os_str().as_encoded_bytes());
                codex.join(h.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect::<String>())
            };
            moves.push((thread(old), thread(new)));
            moves.push((codex.join(format!("{old}.model")), codex.join(format!("{new}.model"))));
        }
    }
    let exists = |path: &PathBuf| match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(format!("{}: {e}", path.display())),
    };
    for (_, dst) in &moves {
        if exists(dst)? { return Err(format!("{new} already owns {}", dst.display())); }
    }
    let mut moved = Vec::new();
    let result = (|| {
        for (src, dst) in &moves {
            if exists(src)? {
                std::fs::rename(src, dst).map_err(|e| format!("{}: {e}", src.display()))?;
                moved.push((src, dst));
            }
        }
        let mut c = tmux();
        c.args(["rename-session", "-t", &format!("{}{old}", prefix()), &format!("{}{new}", prefix())]);
        run(c).map(|_| ())
    })();
    if let Err(mut why) = result {
        for (src, dst) in moved.into_iter().rev() {
            if let Err(e) = std::fs::rename(dst, src) { why.push_str(&format!("; couldn't restore {}: {e}", src.display())); }
        }
        return Err(why);
    }
    drop(held);
    let mut warnings = Vec::new();
    remember_rename(old, new);
    if agent.is_some() && !remembered().iter().any(|a| a.name == new) {
        warnings.push(format!("Couldn't save the new name {new} for restart."));
    }
    // Union the delivery records with any earlier ones under this name.
    for d in [had_dir(&dir), ran_dir()] {
        let merge = || -> std::io::Result<()> {
            let _held = hold(&d).ok_or_else(|| std::io::Error::other("lock unavailable"))?;
            let ids = match std::fs::read(d.join(old)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
                other => other?,
            };
            std::fs::OpenOptions::new().create(true).append(true).open(d.join(new))?.write_all(&ids)?;
            std::fs::remove_file(d.join(old))
        };
        if let Err(e) = merge() { warnings.push(format!("Couldn't move delivery records in {}: {e}", d.display())); }
    }
    let text = format!("[chat: from pingpong] The user has renamed you: your name in pingpong's chat is now \"{new}\" (it was \"{old}\"). Messages for you are addressed @{new}, and the pingpong command signs what you say as {new} by itself. Nothing else has changed. Do not announce it, and never start what you say with your name: the chat already shows who is speaking. No reply is needed.");
    let l = Line { id: format!("rename-{}", now()), time: now(), from: "pingpong".into(), human: false, kind: Kind::Say, to: new.into(), text };
    if let Err(e) = inbox_add(&dir, new, &l) { warnings.push(format!("Could not notify {new}: {e}")); }
    // (Claude Code's own name for the session, which is what the Claude app lists, follows too:
    // without this a renamed agent keeps its first name there, and two can share one)
    if adapter.kind() == "claude-code" {
        let own = Line { id: format!("rename-own-{}", now()), time: now(), from: "pingpong".into(), human: false, kind: Kind::Say, to: new.into(), text: format!("/rename {new}") };
        if let Err(e) = inbox_add(&dir, new, &own) { warnings.push(format!("Could not send /rename to {new}: {e}")); }
    }
    Ok(warnings)
}

/// The name of the agent this program was started by, when it runs inside an agent's tmux session
/// (the session's name is the agent's, and follows a rename).
pub fn own_name() -> Option<String> {
    std::env::var_os("TMUX")?;
    let mut c = Command::new("tmux");
    c.args(["display-message", "-p", "#S"]);
    run(c).ok()?.trim().strip_prefix(prefix()).map(str::to_string)
}

// ---- the agents' standing instructions: in src/instructions.rs ----

pub use crate::instructions::{instruction_changes, INSTRUCTIONS_VERSION};

fn told_path() -> PathBuf {
    crate::config::path().with_file_name("instructions-told")
}

/// Which version of the instructions each agent was last given ("NAME\tVERSION" lines). An agent
/// not in it was started before versions were kept: version 1.
pub fn parse_told(text: &str) -> std::collections::BTreeMap<String, u32> {
    text.lines().filter_map(|l| {
        let (name, v) = l.split_once('\t')?;
        Some((name.trim().to_string(), v.trim().parse().ok()?))
    }).filter(|(n, _)| good_name(n)).collect()
}

pub fn told_version(name: &str) -> u32 {
    parse_told(&std::fs::read_to_string(told_path()).unwrap_or_default()).get(name).copied().unwrap_or(1)
}

/// Notes that the agent has been given the current instructions (or `None`: forgets it).
pub fn set_told(name: &str, version: Option<u32>) {
    if cfg!(test) {
        return;
    }
    let mut all = parse_told(&std::fs::read_to_string(told_path()).unwrap_or_default());
    match version {
        Some(v) => all.insert(name.to_string(), v),
        None => all.remove(name),
    };
    if let Some(dir) = told_path().parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(told_path(), all.iter().map(|(n, v)| format!("{n}\t{v}\n")).collect::<String>());
}

/// When the agent was told an older version: what changed goes into its inbox (once: it's then on
/// the current one). True when there was something to tell.
pub fn tell_changes(dir: &std::path::Path, name: &str) -> bool {
    // (only the one real window on this settings folder tells: never a staging window, one with
    // settings of its own beside the real one, or a second window on the same folder)
    // (nor a unit test's window, whatever folder it ends up reading: one told the real agents once)
    if cfg!(test) || !may_act_for_agents(crate::config::staging(), chat_isolated().is_some(), duplicate_window()) {
        return false;
    }
    let told = told_version(name);
    if told >= INSTRUCTIONS_VERSION {
        return false;
    }
    let text = instruction_changes(told);
    let l = Line { id: format!("instructions-{INSTRUCTIONS_VERSION}-{}", now()), time: now(), from: "pingpong".into(), human: false, kind: Kind::Say, to: name.into(), text };
    if inbox_add(dir, name, &l).is_err() {
        return false;
    }
    set_told(name, Some(INSTRUCTIONS_VERSION));
    true
}

/// Starts an agent: `claude` in a new tmux session, in the folder given.
pub fn start(name: &str, dir: &str) -> Result<(), String> {
    start_as(name, dir, None, None, None, None, Default::default())
}

/// Starts the remembered agents that aren't running (the machine was restarted): those that couldn't be, and why.
pub fn bring_back() -> Vec<(String, String)> {
    let running = agents();
    let gone = remembered().into_iter().filter(|a| !running.contains(&a.name));
    gone.filter_map(|a| start(&a.name, &a.dir).err().map(|why| (a.name.clone(), format!("{} wasn't brought back after the restart: {why}", a.name)))).collect()
}

/// `start`, with the permission checks bypassed or asked as `asked` says ("bypass" or "ask"; None:
/// as PINGPONG_AGENT_PERMISSIONS or the setting says), running `command` in place of Claude Code
/// (None: what this agent ran before, else what the setting says). `keep`: the environment variables
/// it's given though their names say secret (`--keep-env`; None: as before; see redact::DROPPED).
/// `sandbox`: the one it runs in (see sandbox::Profile; None: as before).
pub fn start_as(name: &str, dir: &str, asked: Option<&str>, command: Option<&str>, keep: Option<&str>, sandbox: Option<&str>, caps: crate::limits::Limits) -> Result<(), String> {
    if crate::config::staging() {
        return Err("a staging window starts no agents (stand-ins for a test: tmux sessions named pps-NAME)".into());
    }
    if let Some(why) = chat_isolated() {
        return Err(format!("this window starts no agents: {why}"));
    }
    if duplicate_window() {
        return Err("this window starts no agents: another pingpong window was already open on the same settings folder when it started".into());
    }
    if !good_name(name) {
        return Err("an agent's name is lowercase letters, digits, - and _ (24 at most), and not \"all\"".into());
    }
    if agents().iter().any(|a| a == name) {
        return Err(format!("{name} is running already (pingpong agent attach {name} shows it)"));
    }
    let settings = crate::config::Config::load().settings;
    let env = std::env::var(PERMISSIONS_ENV).ok();
    let before = remembered().into_iter().find(|a| a.name == name);
    let own = own_command(command, before.as_ref().map(|a| a.command.as_str()));
    let launch = Launch::from(if own.is_empty() { &settings.agent_command } else { &own }, &settings.agent_permissions, asked.or(env.as_deref()))?;
    if let Some(why) = missing(&launch) {
        return Err(why);
    }
    let dir = &folder(dir)?;
    let keep = crate::redact::keep_names(keep.or(before.as_ref().map(|a| a.extra("keep-env"))).unwrap_or(""))?;
    let scrub = crate::redact::scrub_script(&launch.keeps(&keep));
    let mut agent = Remembered { name: name.into(), dir: dir.into(), session: String::new(), command: own, extra: before.as_ref().map(|a| a.extra.clone()).unwrap_or_default() };
    agent.set_extra("keep-env", &keep);
    if before.as_ref().is_some_and(|b| b.command != agent.command) {
        agent.set_extra("model", ""); // (another program's)
    }
    if let Some(s) = sandbox {
        agent.set_extra("sandbox", if s == "none" { "" } else { s });
    }
    // (its own caps: what's said now, over what was said before; the settings' where neither says)
    let caps = caps.over(crate::limits::Limits::parse(agent.extra("caps")));
    agent.set_extra("caps", &caps.spec());
    let limits = caps.over(crate::limits::Limits::from_settings(&settings));
    let wrap = match crate::sandbox::Profile::read(agent.extra("sandbox"))? {
        // (what it isn't given is taken out before the sandbox: bwrap's own process can be read in there)
        Some(profile) => ["sh", "-c", &crate::limits::wrap(name, &limits, &format!("{scrub}exec \"$@\"")), "sh"].map(String::from).into_iter().chain(crate::sandbox::wrapped(name, dir, profile, &launch.program())?).collect(),
        None => Vec::new(),
    };
    let mut c = tmux();
    c.args(["new-session", "-d", "-s", &format!("{}{name}", prefix()), "-x", "200", "-y", "50", "-e", &format!("PINGPONG_AGENT={name}")]);
    if !dir.is_empty() {
        c.args(["-c", dir]);
    }
    // (in WSL, programs are often only on a login shell's PATH; with no folder given, the Linux home)
    let go = if cfg!(windows) && dir.is_empty() { "cd; " } else { "" };
    c.args(["-e", &format!("{}={}", crate::limits::ENV, limits.spec())]);
    // (it prints which process and pane it made: asked later, one that ended at once is gone)
    c.args(["-P", "-F", crate::limits::MADE]);
    let shell = |c: &mut Command, script: &str| {
        c.args(&wrap);
        // (in a sandbox the caps go round the sandbox: see `wrap` above)
        let script = &if wrap.is_empty() { crate::limits::wrap(name, &limits, script) } else { script.to_string() };
        if cfg!(windows) {
            c.args(["bash", "-lc", &format!("{go}{scrub}{script}")]);
        } else {
            c.args(["sh", "-c", &format!("{scrub}{script}")]);
        }
    };
    let kept = before.map(|a| a.session).filter(|s| is_uuid(s)).unwrap_or_default();
    let model = agent.extra("model").to_string();
    let start = Start { name, launch: &launch, session: &kept, model: &model };
    let begin = launch.adapter().begin(&start);
    shell(&mut c, &begin.script);
    c.args(&begin.args);
    let made = run(c)?;
    crate::limits::start_watch(name, &limits, &made);
    remember(Remembered { session: begin.session.clone(), ..agent });
    launch.adapter().begun(&start, &begin);
    Ok(())
}

/// Says yes to Claude Code's question whether the folder is trusted, when it comes up.
pub(crate) fn answer_trust(name: &str) {
    // Claude Code first asks whether the folder is trusted, with "No, exit" marked: the first chat
    // message typed at that would end the agent. An agent is the user's own, in their own folder,
    // so the answer is yes (looked for every few seconds for a minute, since it comes up when it comes up; tmux does the waiting).
    let target = format!("{}{name}", prefix());
    let mut c = tmux();
    c.args(["run-shell", "-b", &format!("for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do sleep 3; s=$(tmux capture-pane -p -t {target}); echo \"$s\" | grep -q 'trust.*folder' || continue; if echo \"$s\" | grep -Eq '❯ *(1\\. *)?Yes'; then tmux send-keys -t {target} Enter; else tmux send-keys -t {target} Down Enter; fi; break; done")]);
    let _ = run(c);
}

/// Claude Code's flag for running with its permission checks bypassed.
pub const BYPASS_FLAG: &str = "--dangerously-skip-permissions";

/// Set (to "bypass" or "ask") in `pingpong agent start`'s environment by a window that asked its
/// person (Deploy agent on another machine): that choice, in place of this machine's setting.
pub const PERMISSIONS_ENV: &str = "PINGPONG_AGENT_PERMISSIONS";

/// The program this agent runs when it isn't the setting's: the one asked for now (`--run`), else
/// the one it ran before (so a restart brings back the same program). Empty: as the setting says.
pub fn own_command(asked: Option<&str>, before: Option<&str>) -> String {
    asked.or(before).unwrap_or("").trim().replace(['\t', '\r', '\n'], " ")
}

/// What an agent runs.
#[derive(Debug, PartialEq)]
pub enum Launch {
    /// Claude Code, with its permission checks bypassed or not.
    Claude { bypass: bool },
    /// Another program: a shell command.
    Other(String),
}

/// What's said when nobody has chosen how agents treat permission checks.
pub const UNCHOSEN: &str = "nobody has chosen yet how agents treat Claude Code's permission checks. Bypassed: an agent edits files and runs commands on an order without asking anyone (how pingpong's agents are meant to work, and only for your own machines and folders). Asked: it stops at each one, in its own terminal, until someone answers there. Choose in Settings > Chat and agents, or answer Deploy agent's question, or start it with pingpong agent start NAME [DIR] --bypass (or --ask)";

impl Launch {
    /// From the settings (`command`: another program, or empty; `permissions`: "bypass", "ask" or
    /// not chosen) and a choice passed in from elsewhere (`asked`, which wins).
    pub fn from(command: &str, permissions: &str, asked: Option<&str>) -> Result<Launch, String> {
        if !command.trim().is_empty() {
            return Ok(Launch::Other(command.trim().to_string()));
        }
        match asked.filter(|a| !a.trim().is_empty()).unwrap_or(permissions).trim() {
            "bypass" => Ok(Launch::Claude { bypass: true }),
            "ask" => Ok(Launch::Claude { bypass: false }),
            _ => Err(UNCHOSEN.to_string()),
        }
    }

    /// The kind of agent it starts.
    pub fn adapter(&self) -> &'static dyn Adapter {
        crate::adapter::started_by(self.program_line())
    }

    /// The command, as given; empty: Claude Code.
    pub fn program_line(&self) -> &str {
        match self {
            Launch::Claude { .. } => "",
            Launch::Other(c) => c,
        }
    }

    pub fn bypass(&self) -> bool {
        matches!(self, Launch::Claude { bypass: true })
    }

    /// The variables it's given though their names say secret: those `--keep-env` named, and its
    /// kind's own (Claude Code's sign-in).
    pub fn keeps(&self, named: &str) -> String {
        [self.adapter().own_secrets(), named].into_iter().filter(|n| !n.is_empty()).collect::<Vec<_>>().join(",")
    }

    /// The program it needs: `claude`, or the command's first word.
    pub fn program(&self) -> String {
        match self {
            Launch::Claude { .. } => "claude".into(),
            Launch::Other(c) => c.split_whitespace().find(|w| !w.contains('=')).unwrap_or("").trim_matches(|c| c == '"' || c == '\'').to_string(),
        }
    }
}

/// Prints the folder $0 in full, or fails when it isn't there (`~`: a Windows console hands it over as it is).
const FOLDER: &str = r#"d=$0; case "$d" in "~"|"~/"*) d=$HOME${d#"~"};; esac; CDPATH= cd -- "$d" 2>/dev/null && pwd"#;

/// An agent's folder in full, asked where the agent will run. One that isn't there is refused: tmux
/// would start the agent in the home folder without a word. Empty (no folder given) stays empty.
fn folder(dir: &str) -> Result<String, String> {
    if dir.is_empty() {
        return Ok(String::new());
    }
    let mut c = if cfg!(windows) { wsl() } else { Command::new("sh") };
    if cfg!(windows) {
        c.args(["--exec", "sh"]);
    }
    let out = c.args(["-c", FOLDER, dir]).stdin(std::process::Stdio::null()).output().map_err(|e| format!("the folder {dir} can't be looked at: {e}"))?;
    if out.status.success() {
        return Ok(String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string());
    }
    let place = if cfg!(windows) { " in WSL, where agents run (C:\\work is /mnt/c/work there)" } else { "" };
    Err(format!("the folder {dir} isn't there{place}, or it can't be opened: nothing was started"))
}

/// What's missing on this machine for an agent to start (WSL on Windows, tmux, the agent's program,
/// pingpong itself where the agent runs), each with how to get it; None when nothing is.
pub fn missing(launch: &Launch) -> Option<String> {
    let found = |what: &str| -> bool {
        let script = "command -v \"$0\" >/dev/null";
        if cfg!(windows) {
            let mut c = wsl();
            c.args(["--exec", "bash", "-lc", script, what]);
            c.stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success())
        } else {
            // (a window started from the desktop may have a shorter PATH than a login shell, and
            // ~/.local/bin, where installers put things, on neither)
            ["-c", "-lc"].iter().any(|how| Command::new("sh").args([how, script, what]).stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success()))
                || dirs::home_dir().is_some_and(|h| h.join(".local/bin").join(what).exists())
        }
    };
    let wsl_there = !cfg!(windows) || {
        let mut c = wsl();
        c.args(["--exec", "true"]);
        c.stdin(std::process::Stdio::null()).output().is_ok_and(|o| o.status.success())
    };
    let tmux_there = wsl_there && run({
        let mut c = tmux();
        c.arg("-V");
        c
    })
    .is_ok();
    let program = launch.program();
    let program_there = wsl_there && !program.is_empty() && found(&program);
    let pingpong_there = wsl_there && found("pingpong");
    missing_text(cfg!(windows), wsl_there, tmux_there, (&program, program_there), pingpong_there, matches!(launch, Launch::Claude { .. }))
}

/// `missing`'s words, from what was found.
pub fn missing_text(windows: bool, wsl: bool, tmux: bool, program: (&str, bool), pingpong: bool, claude: bool) -> Option<String> {
    if windows && !wsl {
        return Some("An agent can't start here: on Windows, pingpong starts agents in WSL, and WSL isn't installed (or has no Linux distribution). In PowerShell as administrator: wsl --install, then restart, open the new distribution once to make your user, and install tmux and Claude Code inside it. Or do without WSL: start an agent program in Windows yourself, and let it listen for messages (pp listen NAME): https://github.com/WaywardSkylark/pingpong/blob/HEAD/docs/agents-any-program.md#an-agent-in-windows-without-wsl".into());
    }
    let inside = if windows { " inside WSL" } else { "" };
    let mut need = Vec::new();
    if !tmux {
        need.push(format!("tmux{inside} (each agent lives in a tmux session): sudo apt install tmux (Debian, Ubuntu), sudo dnf install tmux (Fedora), sudo pacman -S tmux (Arch), brew install tmux (Mac)"));
    }
    if !program.1 {
        need.push(if claude {
            format!("Claude Code{inside}: curl -fsSL https://claude.ai/install.sh | bash (or npm install -g @anthropic-ai/claude-code), then run claude once to sign in")
        } else if program.0.is_empty() {
            "the agent's program: Settings > Chat and agents has an empty command".to_string()
        } else {
            format!("{}{inside}, the agent's program (Settings > Chat and agents), which isn't on the PATH", program.0)
        });
    }
    if !pingpong {
        need.push(format!("pingpong{inside} on the PATH (the agent answers with pingpong say): put the pingpong binary{} in ~/.local/bin", if windows { " for Linux" } else { "" }));
    }
    (!need.is_empty()).then(|| format!("An agent can't start here yet. Missing: {}.", need.join("; ")))
}

/// The variables here whose names say secret, as those an agent with `keep` is given and those it
/// goes without: of the shell that starts it, and of the tmux server its session gets its
/// environment from. Names only.
pub fn env_secrets(keep: &str) -> (Vec<String>, Vec<String>) {
    let mut c = tmux();
    c.args(["show-environment", "-g"]);
    let server = c.stdin(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default();
    let here = std::env::vars_os().filter(|_| !cfg!(windows)).map(|(n, _)| n.to_string_lossy().to_string());
    let mut all: Vec<String> = server.lines().filter_map(|l| l.split_once('=').map(|(n, _)| n.to_string())).chain(here).filter(|n| crate::redact::drops(n, "")).collect();
    all.sort();
    all.dedup();
    all.into_iter().partition(|n| !crate::redact::drops(n, keep))
}

/// What `pingpong agent start` says of the variables the agent `name` was started without; "" for none.
pub fn started_without(name: &str) -> String {
    let named = remembered().into_iter().find(|a| a.name == name);
    let own = named.as_ref().map(|a| a.command.clone()).filter(|c| !c.is_empty()).unwrap_or_else(|| crate::config::Config::load().settings.agent_command);
    let named = named.map(|a| a.extra("keep-env").to_string()).unwrap_or_default();
    // (which way its permission checks go makes no difference here)
    let keep = Launch::from(&own, "ask", None).map(|l| l.keeps(&named)).unwrap_or(named);
    let (_, without) = env_secrets(&keep);
    if without.is_empty() { String::new() } else { format!("Not passed on to it: {} (--keep-env NAME[,NAME] passes one on).\n", without.join(", ")) }
}

/// `agent check`'s words on them.
fn env_text(given: &[String], without: &[String]) -> String {
    let list = |v: &[String]| if v.is_empty() { "none set here".to_string() } else { v.join(", ") };
    format!("Environment: it's given everything but variables ending in {}. Of those, given: {}; left out: {} (--keep-env NAME[,NAME] passes one on).", crate::redact::DROPPED.join(", "), list(given), list(without))
}

/// `pingpong agent check`: what an agent here would run, and what's missing for it.
pub fn check_shown() -> String {
    let settings = crate::config::Config::load().settings;
    let launch = Launch::from(&settings.agent_command, &settings.agent_permissions, std::env::var(PERMISSIONS_ENV).ok().as_deref());
    let what = match &launch {
        Ok(l) => l.adapter().shown(l),
        Err(_) => "Claude Code (permission checks: not chosen yet)".to_string(),
    };
    let launch = launch.unwrap_or(Launch::Claude { bypass: true });
    let ready = missing(&launch).unwrap_or_else(|| "Nothing is missing.".into());
    let (given, without) = env_secrets(&launch.keeps(""));
    // (each agent that was started in a sandbox: a restart keeps it)
    let boxed: String = remembered().iter().filter_map(|a| match crate::sandbox::Profile::read(a.extra("sandbox")) {
        Ok(None) => None,
        Ok(Some(p)) => Some(format!("{} runs in a sandbox: {}.\n", a.name, p.shown())),
        Err(why) => Some(format!("{} can't start: {why}.\n", a.name)),
    }).collect();
    let capped: String = remembered().iter().map(|a| (a, crate::limits::Limits::parse(a.extra("caps")))).filter(|(_, l)| *l != Default::default()).map(|(a, l)| format!("{} has caps of its own: {}.\n", a.name, l.shown())).collect();
    format!("An agent here runs {what}.\nIts caps: {}.\n{}\n{ready}\n{boxed}{capped}", crate::limits::Limits::from_settings(&settings).shown(), env_text(&given, &without))
}

/// `wsl`, without a console window flashing up.
pub(crate) fn wsl() -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new("wsl");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c
}

/// How an agent's claude is started, by sh ($0 its name, $1 its session id, $2 what a resumed session is
/// told, $3 the welcome, $4 the bypass flag or nothing, $5 its settings: NOTES_HOOK, $6 its model or nothing): it goes on with
/// that session when its transcript is still there, else a new session starts under the same id, with the welcome.
pub(crate) const LAUNCH: &str = r#"for f in "${CLAUDE_CONFIG_DIR:-$HOME/.claude}"/projects/*/"$1".jsonl; do [ -f "$f" ] && exec claude --remote-control "$0" $4 --settings "$5" --resume "$1" ${6:+--model "$6"} "$2"; done; exec claude --remote-control "$0" $4 --settings "$5" --session-id "$1" ${6:+--model "$6"} "$3""#;

/// What an agent that was started again is told, in place of the welcome (it has read that already).
pub fn restarted(name: &str) -> String {
    format!("[chat: from pingpong] pingpong restarted you (the machine rebooted, or your session ended) and this conversation goes on where it stopped. You are still \"{name}\" in pingpong's chat. Run pingpong inbox for what came in meanwhile.")
}

/// A new session id: a random (version 4) UUID, as claude --session-id wants.
pub(crate) fn new_session_id() -> String {
    uuid(u128::from_str_radix(&crate::control::token(), 16).unwrap_or_default())
}

fn uuid(bits: u128) -> String {
    let v = (bits & !(0xf << 76) | 0x4 << 76) & !(0x3 << 62) | 0x2 << 62;
    let h = format!("{v:032x}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn is_uuid(s: &str) -> bool {
    s.len() == 36 && s.char_indices().all(|(i, c)| if [8, 13, 18, 23].contains(&i) { c == '-' } else { c.is_ascii_hexdigit() })
}

/// What tells one start of the machine (of WSL, on Windows) from the next: agents end with it.
pub fn boot_id() -> String {
    const FILE: &str = "/proc/sys/kernel/random/boot_id";
    #[cfg(not(windows))]
    let text = std::fs::read_to_string(FILE).unwrap_or_default();
    #[cfg(windows)]
    let text = {
        use std::os::windows::process::CommandExt;
        let out = std::process::Command::new("wsl").args(["--exec", "cat", FILE]).creation_flags(0x0800_0000).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).to_string()).unwrap_or_default()
    };
    text.trim().to_string()
}

/// An agent started on this machine: its name, the folder it works in, its Claude Code session's id
/// (empty in a file from before ids were kept, and for another program), and the program it runs
/// when that isn't the setting's (`pingpong agent start --run`; empty: the setting's). They're kept in a file, so that the window can bring
/// them back after a restart of the machine.
#[derive(Clone, Debug, PartialEq)]
pub struct Remembered {
    pub name: String,
    pub dir: String,
    pub session: String,
    pub command: String,
    /// Settings of this agent's own, by name (`keep-env`: the variables `--keep-env` named, by commas; `sandbox`: "edit,no-net").
    pub extra: Vec<(String, String)>,
}

impl Remembered {
    /// One of its own settings; empty when it has none by that name.
    pub fn extra(&self, name: &str) -> &str {
        self.extra.iter().find(|(n, _)| n == name).map(|(_, v)| v.as_str()).unwrap_or("")
    }

    /// Sets one (an empty value takes it away).
    pub fn set_extra(&mut self, name: &str, value: &str) {
        self.extra.retain(|(n, _)| n != name);
        if !value.is_empty() {
            self.extra.push((name.into(), value.replace(['\t', '\r', '\n'], " ")));
        }
    }
}

fn agents_path() -> std::path::PathBuf {
    crate::config::path().with_file_name("agents")
}

/// The file's lines: NAME, tab, FOLDER, and (since ids are kept) tab, SESSION ID, and (an agent with a program of its own) tab, COMMAND.
/// After the command (then written though it's empty) come settings of the agent's own, each a tab and NAME=VALUE.
fn parse_remembered(text: &str) -> Vec<Remembered> {
    text.lines()
        .filter_map(|l| {
            let mut parts = l.split('\t');
            let (name, dir, session, command) = (parts.next()?, parts.next()?, parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let extra = parts.filter_map(|p| p.split_once('=')).map(|(n, v)| (n.trim().to_string(), v.trim().to_string())).collect();
            good_name(name).then(|| Remembered { name: name.into(), dir: dir.into(), session: session.trim().into(), command: command.trim().into(), extra })
        })
        .collect()
}

fn remembered_text(all: &[Remembered]) -> String {
    all.iter()
        .map(|a| {
            let own: String = a.extra.iter().map(|(n, v)| format!("\t{n}={v}")).collect();
            let command = if a.command.is_empty() && own.is_empty() { String::new() } else { format!("\t{}", a.command) };
            format!("{}\t{}\t{}{command}{own}\n", a.name, a.dir, a.session)
        })
        .collect()
}

/// The agents there are, running or to be brought back; not those that were ended (see `forget`).
pub fn remembered() -> Vec<Remembered> {
    let all = parse_remembered(&std::fs::read_to_string(agents_path()).unwrap_or_default());
    all.into_iter().filter(|a| a.extra(ENDED).is_empty()).collect()
}

/// The setting that marks an agent that was ended on purpose.
const ENDED: &str = "ended";

/// Changes that file, one change at a time: agents started at once by several commands would
/// otherwise each write what they read, and lose each other's lines (a sandbox, a cap).
fn change_remembered(path: &std::path::Path, change: impl FnOnce(&mut Vec<Remembered>)) {
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir); // (a first start, before any settings were saved)
    }
    // (let go of when `lock` closes; where it can't be had, the change is still made)
    let lock = std::fs::File::create(path.with_extension("lock"));
    let _ = lock.as_ref().map(|l| l.lock());
    let mut all = parse_remembered(&std::fs::read_to_string(path).unwrap_or_default());
    change(&mut all);
    let _ = std::fs::write(path, remembered_text(&all));
}

/// Sets one of an agent's own settings in that file (see Remembered::extra).
pub fn remember_extra(name: &str, key: &str, value: &str) {
    change_remembered(&agents_path(), |all| all.iter_mut().filter(|a| a.name == name).for_each(|a| a.set_extra(key, value)));
}

/// Whether this can be a model's name: it's typed into programs and given to commands.
pub fn good_model(model: &str) -> bool {
    model.len() <= 80 && model.starts_with(|c: char| c.is_ascii_alphanumeric()) && model.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/@+[]".contains(c))
}

/// Types a line into the agent's terminal once `ready` says so of its screen (with its styles), between
/// deliveries, and does `then` before the next one; Err when it isn't ready within `wait`.
pub(crate) fn type_when(name: &str, text: &str, wait: std::time::Duration, ready: impl Fn(&str) -> bool, then: impl FnOnce() -> Result<String, String>) -> Result<String, String> {
    let until = std::time::Instant::now() + wait;
    loop {
        {
            let _one = PUMPING.lock();
            if ready(&pane_styled(name)?) {
                deliver(name, text)?;
                return then();
            }
        }
        if std::time::Instant::now() >= until {
            return Err(format!("it has been busy for {} min: try again when it's done", wait.as_secs() / 60));
        }
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
}

/// Presses keys (tmux's names for them) in the agent's terminal.
pub(crate) fn press(name: &str, keys: &[&str]) -> Result<(), String> {
    let mut c = tmux();
    c.args(["send-keys", "-t", &format!("{}{name}", prefix())]).args(keys);
    run(c).map(|_| ())
}

/// `sh -c`, where agents run.
pub(crate) fn agent_shell(script: &str) -> Command {
    let mut c = if cfg!(windows) { wsl() } else { Command::new("sh") };
    c.args(if cfg!(windows) { &["--exec", "bash", "-lc"][..] } else { &["-c"] }).arg(script);
    c
}

/// Adds an agent to that file, in place of what was there under its name.
pub fn remember(agent: Remembered) {
    change_remembered(&agents_path(), |all| {
        all.retain(|a| a.name != agent.name);
        all.push(agent);
    });
}

/// An agent was ended on purpose: it's no agent any more, and isn't brought back. Its line stays,
/// marked, so that starting that name again gives the same program in the same folder (`revive`),
/// with a new Claude Code session.
pub fn forget(name: &str) {
    forget_in(&agents_path(), name);
}

fn forget_in(path: &std::path::Path, name: &str) {
    change_remembered(path, |all| {
        for a in all.iter_mut().filter(|a| a.name == name) {
            a.session.clear();
            a.set_extra(ENDED, "yes");
        }
    });
}

/// An agent of this name that was ended counts again. Returns what's kept under the name, and whether
/// it had been ended.
pub fn revive(name: &str) -> Option<(Remembered, bool)> {
    revive_in(&agents_path(), name)
}

fn revive_in(path: &std::path::Path, name: &str) -> Option<(Remembered, bool)> {
    let mut found = None;
    change_remembered(path, |all| {
        if let Some(a) = all.iter_mut().find(|a| a.name == name) {
            let ended = !a.extra(ENDED).is_empty();
            a.set_extra(ENDED, "");
            found = Some((a.clone(), ended));
        }
    });
    found
}

/// Whether the agent just started is still there after `wait`: a program that refuses its options, or
/// isn't signed in, ends at once and takes its message with it.
pub fn stayed(name: &str, wait: std::time::Duration) -> bool {
    let until = std::time::Instant::now() + wait;
    while std::time::Instant::now() < until {
        if !agents().iter().any(|a| a == name) {
            return false;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    true
}

/// A renamed agent keeps its folder and its session under the new name.
pub fn remember_rename(old: &str, new: &str) {
    change_remembered(&agents_path(), |all| {
        if all.iter().any(|a| a.name == old) {
            all.retain(|a| a.name != new); // (one of that name that was ended)
        }
        for a in all.iter_mut().filter(|a| a.name == old) {
            a.name = new.into();
            if let Some(cmd) = a.command.strip_prefix(&format!("pingpong turns {old} ")) {
                let mut command = format!("pingpong turns {new} {cmd}");
                if ["pingpong-api", "pingpong-codex"].iter().any(|helper| cmd.ends_with(&format!("{helper} ask {old}"))) {
                    command.truncate(command.len() - old.len());
                    command.push_str(new);
                }
                a.command = command;
            }
        }
    });
    let on = crate::approve::is_on(old);
    let _ = crate::approve::set(old, true).and_then(|_| crate::approve::set(new, on));
    let v = told_version(old);
    set_told(old, None);
    set_told(new, Some(v));
}

/// A short sound, for when an agent needs the user: played by whatever the system has.
pub fn chime() {
    use std::process::{Command, Stdio};
    #[cfg(not(windows))]
    let mut c = {
        let mut c = Command::new("sh");
        c.args(["-c", "canberra-gtk-play -i message-new-instant || paplay /usr/share/sounds/freedesktop/stereo/message-new-instant.oga || pw-play /usr/share/sounds/freedesktop/stereo/message-new-instant.oga"]);
        c
    };
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-Command", "(New-Object Media.SoundPlayer 'C:\\Windows\\Media\\Windows Notify.wav').PlaySync()"]);
        c.creation_flags(0x0800_0000); // no console window flashing up
        c
    };
    // (reaped in a thread, so no zombie is left behind)
    if let Ok(mut child) = c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}


/// What to type in a shell on the agent's machine to see its terminal.
pub fn attach_command(name: &str, windows: bool) -> String {
    if windows { format!("wsl -- tmux attach -t {}{name}", prefix()) } else { format!("tmux attach -t {}{name}", prefix()) }
}

/// The names a new agent is given, one at random: short, lower case, easy to type and tag, and none
/// of them a pingpong command, "all", "you", "chat" (the room's keeper) or "echo" (the smoke test's stand-in).
pub const AGENT_NAMES: [&str; 60] = [
    "probe", "scout", "relay", "beacon", "pixel", "comet", "quill", "rover", "sonar", "radar",
    "vector", "cipher", "orbit", "nova", "astra", "atlas", "kepler", "lumen", "prism", "spark",
    "flint", "glyph", "sprite", "widget", "gizmo", "bolt", "servo", "sprocket", "piston", "dynamo",
    "ember", "flux", "ion", "quark", "photon", "tensor", "nimbus", "cirrus", "zephyr", "vega",
    "lyra", "juno", "onyx", "cobalt", "argon", "neon", "xenon", "helix", "sigma", "tango",
    "rook", "marble", "pebble", "tinker", "cosmo", "fathom", "ripple", "kite", "lark", "wren",
];

/// A name for a new agent: one of AGENT_NAMES at random that isn't taken (pass every agent's name,
/// and the machines' names, that anyone might mean by it); with all of them taken, the machine's
/// name and the first number nobody has.
pub fn free_name(machine: &str, taken: &[String]) -> String {
    let machine_lower = machine.to_lowercase();
    let free: Vec<&str> = AGENT_NAMES.iter().copied().filter(|n| *n != machine_lower && !taken.iter().any(|t| t.eq_ignore_ascii_case(n))).collect();
    if !free.is_empty() {
        let pick = u128::from_str_radix(&crate::control::token(), 16).unwrap_or_default() % free.len() as u128;
        return free[pick as usize].to_string();
    }
    let base: String = machine.to_lowercase().chars().filter(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == '-').take(16).collect();
    let base = if base.starts_with(|c: char| c.is_ascii_alphanumeric()) { base } else { "agent".to_string() };
    (1..).map(|n| format!("{base}-{n}")).find(|n| !taken.contains(n)).unwrap_or(base)
}

/// A list of agents on one line ("-": none), and back.
pub fn names(list: &[String]) -> String {
    if list.is_empty() { "-".into() } else { list.join(",") }
}

pub fn unnames(text: &str) -> Vec<String> {
    text.split(',').map(str::trim).filter(|n| good_name(n)).map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_agents_get_a_free_name_from_the_list() {
        let verbs = ["agent", "agents", "ask", "asks", "blocked", "board", "chat", "chat-sync", "clip", "close", "done", "failed", "files", "help", "inbox", "instructions", "kill", "list", "listen", "log", "model", "open", "order", "phone", "read", "run", "say", "screen", "search", "send", "status", "stop", "tasks", "wait", "all", "you", "echo", "claude"];
        for (i, n) in AGENT_NAMES.iter().enumerate() {
            assert!(good_name(n) && n.len() <= 8 && !verbs.contains(n), "{n}");
            assert!(!AGENT_NAMES[..i].contains(n), "{n} twice");
        }
        // what's taken (any case) or is the machine's name is never given
        let taken: Vec<String> = AGENT_NAMES.iter().filter(|n| **n != "kite" && **n != "wren").map(|n| n.to_uppercase()).collect();
        for _ in 0..20 {
            assert_eq!(free_name("Wren", &taken), "kite");
        }
        let given: std::collections::HashSet<String> = (0..40).map(|_| free_name("desk", &[])).collect();
        assert!(given.len() > 5, "not random: {given:?}");
    }

    fn line(chat: &mut Chat, from: &str, human: bool, kind: Kind, to: &str) -> Line {
        let l = chat.line("desk", from, human, kind, to, "do it");
        chat.add(l.clone());
        l
    }

    /// An order from `from` to `to`, at `time`, in the conversation.
    fn order(chat: &mut Chat, from: &str, to: &str, time: u64) -> Line {
        let mut l = chat.line("desk", from, from.starts_with("you@"), Kind::Order, to, &format!("task for {to}"));
        l.time = time;
        chat.add(l.clone());
        l
    }

    /// A Done line for no task: from here on, every order is a task (see `tasks`).
    fn tasks_began(chat: &mut Chat) {
        let mut l = chat.line("desk", "x", false, Kind::Done, "y", &done_text("before", true, ""));
        l.time = 0;
        chat.add(l);
    }

    fn close(chat: &mut Chat, task: &Line, by: &str, ok: bool, time: u64) {
        let mut l = chat.line("desk", by, false, Kind::Done, &task.from, &done_text(&task.id, ok, if ok { "it works" } else { "no disk" }));
        l.time = time;
        chat.add(l);
    }

    #[test]
    fn only_the_person_and_the_lead_stop_all() {
        let mut chat = Chat::load(None);
        let lead = chat.line("desk", "you@desk", true, Kind::Lead, "claude", "");
        chat.add(lead);
        let stop = |chat: &mut Chat, from: &str, to: &str| {
            let l = chat.line("desk", from, from.starts_with("you@"), Kind::Stop, to, "");
            chat.add(l.clone());
            chat.may_stop_all(&l)
        };
        assert!(stop(&mut chat, "you@desk", "all"));
        assert!(stop(&mut chat, "claude", "all"));
        assert!(!stop(&mut chat, "sam", "all"), "not the lead");
        assert!(!stop(&mut chat, "claude", "sam"), "one agent: the person's alone, as before");
        // (an agent's own word doesn't make it the lead)
        let fake = chat.line("desk", "sam", false, Kind::Lead, "sam", "");
        chat.add(fake);
        assert!(!stop(&mut chat, "sam", "all"));
        assert!(stop(&mut chat, "claude", "all"));
        assert_eq!(stopped_all("you@desk", &["sam".into(), "alex (on laptop)".into()]), "you@desk stopped all agents: sam, alex (on laptop)");
        assert_eq!(stopped_all("claude", &[]), "claude stopped all agents, but none was running");
    }

    #[test]
    fn a_done_line_survives_its_file() {
        let text = done_text("desk-1f-2", true, "built it\nand tested it");
        assert_eq!(read_done(&text), Some(("desk-1f-2".to_string(), true, "built it and tested it".to_string())));
        assert_eq!(read_done(&done_text("x", false, "")), Some(("x".to_string(), false, String::new())));
        assert_eq!(read_done("x\nmaybe\nsomething"), None);
        assert_eq!(read_done("just one"), None);
        let mut chat = Chat::load(None);
        let l = chat.line("laptop", "sam", false, Kind::Done, "claude", &text);
        assert_eq!(Line::read(&l.write()), Some(l.clone()));
        assert_eq!(l.shown(), "done: built it and tested it");
        assert_eq!(chat.line("laptop", "sam", false, Kind::Done, "claude", &done_text("x", false, "no disk")).shown(), "failed: no disk");
    }

    #[test]
    fn a_line_from_elsewhere_carries_no_escapes() {
        // (a terminal title change and a clipboard write, hidden in a synced line)
        let l = Line::read("x-1\t5\tjunior\t-\tsay\t\thi\u{1b}]0;owned\u{7}\u{1b}]52;c;Y3VybA==\u{7} there\\nnext\\tcol").unwrap();
        assert_eq!(l.text, "hi]0;owned]52;c;Y3VybA== there\nnext\tcol");
        assert!(!l.text.contains('\u{1b}'));
    }

    #[test]
    fn a_task_goes_from_given_to_done() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let first = order(&mut chat, "claude", "sam", 100);
        let to_all = order(&mut chat, "you@desk", "all", 110);
        assert_eq!(tasks(&chat.lines).len(), 1, "an order to all isn't a task");
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Given);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "sam", &first.id);
        chat.add(got);
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Taken);
        // a newer order doesn't close the older one; `pingpong done` without an id closes the newest open
        let second = order(&mut chat, "you@desk", "sam", 200);
        let read = chat.line("desk", "sam", false, Kind::Read, "", &format!("{} {}", second.id, to_all.id));
        chat.add(read);
        assert_eq!(tasks(&chat.lines).iter().map(|t| t.state.clone()).collect::<Vec<_>>(), vec![TaskState::Taken, TaskState::Taken]);
        assert_eq!(open_task(&chat.lines, "sam").unwrap().id, second.id);
        close(&mut chat, &second, "sam", true, 300);
        assert_eq!(open_task(&chat.lines, "sam").unwrap().id, first.id);
        // only the agent doing it can close it
        close(&mut chat, &first, "claude", true, 310);
        assert_eq!(open_task(&chat.lines, "sam").unwrap().id, first.id);
        close(&mut chat, &first, "sam", false, 320);
        assert!(open_task(&chat.lines, "sam").is_none());
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Failed("no disk".to_string(), 320));
        assert_eq!(tasks(&chat.lines)[1].state, TaskState::Done("it works".to_string(), 300));
    }

    #[test]
    fn the_one_who_gave_a_task_is_told_it_is_closed_without_being_put_on_it() {
        let mut chat = Chat::load(None);
        let task = order(&mut chat, "claude", "sam", 100);
        let done = chat.line("laptop", "sam", false, Kind::Done, "claude", &done_text(&task.id, true, "built and tested it"));
        chat.add(done.clone());
        assert_eq!(as_typed(&done), "[chat: done by sam] built and tested it");
        let failed = chat.line("laptop", "sam", false, Kind::Done, "claude", &done_text(&task.id, false, "the disk is full"));
        assert_eq!(as_typed(&failed), "[chat: failed by sam] the disk is full");
        // claude isn't on an order from sam now: it can still hand work to others
        let next = chat.line("desk", "claude", false, Kind::Order, "desk-1", "the next job");
        chat.add(next.clone());
        assert_eq!(chat.refused(&next), None);
        // and it isn't a task for claude
        assert!(tasks(&chat.lines).iter().all(|t| t.agent != "claude"));
    }

    #[test]
    fn a_blocked_task_stays_open_until_its_agent_speaks_or_closes_it() {
        let mut chat = Chat::load(None);
        let task = order(&mut chat, "you@desk", "sam", 100);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "sam", &task.id);
        chat.add(got);
        let mut blocked = chat.line("laptop", "sam", false, Kind::Blocked, "you@desk", &blocked_text(&task.id, "needs the  laptop\nawake"));
        blocked.time = 150;
        chat.add(blocked.clone());
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Blocked("needs the laptop awake".into(), 150));
        assert_eq!(open_task(&chat.lines, "sam").unwrap().id, task.id);
        assert_eq!(as_typed(&blocked), "[chat: blocked, sam] needs the laptop awake");
        assert_eq!(blocked.shown(), "blocked: needs the laptop awake");
        assert_eq!(TaskState::Blocked(String::new(), 0).word(), "blocked");
        // anything the agent says clears it; someone else's words, or pingpong's notes, don't block it
        let other = chat.line("desk", "claude", false, Kind::Say, "", "hello");
        chat.add(other);
        assert!(matches!(tasks(&chat.lines)[0].state, TaskState::Blocked(..)));
        let said = chat.line("laptop", "sam", false, Kind::Say, "", "it's awake now, going on");
        chat.add(said);
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Taken);
        let note = chat.line("desk", "pingpong", false, Kind::Blocked, "sam", &blocked_text(&task.id, "[chat] a nudge"));
        chat.add(note.clone());
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Taken);
        assert_eq!(as_typed(&note), "[chat] a nudge");
        let by_claude = chat.line("desk", "claude", false, Kind::Blocked, "you@desk", &blocked_text(&task.id, "not mine"));
        chat.add(by_claude);
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Taken);
        // blocked again, then done: done wins
        let again = chat.line("laptop", "sam", false, Kind::Blocked, "you@desk", &blocked_text(&task.id, "stuck"));
        chat.add(again);
        close(&mut chat, &task, "sam", true, 400);
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Done("it works".into(), 400));
        assert_eq!(read_blocked("x"), None);
    }

    #[test]
    fn the_health_check_nudges_once_then_tells_the_giver_once() {
        let mut chat = Chat::load(None);
        let task_line = order(&mut chat, "claude", "sam", 1000);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "sam", &task_line.id);
        chat.add(got);
        let task = |chat: &Chat| open_task(&chat.lines, "sam").unwrap();
        let q = 600;
        let health_at = |chat: &Chat, now: u64, working: bool, dialog: bool| health(&chat.lines, &open_task(&chat.lines, "sam").unwrap(), now, working, dialog, q);
        assert_eq!(health_at(&chat, 1500, false, false), Health::Fine);
        assert_eq!(health_at(&chat, 1700, true, false), Health::Fine, "working");
        assert_eq!(health_at(&chat, 1600, false, false), Health::Nudge);
        let (to, text) = health_note(Health::Nudge, &task(&chat), 1600).unwrap();
        assert_eq!(to, "sam");
        assert_eq!(text, format!("[chat] you have had task {} (\"task for sam\") for 10 min without a word: say where it stands, or pingpong blocked / done / failed", task_line.id));
        let mut nudge = chat.line("desk", "pingpong", false, Kind::Blocked, &to, &blocked_text(&task_line.id, &text));
        nudge.time = 1600;
        chat.add(nudge);
        // the nudge is sent once: quiet again only 10 minutes after it
        assert_eq!(health_at(&chat, 1700, false, false), Health::Fine);
        assert_eq!(health_at(&chat, 2200, false, false), Health::Quiet);
        // a word from the agent starts the wait again
        let mut said = chat.line("laptop", "sam", false, Kind::Say, "", "still on it");
        said.time = 2100;
        chat.add(said);
        assert_eq!(health_at(&chat, 2200, false, false), Health::Fine);
        assert_eq!(health_at(&chat, 2700, false, false), Health::Quiet);
        let (to, text) = health_note(Health::Quiet, &task(&chat), 2700).unwrap();
        assert_eq!((to.as_str(), text.contains("sam has gone quiet on task")), ("claude", true));
        let mut told = chat.line("desk", "pingpong", false, Kind::Blocked, &to, &blocked_text(&task_line.id, &text));
        told.time = 2700;
        chat.add(told);
        // never a third note, not even for a dialog
        assert_eq!(health_at(&chat, 9000, false, false), Health::Fine);
        assert_eq!(health_at(&chat, 9000, false, true), Health::Fine);
        assert_eq!(tasks(&chat.lines)[0].state, TaskState::Taken);
    }

    #[test]
    fn a_dialog_is_reported_at_once_and_only_taken_tasks_count() {
        let mut chat = Chat::load(None);
        let given = order(&mut chat, "you@desk", "sam", 100);
        assert_eq!(health(&chat.lines, &open_task(&chat.lines, "sam").unwrap(), 105, false, true, 600), Health::Fine, "not taken yet");
        // never taken in ten minutes: the giver is told
        assert_eq!(health(&chat.lines, &open_task(&chat.lines, "sam").unwrap(), 100 + NEVER_TAKEN_SECS, false, false, 600), Health::NotTaken);
        let (to, text) = health_note(Health::NotTaken, &open_task(&chat.lines, "sam").unwrap(), 100 + NEVER_TAKEN_SECS).unwrap();
        assert!(to == "you@desk" && text.contains("hasn't reached sam in 10 min"), "{text}");
        // an old one, from before the check, isn't told about (it would come with every other)
        assert_eq!(health(&chat.lines, &open_task(&chat.lines, "sam").unwrap(), 100 + NOT_TAKEN_TOLD_SECS, false, false, 600), Health::Fine);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "sam", &given.id);
        chat.add(got);
        let task = open_task(&chat.lines, "sam").unwrap();
        assert_eq!(health(&chat.lines, &task, 101, false, true, 600), Health::Dialog);
        let (to, text) = health_note(Health::Dialog, &task, 101).unwrap();
        assert_eq!(to, "you@desk");
        assert!(text.contains("sam is waiting at a dialog"));
        assert_eq!(health_note(Health::Fine, &task, 101), None);
        let blocked = chat.line("laptop", "sam", false, Kind::Blocked, "you@desk", &blocked_text(&given.id, "stuck"));
        chat.add(blocked);
        assert_eq!(health(&chat.lines, &open_task(&chat.lines, "sam").unwrap(), 9000, false, false, 600), Health::Fine, "blocked: it said so");
    }

    #[test]
    fn what_a_dialog_looks_like() {
        assert!(at_dialog(&format!("{RULE}\n Do you trust the files in this folder?\n\n ❯ 1. Yes, proceed\n   2. No, exit\n\n Enter to confirm · Esc to exit\n")));
        assert!(at_dialog(&format!("{RULE}\n ☐ Layout\n\nWhich layout?\n\n❯ 1. Two columns\n  2. One column\n{RULE}\nEnter to select · ↑/↓ to navigate · Esc to cancel\n")));
        assert!(!at_dialog(&screen("❯ ", "⏵⏵ bypass permissions on (shift+tab to cycle)")), "the prompt");
        assert!(!at_dialog(&format!("· Forming… (5s)\n\n{RULE}\n❯ \n{RULE}\n  ⏵⏵ bypass permissions on · esc to interrupt\n")), "working");
        assert!(!at_dialog("you@desk ~ $ \n"), "a shell");
    }

    #[test]
    fn the_board_lists_open_tasks_recent_done_ones_and_failures() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let a = order(&mut chat, "claude", "sam", 100);
        let b = order(&mut chat, "claude", "desk-1", 110);
        let c = order(&mut chat, "claude", "laptop-1", 120);
        close(&mut chat, &a, "sam", true, 200);
        close(&mut chat, &b, "desk-1", false, 210);
        let ids = |now| board_tasks(&chat.lines, now, None).0.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(300), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
        // done: gone after ten minutes; failed: stays...
        assert_eq!(ids(200 + DONE_SHOWN_SECS + 1), vec![b.id.clone(), c.id.clone()]);
        // ...until a later task for that agent is done
        let d = order(&mut chat, "claude", "desk-1", 400);
        assert_eq!(board_tasks(&chat.lines, 900, None).0.len(), 3);
        close(&mut chat, &d, "desk-1", true, 500);
        let ids = board_tasks(&chat.lines, 2000, None).0.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids, vec![c.id.clone()]);
    }

    #[test]
    fn open_tasks_last_activity_and_stuck() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let quiet = 900;
        let at = |chat: &mut Chat, from: &str, kind: Kind, to: &str, text: &str, time: u64| {
            let mut l = chat.line("desk", from, false, kind, to, text);
            l.time = time;
            chat.add(l);
        };
        let a = order(&mut chat, "claude", "sam", 1000);
        let b = order(&mut chat, "claude", "desk-1", 1000);
        let c = order(&mut chat, "you@desk", "robin", 1000);
        let gone = order(&mut chat, "claude", "nobody", 1000);
        at(&mut chat, "pingpong", Kind::Got, "sam", &a.id, 1010);
        at(&mut chat, "pingpong", Kind::Got, "desk-1", &b.id, 1010);
        at(&mut chat, "sam", Kind::Say, "claude", "on it", 1500);
        at(&mut chat, "desk-1", Kind::Blocked, "claude", &blocked_text(&b.id, "no disk"), 1200);
        let running: Vec<(String, String)> = [("laptop", "sam"), ("desk", "desk-1"), ("laptop", "robin")].iter().map(|(m, a)| (m.to_string(), a.to_string())).collect();
        let open = open_tasks(&chat.lines, 2000, &running, &[], quiet);
        // an agent that isn't running has no row; the rest oldest first
        assert_eq!(open.iter().map(|o| o.task.id.clone()).collect::<Vec<_>>(), vec![a.id.clone(), b.id.clone(), c.id.clone()]);
        assert!(!open.iter().any(|o| o.task.id == gone.id));
        assert_eq!((open[0].last, open[0].stuck.clone(), open[0].machine.as_str()), (1500, None, "laptop"));
        assert_eq!(open[1].stuck.as_deref(), Some("blocked: no disk"));
        assert_eq!(open[2].stuck.as_deref(), Some("given, never taken"));
        // taken, idle and silent for the quiet time: stuck; working, it isn't
        let open = open_tasks(&chat.lines, 1500 + quiet, &running, &[], quiet);
        assert_eq!(open[0].stuck.as_deref(), Some("silent 15 min"));
        let open = open_tasks(&chat.lines, 1500 + quiet, &running, &["sam".to_string()], quiet);
        assert_eq!(open[0].stuck, None);
        // nothing at all for twelve hours: abandoned, still listed (not hidden as stale)
        let late = 1500 + STALE_SECS + 1;
        let open = open_tasks(&chat.lines, late, &running, &[], quiet);
        assert_eq!(open[0].stuck.as_deref(), Some("abandoned"));
        assert_eq!(open.len(), 3);
        // a task that never reached its agent doesn't move when the agent talks of other things
        at(&mut chat, "robin", Kind::Say, "claude", "busy elsewhere", 1900);
        let open = open_tasks(&chat.lines, 2000, &running, &[], quiet);
        assert_eq!((open[2].last, open[2].stuck.as_deref()), (1000, Some("given, never taken")));
        let open = open_tasks(&chat.lines, 1000 + STALE_SECS + 1, &running, &["robin".to_string()], quiet);
        assert_eq!(open[2].stuck.as_deref(), Some("abandoned"));
        // pingpong tasks: filtered by agent and by stuck, as text and JSON
        let open = open_tasks(&chat.lines, 2000, &running, &[], quiet);
        let text = tasks_shown(&tasks(&chat.lines), &open, 2000, None, false, false);
        assert!(text.contains(&format!("{}  sam (on laptop)  from claude, 16 min ago, taken, last moved 8 min ago\n    task for sam\n", a.id)), "{text}");
        assert!(text.ends_with("3 open, 2 stuck\n"), "{text}");
        let text = tasks_shown(&tasks(&chat.lines), &open, 2000, None, true, false);
        assert!(!text.contains(&a.id) && text.contains(&b.id) && text.contains("STUCK: blocked: no disk"), "{text}");
        assert_eq!(tasks_shown(&tasks(&chat.lines), &open, 2000, Some("nobody"), false, false), "no open tasks for nobody\n");
        let json = tasks_shown(&tasks(&chat.lines), &open, 2000, Some("robin"), false, true);
        assert_eq!(json, format!("{{\"tasks\":[{{\"id\":\"{}\",\"agent\":\"robin\",\"machine\":\"laptop\",\"from\":\"you@desk\",\"age\":1000,\"state\":\"given\",\"text\":\"task for robin\",\"last\":1000,\"stuck\":\"given, never taken\",\"parent\":null,\"request\":\"{}\"}}]}}\n", c.id, c.id));
        assert_eq!(task_gist("a  b\nc", 10), "a b c");
        assert_eq!(task_gist("abcdef", 3), "abc…");
    }

    fn put(chat: &mut Chat, from: &str, kind: Kind, to: &str, text: &str, time: u64) -> Line {
        let mut l = chat.line("desk", from, from.starts_with("you@"), kind, to, text);
        l.time = time;
        chat.add(l.clone());
        l
    }

    #[test]
    fn claims_overlap_lapse_and_let_go() {
        assert!(areas_overlap("src", "src/app.rs") && areas_overlap("./src/app.rs", "SRC/") && areas_overlap("docs", "docs"));
        assert!(!areas_overlap("src/app", "src/app.rs") && !areas_overlap("", "src"));
        let mut chat = Chat::load(None);
        put(&mut chat, "sam", Kind::Claim, "", &claim_text(true, "src/chat.rs/", "the queue"), 100);
        put(&mut chat, "scout", Kind::Claim, "", &claim_text(true, "docs", ""), 110);
        put(&mut chat, "sam", Kind::Claim, "", &claim_text(true, "scripts/smoke.sh", ""), 120);
        let held = claims(&chat.lines, 200);
        assert_eq!(held.iter().map(|c| (c.agent.as_str(), c.area.as_str())).collect::<Vec<_>>(), vec![("sam", "src/chat.rs"), ("scout", "docs"), ("sam", "scripts/smoke.sh")]);
        assert_eq!(held[0].note, "the queue");
        // someone else on a folder that holds it, or the same file: they're told
        assert_eq!(claimed_by_others(&held, "robin", "src").len(), 1);
        assert!(claimed_by_others(&held, "sam", "src/chat.rs").is_empty(), "your own claim isn't in your way");
        assert!(claims_shown(&held, 200).contains("src/chat.rs  sam, 1 min ago: the queue\n"));
        // letting go of one, then of all
        put(&mut chat, "sam", Kind::Claim, "", &claim_text(false, "SRC/chat.rs", ""), 130);
        assert_eq!(claims(&chat.lines, 200).len(), 2);
        put(&mut chat, "sam", Kind::Claim, "", &claim_text(false, "", ""), 140);
        assert_eq!(claims(&chat.lines, 200).iter().map(|c| c.agent.as_str()).collect::<Vec<_>>(), vec!["scout"]);
        // a claim lapses after CLAIM_SECS
        assert!(claims(&chat.lines, 110 + CLAIM_SECS + 1).is_empty());
        // a claim follows its agent's rename, and the new name lets go of it
        put(&mut chat, "robin", Kind::Claim, "", &claim_text(true, "src/look.rs", ""), 150);
        put(&mut chat, "you@desk", Kind::Rename, "robin", "alex", 160);
        assert!(claims(&chat.lines, 200).iter().any(|c| c.agent == "alex" && c.area == "src/look.rs"));
        put(&mut chat, "alex", Kind::Claim, "", &claim_text(false, "src/look.rs", ""), 170);
        assert!(!claims(&chat.lines, 200).iter().any(|c| c.area == "src/look.rs"));
        assert_eq!(claims_shown(&[], 0), "no claims\n");
    }

    #[test]
    fn the_merge_queue() {
        let mut chat = Chat::load(None);
        let a = put(&mut chat, "sam", Kind::Queue, "claude", &queue_text(&QueueLine::Ready { branch: "tools-a".into(), commit: "abc1234".into(), tests: "102 pass".into(), repo: "/work/one".into() }), 100);
        let b = put(&mut chat, "scout", Kind::Queue, "claude", &queue_text(&QueueLine::Ready { branch: "tools-b".into(), commit: "def5678".into(), tests: "99 pass".into(), repo: "/work/two".into() }), 110);
        assert_eq!(merge_queue(&chat.lines).iter().map(|r| r.branch.as_str()).collect::<Vec<_>>(), vec!["tools-a", "tools-b"]);
        // a newer ready for the same branch stands in for the older
        let a2 = put(&mut chat, "sam", Kind::Queue, "claude", &queue_text(&QueueLine::Ready { branch: "tools-a".into(), commit: "aaa9999".into(), tests: "103 pass".into(), repo: "/work/one".into() }), 120);
        let q = merge_queue(&chat.lines);
        assert_eq!(q.iter().map(|r| r.id.clone()).collect::<Vec<_>>(), vec![b.id.clone(), a2.id.clone()]);
        assert_eq!(q.iter().map(|r| r.repo.as_str()).collect::<Vec<_>>(), vec!["/work/two", "/work/one"]);
        // an old Ready line, with no repository line, still parses (with none)
        assert_eq!(read_queue("ready\ntools-c\nccc1111\n100 pass"), Some(QueueLine::Ready { branch: "tools-c".into(), commit: "ccc1111".into(), tests: "100 pass".into(), repo: String::new() }));
        let round = QueueLine::Ready { branch: "tools-a".into(), commit: "abc1234".into(), tests: "102 pass".into(), repo: "/work/one".into() };
        assert_eq!(read_queue(&queue_text(&round)), Some(round));
        assert_eq!(queued(&q, "tools-a").map(|r| r.commit.as_str()), Some("aaa9999"));
        assert_eq!(queued(&q, &b.id).map(|r| r.branch.as_str()), Some("tools-b"));
        assert!(queued(&q, &a.id).is_none());
        assert!(queue_shown(&q, 180, false).contains(&format!("{}  tools-b at def5678, from scout, 1 min ago: 99 pass\n", b.id)));
        assert_eq!(queue_shown(&q[..1], 180, true), format!("{{\"queue\":[{{\"id\":\"{}\",\"agent\":\"scout\",\"branch\":\"tools-b\",\"commit\":\"def5678\",\"tests\":\"99 pass\",\"age\":70}}]}}\n", b.id));
        assert!(!queue_shown(&q, 180, true).contains("repo") && !queue_shown(&q, 180, true).contains("/work/two"));
        // merged, and sent back: out of the queue
        put(&mut chat, "claude", Kind::Queue, "scout", &queue_text(&QueueLine::Merged { ready: b.id.clone(), note: "tools-b at def5678".into() }), 130);
        put(&mut chat, "claude", Kind::Queue, "sam", &queue_text(&QueueLine::Back { ready: a2.id.clone(), why: "conflicts".into() }), 140);
        assert!(merge_queue(&chat.lines).is_empty());
        assert_eq!(queue_shown(&[], 0, false), "the merge queue is empty\n");
        let back = chat.lines.last().unwrap().clone();
        assert_eq!(as_typed(&back), "[chat: sent back by claude] conflicts");
        assert_eq!(back.shown(), "sent back to @sam: conflicts");
        assert_eq!(read_queue("ready\n\nx\ny"), None);
    }

    #[test]
    fn roles_are_kept_in_plain_text_and_read_back() {
        let a = Role { name: "reviewer".into(), dir: "/home/you/projects/pingpong".into(), permissions: "ask".into(), brief: "Review what's in the queue.\nSay \"done\" when = finished.\\".into(), ..Role::default() };
        let b = Role { name: "bot".into(), dir: "/tmp".into(), turns: "python3 bot.py".into(), ..Role::default() };
        let text = roles_text(&[a.clone(), b.clone()]);
        assert!(text.contains("[reviewer]\ndir = /home/you/projects/pingpong\npermissions = ask\nbrief = Review what's in the queue.\\nSay"), "{text}");
        assert!(!text.contains("run = "), "empty values aren't written");
        assert_eq!(parse_roles(&text), vec![a.clone(), b.clone()]);
        assert_eq!(role_launch(&a, "rev-1"), (Some("ask".into()), None));
        assert_eq!(role_launch(&b, "bot-2"), (None, Some("pingpong turns bot-2 python3 bot.py".into())));
        let shown = roles_shown(&[a, b]);
        assert!(shown.starts_with("reviewer  in /home/you/projects/pingpong, ask\n    brief: ") && shown.contains("bot  in /tmp, turns: python3 bot.py\n"), "{shown}");
    }

    #[test]
    fn a_standing_job_orders_at_each_when_and_skips_while_its_last_is_open() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        let job_line = add(&mut chat, Kind::Every, "you@desk", "sam", &every_text(600, "check the build"), 1000);
        let job = every_jobs(&chat.lines).pop().expect("a job");
        assert_eq!((job.machine(), job.human, job.agent.as_str(), job.span, job.text.as_str()), ("desk", true, "sam", 600, "check the build"));
        assert!(Kind::Every.hidden() && Line::read(&job_line.write()) == Some(job_line.clone()));
        // not before its first WHEN; then once in it
        assert!(!job_due(&chat.lines, &job, 1599));
        assert!(job_due(&chat.lines, &job, 1600));
        assert_eq!(job.next(1600), 2200);
        let first = add(&mut chat, Kind::Order, "you@desk", "sam", "check the build", 1600);
        assert!(!job_due(&chat.lines, &job, 1700), "given already in this WHEN");
        // still open at the next WHEN: skipped (nothing piles up)
        assert!(!job_due(&chat.lines, &job, 2200));
        add(&mut chat, Kind::Done, "sam", "you@desk", &done_text(&first.id, true, "green"), 2300);
        assert!(job_due(&chat.lines, &job, 2350), "closed: the WHEN it's in may fire");
        assert!(jobs_shown(&every_jobs(&chat.lines), 2350).starts_with(&format!("{}  every 10 min: you@desk orders sam \"check the build\", next in", job.id)));
        // cancelled: gone
        add(&mut chat, Kind::Got, "you@desk", "sam", &job.id, 2400);
        assert!(every_jobs(&chat.lines).is_empty());
        assert_eq!(read_every("0\nx"), None);
    }

    #[test]
    fn reminders_come_due_once() {
        assert_eq!((parse_span("90s"), parse_span("20m"), parse_span("1h30m"), parse_span("2"), parse_span("1d")), (Some(90), Some(1200), Some(5400), Some(120), Some(86400)));
        assert_eq!((parse_span("m"), parse_span("5x"), parse_span("0m"), parse_span("1h3")), (None, None, None, None));
        let mut chat = Chat::load(None);
        let r = put(&mut chat, "sam", Kind::Remind, "sam", &remind_text(1300, "check  the\nbuild"), 100);
        put(&mut chat, "scout", Kind::Remind, "scout", &remind_text(1200, "look again"), 100);
        let list = reminders(&chat.lines);
        assert_eq!(list.iter().map(|r| r.agent.as_str()).collect::<Vec<_>>(), vec!["scout", "sam"], "soonest first");
        assert_eq!(list[1].text, "check the build");
        assert_eq!(reminder_delivered(&list[1], 1300), "[chat: reminder you set 20 min ago] check the build");
        assert_eq!(reminders_shown(&list, "sam", 1000), format!("{}  in 5 min: check the build\n", r.id));
        assert_eq!(reminders_shown(&list, "robin", 1000), "no reminders for robin\n");
        // handed over (or cancelled): a Got line for it, and it's gone
        put(&mut chat, "pingpong", Kind::Got, "sam", &r.id, 1300);
        assert_eq!(reminders(&chat.lines).len(), 1);
        assert!(Kind::Remind.hidden());
    }

    const NOW: u64 = 100 * DAY;

    /// What this machine ("desk") expires at `now`, by id: with 3 and 7 days, nobody working or away.
    fn due(chat: &Chat, now: u64) -> Vec<String> {
        let (t, q) = due_to_expire(&chat.lines, now, 3, 7, &Around { machine: "desk", settled: true, working: &[], away: &[] });
        t.into_iter().map(|t| t.id).chain(q.into_iter().map(|r| r.id)).collect()
    }

    fn expire(chat: &mut Chat, ids: &[String], now: u64) {
        for text in expired_texts(ids) {
            put(chat, "pingpong", Kind::Got, "", &text, now);
        }
    }

    fn state_of(chat: &Chat, id: &str) -> TaskState {
        tasks(&chat.lines).into_iter().find(|t| t.id == id).unwrap().state
    }

    #[test]
    fn a_task_nobody_touches_expires_and_a_live_one_does_not() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let start = NOW - 3 * DAY;
        let old = order(&mut chat, "claude", "sam", start);
        put(&mut chat, "pingpong", Kind::Got, "sam", &old.id, start);
        let named = order(&mut chat, "claude", "sam", start);
        let newest = order(&mut chat, "claude", "sam", start + 5);
        put(&mut chat, "pingpong", Kind::Got, "sam", &newest.id, start + 5);
        assert!(due(&chat, NOW - 1).is_empty(), "not a second early");
        // its agent talks: that's about its newest task; an older one lives on only when it's named
        put(&mut chat, "sam", Kind::Say, "", "still at it", NOW - 100);
        put(&mut chat, "claude", Kind::Say, "", &format!("(task {}) next week", named.id), NOW - 90);
        assert_eq!(due(&chat, NOW), vec![old.id.clone()]);
        assert!(due_to_expire(&chat.lines, NOW, 0, 0, &Around { machine: "desk", settled: true, working: &[], away: &[] }).0.is_empty(), "0: never");

        expire(&mut chat, &[old.id.clone()], NOW);
        assert!(matches!(state_of(&chat, &old.id), TaskState::Done(s, NOW) if s.starts_with("expired")));
        assert!(due(&chat, NOW).is_empty() && !state_of(&chat, &old.id).open() && state_of(&chat, &named.id).open());
        assert!(task_story_shown(&chat.lines, &old.id, false).unwrap().contains("expired"));
        // only pingpong expires anything, and its agent's own word still counts after it
        put(&mut chat, "sam", Kind::Got, "", &format!("{EXPIRED}{}", newest.id), NOW);
        assert!(state_of(&chat, &newest.id).open());
        let (late, _) = task_to_close(&chat.lines, "sam", &format!("{} it works", old.id), NOW + 5).unwrap();
        put(&mut chat, "sam", Kind::Done, "claude", &done_text(&late.id, true, "it works"), NOW + 5);
        assert_eq!(state_of(&chat, &old.id), TaskState::Done("it works".into(), NOW + 5));
    }

    #[test]
    fn what_keeps_a_task_from_expiring() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let start = NOW - 10 * DAY;
        let top = order(&mut chat, "you@desk", "claude", start);
        let part = order(&mut chat, "claude", "sam", start + 1);
        assert_eq!(tasks(&chat.lines).last().unwrap().parent.as_deref(), Some(top.id.as_str()));
        put(&mut chat, "pingpong", Kind::Got, "sam", &part.id, start + 1);
        order(&mut chat, "you@desk", "claude", start + 2);
        put(&mut chat, "sam", Kind::Say, "", "the part goes on", NOW - 10);
        assert!(!due(&chat, NOW).contains(&top.id), "its part moved");
        put(&mut chat, "sam", Kind::Done, "claude", &done_text(&part.id, true, "ok"), NOW - 5);
        assert!(!due(&chat, NOW).contains(&top.id), "its part has just closed");
        assert!(due(&chat, NOW + 3 * DAY).contains(&top.id));

        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let t = order(&mut chat, "claude", "sam", start);
        put(&mut chat, "pingpong", Kind::Got, "sam", &t.id, start);
        let waits = put(&mut chat, "claude", Kind::Order, "robin", &after_text(&t.id, "then this"), start + 1);
        let ask = |working: &[String], away: &[(String, u64)], machine: &str, now: u64| due_to_expire(&chat.lines, now, 3, 7, &Around { machine, settled: true, working, away }).0.into_iter().map(|t| t.id).collect::<Vec<_>>();
        assert_eq!(ask(&[], &[], "desk", NOW), vec![t.id.clone()], "an order waiting on an open task waits");
        assert!(ask(&["sam".into()], &[], "desk", NOW).is_empty(), "at work");
        assert!(ask(&[], &[("sam".into(), NOW - DAY)], "desk", NOW).is_empty(), "out of sight: what it said isn't known here");
        // another machine's: a day later than its own window would (the waiting order named it, a second in)
        let own = start + 1 + 3 * DAY;
        assert_eq!(ask(&[], &[], "desk", own), vec![t.id.clone()]);
        assert!(ask(&[], &[], "laptop", own + DAY - 1).is_empty() && ask(&[], &[], "des", own).is_empty());
        assert_eq!(ask(&[], &[], "laptop", own + DAY), vec![t.id.clone()]);
        // (however old: not in a window just started, whose neighbour is clearing up its own)
        let fresh = |machine: &str| due_to_expire(&chat.lines, NOW, 3, 7, &Around { machine, settled: false, working: &[], away: &[] }).0.len();
        assert_eq!((fresh("laptop"), fresh("desk")), (0, 1));
        // what waited on it is held, and goes the same way
        expire(&mut chat, &[t.id.clone()], NOW);
        let all = tasks(&chat.lines);
        assert!(held_words(&all, &t.id, all.iter().find(|x| x.id == waits.id).unwrap()).contains("was expired"));
        assert_eq!(due(&chat, NOW), vec![waits.id]);
    }

    #[test]
    fn an_old_ready_branch_leaves_the_queue() {
        let mut chat = Chat::load(None);
        let ready = |chat: &mut Chat, branch: &str, at: u64| put(chat, "sam", Kind::Queue, "claude", &queue_text(&QueueLine::Ready { branch: branch.into(), commit: "abc1234".into(), tests: "3 pass".into(), repo: String::new() }), at);
        let old = ready(&mut chat, "page", NOW - 7 * DAY);
        let new = ready(&mut chat, "menu", NOW - 6 * DAY);
        assert_eq!(due(&chat, NOW), vec![old.id.clone()]);
        let (_, gone) = due_to_expire(&chat.lines, NOW, 3, 7, &Around { machine: "desk", settled: true, working: &[], away: &[] });
        let said = expired_words(&[], &gone, 3, 7).unwrap();
        assert_eq!((said[0].0.as_str(), said.len()), ("sam", 1));
        assert!(said[0].2.contains("page at abc1234") && said[0].2.contains("over 7 days"), "{}", said[0].2);
        expire(&mut chat, &[old.id], NOW);
        assert_eq!(merge_queue(&chat.lines).iter().map(|r| r.id.as_str()).collect::<Vec<_>>(), vec![new.id.as_str()]);
        // ready again: back in
        ready(&mut chat, "page", NOW + 1);
        assert_eq!(merge_queue(&chat.lines).len(), 2);
    }

    #[test]
    fn a_clean_up_is_one_line_and_its_ids_fit_the_swap() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        for i in 0..330 {
            order(&mut chat, "claude", "sam", NOW - 20 * DAY + i);
        }
        let (tasks_due, _) = due_to_expire(&chat.lines, NOW, 3, 7, &Around { machine: "desk", settled: true, working: &[], away: &[] });
        assert_eq!(tasks_due.len(), 330);
        let said = expired_words(&tasks_due, &[], 3, 7).unwrap_err();
        assert!(said.contains("330 open tasks") && !said.contains('\n'), "{said}");
        assert_eq!(expired_words(&tasks_due[..EXPIRED_SAID], &[], 3, 7).unwrap().len(), EXPIRED_SAID, "a few are said one by one");
        // (with the longest name a machine is likely to have, too)
        let ids: Vec<String> = tasks_due.iter().map(|t| t.id.replace("desk-", "a-rather-long-machine-name-")).collect();
        for text in expired_texts(&ids) {
            let l = Line { id: ids[0].clone(), time: NOW, from: "pingpong".into(), human: false, kind: Kind::Got, to: String::new(), text };
            assert!(l.kind.hidden());
            assert_eq!(fit(0, l.write().len() + 1, sync_limits(true)), Fit::Add);
            assert!(l.write().len() < sync_limits(true).0, "{}", l.write().len());
            assert_eq!(Line::read(&l.write()).unwrap(), l, "kept in chat.log and sent as it is");
        }
        let ids: Vec<String> = tasks_due.into_iter().map(|t| t.id).collect();
        expire(&mut chat, &ids, NOW);
        assert!(!tasks(&chat.lines).iter().any(|t| t.state.open()));
    }

    #[test]
    fn a_task_whose_agent_has_gone_is_free_for_another() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let t = order(&mut chat, "claude", "sam", NOW);
        let gone: std::collections::HashMap<String, u64> = [("sam".to_string(), NOW + 100)].into();
        assert!(free_tasks(&chat.lines, NOW + 700, &gone, 600).is_empty(), "it never reached sam");
        put(&mut chat, "pingpong", Kind::Got, "sam", &t.id, NOW + 1);
        assert!(free_tasks(&chat.lines, NOW + 699, &gone, 600).is_empty(), "sam may be back in a moment");
        let free = free_tasks(&chat.lines, NOW + 700, &gone, 600);
        assert_eq!(free.len(), 1);
        assert!(free[0].stuck.as_deref().unwrap().starts_with("free: sam"));
        assert!(status_shown(&[AgentStatus { machine: "desk".into(), name: "claude".into(), working: false, task: None, unread: 0, offline: None, usage: None }], &free, NOW + 700, false).contains("pingpong reassign"));
        assert!(free_tasks(&chat.lines, NOW + 2 + STALE_SECS, &gone, 600).is_empty(), "abandoned by then");
        // its giver is told once
        let note = free_note(&chat.lines, &free[0].task).unwrap();
        put(&mut chat, "pingpong", Kind::Blocked, "claude", &blocked_text(&t.id, &note), NOW + 700);
        assert_eq!(free_note(&chat.lines, &free[0].task), None);
        // who may hand it on, and only when its agent has gone
        let (yes, no) = (|_: &str| true, |_: &str| false);
        assert!(task_to_reassign(&chat.lines, "claude", false, &t.id, &yes).is_ok());
        assert!(task_to_reassign(&chat.lines, "you@desk", true, &t.id, &yes).is_ok());
        assert!(task_to_reassign(&chat.lines, "robin", false, &t.id, &yes).unwrap_err().contains("whoever gave it"));
        assert!(task_to_reassign(&chat.lines, "claude", false, &t.id, &no).unwrap_err().contains("still has"));
    }

    #[test]
    fn whoever_gave_a_task_drops_it() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let t = order(&mut chat, "claude", "sam", 100);
        let other = order(&mut chat, "robin", "sam", 110);
        // not someone else's, nor a closed one, nor one that isn't there
        assert!(task_to_drop(&chat.lines, "robin", &t.id).unwrap_err().contains("given by claude"));
        assert!(task_to_drop(&chat.lines, "claude", "desk-0000000000000000-1").is_err());
        // a drop by someone who didn't give it closes nothing
        put(&mut chat, "robin", Kind::Done, "sam", &drop_text(&t.id, "mine now"), 115);
        assert!(tasks(&chat.lines).iter().find(|x| x.id == t.id).unwrap().state.open());
        assert!(task_to_drop(&chat.lines, "claude", &t.id).is_ok());
        let d = put(&mut chat, "claude", Kind::Done, "sam", &drop_text(&t.id, "not needed"), 120);
        assert_eq!(tasks(&chat.lines).iter().find(|x| x.id == t.id).unwrap().state, TaskState::Done("dropped: not needed".into(), 120));
        assert!(task_to_drop(&chat.lines, "claude", &t.id).unwrap_err().contains("closed already"));
        assert_eq!(done_delivered(&d), format!("[chat: dropped by claude] task {} is taken back: stop work on it, and don't close it (not needed)", t.id));
        // the agent's own close still counts as before, and isn't a drop
        close(&mut chat, &other, "sam", true, 130);
        assert!(matches!(tasks(&chat.lines).iter().find(|x| x.id == other.id).unwrap().state, TaskState::Done(..)));
    }

    #[test]
    fn the_person_or_the_lead_dismisses_any_task() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        let a = order(&mut chat, "claude", "sam", 100);
        let b = order(&mut chat, "robin", "probe", 110);
        // not an agent that isn't the lead, nor a task that isn't there
        assert!(task_to_dismiss(&chat.lines, "robin", false, &a.id).unwrap_err().contains("only the person or the lead"));
        assert!(task_to_dismiss(&chat.lines, "", true, "desk-0000000000000000-1").is_err());
        // a dismissal from such an agent closes nothing
        put(&mut chat, "robin", Kind::Done, "sam", &dismiss_text(&a.id, "mine now"), 115);
        assert!(tasks(&chat.lines).iter().find(|x| x.id == a.id).unwrap().state.open());
        // the person closes one neither gave nor holds, and its agent is told to stop
        let d = put(&mut chat, "you@desk", Kind::Done, "sam", &dismiss_text(&a.id, "  stuck   for hours "), 120);
        assert_eq!(tasks(&chat.lines).iter().find(|x| x.id == a.id).unwrap().state, TaskState::Done("dismissed: stuck for hours".into(), 120));
        assert_eq!(done_delivered(&d), format!("[chat: dismissed by you@desk] task {} is dismissed: stop work on it, and don't close it (stuck for hours)", a.id));
        assert!(task_to_dismiss(&chat.lines, "", true, &a.id).unwrap_err().contains("closed already"));
        // and it's gone from the open tasks
        assert!(open_tasks(&chat.lines, 200, &[], &[], 600).iter().all(|o| o.task.id != a.id));
        // the lead dismisses one robin gave
        put(&mut chat, "you@desk", Kind::Lead, "claude", "", 130);
        assert!(task_to_dismiss(&chat.lines, "claude", false, &b.id).is_ok());
        put(&mut chat, "claude", Kind::Done, "probe", &dismiss_text(&b.id, ""), 140);
        assert_eq!(tasks(&chat.lines).iter().find(|x| x.id == b.id).unwrap().state, TaskState::Done("dismissed: ".into(), 140));
    }

    #[test]
    fn a_senders_lines_and_its_older_names() {
        assert_eq!(from_view("from @Scout"), Some("scout".to_string()));
        assert_eq!(from_view("  /from scout "), Some("scout".to_string()));
        assert_eq!(from_view("/from"), None);
        assert_eq!(from_view("from here on we ship"), None, "a sentence isn't a view");
        assert_eq!(from_view("@scout from now"), None);
        let mut chat = Chat::load(None);
        let mut put = |from: &str, human: bool, kind: Kind, to: &str, text: &str| {
            let l = chat.line("desk", from, human, kind, to, text);
            chat.add(l);
        };
        put("laptop-1", false, Kind::Say, "", "before the rename");
        put("you@desk", true, Kind::Rename, "laptop-1", "scout");
        put("scout", false, Kind::Say, "", "after it");
        put("scout", false, Kind::Read, "", "x");
        put("scout", false, Kind::Post, "abc", "a board post");
        put("robin", false, Kind::Say, "", "someone else");
        put("you@laptop", true, Kind::Say, "", "from the other machine");
        let texts = |name: &str| lines_by(&chat.lines, name).iter().map(|&i| chat.lines[i].text.clone()).collect::<Vec<_>>();
        assert_eq!(texts("@Scout"), vec!["before the rename", "after it"], "its old name counts; ticks and board posts don't");
        assert_eq!(texts("you"), vec!["scout", "from the other machine"], "the person, from either machine");
        assert_eq!(texts("you@laptop"), vec!["from the other machine"]);
        assert!(texts("nobody").is_empty());
        assert_eq!(former_names(&chat.lines, "scout"), vec!["scout", "laptop-1"]);
    }

    #[test]
    fn only_the_real_window_acts_for_the_agents() {
        assert!(may_act_for_agents(false, false, false));
        assert!(!may_act_for_agents(true, false, false), "staging");
        assert!(!may_act_for_agents(false, true, false), "settings of its own beside the real window");
        assert!(!may_act_for_agents(false, false, true), "a second window on the same folder");
    }

    #[test]
    fn the_box_says_where_a_line_goes() {
        assert!(box_hint("", None, false).starts_with("No agent is running yet"));
        assert!(box_hint("", Some("uxa"), true).ends_with("anything else goes to uxa as a task"));
        assert!(box_hint("", None, true).ends_with("is shown to everyone, and no agent is given it"));
        assert_eq!(box_hint("ship it", Some("uxa"), true), "Enter gives uxa this as a task (nobody is tagged, so it goes to uxa: Settings, Untagged messages)");
        assert!(box_hint("ship it", None, true).starts_with("Enter shows this to everyone"));
        assert_eq!(box_hint("@kite @wren look", Some("uxa"), true), "Enter gives kite, wren this as a task");
        assert_eq!(box_hint("/kill @kite", None, true), "Enter asks you first, then ends kite's session");
        assert_eq!(box_hint("/stop", None, true), "/stop @name: interrupts what that agent is doing");
        assert!(box_hint("/", None, true).contains("/kill @name ends a session (asks first)"));
        assert_eq!(box_hint("from @kite", None, true), "Enter shows only what kite wrote (nothing is sent)");
    }

    #[test]
    fn the_shared_files_newest_first() {
        let mut chat = Chat::load(None);
        let a = stored_name("notes.md", 0x10 * 1_000_000_000);
        let b = stored_name("town.png", 0x20 * 1_000_000_000);
        let gone = stored_name("old.zip", 0x05 * 1_000_000_000);
        for (who, stored, at) in [("robin", &a, 100), ("you@desk", &b, 300), ("probe", &gone, 50)] {
            let mut l = chat.line("desk", who, who.starts_with("you@"), Kind::File, "", &file_text(stored, 2048, "a caption"));
            l.time = at;
            chat.add(l);
        }
        // a screenshot: in the folder, no chat line; and a stray file that isn't ours
        let shot = stored_name("screen-desk.png", 200 * 1_000_000_000);
        let present = vec![(a.clone(), 2048), (b.clone(), 2048), (shot.clone(), 9000), ("desktop.ini".to_string(), 10)];
        let list = shared_files(&chat.lines, &present);
        assert_eq!(list.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), vec!["town.png", "screen-desk.png", "notes.md"], "newest first; a file not here is left out, so is one that isn't ours");
        assert_eq!((list[0].from.as_str(), list[0].caption.as_str(), list[0].time), ("you@desk", "a caption", 300));
        assert_eq!((list[1].from.as_str(), list[1].time, list[1].size), ("", 200, 9000));
        assert_eq!(stored_time(&shot), Some(200));
        assert_eq!(stored_time("not-ours"), None);
        assert_eq!((file_kind("Town.PNG"), file_kind("notes.md"), file_kind("pingpong.apk"), file_kind("chime.wav"), file_kind("README")), (FileKind::Picture, FileKind::Document, FileKind::Package, FileKind::Other, FileKind::Other));
    }

    #[test]
    fn status_as_text_and_json() {
        let mut chat = Chat::load(None);
        let t = order(&mut chat, "claude", "sam", 1000);
        let rows = vec![
            AgentStatus { name: "sam".into(), machine: "laptop".into(), working: true, task: open_task(&chat.lines, "sam"), unread: 2, offline: None, usage: Some(crate::usage::Usage { context: 150_000, limit: 200_000, out: 1_234_567, working: 2_600 }) },
            AgentStatus { name: "desk-1".into(), machine: "desk".into(), working: false, task: None, unread: 0, offline: None, usage: None },
        ];
        let running = vec![("laptop".to_string(), "sam".to_string()), ("desk".to_string(), "desk-1".to_string())];
        let open = open_tasks(&chat.lines, 1130, &running, &["sam".to_string()], 900);
        let text = status_shown(&rows, &open, 1130, false);
        assert!(text.contains(&format!("sam (on laptop)  working  task {} from claude, 2 min ago, given  2 unread\n      \"task for sam\"\n      75% full of 200k, 1.2M out, 43 min working today\n", t.id)), "{text}");
        assert!(text.contains("desk-1 (on desk)  idle  no open task  0 unread"));
        assert!(!text.contains("stuck"), "{text}");
        let json = status_shown(&rows, &open, 1130, true);
        assert_eq!(json, format!("{{\"agents\":[{{\"name\":\"sam\",\"machine\":\"laptop\",\"working\":true,\"task\":{{\"id\":\"{}\",\"from\":\"claude\",\"age\":130,\"state\":\"given\",\"text\":\"task for sam\",\"last\":130,\"stuck\":null}},\"unread\":2,\"open\":1,\"offline\":null,\"usage\":{{\"context\":150000,\"limit\":200000,\"percent\":75,\"out\":1234567,\"working\":2600}}}},{{\"name\":\"desk-1\",\"machine\":\"desk\",\"working\":false,\"task\":null,\"unread\":0,\"open\":0,\"offline\":null,\"usage\":null}}],\"stuck\":[]}}\n", t.id));
        // an agent whose machine is out of sight: listed, with since when
        let away = vec![AgentStatus { name: "scout".into(), machine: "laptop".into(), working: false, task: None, unread: 0, offline: Some(1000), usage: None }];
        assert!(status_shown(&away, &[], 1130, false).starts_with(&format!("agents:\n  scout (on laptop)  OFFLINE since {}  no open task\n", chat_time(1000))));
        assert!(status_shown(&away, &[], 1130, true).contains(&format!("\"offline\":\"{}\"", chat_time(1000))));
        // ten minutes on, never taken: stuck, in the text and the JSON
        let open = open_tasks(&chat.lines, 1000 + NEVER_TAKEN_SECS, &running, &[], 900);
        let text = status_shown(&rows, &open, 1000 + NEVER_TAKEN_SECS, false);
        assert!(text.contains("STUCK: given, never taken") && text.contains("stuck (1):"), "{text}");
        let json = status_shown(&rows, &open, 1000 + NEVER_TAKEN_SECS, true);
        assert!(json.contains(&format!("\"stuck\":[{{\"id\":\"{}\",\"agent\":\"sam\",\"machine\":\"laptop\",\"from\":\"claude\",\"age\":600,\"reason\":\"given, never taken\",\"text\":\"task for sam\"}}]", t.id)), "{json}");
        assert_eq!(json_str("a \"q\"\\ \n\u{1}"), "\"a \\\"q\\\"\\\\ \\n\\u0001\"");
        assert_eq!(status_shown(&[], &[], 0, false), "agents: none running\n");
        assert_eq!(age(59), "59 s");
        assert_eq!(age(7500), "2 h 5 min");
    }

    #[test]
    fn waiting_messages_and_what_wait_hears() {
        let mut chat = Chat::load(None);
        let a = order(&mut chat, "claude", "sam", 100);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "sam", &a.id);
        chat.add(got);
        let b = order(&mut chat, "you@desk", "sam", 110);
        let got = chat.line("desk", "pingpong", false, Kind::Got, "desk-1, sam", &b.id);
        chat.add(got);
        assert_eq!(waiting_for(&chat.lines, "sam"), 2);
        let mark = chat.lines.len();
        assert!(heard_from(&chat.lines, mark, "sam").is_none());
        let read = chat.line("desk", "sam", false, Kind::Read, "", &a.id);
        chat.add(read);
        assert_eq!(waiting_for(&chat.lines, "sam"), 0);
        assert!(heard_from(&chat.lines, mark, "sam").is_none(), "reading isn't saying anything");
        let other = chat.line("desk", "desk-1", false, Kind::Say, "", "me");
        chat.add(other);
        close(&mut chat, &a, "sam", true, 200);
        assert_eq!(heard_from(&chat.lines, mark, "sam").unwrap().kind, Kind::Done);
        let said = chat.line("desk", "sam", false, Kind::Say, "", "done, see above");
        chat.add(said);
        assert_eq!(heard_from(&chat.lines, chat.lines.len() - 1, "sam").unwrap().text, "done, see above");
    }

    fn forum(chat: &mut Chat, from: &str, kind: Kind, to: &str, text: &str, time: u64) -> Line {
        let mut l = chat.line("desk", from, from.starts_with("you@"), kind, to, text);
        l.time = time;
        chat.add(l.clone());
        l
    }

    #[test]
    fn forum_lines_survive_their_file() {
        let mut chat = Chat::load(None);
        for (kind, to, text) in [(Kind::Category, "", "Ideas"), (Kind::Topic, "Projects", &topic_text("Two  panels\n", "first post\nwith lines") as &str), (Kind::Post, "desk-1-2", "a reply"), (Kind::Mark, "desk-1-2", "pin")] {
            let l = chat.line("desk", "you@desk", true, kind, to, text);
            assert_eq!(Line::read(&l.write()), Some(l.clone()));
            assert!(kind.hidden() && kind.forum());
        }
        assert_eq!(read_topic(&topic_text("Two  panels\n", "first post\nwith lines")), ("Two panels".to_string(), "first post\nwith lines".to_string()));
        assert_eq!(short_ref("desk-18ecb228cdcdac27-19"), short_ref("desk-18ecb228cdcdac27-19"));
        assert_eq!(short_ref("x").len(), 5);
        assert_ne!(short_ref("a"), short_ref("b"));
    }

    #[test]
    fn the_news_for_the_phone_app() {
        let mut chat = Chat::load(None);
        let mut add = |from: &str, human: bool, kind: Kind, to: &str, text: &str| {
            let l = chat.line("desk", from, human, kind, to, text);
            chat.add(l.clone());
            l
        };
        add("claude", false, Kind::Say, "", "@you before the app looked");
        let since = 1;
        let ask = add("sam", false, Kind::Ask, "you", &ask_text("Ship\tit?\nnow", &["yes".to_string(), "no".to_string()]));
        let tag = add("claude", false, Kind::Say, "", "@you a look\tplease");
        add("claude", false, Kind::Say, "", "@everyone stand up");
        add("you@desk", true, Kind::Say, "", "@you my own");
        add("claude", false, Kind::Say, "", "'@you' only mentioned, and @sam");
        let order = add("claude", false, Kind::Order, "desk-1", "a task");
        let task = tasks(&chat.lines).into_iter().find(|t| t.id == order.id).unwrap();
        let stuck = vec![OpenTask { task: task.clone(), machine: "desk".into(), last: 0, stuck: Some("given, never taken".into()) }, OpenTask { task, machine: "desk".into(), last: 0, stuck: None }];
        let news = news_text("0.11.1", &chat.lines, since, &stuck);
        let lines: Vec<&str> = news.lines().collect();
        assert_eq!(lines[0], "version\t0.11.1");
        assert_eq!(lines[1], format!("next\t{}", chat.lines.len()));
        assert!(lines.iter().all(|l| l.split('\t').count() <= 4), "{news}");
        assert!(lines.contains(&format!("ask\t{}\tsam\tShip it? now", ask.id).as_str()), "{news}");
        assert!(lines.contains(&format!("tag\t{}\tclaude\t@you a look please", tag.id).as_str()), "{news}");
        assert_eq!(lines.iter().filter(|l| l.starts_with("tag\t")).count(), 2, "@you and @everyone since N; not before it, not the user's own, not a quoted one: {news}");
        assert_eq!(lines.iter().filter(|l| l.starts_with("stuck\t")).count(), 1);
        assert!(lines.iter().any(|l| l.starts_with("stuck\t") && l.contains("desk-1\tgiven, never taken: a task")), "{news}");
        let _ = ask;
        // (since past the end: nothing is a tag, and nothing breaks)
        assert!(!news_text("0.11.1", &chat.lines, 10_000, &[]).contains("tag\t"));
    }

    #[test]
    fn what_needs_you_is_one_list_oldest_first() {
        let mut chat = Chat::load(None);
        tasks_began(&mut chat);
        assert_eq!(needs_shown(&needs(&chat.lines, &[]), 1000, false), "nothing needs you\n");
        assert_eq!(needs_shown(&[], 1000, true), "{\"needs\":[]}\n");
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let q = put(&mut chat, "sam", Kind::Ask, "you", &ask_text("ship it?", &["yes".to_string(), "no".to_string()]), 300);
        let r = put(&mut chat, "probe", Kind::Ask, ROOT_TO, &root_ask_text("desk", &w(&["systemctl", "restart", "tailscaled"])), 200);
        put(&mut chat, "scout", Kind::Queue, "claude", &queue_text(&QueueLine::Ready { branch: "tools-a".into(), commit: "abc1234".into(), tests: "102 pass".into(), repo: String::new() }), 400);
        let t = order(&mut chat, "claude", "eddie", 100);
        // (stuck comes from the overview's list as it is; one that isn't stuck isn't listed)
        let fine = order(&mut chat, "claude", "pink", 150);
        let open = [
            OpenTask { task: tasks(&chat.lines).into_iter().find(|x| x.id == t.id).unwrap(), machine: "desk".into(), last: 100, stuck: Some("given, never taken".into()) },
            OpenTask { task: tasks(&chat.lines).into_iter().find(|x| x.id == fine.id).unwrap(), machine: "desk".into(), last: 150, stuck: None },
        ];
        let all = needs(&chat.lines, &open);
        assert_eq!(all.iter().map(|n| n.kind).collect::<Vec<_>>(), ["stuck", "root", "question", "merge"]);
        assert_eq!(all[0].settle, format!("pingpong dismiss {}", t.id));
        assert_eq!(all[1].id, r.id);
        assert_eq!(all[2].text, "ship it? (yes / no)");
        assert_eq!(all[3].settle, "pingpong merged tools-a [NOTE], or pingpong sendback tools-a WHY");
        let text = needs_shown(&all, 1000, false);
        assert!(text.starts_with("15 min ago  stuck from eddie: given, never taken: "), "{text}");
        assert!(text.ends_with("4 things need you\n"), "{text}");
        let json = needs_shown(&all, 1000, true);
        assert!(json.contains(&format!("{{\"kind\":\"question\",\"id\":\"{}\",\"from\":\"sam\",\"age\":700,\"text\":\"ship it? (yes / no)\",\"settle\":\"answer it in the window's yellow bar, or on the phone\"}}", q.id)), "{json}");
        // an answered question leaves the list
        put(&mut chat, "you@desk", Kind::Answer, "sam", &answer_text(&q.id, "yes"), 500);
        assert!(needs(&chat.lines, &open).iter().all(|n| n.id != q.id));
    }

    #[test]
    fn root_asks_show_the_exact_command() {
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        assert!(root_words(&w(&["apt-get", "install", "-y", "zenity"])).is_ok());
        assert!(root_words(&[]).is_err());
        assert!(root_words(&w(&["-u", "bob", "ls"])).is_err(), "no sudo options in front");
        assert!(root_words(&w(&["sh", "-c", "a\nb"])).is_err(), "no line breaks");
        assert!(root_words(&w(&["ls", ""])).is_err());
        assert!(root_words(&w(&["rm", "/tmp/\u{202E}txt.hs"])).is_err(), "no right-to-left override");
        assert!(root_words(&w(&["ls", "a\u{200B}b"])).is_err(), "no zero-width space");
        assert!(root_words(&w(&["ls", "/home/zoë"])).is_ok(), "other letters are fine");
        assert!(root_words(&w(&["echo", &"x".repeat(400)])).is_err(), "not so long its end is out of sight");
        assert_eq!(root_shown(&w(&["sh", "-c", "echo it's here", "/tmp/a b"])), "sh -c 'echo it'\\''s here' '/tmp/a b'");
        assert_eq!(root_dialog_command(&w(&["sh", "-c", "echo hi"])), "sh -c echo hi");
        let mut chat = Chat::load(None);
        let l = chat.line("desk", "sam", false, Kind::Ask, ROOT_TO, &root_ask_text("desk", &w(&["systemctl", "restart", "tailscaled"])));
        assert!(is_root_ask(&l));
        assert_eq!(read_ask(&l.text), ("Run as root on desk: systemctl restart tailscaled".to_string(), vec!["run".to_string(), "refuse".to_string()]));
        let plain = chat.line("desk", "sam", false, Kind::Ask, "you", &ask_text("ok?", &["yes".to_string()]));
        assert!(!is_root_ask(&plain));
    }

    /// A folder for a test of its own, emptied.
    #[cfg(unix)]
    fn test_dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pp-test-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[cfg(unix)]
    fn executable(path: &std::path::Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
    }

    #[test]
    fn the_lead_answers_a_root_command_only_after_the_wait_and_never_its_own() {
        let w = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<String>>();
        let mut chat = Chat::load(None);
        let mut ask = chat.line("desk", "sam", false, Kind::Ask, ROOT_TO, &root_ask_text("desk", &w(&["apt-get", "update"])));
        ask.time = 1000;
        let wait = 600;
        // before the time is up: refused
        assert!(root_lead_may(&ask, "claude", "claude", "run", "the update is needed", 1000 + 599, wait, "desk").unwrap_err().contains("min more"));
        // after it: the lead may, either way, with a reason
        assert_eq!(root_lead_may(&ask, "claude", "claude", "run", "the update is needed", 1000 + 600, wait, "desk"), Ok(()));
        assert_eq!(root_lead_may(&ask, "claude", "claude", "refuse", "not now", 1000 + 600, wait, "desk"), Ok(()));
        // not without a reason, nor another choice
        assert!(root_lead_may(&ask, "claude", "claude", "run", "  ", 2000, wait, "desk").is_err());
        assert!(root_lead_may(&ask, "claude", "claude", "yes", "why", 2000, wait, "desk").is_err());
        // only the lead; with none, nobody
        assert!(root_lead_may(&ask, "claude", "robin", "run", "why", 2000, wait, "desk").unwrap_err().contains("isn't the lead"));
        assert!(root_lead_may(&ask, "", "claude", "run", "why", 2000, wait, "desk").is_err());
        // never the agent that asked, lead or not: its own waits for the user
        assert!(root_lead_may(&ask, "sam", "sam", "run", "why", 2000, wait, "desk").unwrap_err().contains("its own"));
        // only on the machine it was asked on, and only a root ask
        assert!(root_lead_may(&ask, "claude", "claude", "run", "why", 2000, wait, "laptop").is_err());
        let plain = chat.line("desk", "sam", false, Kind::Ask, "you", &ask_text("ok?", &["run".to_string()]));
        assert!(root_lead_may(&plain, "claude", "claude", "run", "why", u64::MAX, wait, "desk").is_err());
    }

    /// Stand-ins for sudoplz's chain, in `d`: "sudoplz" turns into "sudo -k -A WORDS" in place (as the
    /// real one does), "sudo" starts "askpass" as a child and runs the words (as the user, of course)
    /// only on its yes, and "askpass" asks zenity the way sudoplz's does. `mangle`: sudoplz splits
    /// its words at spaces first, so the dialog shows the same line but sudo gets other words.
    /// "other/zenity", the "real" dialog, says no (7): a real one never opens in a test.
    #[cfg(unix)]
    fn sudo_chain(d: &std::path::Path, mangle: bool) -> (PathBuf, String) {
        let other = d.join("other");
        std::fs::create_dir_all(&other).unwrap();
        executable(&other.join("zenity"), "#!/bin/sh\nexit 7\n");
        let split = if mangle { "set -- $*\n" } else { "" };
        executable(&d.join("sudoplz"), &format!("#!/bin/sh\n{split}exec /bin/sh {}/sudo -k -A \"$@\"\n", d.display()));
        executable(&d.join("sudo"), &format!("#!/bin/sh\nshift 2\n{}/askpass \"$*\" || {{ echo refused >&2; exit 1; }}\necho \"stand-in root: $*\"\n", d.display()));
        executable(&d.join("askpass"), "#!/bin/sh\nzenity --question --title=Sudo \"--text=Administrator privileges requested\n\nUser: me\nHost: test\nCommand: $1\n\nDo you want to allow this?\" --ok-label=Allow\n");
        (d.join("sudoplz"), format!("{}:/usr/bin:/bin", other.display()))
    }

    #[cfg(unix)]
    #[test]
    fn an_approved_root_command_runs_once_through_sudoplz() {
        let d = test_dir("rootrun");
        let (sudoplz, path) = sudo_chain(&d, false);
        let words: Vec<String> = ["sh", "-c", "echo a  b", "x"].iter().map(|s| s.to_string()).collect();
        let (code, out, taken) = root_run_with(&sudoplz, &d, &path, &words).unwrap();
        assert_eq!((code, out.trim(), taken), (0, "stand-in root: sh -c echo a  b x", true));
        // its own folder is gone afterwards: nothing is left for a later run to find
        assert!(!std::fs::read_dir(&d).unwrap().any(|e| e.unwrap().file_name().to_string_lossy().starts_with("pingpong-root-")));
        assert!(root_run_with(&sudoplz, &d, &path, &["-k".to_string()]).is_err(), "no sudo options");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_stand_in_says_yes_only_to_sudo_running_exactly_those_words() {
        let d = test_dir("rootmangle");
        // the dialog shows "sh -c echo hi" either way, but sudo was given other words: the real
        // dialog is asked (and here says no)
        let (sudoplz, path) = sudo_chain(&d, true);
        let words: Vec<String> = ["sh", "-c", "echo hi"].iter().map(|s| s.to_string()).collect();
        let (code, out, taken) = root_run_with(&sudoplz, &d, &path, &words).unwrap();
        assert_eq!((code, out.trim(), taken), (1, "refused", false));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn the_stand_in_says_no_to_anyone_else() {
        // asked by a process that isn't the sudo pingpong started (here: this test), with a ticket for
        // the same command: the real dialog's answer, and the ticket kept
        let d = test_dir("rootother");
        let (_, path) = sudo_chain(&d, false);
        executable(&d.join("zenity"), ROOT_ZENITY);
        let ticket = d.join("ticket");
        std::fs::write(&ticket, format!("{}\napt-get\nupdate", std::process::id())).unwrap();
        let code = Command::new(d.join("zenity")).args(["--question", "--text=Command: apt-get update"])
            .env("PATH", format!("{}:{path}", d.display())).env("PINGPONG_ROOT_TICKET", &ticket).status().unwrap().code();
        assert_eq!(code, Some(7));
        assert!(ticket.exists());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn threads_sit_under_threads() {
        let mut chat = Chat::load(None);
        let big = forum(&mut chat, "claude", Kind::Topic, "Projects", &topic_text("pingpong", "the whole"), 10);
        let part = forum(&mut chat, "sam", Kind::Topic, "General", &topic_text("0.10 batch", "a part"), 20);
        let bit = forum(&mut chat, "robin", Kind::Topic, "Projects", &topic_text("phone page", "a bit"), 30);
        let other = forum(&mut chat, "desk-1", Kind::Topic, "Projects", &topic_text("renders", "elsewhere"), 40);
        // old logs: everything on top
        assert!(threads(&chat.lines).iter().all(|t| t.parent.is_none()));
        // the author puts its own under another; the thread takes the parent's category
        forum(&mut chat, "sam", Kind::Mark, &part.id, &format!("under\n{}", big.id), 50);
        // someone else's (not the lead, not the person): ignored
        forum(&mut chat, "sam", Kind::Mark, &bit.id, &format!("under\n{}", part.id), 51);
        let all = threads(&chat.lines);
        let find = |all: &[Thread], id: &str| all.iter().find(|t| t.id == id).cloned().unwrap();
        assert_eq!(find(&all, &part.id).parent.as_deref(), Some(big.id.as_str()));
        assert_eq!(find(&all, &part.id).category, "Projects");
        assert_eq!(find(&all, &bit.id).parent, None);
        // the lead may, and a third level holds
        forum(&mut chat, "you@desk", Kind::Lead, "claude", "", 52);
        forum(&mut chat, "claude", Kind::Mark, &bit.id, &format!("under\n{}", part.id), 53);
        let all = threads(&chat.lines);
        assert_eq!(find(&all, &bit.id).parent.as_deref(), Some(part.id.as_str()));
        assert_eq!(under_count(&all, &big.id), 2);
        assert!(is_under(&all, &bit.id, &big.id) && !is_under(&all, &big.id, &bit.id));
        // the parent's activity counts what's under it: big (10) comes before renders (40) once bit has a reply
        forum(&mut chat, "robin", Kind::Post, &bit.id, "news", 60);
        let all = threads(&chat.lines);
        assert_eq!(all[0].id, big.id);
        // the tree: big, the part under it, the bit under that, then renders
        let refs: Vec<&Thread> = all.iter().filter(|t| t.category == "Projects").collect();
        let tree: Vec<(String, usize)> = as_tree(&refs).into_iter().map(|(t, d)| (t.title.clone(), d)).collect();
        assert_eq!(tree, vec![("pingpong".into(), 0), ("0.10 batch".into(), 1), ("phone page".into(), 2), ("renders".into(), 0)]);
        // never under itself or one of its own: ignored
        forum(&mut chat, "you@desk", Kind::Mark, &big.id, &format!("under\n{}", bit.id), 61);
        forum(&mut chat, "you@desk", Kind::Mark, &other.id, &format!("under\n{}", other.id), 62);
        let all = threads(&chat.lines);
        assert_eq!(find(&all, &big.id).parent, None);
        assert_eq!(find(&all, &other.id).parent, None);
        // shown by board and board read
        let shown = board_shown(&chat.lines, &Default::default(), "you", 100, None);
        assert!(shown.contains(&format!("  #{}  pingpong  (by claude, 1 post, last 1 min ago, 1 unread, 2 under it)", short_ref(&big.id))), "{shown}");
        assert!(shown.contains(&format!("          #{}  phone page", short_ref(&bit.id))), "{shown}");
        let read = thread_shown(&find(&all, &part.id), &all, true);
        assert!(read.contains(&format!("under #{}  pingpong", short_ref(&big.id))) && read.contains("1 thread under it:") && read.contains("phone page"), "{read}");
        // back on top; and a deleted parent leaves its children on top
        forum(&mut chat, "you@desk", Kind::Mark, &bit.id, "under", 70);
        forum(&mut chat, "you@desk", Kind::Mark, &big.id, "delete", 71);
        let all = threads(&chat.lines);
        assert_eq!(find(&all, &bit.id).parent, None);
        assert_eq!(find(&all, &part.id).parent, None);
        assert_eq!(find(&all, &part.id).category, "General");
    }

    #[test]
    fn categories_threads_and_posts() {
        let mut chat = Chat::load(None);
        forum(&mut chat, "sam", Kind::Category, "", "  Ideas  for  later ", 1);
        forum(&mut chat, "claude", Kind::Category, "", "ideas for LATER", 2);
        forum(&mut chat, "claude", Kind::Category, "", "Projects", 3);
        assert_eq!(categories(&chat.lines), vec!["Rules", "Projects", "Reference", "Tasks", "General", "Ideas for later"]);
        let a = forum(&mut chat, "sam", Kind::Topic, "projects", &topic_text("Forum", "the plan"), 10);
        let b = forum(&mut chat, "claude", Kind::Topic, "nowhere", &topic_text("Lunch", "soup"), 20);
        forum(&mut chat, "claude", Kind::Post, &a.id, "looks good", 30);
        forum(&mut chat, "claude", Kind::Post, "no-such-thread", "lost", 31);
        let all = threads(&chat.lines);
        // newest activity first; an unknown category is General; a post to no thread is left out
        assert_eq!(all.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["Forum", "Lunch"]);
        assert_eq!((all[0].category.as_str(), all[1].category.as_str()), ("Projects", "General"));
        assert_eq!(all[0].posts.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["the plan", "looks good"]);
        assert_eq!(all[0].last(), 30);
        // pinned goes first; an agent's pin or close counts for nothing
        forum(&mut chat, "claude", Kind::Mark, &b.id, "close", 40);
        forum(&mut chat, "you@desk", Kind::Mark, &b.id, "pin", 41);
        let all = threads(&chat.lines);
        assert_eq!(all[0].title, "Lunch");
        assert!(all[0].pinned && !all[0].closed);
        forum(&mut chat, "you@desk", Kind::Mark, &b.id, "close", 42);
        forum(&mut chat, "you@desk", Kind::Mark, &b.id, "unpin", 43);
        let all = threads(&chat.lines);
        assert_eq!(all[1].title, "Lunch");
        assert!(all[1].closed && !all[1].pinned);
        // found by id, #short name, title, or the start of one title
        assert_eq!(find_thread(&all, &a.id).unwrap().title, "Forum");
        assert_eq!(find_thread(&all, &format!("#{}", short_ref(&b.id))).unwrap().title, "Lunch");
        assert_eq!(find_thread(&all, "forum").unwrap().title, "Forum");
        assert_eq!(find_thread(&all, "lun").unwrap().title, "Lunch");
        assert!(find_thread(&all, "").is_none() && find_thread(&all, "nothing").is_none());
    }

    #[test]
    fn the_old_board_carries_over_once() {
        let mut chat = Chat::load(None);
        assert!(carried_over(&chat.lines).is_empty());
        forum(&mut chat, "you@desk", Kind::Board, "", &board_join("old rule", "old plan"), 5);
        forum(&mut chat, "you@desk", Kind::Board, "", &board_join("tag people\nask first", "taking X"), 6);
        let lines = carried_over(&chat.lines);
        // both machines make the same lines: each is taken once
        assert_eq!(lines, carried_over(&chat.lines));
        for l in lines.clone() {
            assert!(chat.add(l));
        }
        for l in lines {
            assert!(!chat.add(l));
        }
        let all = threads(&chat.lines);
        let rules = rules_thread(&all).unwrap();
        assert_eq!((rules.title.as_str(), rules.category.as_str(), rules.pinned), ("General rules", "Rules", true));
        assert_eq!(rules.posts[0].text, "tag people\nask first");
        let project = project_thread(&all).unwrap();
        assert_eq!((project.title.as_str(), project.posts[0].text.as_str()), ("Current project", "taking X"));
        // `board add` goes to the open "Current project", else the newest open thread in Projects
        forum(&mut chat, "you@desk", Kind::Mark, &project.id, "close", 7);
        let newer = forum(&mut chat, "sam", Kind::Topic, "Projects", &topic_text("Forum", "x"), 8);
        assert_eq!(project_thread(&threads(&chat.lines)).unwrap().id, newer.id);
    }

    #[test]
    fn what_has_been_read() {
        let mut chat = Chat::load(None);
        let t = forum(&mut chat, "claude", Kind::Topic, "General", &topic_text("Hi", "one"), 1);
        forum(&mut chat, "sam", Kind::Post, &t.id, "two", 2);
        forum(&mut chat, "claude", Kind::Post, &t.id, "three", 3);
        let all = threads(&chat.lines);
        assert_eq!(unread_posts(&all[0], 0, "sam"), 2, "one's own posts don't count");
        assert_eq!(unread_posts(&all[0], 2, "sam"), 1);
        let mut seen = std::collections::HashMap::new();
        seen.insert(("sam".to_string(), t.id.clone()), 2);
        seen.insert(("you".to_string(), t.id.clone()), 3);
        assert_eq!(read_seen(&write_seen(&seen)), seen);
        let shown = board_shown(&chat.lines, &seen, "sam", 100, None);
        assert!(shown.contains("General  (1 unread)"), "{shown}");
        assert!(shown.contains(&format!("#{}  Hi  (by claude, 3 posts, last 1 min ago, 1 unread)", short_ref(&t.id))), "{shown}");
        assert!(shown.starts_with("Rules\nProjects\nReference\nTasks\n"));
        assert!(thread_shown(&all[0], &[], true).contains("--- sam, "));
    }

    #[test]
    fn old_orders_absent_agents_and_stale_tasks() {
        let h = 3600;
        let mut chat = Chat::load(None);
        // before tasks began: only each agent's newest order counts
        let a1 = order(&mut chat, "claude", "sam", h);
        let a2 = order(&mut chat, "claude", "sam", 2 * h);
        let gone = order(&mut chat, "claude", "claudejr", 2 * h);
        let b0 = order(&mut chat, "claude", "desk-1", 2 * h);
        close(&mut chat, &b0, "desk-1", true, 3 * h); // (the conversation's first Done line: tasks began)
        let b1 = order(&mut chat, "claude", "desk-1", 4 * h);
        let b2 = order(&mut chat, "you@desk", "desk-1", 5 * h);
        let ids = |chat: &Chat| tasks(&chat.lines).iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        // (b0 came before too, and isn't desk-1's newest)
        assert_eq!(ids(&chat), vec![a2.id.clone(), gone.id.clone(), b1.id.clone(), b2.id.clone()]);
        assert!(!ids(&chat).contains(&b0.id));
        assert!(!ids(&chat).contains(&a1.id));
        // a name that isn't running is left out; old open ones without a word are stale, at the bottom
        let running = vec!["sam".to_string(), "desk-1".to_string()];
        let now = 16 * h + h / 2; // (b1, given at 4 h, is 12.5 h old; b2, at 5 h, 11.5 h)
        let (list, old) = board_tasks(&chat.lines, now, Some(&running));
        assert_eq!(list.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), vec![b2.id.clone()]);
        assert_eq!(old.iter().map(|t| t.id.clone()).collect::<Vec<_>>(), vec![b1.id.clone(), a2.id.clone()], "newest first");
        let task = |id: &str| tasks(&chat.lines).into_iter().find(|t| t.id == id).unwrap();
        assert!(stale(&chat.lines, &task(&a2.id), now) && !stale(&chat.lines, &task(&b2.id), now));
        // a word from the agent since the task was given keeps it from going stale
        let said = chat.line("desk", "sam", false, Kind::Say, "", "still on it");
        let mut said = said;
        said.time = 6 * h;
        chat.add(said);
        assert!(!stale(&chat.lines, &tasks(&chat.lines)[0], now));
        // status and the health check look at the newest task that isn't stale
        assert_eq!(current_task(&chat.lines, "desk-1", now).unwrap().id, b2.id);
        assert_eq!(current_task(&chat.lines, "desk-1", 16 * h), Some(tasks(&chat.lines).into_iter().find(|t| t.id == b2.id).unwrap()));
        assert!(current_task(&chat.lines, "desk-1", 30 * h).is_none());
        assert_eq!(open_task(&chat.lines, "desk-1").unwrap().id, b2.id, "pingpong done still finds it");
    }

    #[test]
    fn at_most_five_stale_tasks_are_listed() {
        let mut chat = Chat::load(None);
        let first = order(&mut chat, "claude", "x", 0);
        close(&mut chat, &first, "x", true, 1);
        let ids: Vec<String> = (0..8).map(|k| order(&mut chat, "claude", "sam", 10 + k).id).collect();
        let old: Vec<Task> = ids.iter().map(|id| tasks(&chat.lines).into_iter().find(|t| &t.id == id).unwrap()).collect();
        let shown = stale_shown(&old.iter().rev().cloned().collect::<Vec<_>>(), 100 * 3600);
        assert_eq!(shown.len(), STALE_SHOWN + 1);
        assert!(shown[0].starts_with("abandoned: sam from claude, "));
        assert_eq!(shown.last().unwrap(), "... and 3 older");
        assert_eq!(stale_shown(&old[..2], 100 * 3600).len(), 2);
    }

    #[test]
    fn edits_renames_moves_and_deletes() {
        let mut chat = Chat::load(None);
        let t = forum(&mut chat, "sam", Kind::Topic, "Projects", &topic_text("Forum", "first"), 10);
        let r1 = forum(&mut chat, "sam", Kind::Post, &t.id, "mine", 11);
        let r2 = forum(&mut chat, "claude", Kind::Post, &t.id, "theirs", 12);
        // an agent edits only its own posts; the person edits any; the newest edit stands, with its time
        forum(&mut chat, "sam", Kind::Edit, &r2.id, "not allowed", 20);
        forum(&mut chat, "sam", Kind::Edit, &t.id, "first, fixed", 21);
        forum(&mut chat, "you@desk", Kind::Edit, &r2.id, "theirs, tidied", 22);
        let th = &threads(&chat.lines)[0];
        assert_eq!(th.posts.iter().map(|p| (p.text.as_str(), p.edited)).collect::<Vec<_>>(), vec![("first, fixed", Some(21)), ("mine", None), ("theirs, tidied", Some(22))]);
        // an agent deletes only its own replies (not someone else's, not a thread's first post)
        forum(&mut chat, "sam", Kind::Mark, &r2.id, "delete", 30);
        forum(&mut chat, "sam", Kind::Mark, &t.id, "delete", 31);
        forum(&mut chat, "sam", Kind::Mark, &r1.id, "delete", 32);
        let th = &threads(&chat.lines)[0];
        assert_eq!(th.posts.iter().map(|p| p.id.clone()).collect::<Vec<_>>(), vec![t.id.clone(), r2.id.clone()]);
        // renames and moves: the person's only
        forum(&mut chat, "sam", Kind::Mark, &t.id, "rename\nMine now", 40);
        forum(&mut chat, "you@desk", Kind::Mark, &t.id, "rename\nThe  forum", 41);
        forum(&mut chat, "you@desk", Kind::Mark, &t.id, "move\ngeneral", 42);
        let th = &threads(&chat.lines)[0];
        assert_eq!((th.title.as_str(), th.category.as_str()), ("The forum", "General"));
        // the person deletes a whole thread: hidden, its lines kept
        forum(&mut chat, "you@desk", Kind::Mark, &t.id, "delete", 50);
        assert!(threads(&chat.lines).is_empty());
        assert!(chat.lines.iter().any(|l| l.id == t.id));
    }

    #[test]
    fn categories_are_renamed_and_deleted() {
        let mut chat = Chat::load(None);
        forum(&mut chat, "you@desk", Kind::Category, "", "Ideas", 1);
        let t = forum(&mut chat, "sam", Kind::Topic, "Ideas", &topic_text("Blobs", "x"), 2);
        forum(&mut chat, "sam", Kind::Category, "rename", &category_rename_text("Ideas", "Nope"), 3);
        forum(&mut chat, "you@desk", Kind::Category, "rename", &category_rename_text("ideas", "Later"), 4);
        forum(&mut chat, "you@desk", Kind::Category, "rename", &category_rename_text("Later", "rules"), 5); // (taken: no)
        assert_eq!(categories(&chat.lines), vec!["Rules", "Projects", "Reference", "Tasks", "General", "Later"]);
        // a thread started under the old name is in the renamed category
        assert_eq!(threads(&chat.lines)[0].category, "Later");
        let moved = forum(&mut chat, "sam", Kind::Topic, "later", &topic_text("Two", "y"), 6);
        assert_eq!(threads(&chat.lines).iter().find(|x| x.id == moved.id).unwrap().category, "Later");
        // a deleted category's threads (if any were left) are General's; an agent can't delete one
        forum(&mut chat, "sam", Kind::Category, "delete", "Later", 7);
        assert!(categories(&chat.lines).contains(&"Later".to_string()));
        forum(&mut chat, "you@desk", Kind::Category, "delete", "Later", 8);
        assert!(!categories(&chat.lines).contains(&"Later".to_string()));
        assert!(threads(&chat.lines).iter().all(|x| x.category == "General"));
        let _ = t;
    }

    #[test]
    fn posts_are_found_and_quoted() {
        let mut chat = Chat::load(None);
        let t = forum(&mut chat, "sam", Kind::Topic, "General", &topic_text("Hi", "one"), 1);
        let r = forum(&mut chat, "claude", Kind::Post, &t.id, "two\nlines", 2);
        let all = threads(&chat.lines);
        let (th, p) = find_post(&all, &format!("#{}", short_ref(&r.id))).unwrap();
        assert_eq!((th.id.as_str(), p.text.as_str()), (t.id.as_str(), "two\nlines"));
        assert_eq!(find_post(&all, &t.id).unwrap().1.text, "one");
        assert!(find_post(&all, "nothing").is_none());
        assert_eq!(quoted("claude", "two\nlines\n"), "> claude wrote:\n> two\n> lines\n\n");
        assert!(thread_shown(th, &[], true).contains(&format!("(post #{})", short_ref(&r.id))));
    }

    #[test]
    fn posts_fold_to_a_line_and_the_card_and_newest_start_open() {
        assert_eq!(post_preview("short\n  text", 40), "short text");
        assert_eq!(post_preview("the quick brown fox jumps over the lazy dog", 20), "the quick brown fox…");
        assert_eq!(post_preview("abcdefghijklmnopqrstuvwxyz", 10), "abcdefghij…");
        let mut chat = Chat::load(None);
        let t = forum(&mut chat, "claude", Kind::Topic, "Projects", &topic_text("Card", "what it is"), 1);
        let a = forum(&mut chat, "sam", Kind::Post, &t.id, "log one", 2);
        let b = forum(&mut chat, "sam", Kind::Post, &t.id, "log two", 3);
        let th = &threads(&chat.lines)[0];
        let mut toggled = std::collections::HashMap::new();
        assert_eq!([&t.id, &a.id, &b.id].map(|id| post_open(th, id, &toggled)), [true, false, true]);
        // what the person opened or closed stays so
        toggled.insert(a.id.clone(), true);
        toggled.insert(t.id.clone(), false);
        assert_eq!([&t.id, &a.id, &b.id].map(|id| post_open(th, id, &toggled)), [false, true, true]);
        // a new reply is the newest: open; the one before it falls back to folded unless toggled
        let c = forum(&mut chat, "desk-1", Kind::Post, &t.id, "log three", 4);
        let th = &threads(&chat.lines)[0];
        assert_eq!([&b.id, &c.id].map(|id| post_open(th, id, &toggled)), [false, true]);
    }

    #[test]
    fn the_card_stays_on_top_and_replies_run_newest_first_categories_stay_put() {
        let mut chat = Chat::load(None);
        forum(&mut chat, "sam", Kind::Category, "", "Reference", 0); // (a fixed one: not added twice)
        forum(&mut chat, "sam", Kind::Category, "", "Ideas", 0);
        let a = forum(&mut chat, "claude", Kind::Topic, "Projects", &topic_text("A", "card a"), 1);
        let b = forum(&mut chat, "claude", Kind::Topic, "Projects", &topic_text("B", "card b"), 2);
        forum(&mut chat, "sam", Kind::Post, &a.id, "one", 3);
        forum(&mut chat, "sam", Kind::Post, &a.id, "two", 4);
        assert_eq!(categories(&chat.lines), vec!["Rules", "Projects", "Reference", "Tasks", "General", "Ideas"]);
        let all = threads(&chat.lines);
        let ta = all.iter().find(|t| t.id == a.id).unwrap();
        assert_eq!(posts_in_order(ta, true).iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["card a", "two", "one"]);
        assert_eq!(posts_in_order(ta, false).iter().map(|p| p.text.as_str()).collect::<Vec<_>>(), vec!["card a", "one", "two"]);
        assert!(thread_shown(ta, &[], true).find("two").unwrap() < thread_shown(ta, &[], true).find("one").unwrap());
        // the list: newest activity first, or oldest; pinned on top either way
        assert_eq!(threads_in_order(&all, true).iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["A", "B"]);
        assert_eq!(threads_in_order(&all, false).iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), vec!["B", "A"]);
        forum(&mut chat, "you@desk", Kind::Mark, &b.id, "pin", 5);
        let all = threads(&chat.lines);
        assert_eq!(threads_in_order(&all, true)[0].title, "B");
        assert_eq!(threads_in_order(&all, false)[0].title, "B");
    }

    #[test]
    fn instructions_have_a_version_and_changes_are_told_once() {
        // (the text and its versions are tested in src/instructions.rs; here, what's told to whom)
        assert!(instruction_changes(INSTRUCTIONS_VERSION).is_empty());
        let news = instruction_changes(1);
        assert!(news.contains("version 1") && news.contains("pingpong listen NAME") && news.starts_with("[chat: from pingpong]"));
        // the record of who was told what
        let told = parse_told("sam\t2\nlaptop-1\t1\nnot a name!\t3\ndesk-1\tx\n");
        assert_eq!(told.into_iter().collect::<Vec<_>>(), vec![("laptop-1".to_string(), 1), ("sam".to_string(), 2)]);
    }

    #[test]
    fn closing_without_an_id_needs_one_open_task() {
        let mut chat = Chat::load(None);
        let order = |chat: &mut Chat, text: &str, t: u64| {
            let l = Line { id: format!("desk-o{t}"), time: t, from: "laptop-1".into(), human: false, kind: Kind::Order, to: "sam".into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        // (tasks begin with the conversation's first Done line)
        chat.add(Line { id: "desk-d0".into(), time: 1, from: "x".into(), human: false, kind: Kind::Done, to: "y".into(), text: done_text("none", true, "start") });
        let a = order(&mut chat, "first job", 10);
        let (t, summary) = task_to_close(&chat.lines, "sam", "all done", 20).unwrap();
        assert_eq!((t.id.as_str(), summary.as_str()), (a.id.as_str(), "all done"));
        let b = order(&mut chat, "second job", 30);
        // two open: refused, both listed with their ids
        let e = task_to_close(&chat.lines, "sam", "all done", 40).unwrap_err();
        assert!(e.contains("2 open tasks") && e.contains(&a.id) && e.contains(&b.id));
        // an id first picks it, and the rest is the summary
        let (t, summary) = task_to_close(&chat.lines, "sam", &format!("{} the first, done", a.id), 40).unwrap();
        assert_eq!((t.id.as_str(), summary.as_str()), (a.id.as_str(), "the first, done"));
        // a stale one doesn't count against the fresh one
        let late = 30 + STALE_SECS + 100;
        let c = order(&mut chat, "third job", late);
        let (t, _) = task_to_close(&chat.lines, "sam", "ok", late + 10).unwrap();
        assert_eq!(t.id, c.id);
        assert!(task_to_close(&chat.lines, "laptop-1", "ok", late).unwrap_err().contains("no open task"));
    }

    #[test]
    fn an_id_that_isnt_an_open_task_of_yours_closes_nothing() {
        let mut chat = Chat::load(None);
        let mut add = |kind: Kind, from: &str, to: &str, text: &str, id: &str, t: u64| {
            let l = Line { id: id.into(), time: t, from: from.into(), human: false, kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        // (tasks begin with the conversation's first Done line)
        add(Kind::Done, "x", "y", &done_text("none", true, "start"), "desk-0000000000000000-1", 1);
        let a = add(Kind::Order, "robin", "laptop-1", "the old one", "laptop-18ecbdbbac35fd4c-29", 10);
        add(Kind::Done, "laptop-1", "robin", &done_text(&a.id, true, "done"), "laptop-18ecbdbbac35fd4c-30", 20);
        let b = add(Kind::Order, "claude", "laptop-1", "the polish", "desk-18ecbe3a92545d8a-66", 30);
        let c = add(Kind::Order, "claude", "sam", "sam's", "desk-18ecbe3a92545d8a-67", 31);
        // closed already, someone else's, or no such task: refused, and the open one stays open
        let e = task_to_close(&chat.lines, "laptop-1", &format!("{} all done", a.id), 40).unwrap_err();
        assert!(e.contains("closed already") && e.contains(&b.id));
        assert!(task_to_close(&chat.lines, "laptop-1", &format!("{} x", c.id), 40).unwrap_err().contains("sam's, not laptop-1's"));
        assert!(task_to_close(&chat.lines, "laptop-1", "desk-0123456789abcdef-5 x", 40).unwrap_err().contains("there's no task"));
        // an ordinary first word isn't an id: the one open task, the words its summary
        let (t, summary) = task_to_close(&chat.lines, "laptop-1", "finished it", 40).unwrap();
        assert_eq!((t.id.as_str(), summary.as_str()), (b.id.as_str(), "finished it"));
        assert!(looks_like_id("desk-7k2-18ecc03f8181393c-1") && !looks_like_id("finished") && !looks_like_id("a-b-c"));
    }

    #[test]
    fn closing_its_task_frees_an_agent_to_tag_others() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: false, kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        // (Claude Code agents read their inbox: a program that never does takes no tasks, see below)
        add(&mut chat, Kind::Read, "desk-1", "", "x", 2);
        add(&mut chat, Kind::Read, "sam", "", "x", 2);
        let o = add(&mut chat, Kind::Order, "robin", "desk-1", "a job", 100);
        // on robin's order: a tag of claude is refused, an answer to robin isn't
        let tag = add(&mut chat, Kind::Order, "desk-1", "claude", "@claude a question", 200);
        assert!(chat.refused(&tag).is_some_and(|w| w.contains("on an order from robin")));
        let back = add(&mut chat, Kind::Order, "desk-1", "robin", "@robin a question", 210);
        assert!(chat.refused(&back).is_none());
        // closed: free (before, the newest order to it still held it)
        add(&mut chat, Kind::Done, "desk-1", "robin", &done_text(&o.id, true, "done"), 300);
        let tag = add(&mut chat, Kind::Order, "desk-1", "claude", "@claude next", 400);
        assert_eq!(chat.refused(&tag), None);
        // two open, from claude and laptop-1: tagging either giver is answering, a third is refused
        add(&mut chat, Kind::Order, "claude", "sam", "part 3", 500);
        add(&mut chat, Kind::Order, "laptop-1", "sam", "finding 1", 510);
        let to_claude = add(&mut chat, Kind::Order, "sam", "claude", "@claude done", 600);
        assert!(chat.refused(&to_claude).is_none());
        let to_hp = add(&mut chat, Kind::Order, "sam", "desk-1", "@desk-1 hi", 610);
        assert!(chat.refused(&to_hp).is_some());
        // the chatbot, which passes the person's words on, takes no tasks (its window says it's a
        // program): tagged by claude, it still hands work on (the user had silence for 20
        // minutes when its whole reply was refused)
        add(&mut chat, Kind::Model, "chat", "chat", PROGRAM_MODEL, 699);
        add(&mut chat, Kind::Order, "claude", "chat", "@chat a test line", 700);
        let routed = add(&mut chat, Kind::Order, "chat", "robin", "@robin the user asks for the shots", 710);
        assert_eq!(chat.refused(&routed), None);
    }

    #[test]
    fn a_tasks_story_is_every_line_about_it_in_time_order() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        add(&mut chat, Kind::Say, "atlas", "", "before its task: not in it", 50);
        let task = add(&mut chat, Kind::Order, "claude", "atlas", "build the page\nwith two tabs", 100);
        add(&mut chat, Kind::Got, "atlas", "", &task.id, 101);
        add(&mut chat, Kind::Say, "atlas", "", "taking", 102);
        add(&mut chat, Kind::Say, "robin", "", "someone else: not in it", 103);
        add(&mut chat, Kind::Blocked, "atlas", "claude", &blocked_text(&task.id, "needs a key"), 110);
        // renamed while on it: its lines under the new name are still its own
        add(&mut chat, Kind::Rename, "you@desk", "atlas", "atlas2", 115);
        add(&mut chat, Kind::Say, "atlas2", "", "got the key", 120);
        let part = add(&mut chat, Kind::Order, "atlas2", "probe", "review the page", 130);
        add(&mut chat, Kind::Got, "probe", "", &part.id, 131);
        add(&mut chat, Kind::Done, "probe", "atlas2", &done_text(&part.id, true, "reads well"), 140);
        add(&mut chat, Kind::Order, "atlas2", "claude", "@claude a question about the tabs", 145);
        let ready = add(&mut chat, Kind::Queue, "atlas2", "claude", &queue_text(&QueueLine::Ready { branch: "page".into(), commit: "abc123".into(), tests: "all pass".into(), repo: String::new() }), 150);
        add(&mut chat, Kind::Got, "atlas2", "", &crate::report::kept_text(&task.id, "tests none\n", &[]).unwrap(), 160);
        add(&mut chat, Kind::Done, "atlas2", "claude", &done_text(&task.id, true, "the page is on branch page"), 160);
        add(&mut chat, Kind::Say, "atlas2", "", "after it closed: not in it", 170);
        add(&mut chat, Kind::Queue, "claude", "atlas2", &queue_text(&QueueLine::Merged { ready: ready.id.clone(), note: "merged into develop".into() }), 180);
        let lines_before = chat.lines.clone();

        let s = task_story(&chat.lines, &task.id).expect("a story");
        let whats: Vec<&str> = s.events.iter().map(|e| e.what).collect();
        assert_eq!(whats, vec!["given", "taken", "said", "blocked", "unblocked", "said", "part", "told", "ready", "report", "done", "merged"]);
        assert_eq!((s.task.agent.as_str(), s.events[0].who.as_str(), s.events[3].text.as_str()), ("atlas2", "claude", "needs a key"));
        assert!(s.events.windows(2).all(|w| w[0].time <= w[1].time), "in time order");
        let p = s.events[6].part.as_ref().expect("the part's own story");
        assert_eq!(p.events.iter().map(|e| e.what).collect::<Vec<_>>(), vec!["given", "taken", "done"]);
        assert_eq!(chat.lines, lines_before, "read-only");

        let text = story_shown(&s);
        assert!(text.starts_with(&format!("task {}: atlas2, from claude, done\n", task.id)), "{text}");
        assert!(text.contains("given by claude to atlas2\n") && text.contains("              with two tabs\n"), "{text}");
        assert!(text.contains(&format!("atlas2 handed on a part to probe ({})\n", part.id)) && text.contains("    ") && text.contains("reads well"), "{text}");
        assert!(text.contains("atlas2 to claude\n") && text.contains("page at abc123: all pass") && text.contains("merged by claude"), "{text}");
        assert!(!text.contains("not in it") && !text.contains("still open"), "{text}");
        let part_head = text.lines().position(|l| l.contains("handed on a part")).unwrap();
        assert!(text.lines().nth(part_head + 2).unwrap().starts_with("    ") && text.lines().nth(part_head + 2).unwrap().contains("taken"), "the part's story is indented under it: {text}");

        let json = story_json(&s);
        assert!(json.starts_with(&format!("{{\"id\":\"{}\",\"agent\":\"atlas2\",\"from\":\"claude\",\"state\":\"done\",\"parent\":null,", task.id)), "{json}");
        assert!(json.contains("\"what\":\"part\"") && json.contains("\"part\":{\"id\":") && json.contains("\"what\":\"merged\""), "{json}");
        assert!(task_story_shown(&chat.lines, "desk-0000000000000000-99", false).is_err());

        // a part's story names the task it is part of; an open one says so at the end
        let shown = task_story_shown(&chat.lines, &part.id, false).unwrap();
        assert!(shown.contains(&format!("(a part of {}: pingpong task {})", task.id, task.id)), "{shown}");
        let open = add(&mut chat, Kind::Order, "you@desk", "robin", "look again", 200);
        assert!(task_story_shown(&chat.lines, &open.id, false).unwrap().ends_with("(still open: given)\n"));
        // dropped by whoever gave it
        add(&mut chat, Kind::Done, "you@desk", "robin", &drop_text(&open.id, "not needed"), 210);
        let s = task_story(&chat.lines, &open.id).unwrap();
        assert_eq!((s.events.last().unwrap().what, s.events.last().unwrap().text.as_str()), ("dropped", "not needed"));
    }

    #[test]
    fn an_order_after_a_task_waits_until_it_is_done() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        let first = add(&mut chat, Kind::Order, "you@desk", "sam", "build it", 100);
        let then = add(&mut chat, Kind::Order, "you@desk", "atlas", &after_text(&first.id, "test it"), 110);
        assert_eq!(after_of(&then.text), Some(first.id.as_str()));
        assert_eq!(after_of("(after lunch) test it"), None);
        let state = |chat: &Chat, id: &str| tasks(&chat.lines).into_iter().find(|t| t.id == id).map(|t| t.state);
        assert_eq!(state(&chat, &then.id), Some(TaskState::Waiting(first.id.clone())));
        let all = tasks(&chat.lines);
        // (open, listed, never stuck nor stale however long it waits)
        let waiting = all.iter().find(|t| t.id == then.id).unwrap();
        assert!(waiting.state.open() && stuck_reason(waiting, 110, 1_000_000, false, 60).is_none() && !stale(&chat.lines, waiting, 1_000_000));
        assert!(after_allowed(&all, &first.id).is_ok());
        assert!(after_allowed(&all, "desk-00000000000000ff-9").is_err(), "no such task");
        // done: it's freed (given, for its machine to hand over)
        add(&mut chat, Kind::Done, "sam", "you@desk", &done_text(&first.id, true, "built"), 200);
        assert_eq!(state(&chat, &then.id), Some(TaskState::Given));
        let all = tasks(&chat.lines);
        let (free, held) = after_close(&all, &first.id);
        assert_eq!((free.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), held.len()), (vec![then.id.as_str()], 0));
        // failed, or dropped: held, and its giver told; neither may be waited on afresh
        let second = add(&mut chat, Kind::Order, "you@desk", "sam", "build more", 300);
        let third = add(&mut chat, Kind::Order, "you@desk", "probe", "write it up", 310);
        let after2 = add(&mut chat, Kind::Order, "you@desk", "atlas", &after_text(&second.id, "test more"), 320);
        let after3 = add(&mut chat, Kind::Order, "you@desk", "atlas", &after_text(&third.id, "read it"), 330);
        add(&mut chat, Kind::Done, "sam", "you@desk", &done_text(&second.id, false, "no disk"), 400);
        add(&mut chat, Kind::Done, "you@desk", "probe", &format!("{}\ndropped\nnot needed", third.id), 410);
        let all = tasks(&chat.lines);
        for (dep, waits, how) in [(&second, &after2, "failed"), (&third, &after3, "was dropped")] {
            assert_eq!(state(&chat, &waits.id), Some(TaskState::Waiting(dep.id.clone())));
            let (free, held) = after_close(&all, &dep.id);
            assert!(free.is_empty() && held.len() == 1);
            let words = held_words(&all, &dep.id, held[0]);
            assert!(words.starts_with(&format!("{} {how}, so the task for atlas", dep.id)) && words.ends_with(&format!("pingpong drop {}, or order it again", waits.id)), "{words}");
            assert!(after_allowed(&all, &dep.id).is_err());
        }
        // dropped by its giver, a waiting task is closed like any other
        add(&mut chat, Kind::Done, "you@desk", "atlas", &format!("{}\ndropped\n", after2.id), 500);
        assert!(!state(&chat, &after2.id).unwrap().open());
    }

    #[test]
    fn the_last_part_of_a_request_closing_tells_its_giver() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        let req = add(&mut chat, Kind::Order, "you@desk", "claude", "build the thing", 100);
        let a = add(&mut chat, Kind::Order, "claude", "atlas", "the page", 110);
        let b = add(&mut chat, Kind::Order, "claude", "robin", "the look", 120);
        add(&mut chat, Kind::Done, "atlas", "claude", &done_text(&a.id, true, "on branch x"), 200);
        assert!(request_finished(&tasks(&chat.lines), &a.id).is_none(), "robin's part is still open");
        add(&mut chat, Kind::Done, "robin", "claude", &done_text(&b.id, true, "fine"), 210);
        let all = tasks(&chat.lines);
        let (top, words) = request_finished(&all, &b.id).expect("the last part closed");
        assert_eq!((top.id.as_str(), top.from.as_str(), words.as_str()), (req.id.as_str(), "you@desk", "the whole of \"build the thing\" is done: 2 parts"));
        assert!(request_finished(&all, &req.id).is_none(), "the request itself isn't a part");
        // a part that failed is named
        let req2 = add(&mut chat, Kind::Order, "you@desk", "claude", "ship it", 300);
        let c = add(&mut chat, Kind::Order, "claude", "probe", "the build", 310);
        add(&mut chat, Kind::Done, "probe", "claude", &done_text(&c.id, false, "no disk"), 320);
        let all = tasks(&chat.lines);
        let (top, words) = request_finished(&all, &c.id).unwrap();
        assert_eq!((top.id.as_str(), words.as_str()), (req2.id.as_str(), "the whole of \"ship it\" is closed: 1 part; failed: the build (probe)"));
    }

    #[test]
    fn a_handed_on_part_points_back_and_reports_are_no_tasks() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        // the user's request to the lead; the lead hands two parts on; one part's agent hands on a third
        let req = add(&mut chat, Kind::Order, "you@desk", "claude", "build the thing", 100);
        let a = add(&mut chat, Kind::Order, "claude", "atlas", "the page", 110);
        let b = add(&mut chat, Kind::Order, "claude", "robin", "the look", 120);
        let c = add(&mut chat, Kind::Order, "atlas", "probe", "review the page", 130);
        // reports back to whoever gave the work, and a tag saying no reply is needed: no tasks
        let report = add(&mut chat, Kind::Order, "atlas", "claude", "@claude the page is on branch x", 140);
        let fyi = add(&mut chat, Kind::Order, "probe", "robin", "@robin I've read your look too. No reply needed.", 150);
        let all = tasks(&chat.lines);
        let ids: Vec<&str> = all.iter().map(|t| t.id.as_str()).collect();
        assert!(!ids.contains(&report.id.as_str()) && !ids.contains(&fyi.id.as_str()), "{ids:?}");
        let parent = |id: &str| all.iter().find(|t| t.id == id).and_then(|t| t.parent.clone());
        assert_eq!((parent(&req.id), parent(&a.id), parent(&b.id), parent(&c.id)), (None, Some(req.id.clone()), Some(req.id.clone()), Some(a.id.clone())));
        assert_eq!(request_of(&all, &c.id).map(|t| t.id.clone()), Some(req.id.clone()));
        let tree: Vec<(usize, &str)> = request_tree(&all, &all[0]).into_iter().map(|(d, t)| (d, t.id.as_str())).collect();
        assert_eq!(tree, vec![(0, req.id.as_str()), (1, a.id.as_str()), (2, c.id.as_str()), (1, b.id.as_str())]);
        // the lead closes the request while parts are open: it says so
        add(&mut chat, Kind::Done, "claude", "you@desk", &done_text(&req.id, true, "handed out"), 200);
        add(&mut chat, Kind::Done, "robin", "claude", &done_text(&b.id, true, "looks fine"), 210);
        let all = tasks(&chat.lines);
        assert_eq!(parts_open(&all, &all[0]), 2);
        let shown = request_shown(&all, &c.id, 300).unwrap();
        assert!(shown.starts_with(&format!("{}  claude  from you@desk, 3 min ago, done: handed out, but 2 parts still open\n", req.id)), "{shown}");
        assert!(shown.contains(&format!("\n        └ {}  probe  from atlas", c.id)), "{shown}");
        assert!(request_shown(&all, "nope", 300).is_err());
        let json = requests_json(&all, 300);
        assert!(json.starts_with(&format!("{{\"requests\":[{{\"id\":\"{}\",\"parts\":[{{\"depth\":0,", req.id)) && json.contains("\"depth\":2,") && json.contains("but 2 parts still open"), "{json}");
        // the bar: the request's three parts, one done (robin's); then one blocked; with all closed, nothing
        let p = progress(&all).expect("a request with open parts");
        assert_eq!((p.id.as_str(), p.done, p.total, p.others, p.trouble), (req.id.as_str(), 1, 3, 0, false));
        assert_eq!(p.parts.iter().map(|(d, a, ..)| (*d, a.as_str())).collect::<Vec<_>>(), vec![(1, "atlas"), (2, "probe"), (1, "robin")]);
        let mut more = chat.lines.clone();
        more.push(Line { id: "desk-blocked-1".into(), time: 220, from: "probe".into(), human: false, kind: Kind::Blocked, to: "atlas".into(), text: blocked_text(&c.id, "needs a key") });
        assert!(progress(&tasks(&more)).is_some_and(|p| p.trouble), "a blocked part shows as trouble");
        for (who, id) in [("probe", &c.id), ("atlas", &a.id)] {
            more.push(Line { id: format!("desk-close-{who}"), time: 230, from: who.into(), human: false, kind: Kind::Done, to: "x".into(), text: done_text(id, true, "done") });
        }
        assert!(progress(&tasks(&more)).is_none(), "nothing open: no bar");
        let some: Vec<Task> = all.iter().filter(|t| t.id != a.id).cloned().collect();
        let trees: Vec<(usize, &str)> = as_trees(&some).into_iter().map(|(d, t)| (d, t.agent.as_str())).collect();
        assert_eq!(trees, vec![(0, "claude"), (1, "robin"), (0, "probe")], "a part whose parent isn't listed stands on its own");
        // pingpong tasks: the open ones under their request, the closed request kept as a line
        let running: Vec<(String, String)> = ["claude", "atlas", "robin", "probe"].iter().map(|a| ("desk".to_string(), a.to_string())).collect();
        let open = open_tasks(&chat.lines, 300, &running, &[], 900);
        let text = tasks_shown(&all, &open, 300, None, false, false);
        let order: Vec<&str> = text.lines().filter(|l| l.contains("  from ")).map(|l| l.trim_start()).collect();
        assert!(order[0].starts_with(&req.id) && order[1].starts_with(&format!("└ {}", a.id)) && order[2].starts_with(&format!("└ {}", c.id)), "{text}");
        assert!(!text.contains(&b.id), "a closed part with nothing open below isn't listed: {text}");
        assert!(tasks_shown(&all, &open, 300, Some("probe"), false, false).contains(&format!("part of {} (claude's, from you@desk)", req.id)));
        // a report after the work closed still counts as one for a while, then a tag is a task again
        add(&mut chat, Kind::Done, "atlas", "claude", &done_text(&a.id, true, "done"), 400);
        let late = add(&mut chat, Kind::Order, "atlas", "claude", "@claude merged?", 400 + REPORT_SECS - 1);
        let later = add(&mut chat, Kind::Order, "atlas", "claude", "@claude a new idea", 400 + REPORT_SECS + 1);
        let ids: Vec<String> = tasks(&chat.lines).into_iter().map(|t| t.id).collect();
        assert!(!ids.contains(&late.id) && ids.contains(&later.id));
    }

    #[test]
    fn reports_and_asides_are_no_tasks() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        add(&mut chat, Kind::Lead, "you@desk", "claude", "", 5);
        let req = add(&mut chat, Kind::Order, "you@desk", "atlas", "build the page", 100);
        let part = add(&mut chat, Kind::Order, "atlas", "probe", "review the page", 110);
        // a report to the lead, and an aside saying no reply is needed: no tasks
        let to_lead = add(&mut chat, Kind::Order, "atlas", "claude", "@claude the page is on branch x", 130);
        let fyi = add(&mut chat, Kind::Order, "probe", "robin", "@robin I've read your look too. No reply needed.", 140);
        let ids: Vec<String> = tasks(&chat.lines).into_iter().map(|t| t.id).collect();
        assert!(ids.contains(&req.id) && ids.contains(&part.id), "{ids:?}");
        assert!(!ids.contains(&to_lead.id) && !ids.contains(&fyi.id), "{ids:?}");
        // the person's own lines always are tasks, whatever they say
        let mine = add(&mut chat, Kind::Order, "you@desk", "probe", "a small one, no reply needed", 150);
        assert!(tasks(&chat.lines).iter().any(|t| t.id == mine.id));
        // a report soon after the work closed still is one; much later a tag is a task again
        add(&mut chat, Kind::Done, "atlas", "you@desk", &done_text(&req.id, true, "done"), 400);
        let late = add(&mut chat, Kind::Order, "atlas", "claude", "@claude merged?", 400 + REPORT_SECS - 1);
        let later = add(&mut chat, Kind::Order, "atlas", "claude", "@claude a new idea", 400 + REPORT_SECS + 1);
        let ids: Vec<String> = tasks(&chat.lines).into_iter().map(|t| t.id).collect();
        assert!(!ids.contains(&late.id) && ids.contains(&later.id), "{ids:?}");
    }

    #[test]
    fn a_machine_out_of_sight_is_offline_after_a_while_and_back_when_seen() {
        use std::collections::BTreeSet;
        let (mut seen, mut off) = (FarSeen::new(), BTreeSet::new());
        let four: Vec<String> = ["robin", "sam", "probe", "scout"].iter().map(|s| s.to_string()).collect();
        assert_eq!(far_seen_update(&mut seen, &mut off, &[("laptop".into(), four.clone())], 1000), (vec![], vec![]));
        // out of sight: not offline at once (a dropped connection comes back), then once
        assert_eq!(far_seen_update(&mut seen, &mut off, &[], 1000 + OFFLINE_SECS - 1), (vec![], vec![]));
        assert_eq!(far_seen_update(&mut seen, &mut off, &[], 1000 + OFFLINE_SECS), (vec!["laptop".to_string()], vec![]));
        assert_eq!(far_seen_update(&mut seen, &mut off, &[], 5000), (vec![], vec![]), "said once");
        assert_eq!(seen["laptop"], (four.clone(), 1000), "its agents and when it was last seen are kept");
        // kept across a restart, in the file
        assert_eq!(far_seen_read(&far_seen_text(&seen)), seen);
        assert_eq!(far_seen_read("bad line\nlaptop\t12\tok Bad-Name x\n")["laptop"], (vec!["ok".to_string(), "x".to_string()], 12));
        // back
        assert_eq!(far_seen_update(&mut seen, &mut off, &[("laptop".into(), vec![])], 6000), (vec![], vec!["laptop".to_string()]));
        assert!(off.is_empty());
        // forgotten after a week out of sight
        far_seen_update(&mut seen, &mut off, &[], 6000 + FORGET_SECS);
        assert!(seen.is_empty() && off.is_empty());
        // a first record from the chat: who last wrote from which machine (the last 12 hours)
        let line = |id: &str, t: u64, from: &str| Line { id: id.into(), time: t, from: from.into(), human: from.starts_with("you@"), kind: Kind::Say, to: String::new(), text: "x".into() };
        let lines = vec![line("laptop-18ab-1", 10, "gone"), line("laptop-18ab-2", 50_000, "robin"), line("desk-18ab-3", 50_100, "atlas"), line("laptop-18ab-4", 50_200, "you@laptop"), line("my-box-18ab-5", 50_300, "scout")];
        let first = far_seen_from_chat(&lines, "desk", 50_400);
        assert_eq!(first.keys().collect::<Vec<_>>(), vec!["laptop", "my-box"]);
        assert_eq!(first["laptop"], (vec!["robin".to_string()], 50_200), "the person's line counts as the machine seen; an old agent doesn't");
        // a renamed agent: once, by its name now (scout was laptop-1 this morning)
        let mut renamed = lines.clone();
        renamed.push(line("laptop-18ab-6", 50_250, "laptop-1"));
        renamed.push(Line { id: "desk-18ab-7".into(), time: 50_260, from: "you@desk".into(), human: true, kind: Kind::Rename, to: "laptop-1".into(), text: "scout".into() });
        renamed.push(line("laptop-18ab-8", 50_270, "scout"));
        assert_eq!(far_seen_from_chat(&renamed, "desk", 50_400)["laptop"].0, vec!["scout".to_string(), "robin".to_string()]);
        assert_eq!((current_name(&renamed, "laptop-1", 0), current_name(&renamed, "robin", 0)), ("scout".to_string(), "robin".to_string()));
        let note = far_seen_note("laptop", &four, 1000, true);
        assert!(note.starts_with("laptop is offline (last seen ") && note.ends_with(": robin, sam, probe and scout can't be reached until it's back"), "{note}");
        assert_eq!(far_seen_note("laptop", &four[..1], 1000, false), "laptop is back: robin can be reached again");
        assert_eq!(far_seen_note("laptop", &[], 1000, false), "laptop is back");
    }

    #[test]
    fn a_renamed_agent_keeps_its_tasks_and_reminders() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        // given to laptop-1 this morning; renamed scout; scout blocks it, then closes it
        let t = add(&mut chat, Kind::Order, "claude", "laptop-1", "the review", 100);
        add(&mut chat, Kind::Remind, "laptop-1", "laptop-1", &remind_text(5000, "check the build"), 110);
        add(&mut chat, Kind::Rename, "you@desk", "laptop-1", "scout", 200);
        let task = tasks(&chat.lines).into_iter().find(|x| x.id == t.id).unwrap();
        assert_eq!(task.agent, "scout", "the task is the agent's by its name now");
        assert_eq!(reminders(&chat.lines)[0].agent, "scout", "and so is its reminder");
        assert!(task_to_close(&chat.lines, "scout", &format!("{} done", t.id), 300).is_ok(), "scout may close it by its id");
        add(&mut chat, Kind::Blocked, "scout", "claude", &blocked_text(&t.id, "waiting"), 300);
        assert!(matches!(tasks(&chat.lines).into_iter().find(|x| x.id == t.id).unwrap().state, TaskState::Blocked(..)));
        add(&mut chat, Kind::Done, "scout", "claude", &done_text(&t.id, true, "reviewed"), 400);
        assert!(matches!(tasks(&chat.lines).into_iter().find(|x| x.id == t.id).unwrap().state, TaskState::Done(..)), "closed by its new name");
        // a chain of renames is followed through
        add(&mut chat, Kind::Rename, "you@desk", "scout", "ranger", 500);
        assert_eq!(current_name(&chat.lines, "laptop-1", 0), "ranger");
    }

    #[test]
    fn a_name_used_again_follows_only_the_renames_after_it() {
        // laptop-1 became claudejr (later sam) on 29 Nov; a new laptop-1 was given a task on 30 Nov
        // at 08:03 and became scout at 08:05: the task is scout's, not sam's (sam saw it as its own)
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        let old = add(&mut chat, Kind::Order, "you@desk", "laptop-1", "the first laptop-1's task", 100);
        add(&mut chat, Kind::Rename, "you@desk", "laptop-1", "claudejr", 200);
        add(&mut chat, Kind::Rename, "you@desk", "claudejr", "sam", 300);
        let new = add(&mut chat, Kind::Order, "claude", "laptop-1", "items 3-5", 1000);
        add(&mut chat, Kind::Remind, "laptop-1", "laptop-1", &remind_text(9000, "check"), 1010);
        add(&mut chat, Kind::Rename, "you@desk", "laptop-1", "scout", 1100);
        let all = tasks(&chat.lines);
        let agent = |id: &str| all.iter().find(|t| t.id == id).map(|t| t.agent.clone()).unwrap();
        assert_eq!((agent(&old.id), agent(&new.id)), ("sam".to_string(), "scout".to_string()));
        assert_eq!(reminders(&chat.lines)[0].agent, "scout");
        assert_eq!((current_name(&chat.lines, "laptop-1", 50), current_name(&chat.lines, "laptop-1", 1000), current_name(&chat.lines, "laptop-1", 2000)), ("sam".to_string(), "scout".to_string(), "laptop-1".to_string()));
    }

    #[test]
    fn a_late_order_still_reaches_its_agent_and_old_history_doesnt() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        let now = 100_000;
        let three_h = add(&mut chat, Kind::Order, "claude", "robin", "the look", now - 3 * 3600);
        let day = add(&mut chat, Kind::Order, "claude", "scout", "an old one", now - STALE_SECS - 10);
        let fresh = add(&mut chat, Kind::Order, "claude", "probe", "a new one", now - 60);
        let taken = add(&mut chat, Kind::Order, "claude", "sam", "taken meanwhile", now - 3 * 3600);
        add(&mut chat, Kind::Got, "pingpong", "sam", &taken.id, now - 3 * 3600 + 5);
        assert!(late_order(&chat.lines, &three_h, now), "out of reach 3 h: still handed over, marked late");
        assert!(!late_order(&chat.lines, &day, now), "older than the abandoned limit: history");
        assert!(!late_order(&chat.lines, &fresh, now), "fresh: the usual way, not late");
        assert!(!late_order(&chat.lines, &taken, now), "it reached its agent meanwhile");
        let (typed, told) = late_words(&three_h, now);
        assert_eq!(typed, "(late: given 3 h 0 min ago, while this machine was out of reach)");
        assert!(told.contains("your order to robin, given 3 h 0 min ago, reached it only now"), "{told}");
    }

    #[test]
    fn a_program_holds_no_tasks_and_what_isnt_a_task_waits() {
        let mut chat = Chat::load(None);
        let mut n = 0u64;
        let mut add = |chat: &mut Chat, kind: Kind, from: &str, to: &str, text: &str, t: u64| {
            n += 1;
            let l = Line { id: format!("desk-{n:016x}-{n}"), time: t, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text: text.into() };
            chat.add(l.clone());
            l
        };
        add(&mut chat, Kind::Done, "x", "y", &done_text("none", true, "start"), 1);
        add(&mut chat, Kind::Lead, "you@desk", "claude", "", 2);
        add(&mut chat, Kind::Model, "chat", "chat", PROGRAM_MODEL, 3);
        // the person's line to the chatbot, and claude's: no tasks (it takes none), and it may hand work on
        let to_chat = add(&mut chat, Kind::Order, "you@desk", "chat", "what is everyone on?", 10);
        add(&mut chat, Kind::Order, "claude", "chat", "@chat a test", 11);
        assert!(!is_task(&chat.lines, &to_chat.id) && is_program(&chat.lines, "chat"));
        let routed = add(&mut chat, Kind::Order, "chat", "robin", "@robin the user asks for shots", 12);
        assert_eq!(chat.refused(&routed), None);
        assert!(is_task(&chat.lines, &routed.id), "what the chatbot hands on is a task for robin");
        // a report back to the giver: not a task, held as a plain line, shown as from, waits for idle
        let job = add(&mut chat, Kind::Order, "claude", "atlas", "the page", 20);
        let report = add(&mut chat, Kind::Order, "atlas", "claude", "@claude the page is on branch x", 30);
        assert!(is_task(&chat.lines, &job.id) && !is_task(&chat.lines, &report.id));
        let mut held = report.clone();
        held.kind = held_kind(&chat.lines, &report);
        assert_eq!(held.kind, Kind::Say);
        assert!(waits_for_idle(&held) && as_typed(&held).starts_with("[chat: from atlas]"), "{}", as_typed(&held));
        let mut order = job.clone();
        order.kind = held_kind(&chat.lines, &job);
        assert!(!waits_for_idle(&order) && as_typed(&order).starts_with("[chat: order from claude]"));
        // back to Claude Code: said again, and it takes tasks once more
        add(&mut chat, Kind::Model, "chat", "chat", "Claude Code", 40);
        let now_task = add(&mut chat, Kind::Order, "you@desk", "chat", "a job", 41);
        assert!(!is_program(&chat.lines, "chat") && is_task(&chat.lines, &now_task.id));
        assert!(says_no_reply("Thanks, nothing more needed from you.") && says_no_reply("Please don't reply to this one"));
    }

    #[test]
    fn the_board_folds_old_open_tasks_under_a_count() {
        let task = |id: &str, agent: &str, time: u64, state: TaskState| Task { id: id.into(), agent: agent.into(), from: "you@desk".into(), time, text: id.into(), state, parent: None };
        let now = 10_000;
        let list = vec![
            task("c1", "claude", 100, TaskState::Taken),
            task("c2", "claude", 200, TaskState::Taken),
            task("c3", "claude", 300, TaskState::Taken),          // claude's newest open: shown
            task("j1", "sam", 150, TaskState::Blocked("why".into(), 160)),   // blocked: shown
            task("j2", "sam", 400, TaskState::Done("ok".into(), 9_900)),     // closed lately: shown
            task("h1", "desk-1", 9_000, TaskState::Taken),          // this hour: shown
            task("h2", "desk-1", 9_500, TaskState::Given),
        ];
        let (shown, folded) = tasks_folded(&list, now);
        assert_eq!(shown.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["c3", "j1", "j2", "h1", "h2"]);
        assert_eq!(folded.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(), vec!["c1", "c2"]);
    }

    #[test]
    fn a_line_survives_its_file() {
        let l = Line { id: "desk-1f-2".into(), time: 1_800_000_000, from: "you@desk".into(), human: true, kind: Kind::Order, to: "desk-1".into(), text: "run\tthe tests\nthen \\ say so".into() };
        assert_eq!(Line::read(&l.write()), Some(l.clone()));
        assert_eq!(Line::read(&(l.write() + "\r\n")), Some(l));
        assert_eq!(Line::read("not a line"), None);
        assert_eq!(unhex(&hex("héllo\n".as_bytes())), Some("héllo\n".as_bytes().to_vec()));
        assert_eq!(unhex("abc"), None);
    }

    #[test]
    fn the_highest_model_gets_the_star() {
        assert!(rank("Fable 5.2") > rank("Opus 5.5"));
        assert!(rank("claude-opus-5-5") > rank("claude-opus-5-1"));
        assert!(rank("Opus 5.5") > rank("Sonnet 5.5") && rank("Sonnet 5.5") > rank("claude-haiku-5-5"));
        assert_eq!(rank("claude-opus-5-5"), rank("Opus 5.5"));
        assert_eq!(rank("something else"), None);
        assert_eq!([maker("GPT-6"), maker("gpt-6-codex"), maker("deepseek-flash"), maker("something else"), maker("")], [Some(Maker::OpenAi), Some(Maker::OpenAi), Some(Maker::DeepSeek), None, None]);
        let agents = |list: &[(&str, &str)]| list.iter().map(|(a, m)| (a.to_string(), m.to_string())).collect::<Vec<_>>();
        assert_eq!(highest(&agents(&[("desk-1", "Opus 5.5"), ("claude", "Fable 5.2"), ("x", "no idea")])), vec!["claude"]);
        assert_eq!(highest(&agents(&[("a", "Opus 5.5"), ("b", "claude-opus-5-5")])), vec!["a", "b"]);
        assert!(highest(&agents(&[("a", "who knows")])).is_empty());
    }

    #[test]
    fn the_board_is_its_newest_version() {
        let mut chat = Chat::load(None);
        assert!(chat.board().is_none());
        for text in ["first", "second\nline"] {
            let l = chat.line("desk", "claude", false, Kind::Board, "", text);
            assert_eq!(Line::read(&l.write()), Some(l.clone()));
            chat.add(l);
        }
        let l = chat.line("desk", "you@desk", true, Kind::Say, "", "hello");
        chat.add(l);
        assert_eq!(chat.board().unwrap().text, "second\nline");
        // without the headings it's all project; with them, each half comes back as it went in
        assert_eq!(chat.board_parts(), (String::new(), "second\nline".to_string()));
        assert_eq!(board_parts(&board_join("tag people\nask first", "taking X")), ("tag people\nask first".to_string(), "taking X".to_string()));
        assert_eq!(board_parts(&board_join("", "")), (String::new(), String::new()));
    }

    #[test]
    fn a_swaps_answer_is_found_whatever_powershell_puts_around_it() {
        let answer = "699 laptop sam,laptop-1 -\nlaptop-1-18ec-1\t1795946590\tlaptop-1\tA\tsay\t\thello\n";
        let h = hex(answer.as_bytes());
        let clixml = "#< CLIXML\r\n<Objs Version=\"1.1.0.1\" xmlns=\"http://schemas.microsoft.com/powershell/2004/04\"><Obj S=\"progress\" RefId=\"0\"><MS><I64 N=\"SourceId\">1</I64><PR N=\"Record\"><AV>Preparing modules for first use.</AV><AI>0</AI><Nil /><PI>-1</PI><PC>-1</PC></PR></MS></Obj></Objs>";
        let (a, b) = h.split_at(70);
        for text in [
            format!("{h}\n"),
            format!("Some banner\r\n{h}\r\n"),
            // as it came from the laptop: the record's start before, its body after the hex
            format!("#< CLIXML\r\n{h}\n<Objs><Obj S=\"progress\"></Obj></Objs>"),
            // and, with a long answer, right in the middle of it (what kept desk's tab from ever reading one)
            format!("{a}{clixml}{b}\n"),
            format!("{clixml}{h}\n"),
        ] {
            assert_eq!(sync_answer(&text).as_deref(), Some(answer), "{text}");
        }
        assert_eq!(sync_answer(""), None);
        assert_eq!(sync_answer("error: pingpong isn't running\n"), None);
        assert_eq!(sync_answer(&format!("{}\n", hex(b"no number here\n"))), None);
    }

    #[test]
    fn a_chat_swap_fits_on_a_windows_command_line() {
        let win = sync_limits(true);
        // a batch is filled up to its size, never past it; the first line goes even when big
        assert_eq!(fit(0, 3400, win), Fit::Add);
        assert_eq!(fit(2700, 100, win), Fit::Add);
        assert_eq!(fit(2700, 3386, win), Fit::Stop); // (what got desk's tab to the laptop stuck)
        assert_eq!(fit(0, 5001, win), Fit::Skip);
        assert_eq!(fit(0, 9000, sync_limits(false)), Fit::Add);
        assert_eq!(fit(39_000, 1500, sync_limits(false)), Fit::Stop);
        // the worst a swap can be (one line at the single-line limit, or a full batch plus the
        // biggest line that's let in after it), as the tab sends it: under Windows' 32767
        let numbers = Swap { log: "0123456789abcdef".into(), from: 99_999_999, to: 99_999_999, of: "0123456789abcdef".into(), had: 99_999_999 };
        let me = format!("laptop {} {} {}", ["sam"; 8].join(","), ["sam"; 8].join(","), format!("load:{} {}", "9".repeat(295), numbers.write()));
        let worst = win.1.max(win.0);
        let command = crate::ssh::powershell(&format!(
            "$p = (Get-Command pp -ErrorAction SilentlyContinue).Source; if (-not $p) {{ $p = \"$env:USERPROFILE\\pingpong\\pp.exe\" }}; & $p chat-sync 999999 {} {me}; exit $LASTEXITCODE",
            hex(&vec![b'x'; worst])
        ));
        // (and sshd there may put it inside powershell -c "..." again)
        assert!(command.len() + 40 < 32767, "{}", command.len());
        let over = crate::ssh::powershell(&hex(&vec![b'x'; 6200]));
        assert!(over.len() > 32767);
    }

    #[test]
    fn a_message_is_taken_once() {
        let mut chat = Chat::load(None);
        let l = chat.line("desk", "you@desk", true, Kind::Say, "", "hello");
        assert!(chat.add(l.clone()));
        assert!(!chat.add(l));
        assert_eq!(chat.lines.len(), 1);
        assert_ne!(chat.line("desk", "a", true, Kind::Say, "", "x").id, chat.line("desk", "a", true, Kind::Say, "", "x").id);
    }

    #[test]
    fn mid_job_takes_what_cannot_wait_and_leaves_the_rest() {
        let dir = std::env::temp_dir().join(format!("pp-step-{}", std::process::id())).join("inbox");
        let mut chat = Chat::load(None);
        let ask = chat.line("desk", "scout", false, Kind::Order, "probe", "which port does the page use?");
        let aside = chat.line("desk", "scout", false, Kind::Say, "probe", "merged, no reply needed");
        let done = chat.line("desk", "robin", false, Kind::Done, "probe", "id\nfinished");
        let nudge = Line { id: "n1".into(), time: now(), from: "pingpong".into(), human: false, kind: Kind::Say, to: "probe".into(), text: "[chat] you have had task x for 10 min".into() };
        let board = Line { text: "[board] scout posted on #abcde plan: use 7464".into(), id: "b1".into(), ..nudge.clone() };
        for l in [&ask, &aside, &done, &nudge, &board] {
            inbox_add(&dir, "probe", l).unwrap();
        }
        // the question and the watched thread's post come now; the aside, the report and the nudge wait
        let now_ids: Vec<String> = inbox_take_step(&dir, "probe").unwrap().into_iter().map(|l| l.id).collect();
        assert_eq!(now_ids, vec![ask.id.clone(), "b1".to_string()]);
        let later: Vec<String> = inbox_unread(&dir, "probe").into_iter().map(|l| l.id).collect();
        assert_eq!(later, vec![aside.id.clone(), done.id.clone(), "n1".to_string()]);
        // nothing new: nothing taken, and what waits is untouched
        assert!(inbox_take_step(&dir, "probe").unwrap().is_empty());
        assert_eq!(inbox_unread(&dir, "probe").len(), 3);
        // a watch is kept, listed once, and dropped
        watch(&dir, "probe", "t1", true).unwrap();
        watch(&dir, "probe", "t1", true).unwrap();
        watch(&dir, "probe", "t2", true).unwrap();
        assert_eq!(watching(&dir, "probe"), vec!["t1", "t2"]);
        watch(&dir, "probe", "t1", false).unwrap();
        assert_eq!(watching(&dir, "probe"), vec!["t2"]);
        assert!(watching(&dir, "nobody").is_empty());
        let _ = std::fs::remove_dir_all(dir.parent().unwrap());
        assert!(NOTES_HOOK.contains("\"PostToolUse\"") && NOTES_HOOK.contains("pingpong inbox --step"));
        // (a failed tool call runs the other event: a message must not wait for a command that succeeds)
        assert!(NOTES_HOOK.contains("\"PostToolUseFailure\"") && NOTES_HOOK.contains("pingpong inbox --step PostToolUseFailure"));
        // (in both events the inbox step stays first, and the audit record is the exact second command)
        let audit_hook = r#"{"type":"command","command":"pingpong audit --record"}"#;
        let (post_at, failure_at, session_at) = (
            NOTES_HOOK.find(r#""PostToolUse":"#).unwrap(),
            NOTES_HOOK.find(r#""PostToolUseFailure":"#).unwrap(),
            NOTES_HOOK.find(r#""SessionStart":"#).unwrap(),
        );
        let (post, failure) = (&NOTES_HOOK[post_at..failure_at], &NOTES_HOOK[failure_at..session_at]);
        for (event, part, inbox) in [
            ("PostToolUse", post, r#"{"type":"command","command":"pingpong inbox --step"}"#),
            ("PostToolUseFailure", failure, r#"{"type":"command","command":"pingpong inbox --step PostToolUseFailure"}"#),
        ] {
            let inbox_at = part.find(inbox).unwrap_or_else(|| panic!("{event}: inbox command must be first: {part}"));
            let audit_at = part.find(audit_hook).unwrap_or_else(|| panic!("{event}: audit command missing: {part}"));
            assert!(inbox_at < audit_at, "{event}: inbox command before audit command: {part}");
            assert!(part.contains(&format!("{inbox},{audit_hook}]}}]")), "{event}: inbox first, exact audit second: {part}");
        }
        // (the hook outlasts the wait for an answer: one that's cut off lets the command through)
        assert!(serde_json::from_str::<serde_json::Value>(NOTES_HOOK).is_ok_and(|h| h["hooks"]["PreToolUse"][0]["hooks"][0]["command"] == "pingpong approve --check"));
        assert!(NOTES_HOOK.contains("\"timeout\":660") && crate::approve::WAIT_SECS + 20 < 660);
    }

    #[test]
    fn what_is_typed() {
        assert_eq!(typed("@DESK-1  run the tests "), Ok((Kind::Order, "desk-1".into(), "run the tests".into())));
        assert_eq!(typed("/stop @desk-1"), Ok((Kind::Stop, "desk-1".into(), String::new())));
        assert_eq!(typed("/kill desk-2"), Ok((Kind::Kill, "desk-2".into(), String::new())));
        assert_eq!(typed("hello both"), Ok((Kind::Say, String::new(), "hello both".into())));
        assert!(typed("@desk-1").is_err());
        assert_eq!(typed("/rename @laptop-1 ClaudeJr"), Ok((Kind::Rename, "laptop-1".into(), "claudejr".into())));
        assert_eq!(typed("/model @Kite claude-opus-5-6[1m]"), Ok((Kind::Model, "kite".into(), "claude-opus-5-6[1m]".into())));
        for bad in ["/model", "/model @kite", "/model @all opus", "/model @kite two words", "/model @kite $(reboot)", "/model @kite --help"] {
            assert!(typed(bad).is_err(), "{bad}");
        }
        assert_eq!(typed("/lead @Claude"), Ok((Kind::Lead, "claude".into(), String::new())));
        assert_eq!(typed("/lead"), Ok((Kind::Lead, String::new(), String::new())));
        assert_eq!(mentions("hello @everyone"), vec!["all"]);
        assert!(typed("/rename @laptop-1").is_err() && typed("/rename @a all").is_err() && typed("/rename a b c").is_err());
        assert_eq!(mentions("go ahead @Claude, and tell @laptop-1. (not an@address) @all @claude"), vec!["claude", "laptop-1", "all"]);
        assert!(mentions("no names here").is_empty());
        assert_eq!(unsigned("sam", "sam: done"), "done");
        assert_eq!(unsigned("sam", "Sam here: all tests pass"), "all tests pass");
        assert_eq!(unsigned("sam", "sam-to-be (sam): renamed"), "renamed");
        assert_eq!(unsigned("sam", "desk-1: said this, and sam agrees"), "desk-1: said this, and sam agrees");
        assert_eq!(unsigned("sam", "note: sam is fine"), "note: sam is fine");
        assert_eq!(unsigned("sam", "sam:"), "sam:");
        assert!(mentions("say `@desk-1` or \"@sam\" or '@claude', and \\@laptop-1").is_empty());
        assert_eq!(mentions("don't wait, @desk-1: it's '@sam' that's done"), vec!["desk-1"]);
        assert_eq!(mentions("```\npingpong say \"@claude hi\"\n``` then @sam"), vec!["sam"]);
        assert_eq!(mentions("the agents' work, @desk-1"), vec!["desk-1"]);
        assert_eq!(mentions("an open \"quote @desk-1"), vec!["desk-1"]);     // (never closed: not a quote)
        assert!(typed("/stop").is_err());
        assert_eq!(unnames(&names(&["desk-1".to_string(), "b".to_string()])), vec!["desk-1", "b"]);
        assert!(unnames(&names(&[])).is_empty());
        let mut all: Vec<String> = AGENT_NAMES.iter().map(|n| n.to_string()).collect();
        all.push("laptop-1".into());
        assert_eq!(free_name("Laptop", &all), "laptop-2");
        assert!(good_name(&free_name("@odd name!", &[])));
        assert!(good_name("desk-1") && !good_name("all") && !good_name("a b") && !good_name("x;rm"));
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("pingpong-test-{tag}-{}-{}", std::process::id(), now()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn audit_failed_append_can_be_retried() {
        let dir = temp_dir("append-error");
        let path = dir.join("chat.log");
        let mut chat = Chat::load(Some(path.clone()));
        std::fs::create_dir(&path).unwrap();
        let line = chat.line("desk", "you@desk", true, Kind::Say, "", "keep this");
        assert!(!chat.add(line.clone()));
        assert!(chat.lines.is_empty());
        std::fs::remove_dir(&path).unwrap();
        assert!(chat.add(line.clone()));
        assert!(!chat.add(line));
        assert_eq!(Chat::load(Some(path)).lines.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_unreadable_inbox_is_preserved() {
        let dir = temp_dir("bad-inbox");
        std::fs::create_dir_all(&dir).unwrap();
        let file = inbox_file(&dir, "kite");
        let mut chat = Chat::load(None);
        let a = chat.line("desk", "you@desk", true, Kind::Order, "kite", "go");
        let b = chat.line("desk", "you@desk", true, Kind::Order, "kite", "again");
        let aside = dir.join(".kite.unreadable");
        std::fs::write(&aside, b"previous\n").unwrap();
        inbox_add(&dir, "kite", &a).unwrap();
        let mut bytes = std::fs::read(&file).unwrap();
        bytes.extend_from_slice(b"bad row\n");
        bytes.extend_from_slice(pack(&[b.clone()]).as_bytes());
        std::fs::write(&file, bytes).unwrap();
        assert_eq!(inbox_take(&dir, "kite").unwrap(), vec![a,b]);
        assert_eq!(std::fs::read(&aside).unwrap(), b"previous\nbad row\n");
        std::fs::remove_file(&aside).unwrap();
        std::fs::create_dir(&aside).unwrap();
        std::fs::write(&file, [0xff]).unwrap();
        assert!(inbox_take_step(&dir, "kite").is_err());
        assert_eq!(std::fs::read(&file).unwrap(), [0xff]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn audit_stale_snapshot_cannot_claim_again() {
        let dir = temp_dir("inbox-claim");
        let line = Chat::load(None).line("desk", "you@desk", true, Kind::Order, "kite", "go");
        inbox_add(&dir, "kite", &line).unwrap();
        let snapshot = inbox_unread(&dir, "kite");
        inbox_take(&dir, "kite").unwrap();
        assert!(inbox_take_one(&dir, "kite", &snapshot[0].id).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_inbox_keeps_whole_messages_in_order() {
        let dir = temp_dir("inbox");
        let mut chat = Chat::load(None);
        let a = chat.line("desk", "claude", false, Kind::Order, "laptop-1", "first\nwith a second line\tand a tab");
        let b = chat.line("desk", "you@desk", true, Kind::Order, "laptop-1", "second \\ one");
        assert!(inbox_unread(&dir, "laptop-1").is_empty());
        inbox_add(&dir, "laptop-1", &a).unwrap();
        inbox_add(&dir, "laptop-1", &b).unwrap();
        // one line a message, each the chat's own line (so its id comes along)
        let file = std::fs::read_to_string(dir.join("laptop-1")).unwrap();
        assert_eq!(file.lines().count(), 2);
        assert_eq!(file, pack(&[a.clone(), b.clone()]));
        assert_eq!(inbox_unread(&dir, "laptop-1"), vec![a.clone(), b.clone()]);
        assert!(inbox_unread(&dir, "desk-1").is_empty());
        // what pingpong inbox prints: each in full, as it would have been typed, with its id
        let shown = inbox_shown(&[a.clone(), b.clone()]);
        assert!(shown.starts_with("2 new messages:"));
        assert!(shown.contains(&format!("({})\n[chat: order from claude] first\nwith a second line\tand a tab\n", a.id)));
        assert!(shown.contains("[chat: from you@desk] second \\ one"));
        assert_eq!(inbox_shown(&[]), "No new messages.\n");
        // taking them empties it
        assert_eq!(inbox_take(&dir, "laptop-1").unwrap(), vec![a, b.clone()]);
        assert!(inbox_unread(&dir, "laptop-1").is_empty());
        assert!(inbox_take(&dir, "laptop-1").unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
        // the tick for what was read survives the chat's file, and isn't shown as a line
        let r = Line { id: "desk-2-1".into(), time: 1_800_000_000, from: "laptop-1".into(), human: false, kind: Kind::Read, to: String::new(), text: "desk-1-1 desk-1-2".into() };
        assert_eq!(Line::read(&r.write()), Some(r.clone()));
        assert!(r.kind.hidden() && Kind::Got.hidden() && !Kind::Order.hidden());
        assert_eq!(nudge_text(3), "[chat] 3 new: run pingpong inbox");
        // an answer waits as it's to be typed (the question was looked up when it came)
        let ans = Line { id: "desk-3-1".into(), time: 1_800_000_000, from: "you@desk".into(), human: true, kind: Kind::Answer, to: "laptop-1".into(), text: answer_delivered("you@desk", "Push it?", "yes") };
        assert_eq!(as_typed(&ans), "[chat: answer from you@desk] Push it? -> yes");
    }

    #[test]
    fn a_message_is_put_in_an_inbox_once_however_often_it_comes() {
        let root = temp_dir("inbox-once");
        let dir = root.join("inbox");
        let mut chat = Chat::load(None);
        let a = chat.line("desk", "claude", false, Kind::Order, "kite", "build it");
        for _ in 0..3 {
            inbox_add(&dir, "kite", &a).unwrap(); // (still unread)
        }
        assert_eq!(inbox_take(&dir, "kite").unwrap(), vec![a.clone()]);
        inbox_add(&dir, "kite", &a).unwrap(); // (read already)
        assert!(inbox_unread(&dir, "kite").is_empty() && inbox_had(&dir, "kite", &a.id));
        // another agent's own copy, the same words again under a new id, and one put back untyped, do come
        inbox_add(&dir, "wren", &a).unwrap();
        let again = chat.line("desk", "claude", false, Kind::Order, "kite", "build it");
        inbox_add(&dir, "kite", &again).unwrap();
        inbox_take_one(&dir, "kite", &again.id).unwrap();
        inbox_put_back(&dir, "kite", &again).unwrap();
        assert_eq!((inbox_unread(&dir, "wren").len(), inbox_take(&dir, "kite").unwrap()), (1, vec![again.clone()]));
        // an inbox from before ids were noted: what waits in it isn't added twice either
        std::fs::write(dir.join("old"), pack(std::slice::from_ref(&a))).unwrap();
        inbox_add(&dir, "old", &a).unwrap();
        assert_eq!(inbox_unread(&dir, "old").len(), 1);
        // the ids kept are bounded, the newest staying
        let file = had_dir(&dir).join("kite");
        std::fs::write(&file, (0..HAD_KEPT * 2).map(|n| format!("desk-{n}\n")).collect::<String>()).unwrap();
        inbox_add(&dir, "kite", &a).unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap().lines().count(), HAD_KEPT + 1);
        assert!(inbox_had(&dir, "kite", &a.id) && inbox_had(&dir, "kite", &format!("desk-{}", HAD_KEPT * 2 - 1)) && !inbox_had(&dir, "kite", "desk-1"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn what_is_said_to_nobody_goes_to_the_keeper_or_the_lead() {
        let running = |names: &[&str]| names.iter().map(|n| n.to_string()).collect::<Vec<_>>();
        let to = |setting: &str, names: &[&str], lead: &str| room_keeper(setting, &running(names), lead);
        assert_eq!(to(" Chat ", &["kite", "chat"], "kite").as_deref(), Some("chat"));
        assert_eq!(to("chat", &["wren", "kite"], "kite").as_deref(), Some("kite"));
        assert_eq!(to("chat", &["wren"], "kite").as_deref(), Some("wren"));
        assert_eq!((to("chat", &["wren", "robin"], "kite"), to("chat", &["wren", "robin"], ""), to("", &["wren"], "wren")), (None, None, None));
    }

    #[test]
    fn an_ended_agent_starts_again_as_it_was() {
        let folder = std::env::temp_dir().join(format!("pingpong-ended-{}", std::process::id()));
        let path = folder.join("agents");
        change_remembered(&path, |all| {
            for (name, session, command) in [("kite", "", "pingpong turns kite --stay pingpong-codex ask kite"), ("wren", "0b0f", "")] {
                all.push(Remembered { name: name.into(), dir: "/w".into(), session: session.into(), command: command.into(), extra: vec![("sandbox".into(), "edit".into())] });
            }
        });
        let kept = || parse_remembered(&std::fs::read_to_string(&path).unwrap());
        let before = kept();
        forget_in(&path, "kite");
        forget_in(&path, "wren");
        assert!(kept().iter().all(|a| a.extra(ENDED) == "yes" && a.session.is_empty()));
        assert_eq!(revive_in(&path, "kite"), Some((before[0].clone(), true)));
        assert_eq!(revive_in(&path, "kite"), Some((before[0].clone(), false)));
        assert_eq!((kept()[0].extra(ENDED), kept()[1].extra(ENDED)), ("", "yes"));
        assert_eq!(revive_in(&path, "nobody"), None);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_new_welcome_takes_the_place_of_one_that_waits() {
        let dir = std::env::temp_dir().join(format!("pingpong-drop-{}", std::process::id()));
        for id in ["welcome-kite-1", "desk-1", "welcome-kite-old-1"] {
            let l = Line { id: id.into(), time: 1, from: "pingpong".into(), human: false, kind: Kind::Say, to: "kite".into(), text: "hi".into() };
            inbox_add(&dir, "kite", &l).unwrap();
        }
        inbox_drop(&dir, "kite", "welcome-kite-1").unwrap();
        assert_eq!(inbox_unread(&dir, "kite").iter().map(|l| l.id.as_str()).collect::<Vec<_>>(), ["desk-1", "welcome-kite-old-1"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_turns_agent_runs_once_for_a_message() {
        let dir = temp_dir("turns-ran");
        let id = "desk-18ee235d490f54cc-77";
        let typed = with_id("[chat: order from claude] build it", id);
        assert_eq!(split_id(&typed), ("[chat: order from claude] build it", Some(id)));
        for plain in ["build it", "see [id: 7]", "a list [x]", ""] {
            assert_eq!(split_id(plain), (plain, None));
        }
        assert_eq!(with_id("welcome", "welcome-kite-1800000000"), "welcome", "pingpong's own notes have no such id");
        assert!(first_time(&dir, "kite", id));
        assert!(!first_time(&dir, "kite", id) && first_time(&dir, "wren", id));
        let _ = std::fs::remove_dir_all(&dir);
    }

    // what Claude Code's terminal shows, as tmux capture-pane prints it
    const RULE: &str = "────────────────────────────────────────────────────────────────────────────";

    fn screen(body: &str, footer: &str) -> String {
        format!("● Done: the tests pass.\n\n{RULE}\n{body}\n{RULE}\n  {footer}\n")
    }

    #[test]
    fn only_claude_code_is_waited_for() {
        for c in ["claude", "node", "/usr/bin/node", "2.1.30", " claude\n"] {
            assert!(is_claude_code(Some(c)), "{c}");
        }
        assert!(is_claude_code(None)); // (couldn't ask: wait, rather than type into a dialog)
        for c in ["cat", "bash", "sh", "python3", "less", "vim", "claude-blobs", "v2"] {
            assert!(!is_claude_code(Some(c)), "{c}");
        }
    }

    #[test]
    fn a_renamed_prompt_and_a_suggestion() {
        // scout's pane at 09:50 on 30 Nov, captured with its styles (tmux capture-pane -e): renamed,
        // so its name is in the top rule, idle, and Claude Code suggests (dimly) what was typed last
        let rule = "─".repeat(30);
        let scout = format!("\x1b[38;5;244m{rule} scout ─\n\x1b[39m❯\u{a0}\x1b[2mrun pingpong inbox\x1b[0m\n\x1b[38;5;244m{rule}\n\x1b[39m  \x1b[38;5;211m⏵⏵ bypass permissions on\x1b[38;5;246m (shift+tab to cycle)\x1b[39m\n");
        let plain = strip_codes(&scout);
        assert!(plain.starts_with(&format!("{rule} scout ─\n❯\u{a0}run pingpong inbox\n")), "{plain:?}");
        assert!(ready_prompt(&plain), "a renamed agent's prompt is still a prompt");
        assert_eq!(prompt_input(&scout).as_deref(), Some(""), "the dim suggestion isn't typed text");
        // the same with the text really typed (not dim): it's there
        let typed = scout.replace("\x1b[2mrun pingpong inbox\x1b[0m", "[chat] 1 new: run pingpong inbox");
        assert_eq!(prompt_input(&typed).as_deref(), Some("[chat] 1 new: run pingpong inbox"));
        // half dim: what's typed, then the suggestion's rest
        let half = scout.replace("\x1b[2mrun pingpong inbox\x1b[0m", "run \x1b[2mpingpong inbox\x1b[22m");
        assert_eq!(prompt_input(&half).as_deref(), Some("run"));
        // no prompt at all
        // (Claude Code 2.1.355: the cursor on the suggestion's first letter; then on a letter of typed text)
        let line = |l: &str| format!("{RULE}\n{l}\n{RULE}\n");
        assert_eq!(prompt_input(&line("\x1b[39m❯\u{a0}\x1b[7mO\x1b[0;2mnce fixed, send a message\x1b[0m")).as_deref(), Some(""));
        assert_eq!(prompt_input(&line("\x1b[39m❯\u{a0}typed\x1b[7m \x1b[0m")).as_deref(), Some("typed"));
        assert_eq!(prompt_input(&line("\x1b[39m❯\u{a0}ty\x1b[7mp\x1b[0med")).as_deref(), Some("typed"));
        assert_eq!(prompt_input("you@desk ~ $ \n"), None);
        assert!(is_rule(&rule) && is_rule(&format!("╭{rule}╮")) && is_rule(&format!("{rule} scout ─")));
        assert!(!is_rule("──── a short one") && !is_rule("text ────────────────────") && !is_rule(&format!("{rule} trailing words")));
        assert_eq!(strip_codes("\x1b]0;title\x07a\x1b[1;31mb\x1b[0m"), "ab");
    }

    #[test]
    fn a_ready_prompt_is_told_from_the_rest() {
        // ready: the empty prompt between its rules, nothing running
        assert!(ready_prompt(&screen("❯ ", "⏵⏵ bypass permissions on (shift+tab to cycle)")));
        assert!(ready_prompt(&screen("❯", "? for shortcuts")));
        // the agent's own words above the prompt don't make it a dialog, nor does a suggested prompt
        assert!(ready_prompt(&("● Would you like me to go on? Do you want the long version?\n".to_string() + &screen("❯\u{a0}update the notes", "⏵⏵ bypass permissions on (shift+tab to cycle)"))));
        assert!(ready_prompt(&(screen("❯ ", "⏵⏵ bypass permissions on (shift+tab to cycle)") + "\n\n\n")));
        // the older look: a box with "> " in it
        assert!(ready_prompt("● Hi\n\n╭──────────────────────────────╮\n│ >                            │\n╰──────────────────────────────╯\n  ? for shortcuts\n"));
        // working: it says so
        assert!(!ready_prompt(&format!(
            "· Forming… (53s · ↓ 4.1k tokens · thought for 22s)\n  ⎿  Tip: Use /btw to ask a side question without interrupting Claude\n\n{RULE}\n❯ \n{RULE}\n  ⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt\n"
        )));
        // a permission question
        assert!(!ready_prompt(&format!(
            "{RULE}\n Bash command\n\n   rm -rf build\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. Yes, and don't ask again\n   3. No, and tell Claude what to do differently (esc)\n\n Esc to cancel\n"
        )));
        // a question for the user (AskUserQuestion)
        assert!(!ready_prompt(&format!(
            "{RULE}\n ☐ Layout\n\nWhich layout should the mixer use?\n\n❯ 1. Two columns\n  2. One column\n  3. Type something.\n{RULE}\nEnter to select · ↑/↓ to navigate · Esc to cancel\n"
        )));
        // the folder trust question at start
        assert!(!ready_prompt(&format!(
            "{RULE}\n Do you trust the files in this folder?\n\n /home/you/projects/x\n\n ❯ 1. Yes, proceed\n   2. No, exit\n\n Enter to confirm · Esc to exit\n"
        )));
        // a numbered choice between rules is a dialog, even with no words around it
        assert!(!ready_prompt(&screen("❯ 1. Yes", "")));
        // no prompt at all: a shell, a blank pane, a prompt scrolled away
        assert!(!ready_prompt("you@desk ~ $ \n"));
        assert!(!ready_prompt(""));
        assert!(!ready_prompt(&format!("{RULE}\n❯ \n")));
    }

    #[test]
    fn an_urgent_order_goes_into_a_working_prompt_but_never_a_dialog() {
        let working = format!("· Forming… (53s · ↓ 4.1k tokens)\n\n{RULE}\n❯ \n{RULE}\n  ⏵⏵ bypass permissions on (shift+tab to cycle) · esc to interrupt\n");
        assert!(!prompt_open(&working, false) && prompt_open(&working, true));
        assert!(prompt_open(&screen("❯ ", "? for shortcuts"), true), "idle is open too");
        // (a permission question, a question for the user, or a dialog while working: never)
        let permission = format!("{RULE}\n Bash command\n\n   rm -rf build\n\n Do you want to proceed?\n ❯ 1. Yes\n   2. No\n\n Esc to cancel\n");
        let question = format!("{RULE}\n ☐ Layout\n\nWhich one?\n\n❯ 1. Two columns\n  2. One column\n{RULE}\nEnter to select · ↑/↓ to navigate · Esc to cancel\n");
        for s in [permission, question, screen("❯ 1. Yes", "esc to interrupt")] {
            assert!(!prompt_open(&s, true), "{s}");
        }
        // marked, and typed as urgent
        let mut chat = Chat::load(None);
        let l = chat.line("desk", "claude", false, Kind::Order, "sam", &urgent_text("stop the build, the disk is full"));
        assert!(is_urgent(&l) && l.text == "(now) stop the build, the disk is full");
        assert_eq!(as_typed(&l), "[chat: urgent, from claude] stop the build, the disk is full");
        let plain = chat.line("desk", "claude", false, Kind::Order, "sam", "(now)less");
        assert!(!is_urgent(&plain));
    }

    #[test]
    fn an_ask_and_its_answer_survive_their_file() {
        let choices = vec!["yes".to_string(), "not  now".to_string(), "".to_string(), "push\nit".to_string()];
        let text = ask_text("Push 0.9.3\nto GitHub?", &choices);
        assert_eq!(read_ask(&text), ("Push 0.9.3 to GitHub?".to_string(), vec!["yes".to_string(), "not now".to_string(), "push it".to_string()]));
        assert_eq!(read_ask(&ask_text("Which colour?", &[])), ("Which colour?".to_string(), vec![]));
        let mut chat = Chat::load(None);
        let ask = chat.line("desk", "sam", false, Kind::Ask, "you", &text);
        assert_eq!(Line::read(&ask.write()), Some(ask.clone()));
        let answer = chat.line("laptop", "you@laptop", true, Kind::Answer, "sam", &answer_text(&ask.id, "not now"));
        assert_eq!(Line::read(&answer.write()), Some(answer.clone()));
        assert_eq!(read_answer(&answer.text), Some((ask.id.clone(), "not now".to_string())));
        assert_eq!(read_answer("no id here"), None);
        assert_eq!(answer_delivered("you@laptop", "Push 0.9.3 to GitHub?", "not now"), "[chat: answer from you@laptop] Push 0.9.3 to GitHub? -> not now");
        assert!(ask.shown().contains("[yes / not now / push it]"));
        assert_eq!(answer.shown(), "@sam not now");
    }

    #[test]
    fn search_finds_every_word_whatever_the_case() {
        assert!(matches_all("Build the Windows release", "windows BUILD"));
        assert!(!matches_all("Build the Windows release", "windows linux"));
        assert!(!matches_all("anything", "   "), "an empty search matches nothing");
        let mut chat = Chat::load(None);
        let a = forum(&mut chat, "sam", Kind::Say, "", "the Windows build is green", 10);
        forum(&mut chat, "claude", Kind::Say, "", "Linux only", 20);
        let c = forum(&mut chat, "you@desk", Kind::Order, "sam", "ship the windows zip", 30);
        forum(&mut chat, "pingpong", Kind::Got, "sam", &c.id, 31);
        let found = search_lines(&chat.lines, "WINDOWS");
        assert_eq!(found.iter().map(|&i| chat.lines[i].id.clone()).collect::<Vec<_>>(), vec![a.id.clone(), c.id.clone()]);
        // who wrote it counts, and hidden lines (a Got) never match
        assert_eq!(search_lines(&chat.lines, "sam green").len(), 1);
        assert!(search_lines(&chat.lines, &c.id).is_empty());
        let shown = search_shown(&chat.lines, "windows", false);
        assert_eq!(shown.lines().count(), 2);
        assert!(shown.lines().next().unwrap().ends_with("sam: the Windows build is green"));
        assert_eq!(search_shown(&chat.lines, "nothing here", false), "no matches\n");
        assert!(search_shown(&chat.lines, " ", false).starts_with("pingpong search WORDS"));
    }

    #[test]
    fn search_on_the_board_finds_titles_and_posts() {
        let mut chat = Chat::load(None);
        let t1 = forum(&mut chat, "sam", Kind::Topic, "Projects", &topic_text("Synth mixer", "two columns"), 10);
        let t2 = forum(&mut chat, "claude", Kind::Topic, "General", &topic_text("Lunch", "soup"), 20);
        forum(&mut chat, "desk-1", Kind::Post, &t2.id, "the mixer needs soup too", 30);
        forum(&mut chat, "desk-1", Kind::Post, &t1.id, "mixer: done", 40);
        let all = threads(&chat.lines);
        let found: Vec<(String, usize)> = search_threads(&all, "MIXER").into_iter().map(|(i, n)| (all[i].title.clone(), n)).collect();
        assert!(found.contains(&("Synth mixer".to_string(), 1)), "the title, and one post");
        assert!(found.contains(&("Lunch".to_string(), 1)), "a post in another category");
        assert_eq!(search_threads(&all, "soup mixer").len(), 1);
        let shown = search_shown(&chat.lines, "soup", true);
        assert!(shown.starts_with(&format!("#{} Lunch (General)", all.iter().find(|t| t.title == "Lunch").unwrap().short())));
        assert_eq!(shown.lines().count(), 3, "the thread, then its two matching posts");
    }

    #[test]
    fn the_questions_asked_newest_first() {
        let mut chat = Chat::load(None);
        assert_eq!(asks_shown(&chat.lines), "no questions asked yet\n");
        let first = forum(&mut chat, "sam", Kind::Ask, "you", &ask_text("Push?", &["yes".to_string(), "no".to_string()]), 10);
        let free = forum(&mut chat, "desk-1", Kind::Ask, "you", &ask_text("Which colour?", &[]), 20);
        forum(&mut chat, "you@desk", Kind::Answer, "sam", &answer_text(&first.id, "no"), 30);
        let second = forum(&mut chat, "sam", Kind::Ask, "you", &ask_text("Push now?", &["yes".to_string(), "no".to_string()]), 40);
        let list = asks(&chat.lines);
        assert_eq!(list.iter().map(|(l, s)| (l.id.clone(), s.clone())).collect::<Vec<_>>(), vec![(second.id.clone(), AskState::Open), (free.id.clone(), AskState::Open), (first.id.clone(), AskState::Answered("no".into()))]);
        for (l, state) in &list {
            assert_eq!(*state, ask_state(&chat.lines, l), "the same as ask_state");
        }
        let shown = asks_shown(&chat.lines);
        let rows: Vec<&str> = shown.lines().collect();
        assert!(rows[0].contains("sam asks: Push now?  [yes / no]  -> waiting for an answer"));
        assert!(rows[1].contains("desk-1 asks: Which colour?  -> waiting"));
        assert!(rows[2].contains("sam asks: Push?  [yes / no]  -> answered: no"));
    }

    #[test]
    fn which_asks_are_open() {
        let mut chat = Chat::load(None);
        let ask = |chat: &mut Chat, from: &str, q: &str| {
            let l = chat.line("desk", from, false, Kind::Ask, "you", &ask_text(q, &["yes".to_string(), "no".to_string()]));
            chat.add(l.clone());
            l
        };
        let first = ask(&mut chat, "sam", "Push?");
        let other = ask(&mut chat, "desk-1", "Rebuild?");
        assert_eq!(open_asks(&chat.lines).iter().map(|l| l.id.clone()).collect::<Vec<_>>(), vec![first.id.clone(), other.id.clone()]);
        // a newer ask from the same agent takes the older one's place: that one is left unanswered
        let second = ask(&mut chat, "sam", "Push now?");
        assert_eq!(open_asks(&chat.lines).iter().map(|l| l.id.clone()).collect::<Vec<_>>(), vec![other.id.clone(), second.id.clone()]);
        assert_eq!(ask_state(&chat.lines, &first), AskState::Unanswered);
        assert_eq!(ask_state(&chat.lines, &second), AskState::Open);
        // an answer (from either machine) closes it
        let l = chat.line("laptop", "you@laptop", true, Kind::Answer, "sam", &answer_text(&second.id, "yes"));
        chat.add(l);
        assert_eq!(open_asks(&chat.lines).iter().map(|l| l.id.clone()).collect::<Vec<_>>(), vec![other.id.clone()]);
        assert_eq!(ask_state(&chat.lines, &second), AskState::Answered("yes".to_string()));
        // an answer to an older ask closes only that one
        let l = chat.line("desk", "you@desk", true, Kind::Answer, "sam", &answer_text(&first.id, "no"));
        chat.add(l);
        assert_eq!(ask_state(&chat.lines, &first), AskState::Answered("no".to_string()));
        assert_eq!(open_asks(&chat.lines).len(), 1);
    }

    #[test]
    fn a_shared_file_gets_a_name_that_cant_clash() {
        assert_eq!(stored_name("report.md", 0x19c2), "19c2-report.md");
        assert_eq!(stored_name("/home/you/x/My Report (final).md", 1), "1-My_Report__final_.md");
        assert_eq!(stored_name("C:\\Users\\you\\shot.png", 2), "2-shot.png");
        assert_eq!(stored_name("..", 3), "3-file");
        assert_eq!(stored_name(".hidden", 3), "3-hidden");
        assert_eq!(stored_name(&format!("{}.txt", "a".repeat(200)), 4).len(), 2 + 80);
        assert_ne!(stored_name("a.png", 5), stored_name("a.png", 6));
        assert_eq!(original_name("19c2-report.md"), "report.md");
        assert_eq!(original_name("19c2-my-report.md"), "my-report.md");
        for good in ["19c2-report.md", "1-My_Report__final_.md"] {
            assert!(good_stored_name(good), "{good}");
        }
        for bad in ["", "report.md", "../x-y", "a/b-c", ".x-y", "x-y;rm", "x-y z", "x\\y-z"] {
            assert!(!good_stored_name(bad), "{bad}");
        }
    }

    #[test]
    fn a_file_line_says_what_and_how_big() {
        let text = file_text("19c2-shot.png", 2_500_000, "  the mixer, at 1536 wide ");
        assert_eq!(read_file_text(&text), Some(("19c2-shot.png".into(), 2_500_000, "the mixer, at 1536 wide".into())));
        assert_eq!(read_file_text(&file_text("1-a.txt", 12, "")), Some(("1-a.txt".into(), 12, String::new())));
        assert_eq!(read_file_text("../etc 12 x"), None);
        assert_eq!(read_file_text("1-a.txt many"), None);
        let l = Line { id: "desk-1-1".into(), time: 1_800_000_000, from: "laptop-1".into(), human: false, kind: Kind::File, to: String::new(), text };
        assert_eq!(Line::read(&l.write()), Some(l.clone()));
        assert_eq!(l.shown(), "the mixer, at 1536 wide  [file: shot.png, 2.4 MB]");
        assert_eq!(files_in(&l), vec!["19c2-shot.png"]);
        assert!(!file_expired(&Line { time: now() - 3600, ..l.clone() }));
        assert!(file_expired(&Line { time: now() - 15 * 24 * 3600, ..l.clone() }));
        assert_eq!(file_size(512), "512 bytes");
        assert_eq!(file_size(4096), "4 KB");
        assert_eq!(far_files_dir("Windows"), "AppData/Roaming/pingpong/files");
        assert_eq!(far_files_dir("Linux"), ".config/pingpong/files");
    }

    #[test]
    fn a_report_names_its_file_by_a_mark_each_machine_reads_as_its_own_path() {
        let text = report_text("", "The build passes. Details follow.\nmore", "7-report.md");
        assert_eq!(text, "The build passes. (the full report: [file: 7-report.md])");
        assert_eq!(report_text("  see the numbers ", "ignored", "7-r.md"), "see the numbers (the full report: [file: 7-r.md])");
        let l = Line { id: "x".into(), time: 0, from: "a".into(), human: false, kind: Kind::Say, to: String::new(), text: text.clone() + " and [file: ../evil] and [file: 7-report.md]" };
        assert_eq!(files_in(&l), vec!["7-report.md"]);
        let dir = PathBuf::from("/home/you/.config/pingpong/files");
        assert_eq!(with_paths(&text, &dir, false), "The build passes. (the full report: /home/you/.config/pingpong/files/7-report.md)");
        // Windows' own paths, as an agent in WSL reads them
        assert_eq!(wsl_path("C:\\Users\\USER\\AppData\\Roaming\\pingpong\\files\\7-r.md"), "/mnt/c/Users/USER/AppData/Roaming/pingpong/files/7-r.md");
        assert_eq!(wsl_path("D:\\x"), "/mnt/d/x");
        assert_eq!(wsl_path("\\\\wsl.localhost\\archlinux\\home\\you\\r.md"), "/home/you/r.md");
        assert_eq!(wsl_path("\\\\wsl$\\Ubuntu\\tmp"), "/tmp");
        assert_eq!(wsl_path("/home/you/r.md"), "/home/you/r.md");
        assert_eq!(first_sentence("  One. Two."), "One.");
        assert_eq!(first_sentence("v1.2 is out: see notes\nsecond line"), "v1.2 is out: see notes");
        assert_eq!(first_sentence("Done!"), "Done!");
        assert_eq!(first_sentence(&"x".repeat(500)).chars().count(), 300);
    }

    #[test]
    fn shared_files_are_copied_capped_received_and_cleaned_up() {
        let dir = temp_dir("files");
        let src = temp_dir("files-src");
        std::fs::create_dir_all(&src).unwrap();
        let note = src.join("notes for you.txt");
        std::fs::write(&note, b"hello").unwrap();
        let (stored, size) = store_file(&dir, &note).unwrap();
        assert_eq!((original_name(&stored).as_str(), size), ("notes_for_you.txt", 5));
        assert_eq!(std::fs::read(dir.join(&stored)).unwrap(), b"hello");
        // too big: refused, and said so (the size is all that's looked at)
        let big = src.join("big.bin");
        std::fs::File::create(&big).unwrap().set_len(FILE_MAX + 1).unwrap();
        assert!(store_file(&dir, &big).unwrap_err().contains("20.0 MB at most"));
        assert!(store_file(&dir, &src).unwrap_err().contains("isn't a file"));
        // a file from the other machine: only under one of our names
        receive_file(&dir, "9-shot.png", b"png").unwrap();
        assert_eq!(std::fs::read(dir.join("9-shot.png")).unwrap(), b"png");
        assert!(receive_file(&dir, "../9-x", b"").is_err());
        // two weeks on, they go
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(15 * 24 * 3600);
        std::fs::File::options().write(true).open(dir.join("9-shot.png")).unwrap().set_modified(old).unwrap();
        assert_eq!(files_cleanup(&dir, FILE_DAYS, &[]), 1);
        assert!(!dir.join("9-shot.png").exists() && dir.join(&stored).exists());
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&src);
    }

    #[test]
    fn archiving_does_not_change_who_holds_work_or_can_report() {
        let mut c = Chat::load(None);
        tasks_began(&mut c);
        line(&mut c, "you@desk", true, Kind::Lead, "lead");
        let parent = line(&mut c, "lead", false, Kind::Order, "one");
        let job = line(&mut c, "one", false, Kind::Order, "two");
        let old = line(&mut c, "lead", false, Kind::Order, "peer");
        close(&mut c, &old, "peer", true, now());
        for (kind, text) in [(Kind::Got, job.id.clone()), (Kind::Read, parent.id.clone()), (Kind::Blocked, blocked_text(&job.id, "waiting"))] {
            let l = c.line("desk", "two", false, kind, "", &text);
            c.add(l);
        }
        let talk = line(&mut c, "other", false, Kind::Say, "");
        let at = now() + FIRST_SECS + 10;
        let mut report = c.line("desk", "one", false, Kind::Order, "lead", "ready");
        report.time = at;
        c.add(report);
        let keep = c.archive_keep(at);
        let mut d = Chat::load(None);
        d.lines = c.lines.iter().zip(keep).filter(|(_, k)| *k).map(|(l, _)| l.clone()).collect();
        assert!(!d.lines.iter().any(|l| l.id == talk.id));
        let open = |c: &Chat| tasks(&c.lines).into_iter().filter(|t| t.state.open()).collect::<Vec<_>>();
        let held = open(&d);
        assert_eq!(held, open(&c));
        assert_eq!(held.len(), 2);
        assert_eq!(held[0].state, TaskState::Taken);
        assert_eq!(held[1].parent.as_ref(), Some(&parent.id));
        assert!(matches!(held[1].state, TaskState::Blocked(..)));
        for from in ["lead", "one", "two", "peer"] {
            for to in ["lead", "one", "two", "peer"] {
                let mut next = c.line("desk", from, false, Kind::Order, to, "news");
                next.time = at;
                assert_eq!(d.refused(&next), c.refused(&next), "{from} to {to}");
            }
        }
    }

    #[test]
    fn an_agent_on_an_order_can_report_to_the_lead() {
        let mut c = Chat::load(None);
        tasks_began(&mut c);
        line(&mut c, "you@desk", true, Kind::Lead, "lead");
        line(&mut c, "other", false, Kind::Order, "worker");
        let report = line(&mut c, "worker", false, Kind::Order, "lead");
        assert_eq!(c.refused(&report), None);
        let onward = line(&mut c, "worker", false, Kind::Order, "third");
        assert!(c.refused(&onward).is_some());
    }

    #[test]
    fn agents_orders_have_limits() {
        let mut chat = Chat::load(None);
        // the person's orders always go through; so does an agent's first one
        let mine = line(&mut chat, "you@desk", true, Kind::Order, "a");
        assert_eq!(chat.refused(&mine), None);
        let from_a = line(&mut chat, "a", false, Kind::Order, "b");
        assert_eq!(chat.refused(&from_a), None);
        // b is now on a's order (and reads its inbox: it takes tasks): it can't hand work on...
        line(&mut chat, "b", false, Kind::Read, "");
        let from_b = line(&mut chat, "b", false, Kind::Order, "c");
        assert!(chat.refused(&from_b).unwrap().contains("order from a"));
        // two agents set to work by the same person may talk to each other while on other orders
        let mut team = Chat::load(None);
        for (to, from, human) in [("a", "you@desk", true), ("b", "you@desk", true), ("b", "a", false)] {
            let l = team.line("desk", from, human, Kind::Order, to, "work");
            team.add(l);
        }
        let b_to_a = team.line("desk", "b", false, Kind::Order, "a", "a question");
        team.add(b_to_a.clone());
        assert_eq!(team.refused(&b_to_a), None);
        let c_in = team.line("desk", "a", false, Kind::Order, "c", "you too");
        team.add(c_in);
        let c_reads = team.line("desk", "c", false, Kind::Read, "", "x");
        team.add(c_reads);
        let c_to_b = team.line("desk", "c", false, Kind::Order, "b", "hello");
        team.add(c_to_b.clone());
        assert!(team.refused(&c_to_b).is_some());
        // unless the person has made it the lead (an agent can't make itself one)
        let mut led = Chat::load(None);
        led.lines = chat.lines.clone();
        let l = led.line("desk", "b", false, Kind::Lead, "b", "");
        led.lines.insert(0, l);
        assert!(led.refused(&from_b).is_some());
        let l = led.line("desk", "you@desk", true, Kind::Lead, "b", "");
        led.lines.insert(0, l);
        assert_eq!(led.refused(&from_b), None);
        // (it can answer a, though)
        let back = line(&mut chat, "b", false, Kind::Order, "a");
        assert_eq!(chat.refused(&back), None);
        // ...until the person addresses it
        line(&mut chat, "you@desk", true, Kind::Order, "b");
        let again = line(&mut chat, "b", false, Kind::Order, "c");
        assert_eq!(chat.refused(&again), None);
        // and there's a cap on how many agents give in a minute
        let mut chat = Chat::load(None);
        for _ in 0..ORDERS_A_MINUTE {
            let l = line(&mut chat, "a", false, Kind::Order, "b");
            assert_eq!(chat.refused(&l), None);
        }
        let over = line(&mut chat, "a", false, Kind::Order, "b");
        assert!(chat.refused(&over).unwrap().contains("in a minute"));
        assert!(matches!(chat.refusal(&over), Some((_, true))));
    }

    #[test]
    fn agents_started_at_once_are_all_kept_with_their_own_settings() {
        let dir = std::env::temp_dir().join(format!("pp-at-once-{}", std::process::id()));
        let path = dir.join("agents");
        std::thread::scope(|s| {
            for n in 0..12 {
                let path = &path;
                s.spawn(move || {
                    let mut a = Remembered { name: format!("a{n}"), dir: "/w".into(), session: String::new(), command: String::new(), extra: Vec::new() };
                    a.set_extra("sandbox", "edit");
                    a.set_extra("caps", &format!("mem={},procs=9", 100 + n));
                    change_remembered(path, |all| all.push(a));
                });
            }
        });
        let all = parse_remembered(&std::fs::read_to_string(&path).unwrap());
        assert_eq!(all.len(), 12);
        for n in 0..12 {
            let a = all.iter().find(|a| a.name == format!("a{n}")).unwrap();
            assert_eq!((a.extra("sandbox"), a.extra("caps")), ("edit", format!("mem={},procs=9", 100 + n).as_str()));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_agent_keeps_its_session() {
        let id = uuid(u128::MAX);
        assert_eq!(id, "ffffffff-ffff-4fff-bfff-ffffffffffff");
        assert_eq!(uuid(0), "00000000-0000-4000-8000-000000000000");
        assert!(is_uuid(&id) && is_uuid(&new_session_id()) && new_session_id() != new_session_id());
        assert!(!is_uuid("") && !is_uuid("x; rm -rf ~") && !is_uuid(&id.replace('-', "")));
        // a file from before ids were kept still reads, and gets them on its next write
        let old = parse_remembered("claude\t/home/you\nbad name\t/x\n");
        assert_eq!(old, vec![Remembered { name: "claude".into(), dir: "/home/you".into(), session: String::new(), command: String::new(), extra: Vec::new() }]);
        // (an agent with a program of its own keeps it, with no session id before it)
        let dsh = Remembered { name: "wren".into(), dir: "/w".into(), session: String::new(), command: "pingpong-dsh run wren /w".into(), extra: vec![("keep-env".into(), "DEEPSEEK_API_KEY".into())] };
        let new = vec![Remembered { name: "desk-1".into(), dir: "/home/you/my dir".into(), session: id.clone(), command: String::new(), extra: vec![("keep-env".into(), "GH_TOKEN".into()), ("sandbox".into(), "edit,no-net".into())] }, old[0].clone(), dsh];
        assert_eq!(parse_remembered(&remembered_text(&new)), new);
        // (asked for now wins; else what it ran before; a tab or a newline can't break the file)
        assert_eq!((own_command(Some(" a\tb "), Some("c")), own_command(None, Some("c")), own_command(None, None)), ("a b".to_string(), "c".to_string(), String::new()));
        assert!(restarted("desk-1").contains("\"desk-1\"") && restarted("desk-1").contains("pingpong inbox"));
    }

    #[test]
    fn claude_code_keeps_its_sign_in_and_other_programs_only_what_is_named() {
        let claude = Launch::Claude { bypass: true };
        let sign_in = ["ANTHROPIC_API_KEY", "ANTHROPIC_AUTH_TOKEN", "CLAUDE_CODE_OAUTH_TOKEN"];
        for n in sign_in {
            assert!(!crate::redact::drops(n, &claude.keeps("")) && !crate::redact::drops(n, &claude.keeps("GH_TOKEN")), "{n}");
            assert!(crate::redact::drops(n, &Launch::Other("aider".into()).keeps("GH_TOKEN")), "{n}");
        }
        assert!(crate::redact::drops("OPENAI_API_KEY", &claude.keeps("")) && !crate::redact::drops("GH_TOKEN", &claude.keeps("GH_TOKEN")));
        let said = env_text(&["ANTHROPIC_API_KEY".into()], &[]);
        assert!(said.contains("given: ANTHROPIC_API_KEY; left out: none set here"), "{said}");
    }

    /// The launch line, with a stand-in claude that prints what it was given.
    #[cfg(unix)]
    #[test]
    fn a_notebook_keeps_lines_drops_them_and_is_handed_back() {
        let dir = std::env::temp_dir().join(format!("pp-notes-{}", std::process::id()));
        let words = |s: &str| s.split(' ').map(str::to_string).collect::<Vec<_>>();
        assert!(note(&dir, "", &words("hi"), "30 Nov").is_err(), "the person has no notebook");
        assert_eq!(notes_shown(&dir, "kite", true), "", "an empty notebook hands back nothing");
        assert!(notes_shown(&dir, "kite", false).contains("empty"));
        note(&dir, "kite", &words("branch tools-c,   item 7 first"), "30 Nov").unwrap();
        note(&dir, "kite", &words("then item 9"), "30 Nov").unwrap();
        assert_eq!(notes(&dir, "kite"), ["30 Nov  branch tools-c, item 7 first", "30 Nov  then item 9"]);
        let handed = notes_shown(&dir, "kite", true);
        assert!(handed.starts_with("[chat: from pingpong]") && handed.contains("1. 30 Nov  branch tools-c") && handed.contains("2. 30 Nov  then item 9"));
        assert!(note(&dir, "kite", &words("--drop 3"), "").is_err());
        note(&dir, "kite", &words("--drop 1"), "").unwrap();
        assert_eq!(notes(&dir, "kite"), ["30 Nov  then item 9"]);
        assert!(note(&dir, "kite", &["x".repeat(NOTE_CHARS + 1)], "").is_err(), "too long");
        for i in 1..NOTES_LINES {
            note(&dir, "kite", &[format!("line {i}")], "").unwrap();
        }
        assert!(note(&dir, "kite", &words("one more"), "").unwrap_err().contains("full"));
        note(&dir, "kite", &words("--clear"), "").unwrap();
        assert!(notes(&dir, "kite").is_empty() && notes(&dir, "wren").is_empty(), "one notebook per agent");
        let _ = std::fs::remove_dir_all(&dir);
        // the hook is JSON Claude Code reads, and asks for the notebook after a compaction and a resume
        assert!(NOTES_HOOK.contains("\"compact\"") && NOTES_HOOK.contains("\"resume\"") && NOTES_HOOK.contains("pingpong notes --handed"));
        assert!(NOTES_HOOK.contains(r#"{"type":"command","command":"pingpong audit --record"}"#));
        assert_eq!(NOTES_HOOK.matches('{').count(), NOTES_HOOK.matches('}').count());
    }

    #[cfg(unix)]
    #[test]
    fn a_session_is_resumed_while_its_transcript_is_there() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pp-launch-{}", std::process::id()));
        let (bin, projects) = (dir.join("bin"), dir.join("config/projects/-home-x"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&projects).unwrap();
        std::fs::write(bin.join("claude"), "#!/bin/sh\nprintf '%s|' \"$@\"\n").unwrap();
        std::fs::set_permissions(bin.join("claude"), std::fs::Permissions::from_mode(0o755)).unwrap();
        let id = new_session_id();
        let launch_as = |flag: &str, model: &str| {
            let out = Command::new("sh")
                .args(["-c", LAUNCH, "desk-9", &id, "NOTE", "WELCOME", flag, "HOOKS", model])
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("CLAUDE_CONFIG_DIR", dir.join("config"))
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).to_string()
        };
        let launch_with = |flag| launch_as(flag, "");
        let launch = || launch_with(BYPASS_FLAG);
        assert_eq!(launch_as("", "claude-opus-5-6[1m]"), format!("--remote-control|desk-9|--settings|HOOKS|--session-id|{id}|--model|claude-opus-5-6[1m]|WELCOME|"));
        assert_eq!(launch_with(""), format!("--remote-control|desk-9|--settings|HOOKS|--session-id|{id}|WELCOME|"), "permission checks asked: no flag");
        assert_eq!(launch(), format!("--remote-control|desk-9|--dangerously-skip-permissions|--settings|HOOKS|--session-id|{id}|WELCOME|"));
        std::fs::write(projects.join(format!("{id}.jsonl")), "{}\n").unwrap();
        assert_eq!(launch(), format!("--remote-control|desk-9|--dangerously-skip-permissions|--settings|HOOKS|--resume|{id}|NOTE|"));
        assert_eq!(launch_as("", "claude-haiku-5-5"), format!("--remote-control|desk-9|--settings|HOOKS|--resume|{id}|--model|claude-haiku-5-5|NOTE|"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_staging_or_second_window_shares_no_chat() {
        use std::path::Path;
        let (usual, other) = (Path::new("/home/you/.config/pingpong"), Path::new("/tmp/x/pingpong"));
        assert!(isolation(true, usual, usual, false, false).is_some(), "staging: never");
        assert!(isolation(false, other, usual, true, false).unwrap().contains("already open on this computer"));
        assert_eq!(isolation(false, other, usual, false, false), None, "its own settings, but no real window open: it may share");
        assert_eq!(isolation(false, usual, usual, true, false), None, "the real window itself");
        // a window started on the real folder while the real one answered there: kept out, like a second window
        assert!(isolation(false, usual, usual, true, true).unwrap().contains("already had this settings folder"));
    }

    #[test]
    fn a_guest_sees_no_paths_or_files() {
        assert_eq!(guest_line("Fix the parser in src/chat.rs and ~/notes\nsecond line"), "Fix the parser in … and …");
        assert_eq!(guest_line("Render town.pov at 1920x1080, version 0.9 (C:\\x)"), "Render … at 1920x1080, version 0.9 …");
        assert_eq!(guest_line("Read README.md, then say so."), "Read … then say so.");
        assert_eq!(guest_line(&"word ".repeat(40)).chars().count(), 90);
        // addresses and secrets too; a tag, a time and a sentence's colon stay
        assert_eq!(guest_line("ssh to 100.64.0.7, then ap@example.com and desk:2222"), "ssh to … then … and …");
        assert_eq!(guest_line("@claude: the key 0123456789abcdef0123456789abcdef is wrong, at 10:30"), "@claude: the key … is wrong, at 10:30");
        let a = AgentStatus { name: "probe".into(), machine: "desk".into(), working: true, task: None, unread: 3, offline: None, usage: None };
        let json = guest_shown("Graphite", &[a], &[("probe".into(), "Claude Opus 5.5".into())], &[], 0);
        assert!(json.contains("\"tier\":3") && json.contains("\"task\":null") && json.contains("\"look\":\"Graphite\"") && !json.contains("unread"));
    }

    #[test]
    fn deploy_agent_names_the_machines() {
        let c = |far, addr| deploy_choices(far, "laptop", addr, "desk");
        assert_eq!(c(Some("laptop"), "100.64.0.9"), vec![("On laptop".to_string(), true), ("On this machine (desk)".to_string(), false)]);
        assert_eq!(c(Some("desk"), "100.64.0.7"), vec![("On this machine (desk)".to_string(), false)], "a tab that leads back here");
        assert_eq!(c(None, "127.0.0.1"), vec![("On this machine (desk)".to_string(), false)]);
        assert_eq!(c(None, "localhost"), vec![("On this machine (desk)".to_string(), false)]);
        assert_eq!(c(None, "100.64.0.9")[0], ("On laptop".to_string(), true), "before its window answers: the tab's name");
    }

    #[test]
    fn what_an_agent_runs_comes_from_the_settings_and_a_choice_passed_in() {
        assert_eq!(Launch::from("", "bypass", None), Ok(Launch::Claude { bypass: true }));
        assert_eq!(Launch::from("", "ask", None), Ok(Launch::Claude { bypass: false }));
        assert_eq!(Launch::from("", "", None), Err(UNCHOSEN.to_string()));
        assert_eq!(Launch::from("", "", Some("ask")), Ok(Launch::Claude { bypass: false }), "Deploy's answer from another window");
        assert_eq!(Launch::from("", "ask", Some("bypass")), Ok(Launch::Claude { bypass: true }));
        assert_eq!(Launch::from("", "bypass", Some("")), Ok(Launch::Claude { bypass: true }));
        assert_eq!(Launch::from("  aider --yes ", "", None), Ok(Launch::Other("aider --yes".into())), "another program needs no choice");
        assert_eq!(Launch::Other("OPENAI_KEY=x codex --full-auto".into()).program(), "codex");
        assert_eq!(Launch::Claude { bypass: false }.program(), "claude");
        assert!(LAUNCH.contains("\"$0\" $4 --settings \"$5\" --resume") && LAUNCH.contains("\"$0\" $4 --settings \"$5\" --session-id") && !LAUNCH.contains(BYPASS_FLAG));
    }

    #[test]
    fn what_is_missing_for_an_agent_is_named_with_how_to_get_it() {
        assert_eq!(missing_text(false, true, true, ("claude", true), true, true), None);
        let no_wsl = missing_text(true, false, false, ("claude", false), false, true).unwrap();
        assert!(no_wsl.contains("wsl --install") && !no_wsl.contains("tmux inside"), "{no_wsl}");
        // (and the way without WSL, with a link to a heading that's there)
        assert!(no_wsl.contains("pp listen NAME") && no_wsl.ends_with("docs/agents-any-program.md#an-agent-in-windows-without-wsl"), "{no_wsl}");
        assert!(include_str!("../docs/agents-any-program.md").contains("\n### An agent in Windows, without WSL\n"));
        let all = missing_text(true, true, false, ("claude", false), false, true).unwrap();
        assert!(all.contains("tmux inside WSL") && all.contains("Claude Code inside WSL") && all.contains("claude.ai/install.sh") && all.contains("pingpong inside WSL"), "{all}");
        let other = missing_text(false, true, true, ("aider", false), true, false).unwrap();
        assert!(other.contains("aider, the agent's program") && !other.contains("tmux"), "{other}");
    }

    #[test]
    fn a_screen_counts_as_quiet_once_it_has_stayed_the_same() {
        let t0 = std::time::Instant::now();
        let (still, seen) = settled(None, 7, t0);
        assert!(!still, "first seen: not yet");
        let (still, seen) = settled(Some(seen), 7, t0 + QUIET / 2);
        assert!(!still);
        assert_eq!(seen.1, t0, "the same screen keeps when it was first seen");
        assert!(settled(Some(seen), 7, t0 + QUIET).0);
        let (still, seen) = settled(Some(seen), 8, t0 + QUIET * 2);
        assert!(!still && seen == (8, t0 + QUIET * 2), "a change starts again");
    }
}
