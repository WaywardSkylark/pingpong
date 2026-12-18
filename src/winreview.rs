// SPDX-License-Identifier: GPL-2.0-or-later
//! The window's review screen for a branch in the merge queue: the entry, its checks, the stat and
//! the diff (fetched off the drawing thread: once when opened, again on Refresh), comments on the
//! diff's lines, and Merge and Send back (the window does them as pingpong merged / sendback do).
use crate::chat;
use egui::{Color32, RichText};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// (staging, PINGPONG_SHOW_REVIEW=BRANCH, for the smoke test: that branch's review opens by itself
/// once it's queued, and what the window fetched is written to review-check beside the settings)
static CHECK_OPENED: AtomicBool = AtomicBool::new(false);
static CHECK_WRITTEN: AtomicBool = AtomicBool::new(false);

fn check_branch() -> Option<String> {
    crate::config::staging().then(|| std::env::var("PINGPONG_SHOW_REVIEW").ok()).flatten().filter(|b| !b.is_empty())
}

/// The review the smoke test asked for, once its branch is in the queue (and only once).
pub fn check_open(lines: &[chat::Line], ctx: &egui::Context) -> Option<ReviewWindow> {
    let b = check_branch()?;
    if CHECK_OPENED.load(Ordering::Relaxed) {
        return None;
    }
    let r = chat::merge_queue(lines).into_iter().find(|r| r.branch == b)?;
    CHECK_OPENED.store(true, Ordering::Relaxed);
    Some(ReviewWindow::new(r, ctx))
}

/// For each line of a diff, the place a comment on it is about: "FILE:LINE", the line's number in
/// the new file (from the hunk headers). A removed line is at the new line it stood before. None for
/// the lines outside a hunk (file headers, index lines, hunk headers).
pub fn locate(diff: &str) -> Vec<Option<String>> {
    let (mut file, mut old_file, mut at): (String, String, Option<u64>) = (String::new(), String::new(), None);
    diff.lines()
        .map(|l| {
            if l.starts_with("diff --git ") {
                at = None;
                file = l.rsplit_once(" b/").map(|(_, f)| f.to_string()).unwrap_or_default();
                old_file = file.clone();
                return None;
            }
            match at {
                // (inside a hunk, "+++" is an added line that starts with "++")
                Some(n) if l.starts_with('+') || l.starts_with(' ') || l.is_empty() => {
                    at = Some(n + 1);
                    Some(format!("{file}:{n}"))
                }
                Some(n) if l.starts_with('-') => Some(format!("{file}:{n}")),
                _ if l.starts_with("@@ ") => {
                    // "@@ -a,b +c,d @@": the new file's lines start at c
                    at = l.split_whitespace().nth(2).and_then(|w| w.trim_start_matches('+').split(',').next()?.parse().ok());
                    None
                }
                None if l.starts_with("--- a/") => {
                    old_file = l[6..].to_string();
                    None
                }
                // (a removed file's lines are about the file it was)
                None if l.starts_with("+++ ") => {
                    file = l.strip_prefix("+++ b/").map(str::to_string).unwrap_or_else(|| old_file.clone());
                    None
                }
                _ => None,
            }
        })
        .collect()
}

/// The why that Send back sends: what was typed, then each comment on a line of its own as
/// "FILE:LINE: comment" (each on one line), in the order they were written.
pub fn sendback_why(typed: &str, comments: &[(String, String)]) -> String {
    let flat = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    let typed = flat(typed);
    let mut out: Vec<String> = Vec::new();
    if !typed.is_empty() {
        out.push(typed);
    }
    out.extend(comments.iter().filter(|(_, c)| !flat(c).is_empty()).map(|(at, c)| format!("{at}: {}", flat(c))));
    out.join("\n")
}

/// What the person chose in the review window.
pub enum Action {
    Merge,
    SendBack(String),
}

/// A fetched review, as the window draws it.
struct Shown {
    base: String,
    stat: String,
    /// Each diff line, with where a comment on it is about.
    lines: Vec<(String, Option<String>)>,
}

pub struct ReviewWindow {
    pub ready: chat::Ready,
    fetched: Arc<Mutex<Option<Result<crate::review::Review, String>>>>,
    shown: Option<Result<Shown, String>>,
    comments: Vec<(String, String)>,
    /// A comment being written: where, and its words.
    draft: Option<(String, String)>,
    why: String,
    confirm_merge: bool,
    pub open: bool,
}

impl ReviewWindow {
    pub fn new(ready: chat::Ready, ctx: &egui::Context) -> Self {
        let mut w = ReviewWindow { ready, fetched: Arc::new(Mutex::new(None)), shown: None, comments: Vec::new(), draft: None, why: String::new(), confirm_merge: false, open: true };
        w.fetch(ctx);
        w
    }

    /// git, on a thread of its own: the window shows "fetching" until it's back.
    fn fetch(&mut self, ctx: &egui::Context) {
        self.shown = None;
        let (slot, ctx) = (self.fetched.clone(), ctx.clone());
        let r = self.ready.clone();
        std::thread::spawn(move || {
            let got = crate::review::review(&r.repo, &r.branch, &r.commit);
            *slot.lock().unwrap() = Some(got);
            ctx.request_repaint();
        });
    }

    pub fn show(&mut self, ctx: &egui::Context, now: u64) -> Option<Action> {
        if self.shown.is_none() {
            if let Some(got) = self.fetched.lock().unwrap().take() {
                self.shown = Some(got.map(|r| Shown { lines: r.diff.lines().map(str::to_string).zip(locate(&r.diff)).collect(), base: r.base, stat: r.stat }));
            }
        }
        let mut action = None;
        let mut refresh = false;
        let mut open = self.open;
        let r = self.ready.clone();
        egui::Window::new(format!("Review {}", r.branch)).id(egui::Id::unique(("review", r.id.as_str()))).open(&mut open).default_size([900.0, 640.0]).show(ctx, |ui| {
            ui.label(RichText::new(format!("{} at {}, from {}, {} ago", r.branch, r.commit, r.agent, chat::age(now.saturating_sub(r.time)))).strong());
            ui.label(format!("Checks: {}", r.tests));
            ui.horizontal(|ui| {
                match &self.shown {
                    None => ui.label(RichText::new("fetching the diff…").weak()),
                    Some(Ok(s)) => ui.label(format!("Against {}", s.base)),
                    Some(Err(e)) => ui.label(RichText::new(e).color(Color32::from_rgb(0xe0, 0x6c, 0x75))),
                };
                if ui.small_button("Refresh").on_hover_text("Fetch the diff again (the branch may have moved)").clicked() {
                    refresh = true;
                }
            });
            if let Some(Ok(s)) = &self.shown {
                if !s.stat.is_empty() {
                    egui::CollapsingHeader::new("What it changes").id_salt("review-stat").default_open(false).show(ui, |ui| {
                        ui.label(RichText::new(&s.stat).monospace().small());
                    });
                }
            }
            // (item 12: comments on lines of the diff, sent back as its why)
            if let Some((at, text)) = &mut self.draft {
                let mut done = None;
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{at}:")).monospace());
                    let r = ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width() - 130.0).hint_text("a comment on this line"));
                    r.request_focus();
                    if ui.button("Add").clicked() || (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                        done = Some(true);
                    }
                    if ui.button("Cancel").clicked() || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                        done = Some(false);
                    }
                });
                match done {
                    Some(true) if !text.trim().is_empty() => {
                        self.comments.push((at.clone(), text.trim().to_string()));
                        self.draft = None;
                    }
                    Some(_) => self.draft = None,
                    None => {}
                }
            }
            let mut gone = None;
            for (i, (at, text)) in self.comments.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("✕").on_hover_text("Take this comment out").clicked() {
                        gone = Some(i);
                    }
                    ui.add(egui::Label::new(RichText::new(format!("{at}: {text}")).small()).truncate());
                });
            }
            if let Some(i) = gone {
                self.comments.remove(i);
            }
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut self.why).desired_width(ui.available_width() - 200.0).hint_text("why it goes back (the comments go with it)"));
                let why = sendback_why(&self.why, &self.comments);
                if ui.add_enabled(!why.is_empty(), egui::Button::new("Send back")).on_hover_text("pingpong sendback: the agent gets this why, a comment a line, as its next instruction").on_disabled_hover_text("Say why, or comment on a line of the diff (click it)").clicked() {
                    action = Some(Action::SendBack(why));
                }
                if self.confirm_merge {
                    if ui.button(RichText::new("Yes, merge").color(Color32::from_rgb(0x4c, 0xaf, 0x50))).clicked() {
                        action = Some(Action::Merge);
                        self.confirm_merge = false;
                    }
                    if ui.button("No").clicked() {
                        self.confirm_merge = false;
                    }
                } else if ui.button("Merge").on_hover_text("pingpong merged: out of the queue, and the agent is told (merge the branch itself as you do now)").clicked() {
                    self.confirm_merge = true;
                }
            });
            ui.separator();
            let Some(Ok(s)) = &self.shown else { return };
            if s.lines.is_empty() {
                ui.label("(no changes)");
                return;
            }
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            let (add, del, hunk) = (Color32::from_rgb(0x4c, 0xaf, 0x50), Color32::from_rgb(0xe0, 0x6c, 0x75), Color32::from_rgb(0x56, 0x9c, 0xd6));
            let mut clicked = None;
            egui::ScrollArea::both().id_salt("review-diff").auto_shrink([false, false]).show_rows(ui, row, s.lines.len(), |ui, range| {
                for i in range {
                    let (text, at) = &s.lines[i];
                    let noted = at.as_ref().is_some_and(|a| self.comments.iter().any(|(c, _)| c == a));
                    let rich = RichText::new(format!("{}{text}", if noted { "● " } else { "" })).monospace();
                    let rich = match text.as_bytes().first() {
                        _ if at.is_none() && text.starts_with("@@") => rich.color(hunk),
                        _ if at.is_none() => rich.weak(),
                        Some(b'+') => rich.color(add),
                        Some(b'-') => rich.color(del),
                        _ => rich,
                    };
                    let label = egui::Label::new(rich).extend();
                    let r = if at.is_some() { ui.add(label.sense(egui::Sense::click())).on_hover_text("Click: a comment on this line") } else { ui.add(label) };
                    if r.clicked() {
                        clicked = at.clone();
                    }
                }
            });
            if let Some(at) = clicked {
                self.draft = Some((at, String::new()));
            }
        });
        if refresh {
            self.fetch(ctx);
        }
        if let Some(shown) = self.shown.as_ref().filter(|_| check_branch().as_deref() == Some(r.branch.as_str()) && !CHECK_WRITTEN.swap(true, Ordering::Relaxed)) {
            let said = match shown {
                Ok(s) => format!("review: {} diff lines, {} to comment on, against {}\n", s.lines.len(), s.lines.iter().filter(|(_, at)| at.is_some()).count(), s.base),
                Err(e) => format!("review failed: {e}\n"),
            };
            let _ = std::fs::write(crate::config::path().with_file_name("review-check"), said);
        }
        self.open = open;
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diff_line_is_the_new_files_line_from_the_hunk_headers() {
        let diff = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,4 +10,5 @@ fn x()\n ten\n-eleven\n+eleven again\n+++ twelve, added\n thirteen\n@@ -40 +41,2 @@\n+forty-one\n forty-two\ndiff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-one\n-two\ndiff --git a/new.md b/new.md\nnew file mode 100644\n--- /dev/null\n+++ b/new.md\n@@ -0,0 +1 @@\n+hello\n\\ No newline at end of file";
        let at = locate(diff);
        let lines: Vec<&str> = diff.lines().collect();
        assert_eq!(at.len(), lines.len());
        let of = |text: &str| at[lines.iter().position(|l| *l == text).unwrap()].clone();
        assert_eq!(of("diff --git a/src/a.rs b/src/a.rs"), None);
        assert_eq!(of("+++ b/src/a.rs"), None);
        assert_eq!(of("@@ -10,4 +10,5 @@ fn x()"), None);
        assert_eq!(of(" ten").as_deref(), Some("src/a.rs:10"));
        assert_eq!(of("-eleven").as_deref(), Some("src/a.rs:11"), "a removed line: the new line it stood before");
        assert_eq!(of("+eleven again").as_deref(), Some("src/a.rs:11"));
        assert_eq!(of("+++ twelve, added").as_deref(), Some("src/a.rs:12"), "inside a hunk, +++ is an added line");
        assert_eq!(of(" thirteen").as_deref(), Some("src/a.rs:13"));
        assert_eq!(of("+forty-one").as_deref(), Some("src/a.rs:41"), "a header without a count");
        assert_eq!(of(" forty-two").as_deref(), Some("src/a.rs:42"));
        assert_eq!(of("-two").as_deref(), Some("gone.txt:0"), "a removed file's lines are about it");
        assert_eq!(of("+hello").as_deref(), Some("new.md:1"));
        assert_eq!(of("\\ No newline at end of file"), None);
    }

    #[test]
    fn the_why_is_what_was_typed_then_a_comment_a_line() {
        let c = |a: &str, t: &str| (a.to_string(), t.to_string());
        assert_eq!(sendback_why("  needs  tests ", &[c("src/a.rs:12", "this unwrap\ncan panic"), c("src/b.rs:3", "   ")]), "needs tests\nsrc/a.rs:12: this unwrap can panic");
        assert_eq!(sendback_why("", &[c("x.rs:1", "one"), c("x.rs:9", "two")]), "x.rs:1: one\nx.rs:9: two");
        assert_eq!(sendback_why(" ", &[]), "");
        // (and the queue line keeps it a comment a line, each flattened)
        let why = "needs tests\nsrc/a.rs:12:   this  unwrap";
        let text = chat::queue_text(&chat::QueueLine::Back { ready: "desk-1-2".into(), why: why.into() });
        assert_eq!(chat::read_queue(&text), Some(chat::QueueLine::Back { ready: "desk-1-2".into(), why: "needs tests\nsrc/a.rs:12: this unwrap".into() }));
    }
}
