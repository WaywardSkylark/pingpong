// SPDX-License-Identifier: GPL-2.0-or-later
//! The report a task that changed files closes with (`pingpong done`): what changed (the summary),
//! which files, which tests ran and how they went, what couldn't be checked, and whose other changes
//! it met. The agent's own command finds the files, on its machine; the window finds the others'
//! changes and keeps it all as a line in the chat, which `pingpong task ID` shows.
use crate::chat::{Line, TaskState};

const REPORT: &str = "report\n";
/// Files named in a report; `pingpong changes ID` has them all.
const FILES: usize = 40;
/// Characters of one point.
const LONGEST: usize = 1000;

/// The points its agent gives: the option, the word it's kept under, what it's shown as.
const ASKED: [(&str, &str); 3] = [("--tests", "tests"), ("--results", "results"), ("--unverified", "unverified")];
/// Every point after the summary, as kept and as shown.
const SHOWN: [(&str, &str); 6] = [("file", "files"), ("note", "about the files"), ("tests", "tests run"), ("results", "passed or failed"), ("unverified", "not verified"), ("other", "others' changes")];

/// The words of `pingpong done`: the summary (with the task's id in front, if given), the points given,
/// and whether --no-report is among them. An option takes the words up to the next one.
#[derive(Debug, Default, PartialEq)]
struct Words {
    summary: String,
    points: Vec<(&'static str, String)>,
    no_report: bool,
}

fn words(args: &[String]) -> Words {
    let mut out = Words::default();
    for a in args {
        if a == "--no-report" {
            out.no_report = true;
        } else if let Some((_, key)) = ASKED.iter().find(|(option, _)| option == a) {
            out.points.push((key, String::new()));
        } else {
            let to = out.points.last_mut().map_or(&mut out.summary, |(_, text)| text);
            if !to.is_empty() {
                to.push(' ');
            }
            to.push_str(a);
        }
    }
    out.points.retain(|(_, text)| !text.trim().is_empty());
    out
}

/// The files this task's agent changed, and what isn't known of them. None: nothing is known.
fn changed(id: &str) -> Option<(Vec<String>, Vec<String>)> {
    let c = crate::changes::of(&crate::changes::task(id).ok()?).ok()?;
    let by_git = |how: &crate::changes::How| if *how == crate::changes::How::Git { " (by git)" } else { "" };
    Some((c.files.iter().map(|(path, how)| format!("{path}{}", by_git(how))).collect(), c.notes))
}

/// The files of this task that other agents changed too, a line each: for tasks still open, or closed
/// since this one was given (claims_files::overlaps has the open ones only: whichever of two closed
/// last would say there was nobody).
pub fn others(lines: &[Line], id: &str) -> Vec<String> {
    let all = crate::claims_files::changes(lines);
    let tasks = crate::chat::tasks(lines);
    let Some(given) = tasks.iter().find(|t| t.id == id).map(|t| t.time) else { return Vec::new() };
    let meanwhile = |task: &str| {
        tasks.iter().find(|t| t.id == task).is_some_and(|t| match &t.state {
            TaskState::Done(_, at) | TaskState::Failed(_, at) => *at >= given,
            _ => true,
        })
    };
    let mut out: Vec<String> = Vec::new();
    for mine in all.iter().filter(|c| c.task == id) {
        for c in all.iter().filter(|c| c.agent != mine.agent && meanwhile(&c.task)) {
            if let Some(on_disk) = crate::claims_files::same(&mine.at, &c.at) {
                out.push(format!("{}: {} changed it too, for {}{}", c.at.path, c.agent, c.task, if on_disk { ", in the same folder" } else { ", in another copy" }));
            }
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Why a task that changed `files` isn't closed yet, with the command to fill in; None: all is there.
fn missing(id: &str, w: &Words, files: &[String]) -> Option<String> {
    let said = w.summary.trim().strip_prefix(id).unwrap_or(&w.summary).trim();
    let without: Vec<&str> = ASKED.iter().filter(|(_, key)| !w.points.iter().any(|(k, _)| k == key)).map(|(option, _)| *option).chain(said.is_empty().then_some("what changed")).collect();
    if files.is_empty() || without.is_empty() {
        return None;
    }
    let mut named: String = files.iter().take(FILES).map(|f| format!("  {f}\n")).collect();
    if files.len() > FILES {
        named += &format!("  and {} more\n", files.len() - FILES);
    }
    Some(format!(
        "task {id} isn't closed: it changed files, so it needs a report (missing: {}). Say what is true, \"none\" where there is nothing:\n\
         pingpong done {id} \"WHAT CHANGED\" --tests \"WHICH TESTS RAN\" --results \"WHICH PASSED, WHICH FAILED\" --unverified \"WHAT YOU COULDN'T CHECK\"\n\
         pingpong adds the files, and other agents' changes to them:\n{}",
        without.join(", "),
        named.trim_end()
    ))
}

/// One point a line, for the window.
fn points_text(w: &Words, files: &[String], notes: &[String]) -> String {
    let more = (files.len() > FILES).then(|| format!("and {} more: pingpong changes has them all", files.len() - FILES));
    let ours = files.iter().take(FILES).chain(&more).map(|f| ("file", f)).chain(notes.iter().map(|n| ("note", n)));
    ours.chain(w.points.iter().map(|(k, text)| (*k, text)))
        .map(|(k, text)| format!("{k} {}\n", text.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(LONGEST).collect::<String>()))
        .collect()
}

/// `pingpong done [ID] SUMMARY [--tests ...] [--results ...] [--unverified ...]`, where the agent runs.
pub fn done(args: &[String], from: &str) -> Result<String, String> {
    let w = words(args);
    if w.no_report && (crate::chat::own_name().is_some() || std::env::var_os("PINGPONG_AGENT").is_some()) {
        return Err("--no-report is for the person only: close it with a report, or ask them".into());
    }
    // (the summary is one line: what follows it is the report)
    let plain = format!("{from}\n{}", w.summary.replace('\n', " "));
    // (which one it closes; if that can't be told, closing it says why)
    let found = if w.no_report { None } else { crate::control::call("task-to-close", "", plain.as_bytes()).ok() };
    let Some(id) = found else {
        return crate::control::call("close-task", "done", plain.as_bytes());
    };
    let (files, notes) = changed(id.trim()).unwrap_or_default();
    if let Some(why) = missing(id.trim(), &w, &files) {
        return Err(why);
    }
    crate::control::call("close-task", "done", format!("{plain}\n{}", points_text(&w, &files, &notes)).as_bytes())
}

/// The line text that keeps a task's report; None: there's nothing to keep.
pub fn kept_text(id: &str, points: &str, others: &[String]) -> Option<String> {
    let others: String = others.iter().map(|o| format!("other {o}\n")).collect();
    (!points.trim().is_empty()).then(|| format!("{REPORT}{id}\n{points}{}", if others.is_empty() { "other none known\n" } else { &others }))
}

/// The task a kept report is about, and the report as shown: a point a line, a file a line.
pub fn read(text: &str) -> Option<(&str, String)> {
    let (id, points) = text.strip_prefix(REPORT)?.split_once('\n')?;
    let mut out = String::new();
    for (key, name) in SHOWN {
        let said: Vec<&str> = points.lines().filter_map(|l| l.strip_prefix(key)?.strip_prefix(' ')).collect();
        match said.as_slice() {
            [] => {}
            [one] => out += &format!("{name}: {one}\n"),
            several => out += &format!("{name}:\n{}", several.iter().map(|s| format!("  {s}\n")).collect::<String>()),
        }
    }
    Some((id, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn given(args: &[&str]) -> Words {
        words(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn a_task_that_changed_files_needs_every_point() {
        let files = ["/w/a.rs".to_string(), "/w/b.rs".to_string()];
        let bare = given(&["t-1", "fixed", "it"]);
        assert_eq!((bare.summary.as_str(), bare.points.len()), ("t-1 fixed it", 0));
        assert_eq!(missing("t-1", &bare, &[]), None, "no files changed: as before");
        let why = missing("t-1", &bare, &files).unwrap();
        assert!(why.contains("(missing: --tests, --results, --unverified)") && why.contains("pingpong done t-1 \"WHAT CHANGED\"") && why.contains("  /w/b.rs"), "{why}");
        let part = given(&["t-1", "--tests", "cargo", "test", "--results", "", "--unverified", "none"]);
        assert!(missing("t-1", &part, &files).unwrap().contains("(missing: --results, what changed)"));
        let whole = given(&["fixed it", "--tests", "cargo", "test", "--results", "all passed", "--unverified", "none"]);
        assert_eq!(missing("t-1", &whole, &files), None);
        assert!(given(&["fixed", "--no-report"]).no_report);
    }

    #[test]
    fn whoever_closes_last_still_hears_of_the_other() {
        use crate::chat::{done_text, Kind};
        use crate::claims_files::{wrote_text, Change, Place};
        let mut lines: Vec<Line> = Vec::new();
        let mut put = |from: &str, kind: Kind, to: &str, text: String| {
            let time = 1_000 + lines.len() as u64;
            lines.push(Line { id: format!("desk-18ee235d490f54cc-{time}"), time, from: from.into(), human: from.starts_with("you@"), kind, to: to.into(), text });
            (lines.last().unwrap().id.clone(), lines.clone())
        };
        let wrote = |agent: &str, task: &str, copy: &str, path: &str| wrote_text(&Change { agent: agent.into(), task: task.into(), at: Place { repo: "abc".into(), copy: copy.into(), path: path.into() } });
        put("x", Kind::Done, "y", done_text("before", true, ""));
        let old = put("you@desk", Kind::Order, "wren", "old".into()).0;
        put("pingpong", Kind::Got, "wren", wrote("wren", &old, "desk:/w", "a.rs"));
        put("wren", Kind::Done, "you@desk", done_text(&old, true, "x"));
        let a = put("you@desk", Kind::Order, "kite", "one".into()).0;
        let b = put("you@desk", Kind::Order, "wren", "two".into()).0;
        put("pingpong", Kind::Got, "kite", wrote("kite", &a, "desk:/w", "a.rs"));
        let alone = put("pingpong", Kind::Got, "wren", wrote("wren", &b, "desk:/w", "b.rs")).1;
        assert!(others(&alone, &a).is_empty(), "what wren did before this task was given doesn't count");
        let met = put("pingpong", Kind::Got, "wren", wrote("wren", &b, "desk:/w2", "a.rs")).1;
        assert_eq!(others(&met, &a), [format!("a.rs: wren changed it too, for {b}, in another copy")]);
        let closed = put("kite", Kind::Done, "you@desk", done_text(&a, true, "x")).1;
        assert_eq!(others(&closed, &b), [format!("a.rs: kite changed it too, for {a}, in another copy")]);
    }

    #[test]
    fn a_report_is_kept_and_shown() {
        let w = given(&["x", "--tests", "cargo\ntest", "--results", "2 passed", "--unverified", "Windows"]);
        let points = points_text(&w, &["/w/a.rs".into(), "/w/b.rs".into()], &[]);
        let kept = kept_text("t-1", &points, &["/w/a.rs: wren, for t-2".into()]).unwrap();
        let (id, shown) = read(&kept).unwrap();
        assert_eq!(id, "t-1");
        assert_eq!(shown, "files:\n  /w/a.rs\n  /w/b.rs\ntests run: cargo test\npassed or failed: 2 passed\nnot verified: Windows\nothers' changes: /w/a.rs: wren, for t-2\n");
        assert_eq!(kept_text("t-1", "", &[]), None, "a plain done keeps nothing");
        assert!(read(&kept_text("t-1", "tests none\n", &[]).unwrap()).unwrap().1.ends_with("others' changes: none known\n"));
        let many: Vec<String> = (0..FILES + 3).map(|i| format!("/w/{i}")).collect();
        assert!(points_text(&Words::default(), &many, &[]).ends_with("file and 3 more: pingpong changes has them all\n"));
    }
}
