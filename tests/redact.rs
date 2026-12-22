// SPDX-License-Identifier: GPL-2.0-or-later
//! Every place that stores text, with the secrets of a settings folder of this test's own. (A program
//! of its own, and one test: PINGPONG_CONFIG_DIR is the whole process's.)

use pingpong::chat::{self, Chat, Kind, Line};

const TOKEN: &str = "the-commands-own-token";
const PHONE: &str = "the-phone-pages-secret";
const API: &str = "the-providers-api-key";

#[test]
fn no_store_keeps_a_secret() {
    let dir = std::env::temp_dir().join(format!("pp-redact-stores-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("api-keys")).unwrap();
    std::fs::write(dir.join("control"), format!("1 {TOKEN}\n")).unwrap();
    std::fs::write(dir.join("hosts.toml"), format!("[settings]\nphone_token = \"{PHONE}\"\n")).unwrap();
    std::fs::write(dir.join("api-keys/openai"), format!("{API}\n")).unwrap();
    // (nothing else runs yet: this is the program's only test)
    unsafe { std::env::set_var("PINGPONG_CONFIG_DIR", &dir) };

    let shape = format!("sk-{}", "a1B2c3D4".repeat(5));
    let commit = "863ad038b27aed2b81e5c59b7530098de197b728";
    let text = format!("{TOKEN} {PHONE} {API} {shape} at {commit}");
    let clean = format!("[secret] [secret] [secret] [secret] at {commit}");
    let whole = |t: &str| ![TOKEN, PHONE, API, shape.as_str()].iter().any(|s| t.contains(s)) && t.contains(commit);

    // chat.log and the board: a line made here, and one that came from another machine
    let log = dir.join("chat.log");
    let mut c = Chat::load(Some(log.clone()));
    for kind in [Kind::Say, Kind::Order, Kind::Board, Kind::Post, Kind::Edit] {
        let l = c.line("desk", "sbx-test", false, kind, "sbx-test", &text);
        assert_eq!(l.text, clean);
        c.add(l);
    }
    let topic = c.line("desk", "sbx-test", false, Kind::Topic, "General", &chat::topic_text("a title", &text));
    c.add(topic);
    let far = Line { id: "far-1".into(), time: 1, from: "sbx-test".into(), human: false, kind: Kind::Say, to: String::new(), text: text.clone() };
    c.add(far.clone());
    assert_eq!(c.lines.last().unwrap().text, clean);
    assert!(whole(&std::fs::read_to_string(&log).unwrap()));

    // the shared clipboard still works while the window is open, and isn't written down whole
    let clip = c.line("desk", "you@desk", true, Kind::Clip, "", &format!("T\n{text}"));
    c.add(clip);
    assert_eq!(c.lines.last().unwrap().text, format!("T\n{text}"));
    assert!(whole(&std::fs::read_to_string(&log).unwrap()));

    // a history from before this: shown clean
    std::fs::write(dir.join("old.log"), far.write() + "\n").unwrap();
    assert_eq!(Chat::load(Some(dir.join("old.log"))).lines[0].text, clean);

    // an inbox, a notebook, a long message's file
    chat::inbox_add(&chat::inbox_dir(), "sbx-test", &far).unwrap();
    assert_eq!(chat::inbox_unread(&chat::inbox_dir(), "sbx-test")[0].text, clean);
    chat::note(&chat::notes_dir(), "sbx-test", &[text.clone()], "1 Jan").unwrap();
    assert!(whole(&chat::notes(&chat::notes_dir(), "sbx-test").join("\n")));
    let (stored, _) = chat::store_text(&chat::files_dir(), "message.txt", &text).unwrap();
    assert_eq!(std::fs::read_to_string(chat::files_dir().join(stored)).unwrap(), clean);

    // the audit log
    let hook = format!(r#"{{"hook_event_name":"PostToolUse","tool_name":"Bash","tool_input":{{"command":"echo {text}"}}}}"#);
    let audit = pingpong::audit::audit_path();
    pingpong::audit::record_hook(&hook, "sbx-test", "-", 1, &audit).unwrap();
    assert!(whole(&std::fs::read_to_string(&audit).unwrap()));

    // what a --turns run printed: also when the cut at its longest answer falls inside a key
    assert_eq!(pingpong::turns::answer(true, &text, ""), Some(clean.clone()));
    assert_eq!(pingpong::turns::answer(false, "", &text), Some(format!("(no answer: {clean})")));
    let cut = pingpong::turns::answer(true, &format!("{} {shape}", "x".repeat(5980)), "").unwrap();
    assert!(!cut.contains("sk-"), "{}", &cut[5970..]);

    std::fs::remove_dir_all(&dir).unwrap();
}
