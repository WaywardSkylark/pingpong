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
}
