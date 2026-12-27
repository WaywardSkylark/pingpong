// SPDX-License-Identifier: GPL-2.0-or-later
//! The board as read by a command or delivered with an order.
use crate::chat::{self, Thread};
use std::path::Path;

/// Only expand the wrapper made by board_write, never ordinary attachments.
/// Keep its link when a file has expired or has not arrived yet.
fn post_body(text: &str, files: &Path) -> Option<String> {
    let (_, tail) = text.rsplit_once(" (the full report: [file: ")?;
    let name = tail.strip_suffix("])")?;
    if !chat::good_stored_name(name) || chat::original_name(name) != "post.md" {
        return None;
    }
    let path = files.join(name);
    if !path.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let body = std::fs::read_to_string(path).ok()?;
    (chat::report_text("", &body, name) == text).then_some(body)
}

pub fn read(mut thread: Thread, all: &[Thread], newest: bool, files: &Path, wsl: bool) -> String {
    for p in &mut thread.posts {
        if let Some(body) = post_body(&p.text, files) {
            p.text = body;
        }
    }
    chat::with_paths(&chat::thread_shown(&thread, all, newest), files, wsl)
}


type Seen = std::collections::HashMap<(String, String), usize>;

fn activity(t: &Thread) -> u64 {
    t.posts.iter().map(|p| p.edited.unwrap_or(p.time)).max().unwrap_or(0)
}

fn unread(t: &Thread, reader: &str, seen: &Seen) -> usize {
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
        let n = unread(t, reader, seen);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_posts_are_read_in_full_but_missing_files_keep_their_link() {
        let dir = std::env::temp_dir().join(format!("board-read-{}", std::process::id()));
        let body = format!("First.\n{}\nLast.", "ø".repeat(chat::POST_MAX));
        let (name, _) = chat::store_text(&dir, "post.md", &body).unwrap();
        let text = chat::report_text("", &body, &name);
        assert_eq!(post_body(&text, &dir), Some(body));
        assert_eq!(post_body(&chat::mark(&name), &dir), None);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(post_body(&text, &dir), None);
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

}
