// SPDX-License-Identifier: GPL-2.0-or-later
//! Two machines' chats swapped by number (chat::Swap), as a tab and the window at its other end do it:
//! nothing is lost and nothing is had twice, whatever restarts, is cut short or is an older pingpong.
use pingpong::chat::{Chat, Kind, Line, Swap};
use std::path::PathBuf;

struct Machine {
    name: &'static str,
    log: PathBuf,
    chat: Chat,
    /// (fake) seconds since 1970
    clock: u64,
}

impl Machine {
    fn new(test: &str, name: &'static str) -> Machine {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("sync-{test}-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        let log = dir.join("chat.log");
        Machine { name, chat: Chat::load(Some(log.clone())), log, clock: 1_800_000_000 }
    }

    fn say(&mut self, text: &str) {
        let l = self.chat.line(self.name, "sbx-test", false, Kind::Say, "", text);
        assert!(self.chat.add(Line { time: self.clock, ..l }));
    }

    fn restart(&mut self) {
        self.chat = Chat::load(Some(self.log.clone()));
    }

    /// Only the last `n` lines of the file are left (and the window starts again on it).
    fn cut_to(&mut self, n: usize) {
        let text = std::fs::read_to_string(&self.log).unwrap();
        let all: Vec<&str> = text.lines().collect();
        std::fs::write(&self.log, all[all.len().saturating_sub(n)..].join("\n") + "\n").unwrap();
        self.restart();
    }

    fn texts(&self) -> Vec<&str> {
        self.chat.lines.iter().map(|l| l.text.as_str()).collect()
    }

    /// What it has of the lines made on `machine`, in the order it has them.
    fn of(&self, machine: &str) -> Vec<&str> {
        self.chat.lines.iter().filter(|l| l.id.starts_with(&format!("{machine}-"))).map(|l| l.text.as_str()).collect()
    }
}

/// A tab from one machine to the other: what it knows of the log at the other end.
#[derive(Default)]
struct Tab {
    /// What needn't be sent there, and how many old lines that leaves out (see Chat::meet).
    skip: std::collections::HashSet<String>,
    left: usize,
    far: Option<(String, u64)>,
    /// Lines carried, both ways.
    carried: usize,
}

impl Tab {
    /// One swap; `lost`: the answer never comes back.
    fn swap(&mut self, a: &mut Machine, b: &mut Machine, lost: bool) {
        let (asked, lines) = match &self.far {
            None => (a.chat.swap(0, 0, None), Vec::new()),
            Some((log, has)) => {
                // (three lines at most in one swap, not counting those that needn't go)
                let from = a.chat.after(*has);
                let goes = |i: &usize| !self.skip.contains(&a.chat.lines[*i].id);
                let end = (from..a.chat.lines.len()).filter(goes).nth(2).map_or(a.chat.lines.len(), |i| i + 1);
                (a.chat.swap(*has, end, Some((log, a.chat.had(log)))), a.chat.lines[from..end].to_vec())
            }
        };
        let asked = Swap::find(&format!("desk - - - {}", asked.write())).unwrap();
        self.carried += lines.iter().filter(|l| !self.skip.contains(&l.id)).count();
        for l in lines.into_iter().filter(|l| !l.id.starts_with(b.name) && !self.skip.contains(&l.id)) {
            b.chat.add(l);
        }
        let (told, lines) = b.chat.answer(&asked, a.name).unwrap();
        if lost {
            return;
        }
        let told = Swap::find(&told.write()).unwrap();
        for l in lines.lines().filter_map(Line::read) {
            self.carried += 1;
            a.chat.add(l);
        }
        a.chat.took(&told.log, told.from, told.to);
        if self.far.is_none() && told.had == 0 {
            let (skip, left, had) = a.chat.meet(&lines, a.name, a.clock);
            (self.skip, self.left) = (skip, left);
            a.chat.took(&told.log, 0, had);
        }
        self.far = Some((told.log, told.had));
    }

    fn settle(&mut self, a: &mut Machine, b: &mut Machine) {
        for _ in 0..12 {
            self.swap(a, b, false);
        }
    }
}

#[test]
fn every_line_once_whatever_restarts_is_cut_short_or_goes_offline() {
    let (mut a, mut b) = (Machine::new("once", "desk"), Machine::new("once", "laptop"));
    let mut tab = Tab::default();
    for n in 0..5 {
        a.say(&format!("a{n}"));
        b.say(&format!("b{n}"));
    }
    tab.settle(&mut a, &mut b);
    assert_eq!((a.chat.lines.len(), b.chat.lines.len()), (10, 10));

    // one side starts again, the other's log is cut short meanwhile, and the link is down for an hour
    a.restart();
    b.cut_to(6);
    let left = b.texts().len();
    assert!(left < 10);
    for n in 5..9 {
        (a.clock, b.clock) = (a.clock + 900, b.clock + 900);
        a.say(&format!("a{n}"));
        b.say(&format!("b{n}"));
    }
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    let all = |who: &str| (0..9).map(|n| format!("{who}{n}")).collect::<Vec<_>>();
    assert_eq!(a.of("desk"), all("a"));
    assert_eq!(a.of("laptop"), all("b"));
    assert_eq!(b.chat.lines.len(), left + 8, "what was cut away isn't sent again");
    assert!(b.of("desk").ends_with(&["a5", "a6", "a7", "a8"]) && b.of("laptop").ends_with(&["b5", "b6", "b7", "b8"]));
    // (each way the four new ones, and the laptop's four come by once more on their way back: they're
    // in desk's log now, and only the ids tell whose they are)
    assert!(tab.carried <= 12, "{} lines carried for 8 new ones", tab.carried);

    // both start again with nothing new: nothing is carried
    a.restart();
    b.restart();
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    assert_eq!(tab.carried, 0);
}

#[test]
fn an_answer_that_never_came_is_asked_for_again() {
    let (mut a, mut b) = (Machine::new("lost", "desk"), Machine::new("lost", "laptop"));
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    a.say("a0");
    b.say("b0");
    tab.swap(&mut a, &mut b, true);
    a.restart();
    a.say("a1");
    tab.settle(&mut a, &mut b);
    assert_eq!((a.of("laptop"), b.of("desk")), (vec!["b0"], vec!["a0", "a1"]));
}

#[test]
fn a_gap_in_the_numbers_is_noticed_and_filled() {
    let (mut a, mut b) = (Machine::new("gap", "desk"), Machine::new("gap", "laptop"));
    for n in 0..6 {
        a.say(&format!("a{n}"));
    }
    let mut tab = Tab::default();
    tab.swap(&mut a, &mut b, false);
    // the tab thinks the other side has more than it has (it was put back to an older copy)
    let log = tab.far.take().unwrap().0;
    tab.far = Some((log, 4));
    tab.swap(&mut a, &mut b, false);
    assert_eq!(b.of("desk"), ["a4", "a5"], "taken, but not noted as all there is");
    tab.settle(&mut a, &mut b);
    let mut got = b.of("desk");
    got.sort();
    assert_eq!(got, ["a0", "a1", "a2", "a3", "a4", "a5"]);
}

#[test]
fn a_log_that_is_gone_or_lost_its_end_starts_no_number_again() {
    let (mut a, mut b) = (Machine::new("gone", "desk"), Machine::new("gone", "laptop"));
    let mut tab = Tab::default();
    for n in 0..5 {
        b.say(&format!("b{n}"));
    }
    tab.settle(&mut a, &mut b);
    // the end of the log cut off
    let text = std::fs::read_to_string(&b.log).unwrap();
    std::fs::write(&b.log, text.lines().take(4).map(|l| format!("{l}\n")).collect::<String>()).unwrap();
    b.restart();
    b.say("after the cut");
    tab.settle(&mut a, &mut b);
    assert_eq!(a.of("laptop").last(), Some(&"after the cut"));
    // log and numbers both gone: another log, had from its start
    std::fs::remove_dir_all(b.log.parent().unwrap()).unwrap();
    b.restart();
    b.say("a new start");
    tab.settle(&mut a, &mut b);
    assert_eq!(a.of("laptop").last(), Some(&"a new start"));
    assert_eq!(a.of("laptop").len(), 7);
}

#[test]
fn a_log_from_before_the_numbers_loads_and_swaps() {
    let (mut a, mut b) = (Machine::new("old", "desk"), Machine::new("old", "laptop"));
    for n in 0..4 {
        a.say(&format!("a{n}"));
    }
    // as an older pingpong wrote it, and the lines it would show from one of ours
    let old = |c: &Chat| c.lines.iter().map(|l| l.write() + "\n").collect::<String>();
    let text = std::fs::read_to_string(&a.log).unwrap();
    assert_eq!(text.lines().filter_map(Line::read).collect::<Vec<_>>(), a.chat.lines, "a pingpong that knows no numbers reads the same lines");
    for n in 0..4 {
        b.say(&format!("b{n}"));
    }
    for m in [&mut a, &mut b] {
        std::fs::write(&m.log, old(&m.chat)).unwrap();
        std::fs::remove_file(m.log.with_extension("seq")).unwrap();
        m.restart();
        assert_eq!(m.chat.lines.len(), 4);
    }
    Tab::default().settle(&mut a, &mut b);
    assert_eq!((a.of("laptop").len(), b.of("desk").len()), (4, 4));
    // the numbers it was given hold: cut short before any new line, only new lines are asked for
    a.cut_to(3);
    a.say("a4");
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    assert_eq!(b.of("desk"), ["a0", "a1", "a2", "a3", "a4"]);
    assert!(tab.carried <= 1, "{}", tab.carried);
}

#[test]
fn a_second_window_on_the_same_log_loses_nothing() {
    let (mut a, mut b) = (Machine::new("second", "desk"), Machine::new("second", "laptop"));
    let mut other = Machine { name: "desk", log: a.log.clone(), chat: Chat::load(Some(a.log.clone())), clock: 1 };
    a.say("a0");
    a.say("a1");
    other.say("from the second window");
    a.say("a2");
    Tab::default().settle(&mut a, &mut b);
    assert_eq!(b.of("desk"), ["a0", "a1", "a2"]);
    a.restart();
    Tab::default().settle(&mut a, &mut b);
    assert!(b.of("desk").contains(&"from the second window"));
    assert_eq!(b.chat.lines.len(), 4);
}

#[test]
fn a_copied_log_and_a_strange_word_fall_back_to_the_index() {
    let mut a = Machine::new("copy", "desk");
    a.say("a0");
    let same = a.chat.swap(0, 0, None);
    assert!(a.chat.answer(&same, "laptop").is_none());
    for word in ["", "seq:", "seq:x:1:2:y", "seq:x:1:2:y:z", "seq:x:1:2::4", "seq:x;y:1:2:-:4", "sam:1:2:3:4"] {
        assert_eq!(Swap::find(&format!("7 desk - - {word}")), None, "{word}");
    }
}

#[test]
fn two_machines_that_have_the_chat_already_send_only_what_the_other_lacks() {
    let (mut a, mut b) = (Machine::new("meet", "desk"), Machine::new("meet", "laptop"));
    for n in 0..20 {
        a.say(&format!("a{n}"));
        b.say(&format!("b{n}"));
    }
    Tab::default().settle(&mut a, &mut b);
    // as after an update from a pingpong without numbers: the same lines, nothing known of each other
    for m in [&mut a, &mut b] {
        std::fs::remove_file(m.log.with_extension("seq")).unwrap();
        m.restart();
    }
    a.say("only on desk");
    b.say("only on laptop");
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    assert_eq!((a.chat.lines.len(), b.chat.lines.len()), (42, 42));
    // (one each way, and the laptop's own line passing by once more)
    assert!(tab.carried <= 3 && tab.left == 0, "{} carried, {} left out", tab.carried, tab.left);
}

#[test]
fn a_new_machine_gets_the_recent_past_and_what_still_holds() {
    let (mut a, mut b) = (Machine::new("new", "desk"), Machine::new("new", "laptop"));
    let mut put = |kind: Kind, human: bool, to: &str, text: &str| {
        let l = a.chat.line("desk", "you@desk", human, kind, to, text);
        a.chat.add(Line { time: a.clock, ..l.clone() });
        l.id
    };
    put(Kind::Topic, false, "Rules", "a thread\nits first post");
    put(Kind::Lead, true, "sam", "");
    let job = put(Kind::Every, true, "sam", "every day\ncheck");
    put(Kind::Got, true, "sam", &job);
    for n in 0..700 {
        a.say(&format!("a{n}"));
    }
    a.clock += 3 * 24 * 3600;
    a.say("today");
    let mut tab = Tab::default();
    for _ in 0..260 {
        tab.swap(&mut a, &mut b, false);
    }
    let of = |kind: Kind| b.chat.lines.iter().filter(|l| l.kind == kind).count();
    assert_eq!((of(Kind::Topic), of(Kind::Lead), of(Kind::Every), of(Kind::Got)), (1, 1, 1, 1), "however old");
    assert_eq!((of(Kind::Say), tab.left), (500, 201), "the last 500, though all but one are old");
    assert_eq!((b.texts()[4], *b.texts().last().unwrap()), ("a201", "today"));
    // and from then on every line, as with any other
    a.clock += 10 * 24 * 3600;
    a.say("later");
    a.clock += 10 * 24 * 3600;
    tab.settle(&mut a, &mut b);
    assert_eq!(b.texts().last(), Some(&"later"));
}

#[test]
fn archiving_on_one_machine_keeps_numbers_and_jobs_through_a_swap() {
    let (mut a, mut b) = (Machine::new("archive", "desk"), Machine::new("archive", "laptop"));
    a.say("old here");
    b.say("old there");
    let old = a.clock;
    let mut put = |kind: Kind, text: &str| {
        let l = a.chat.line("desk", "you@desk", true, kind, "sam", text);
        assert!(a.chat.add(Line { time: old, ..l.clone() }));
        l.id
    };
    for kind in [Kind::Topic, Kind::Post, Kind::Mark, Kind::Edit, Kind::Category, Kind::Board, Kind::Rename,
                 Kind::Lead, Kind::Model, Kind::Claim, Kind::Queue, Kind::Every, Kind::Remind] {
        let id = put(kind, "keep");
        if matches!(kind, Kind::Every | Kind::Remind) { put(Kind::Got, &id); }
    }
    put(Kind::Got, "obsolete");
    a.clock += 1;
    a.say("at the boundary");
    Tab::default().settle(&mut a, &mut b);
    let mut leaving = String::new();
    let mut expected = Vec::new();
    for (i, l) in a.chat.lines.iter().enumerate() {
        let n = a.chat.swap(0, i + 1, None).to;
        if l.text.starts_with("old ") || l.text == "obsolete" {
            leaving.push_str(&format!("#{n}\n{}\n", l.write()));
        } else {
            expected.push((n, l.clone()));
        }
    }
    let archive = a.log.with_file_name("chat-archive.log");
    a.clock += 48 * 3600;
    b.clock = a.clock;
    for _ in 0..2 {
        a.chat = Chat::for_window(a.log.clone(), a.clock);
        assert_eq!(std::fs::read_to_string(&archive).unwrap(), leaving);
        assert_eq!(a.chat.lines.len(), expected.len());
        for (i, (seq, l)) in expected.iter().enumerate() {
            assert_eq!(a.chat.swap(0, i + 1, None).to, *seq);
            assert_eq!(&a.chat.lines[i], l);
        }
    }
    let mut tab = Tab::default();
    tab.settle(&mut a, &mut b);
    assert_eq!(tab.carried, 0);
    a.say("new here");
    b.say("new there");
    tab.settle(&mut a, &mut b);
    assert_eq!(a.of("laptop"), ["new there"]);
    assert_eq!(b.of("laptop"), ["old there", "new there"]);
    assert_eq!(b.of("desk").last(), Some(&"new here"));
}

#[test]
fn an_unwritable_archive_leaves_the_live_log_whole() {
    let mut a = Machine::new("archive-error", "desk");
    a.say("still here");
    let before = std::fs::read(&a.log).unwrap();
    std::fs::create_dir(a.log.with_file_name("chat-archive.log")).unwrap();
    a.chat = Chat::for_window(a.log.clone(), a.clock + 48 * 3600 + 1);
    assert_eq!(a.texts(), ["still here"]);
    assert_eq!(std::fs::read(&a.log).unwrap(), before);
}
