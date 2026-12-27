// SPDX-License-Identifier: GPL-2.0-or-later
//! The board as read by a command or delivered with an order.
use crate::chat::{self, Thread};
use std::path::Path;

/// Only retain the generated wrapper, never arbitrary links or uploads.
pub fn post_file(text: &str) -> Option<&str> {
    let (_, tail) = text.rsplit_once(" (the full report: [file: ")?;
    let name = tail.strip_suffix("])")?;
    (chat::good_stored_name(name) && chat::original_name(name) == "post.md").then_some(name)
}

fn post_body(text: &str, files: &Path) -> Option<String> {
    let name = post_file(text)?;
    let path = files.join(name);
    let body = path.symlink_metadata().ok().filter(|m| m.is_file())
        .and_then(|_| std::fs::read_to_string(&path).ok())
        .filter(|s| chat::report_text("", s, name) == text);
    Some(body.unwrap_or_else(|| {
        let summary = text.rsplit_once(" (the full report: ").unwrap().0;
        format!("{summary} [Full post unavailable on this machine.]")
    }))
}

pub fn expand(thread: &mut Thread, files: &Path) {
    for p in &mut thread.posts {
        if let Some(body) = post_body(&p.text, files) {
            p.text = body;
        }
    }
}

pub fn read(mut thread: Thread, all: &[Thread], newest: bool, files: &Path, wsl: bool) -> String {
    expand(&mut thread, files);
    chat::with_paths(&chat::thread_shown(&thread, all, newest), files, wsl)
}


type Seen = std::collections::HashMap<(String, String), usize>;

fn activity(t: &Thread) -> u64 {
    t.posts.iter().map(|p| p.edited.unwrap_or(p.time)).max().unwrap_or(0)
}

fn unread(lines: &[chat::Line], t: &Thread, reader: &str, seen: &Seen) -> usize {
    if let Some(mark) = last_read(lines, reader, t) {
        let read: std::collections::HashSet<_> = mark.text.lines().skip(1).collect();
        return t.posts.iter().filter(|p| p.from != reader && !read.contains(revision(p).as_str())).count();
    }
    chat::unread_posts(t, seen.get(&(reader.into(), t.id.clone())).copied().unwrap_or(0), reader)
}

/// Keep Rules and explicit watches visible even on a busy board.
pub fn digest(lines: &[chat::Line], seen: &Seen, reader: &str, watches: &[String], now: u64) -> String {
    let mut threads = chat::threads(lines);
    let group = |t: &Thread| if t.category == "Rules" { 0 } else if watches.contains(&t.id) { 1 } else { 2 };
    threads.sort_by_key(|t| (group(t), std::cmp::Reverse(activity(t))));
    let mut out = String::new();
    let mut shown = 0;
    for t in &threads {
        let section = group(t);
        if section == 2 && (shown >= 20 || now.saturating_sub(activity(t)) > 14*86400) {
            break;
        }
        let label = ["Rules", "Watching", "Recent"][section];
        let n = unread(lines, t, reader, seen);
        let note = match (section, n) {
            (_, 0) => String::new(),
            (0, _) => " (changed since you read it)".into(),
            _ => format!(" ({n} unread)"),
        };
        out += &format!("{label}  #{}  {}{note}\n", t.short(), t.title);
        shown += 1;
    }
    out + &format!("{} more threads (pingpong board --all). Read a thread with pingpong board read THREAD.\n", threads.len()-shown)
}


/// A reference is a complete five-digit board name. Do not treat a
/// colour, a longer hash or the start of a title as a short name.
fn references(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (i, _) in text.match_indices('#') {
        if text[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let word = text[i+1..].split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap_or("");
        if word.len() == 5 && word.bytes().all(|c| c.is_ascii_hexdigit()) {
            let name = word.to_ascii_lowercase();
            if !names.contains(&name) { names.push(name); }
        }
    }
    names
}

// Only the recipient's copy is extended. An order can reach several
// inboxes and the contents of a card must never supply more references.
pub fn with_cards(order: &chat::Line, all: &[Thread], watches: &[String], files: &Path) -> (chat::Line, Vec<String>) {
    let mut copy = order.clone();
    let mut added = Vec::new();
    for name in references(&order.text) {
        let mut found = all.iter().filter(|t| t.short() == name);
        let Some(t) = found.next() else { continue };
        if found.next().is_some() || watches.contains(&t.id) { continue; }
        if let Some(card) = t.posts.first() {
            let body = post_body(&card.text, files).unwrap_or_else(|| card.text.clone());
            copy.text += &format!("\n[board card #{name} {}, by {}]\n{body}\n[end board card]", t.title, card.from);
            added.push(t.id.clone());
        }
    }
    (copy, added)
}


// Hidden board marks travel with the existing chat sync. Keep each post's
// revision so edits and out-of-order sync cannot disappear behind a count.
fn revision(p: &chat::Post) -> String {
    format!("{}:{}:{}", p.id, p.edited.unwrap_or(0), chat::short_ref(&p.text))
}

pub fn receipt(t: &Thread) -> String {
    format!("seen\n{}", t.posts.iter().map(revision).collect::<Vec<_>>().join("\n"))
}

fn last_read<'a>(lines: &'a [chat::Line], reader: &str, t: &Thread) -> Option<&'a chat::Line> {
    lines.iter().rev().find(|l| l.kind == chat::Kind::Mark && l.to == t.id && l.from == reader && l.text.starts_with("seen\n"))
}

pub fn reminder(lines: &[chat::Line], all: &[Thread], seen: &Seen, name: &str, watches: &[String]) -> String {
    let mut waiting = Vec::new();
    for t in all.iter().filter(|t| t.category == "Rules" || watches.contains(&t.id)) {
        let count = unread(lines, t, name, seen);
        if count > 0 {
            let unit = if waiting.is_empty() { " unread" } else { "" };
            waiting.push(format!("{count}{unit} in #{}", t.short()));
        }
    }
    if waiting.is_empty() { String::new() } else { format!("\nboard: {}: read them first", waiting.join(", ")) }
}


// A snapshot is informational only. A peer never writes the local watch
// files, and an older window ignores unknown hidden board marks.
pub fn watched(lines: &[chat::Line], name: &str) -> Vec<String> {
    lines.iter().rev().find(|l| l.kind == chat::Kind::Mark && l.from == name && l.text.starts_with("watches\n"))
        .map(|l| l.text.lines().skip(1).map(str::to_owned).collect()).unwrap_or_default()
}

pub fn who(lines: &[chat::Line], all: &[Thread], seen: &Seen, agents: &[(String, String)], only: Option<&Thread>, now: u64) -> String {
    let mut out = String::new();
    for (machine, name) in agents {
        let ids = watched(lines, name);
        out += &format!("{name} ({machine})\n");
        let mut count = 0;
        for t in all {
            let watching = ids.contains(&t.id);
            let rule = t.category == "Rules";
            if !only.map_or(watching || rule, |one| one.id == t.id) { continue; }
            count += 1;
            let status = match (watching, rule) {
                (true, _) => "watching",
                (_, true) => "Rules",
                _ => "not watching",
            };
            let read = last_read(lines, name, t).map(|l| format!("{} ago", chat::age(now.saturating_sub(l.time))))
                .unwrap_or_else(|| "not recorded".into());
            let n = unread(lines, t, name, seen);
            out += &format!("  #{} {}  {status}, {n} unread, last read {read}\n", t.short(), t.title);
        }
        if count == 0 { out += "  no watches\n"; }
    }
    if out.is_empty() { "No agents are running.\n".into() } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_posts_are_read_in_full_but_missing_files_are_explained() {
        let dir = std::env::temp_dir().join(format!("board-read-{}", std::process::id()));
        let body = format!("First.\n{}\nLast.", "ø".repeat(chat::POST_MAX));
        let (name, _) = chat::store_text(&dir, "post.md", &body).unwrap();
        let text = chat::report_text("", &body, &name);
        assert_eq!(post_body(&text, &dir), Some(body));
        let mut t = topic("course", "Projects", 1);
        t.text = chat::topic_text("Course", &text);
        let result = chat::search_in(&[t], "last.", true, &dir);
        assert!(result.contains("#") && result.contains("Last."));
        assert_eq!(post_body(&chat::mark(&name), &dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
        let missing = post_body(&text, &dir).unwrap();
        assert!(missing.contains("unavailable") && !missing.contains(&name));
    }

    #[test]
    fn keep_only_live_long_posts_past_the_attachment_deadline() {
        let dir = std::env::temp_dir().join(format!("board-keep-{}", std::process::id()));
        let body = "A long post.";
        let (name, _) = chat::store_text(&dir, "post.md", body).unwrap();
        let text = chat::report_text("", body, &name);
        let mut t = topic("project", "Projects", 1);
        t.text = chat::topic_text("Plan", &text);
        assert_eq!(chat::files_to_sync(&t), [name.clone()]);
        let change = |kind, text: &str| chat::Line { id: "change".into(), kind, human: true,
            to: t.id.clone(), text: text.into(), ..t.clone() };
        let deleted = change(chat::Kind::Mark, "delete");
        let edit = change(chat::Kind::Edit, "Shorter.");
        assert!(chat::files_to_sync(&change(chat::Kind::Say, &text)).is_empty());
        std::fs::OpenOptions::new().write(true).open(dir.join(&name)).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(chat::files_cleanup(&dir, 14, &[t.clone()]), 0);
        let gone = |l| chat::threads(&[t.clone(), l]).iter().all(|t| t.posts.iter().all(|p| post_file(&p.text).is_none()));
        assert!(gone(edit.clone()) && gone(deleted));
        assert_eq!(chat::files_cleanup(&dir, 14, &[t, edit]), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn topic(id: &str, category: &str, time: u64) -> chat::Line {
        chat::Line { id: id.into(), kind: chat::Kind::Topic, time, from: "alice".into(),
            human: false, to: category.into(), text: chat::topic_text(id, "card text") }
    }

    #[test]
    fn digest_lists_rules_watches_and_recent_threads_once() {
        let now = 30*86400;
        let lines = [topic("old", "General", 1), topic("policy", "Rules", 1),
            topic("project", "Projects", 1), topic("today", "General", now)];
        let s = digest(&lines, &Seen::new(), "bob", &["project".into()], now);
        assert!(s.contains("policy (changed since you read it)") && s.contains("project") && s.contains("today"));
        assert!(!s.contains("card text") && !s.contains("old") && s.contains("1 more threads"));
        let busy: Vec<_> = (0..40).map(|i| topic(&format!("t{i}"), "General", now+i)).collect();
        assert_eq!(digest(&busy, &Seen::new(), "bob", &[], now).lines().count(), 21);
    }


    #[test]
    fn an_agent_card_in_a_user_order_names_the_agent() {
        let all = chat::threads(&[topic("project", "Projects", 1)]);
        let tag = all[0].short();
        let order = chat::Line { kind: chat::Kind::Order, human: true, from: "you@here".into(),
            to: "bob".into(), text: format!("Review #{tag}"), ..topic("order", "", 2) };
        let (held, _) = with_cards(&order, &all, &[], Path::new("."));
        assert!(held.human && held.from == order.from);
        assert_eq!(held.text, format!("Review #{tag}\n[board card #{tag} project, by alice]\ncard text\n[end board card]"));
    }

    #[test]
    fn a_tagged_question_gives_its_card_only_to_new_watchers() {
        let all = chat::threads(&[topic("project", "Projects", 1)]);
        let name = all[0].short();
        let mut question = topic("order", "", 2);
        question.kind = chat::Kind::Order;
        question.text = format!("Read (#{name})? #{} #{name}0 #fffffff noise", name.to_uppercase());
        let (held, watches) = with_cards(&question, &all, &[], Path::new("."));
        assert_eq!(watches, ["project"]);
        assert_eq!(held.text.matches("card text").count(), 1);
        assert_eq!(with_cards(&question, &all, &watches, Path::new(".")), (question, vec![]));
        assert!(references("email#12345 #123456 #12345z #12345_no").is_empty());
    }


    #[test]
    fn reminders_include_watches_and_rules_until_read_and_return_on_edit() {
        let mut lines = vec![topic("rules", "Rules", 1), topic("work", "Projects", 1), topic("other", "General", 1)];
        let seen = Seen::new();
        let watches = ["work".to_string()];
        let mut all = chat::threads(&lines);
        let note = reminder(&lines, &all, &seen, "bob", &watches);
        assert_eq!(note.matches(" in #").count(), 2);
        assert!(note.ends_with(": read them first"));
        assert!(reminder(&lines, &all, &seen, "alice", &watches).is_empty());
        for t in &all {
            lines.push(chat::Line { id: format!("read-{}", t.id), time: 2, from: "bob".into(),
                human: false, kind: chat::Kind::Mark, to: t.id.clone(), text: receipt(t) });
        }
        assert!(reminder(&lines, &all, &seen, "bob", &watches).is_empty());
        let policy = all.iter_mut().find(|t| t.category == "Rules").unwrap();
        policy.posts[0].text = "changed".into();
        let id = policy.short();
        assert_eq!(reminder(&lines, &all, &seen, "bob", &watches), format!("\nboard: 1 unread in #{id}: read them first"));
    }


    #[test]
    fn who_uses_synced_marks_and_reports_non_watchers_too() {
        let mut lines = vec![topic("job", "Projects", 1)];
        let all = chat::threads(&lines);
        for text in ["watches\njob".into(), receipt(&all[0])] {
            let to = if text.starts_with("seen") { "job" } else { "" };
            let l = chat::Line { id: format!("mark-{}", lines.len()), kind: chat::Kind::Mark,
                text, from: "sam".into(), to: to.into(), time: 10, ..lines[0].clone() };
            lines.push(chat::Line::read(&l.write()).unwrap());
        }
        let agents = [("far".into(), "sam".into()), ("here".into(), "pat".into())];
        let out = who(&lines, &all, &Seen::new(), &agents, Some(&all[0]), 100);
        assert!(out.contains("sam (far)") && out.contains("watching, 0 unread, last read 1 min"));
        assert!(out.contains("pat (here)") && out.contains("not watching, 1 unread, last read not recorded"));
        assert_eq!(chat::threads(&lines), all);
    }

}
