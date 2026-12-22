// SPDX-License-Identifier: GPL-2.0-or-later
//! Secrets kept out of what pingpong stores and shows: `redact` puts `[secret]` in place of the exact
//! values in pingpong's own secret files, and of what looks like a key by its shape. It's called
//! wherever text is written down (the chat and board in chat.log, inboxes, notebooks, long messages'
//! files), said by a `--turns` agent, or sent to the phone and guest pages. Also here: which
//! environment variables an agent's program isn't given.
//!
//! A shape is only taken for a key when little else looks like it: commit ids, checksums, UUIDs and
//! pingpong's own ids stay as they are.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

pub const MARK: &str = "[secret]";

/// A secret file's value shorter than this isn't looked for (it would blank out ordinary words).
const VALUE_MIN: usize = 8;

/// `text` with every secret replaced: the values in this machine's secret files, and the shapes.
pub fn redact(text: &str) -> String {
    // (read again every few seconds: a key added while the window is open counts too)
    static KNOWN: Mutex<Option<(Instant, PathBuf, Vec<String>)>> = Mutex::new(None);
    let config = crate::config::path();
    let dir = config.parent().unwrap_or(Path::new("."));
    let mut known = KNOWN.lock().unwrap_or_else(|e| e.into_inner());
    if known.as_ref().is_none_or(|(at, d, _)| at.elapsed() > Duration::from_secs(2) || d != dir) {
        *known = Some((Instant::now(), dir.to_path_buf(), values(dir)));
    }
    redact_with(known.as_ref().map(|(_, _, v)| v.as_slice()).unwrap_or_default(), text)
}

/// The values in the secret files of the settings folder `dir`, longest first.
pub fn values(dir: &Path) -> Vec<String> {
    let read = |p: PathBuf| std::fs::read_to_string(p).unwrap_or_default();
    let mut all: Vec<String> = Vec::new();
    // the pingpong command's token: "PORT TOKEN"
    all.extend(read(dir.join("control")).split_whitespace().nth(1).map(str::to_string));
    // the phone and guest pages' secrets, and the PIN as it's kept
    for l in read(dir.join("hosts.toml")).lines() {
        if let Some((key, value)) = l.split_once('=') {
            if matches!(key.trim(), "phone_token" | "guest_token" | "phone_pin") {
                all.push(value.trim().trim_matches(['"', '\'']).to_string());
            }
        }
    }
    let mut files = vec![dir.join("dsh-api-key"), dir.join("chat-api-key")];
    let inside = |d: PathBuf| std::fs::read_dir(d).into_iter().flatten().flatten().map(|e| e.path());
    files.extend(inside(dir.join("api-keys")));
    files.extend(inside(dir.join("api")).map(|agent| agent.join("key")));
    all.extend(files.into_iter().flat_map(|f| read(f).lines().map(|l| l.trim().to_string()).collect::<Vec<_>>()));
    all.retain(|v| v.len() >= VALUE_MIN);
    all.sort_by_key(|v| std::cmp::Reverse(v.len()));
    all.dedup();
    all
}

/// `redact`, with the exact values given.
pub fn redact_with(values: &[String], text: &str) -> String {
    let mut text = text.to_string();
    for v in values {
        if text.contains(v.as_str()) {
            text = text.replace(v.as_str(), MARK);
        }
    }
    let b = text.as_bytes();
    let (mut out, mut kept, mut i) = (String::with_capacity(text.len()), 0, 0);
    while i < b.len() {
        // (every shape begins with an ASCII character, so a cut is never inside a letter)
        match secret_at(&text, i) {
            Some((from, to)) => {
                out.push_str(&text[kept..from]);
                out.push_str(MARK);
                (kept, i) = (to, to);
            }
            None => i += 1,
        }
    }
    out.push_str(&text[kept..]);
    out
}

/// How many bytes from `i` on are `ok`.
fn run(b: &[u8], i: usize, ok: impl Fn(u8) -> bool) -> usize {
    b[i.min(b.len())..].iter().take_while(|c| ok(**c)).count()
}

/// The secret that begins at `i` (or that the word at `i` names), as the bytes to replace.
fn secret_at(text: &str, i: usize) -> Option<(usize, usize)> {
    let b = text.as_bytes();
    let rest = &b[i..];
    match b[i] {
        b'-' if rest.starts_with(b"-----BEGIN ") => private_key(text, i),
        b's' | b'g' | b'A' | b'x' if i == 0 || !b[i - 1].is_ascii_alphanumeric() => shape(rest).map(|n| (i, i + n)),
        _ => None,
    }
    .or_else(|| named(b, i))
}

/// A known kind of key at the start of `b`: its length.
fn shape(b: &[u8]) -> Option<usize> {
    let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    let dashed = |c: u8| word(c) || c == b'-';
    // sk-..., sk-ant-..., sk-proj-... (with a digit: "sk-" can begin plain hyphenated words)
    if b.starts_with(b"sk-") {
        let n = run(b, 3, dashed);
        return (n >= 20 && b[3..3 + n].iter().any(u8::is_ascii_digit)).then_some(3 + n);
    }
    if b.starts_with(b"github_pat_") {
        let n = run(b, 11, word);
        return (n >= 20).then_some(11 + n);
    }
    if b.len() > 4 && b.starts_with(b"gh") && b"pousr".contains(&b[2]) && b[3] == b'_' {
        let n = run(b, 4, |c| c.is_ascii_alphanumeric());
        return (n >= 30).then_some(4 + n);
    }
    if b.starts_with(b"AKIA") || b.starts_with(b"ASIA") {
        let n = run(b, 4, |c| c.is_ascii_uppercase() || c.is_ascii_digit());
        return (n == 16 && !b.get(20).is_some_and(|c| word(*c))).then_some(20);
    }
    if b.len() > 5 && b.starts_with(b"xox") && b[3].is_ascii_lowercase() && b[4] == b'-' {
        let n = run(b, 5, |c| c.is_ascii_alphanumeric() || c == b'-');
        return (n >= 10 && b[5..5 + n].iter().any(u8::is_ascii_digit)).then_some(5 + n);
    }
    None
}

/// A PEM private key: to its END line, or (cut short) as far as it still looks like one.
fn private_key(text: &str, i: usize) -> Option<(usize, usize)> {
    let rest = &text[i..];
    let head = rest.find("PRIVATE KEY-----").filter(|n| *n < 40)? + "PRIVATE KEY-----".len();
    // (never past a quote: this may be one text in a page's JSON, which must stay whole)
    let most = head + rest[head..].find('"').unwrap_or(rest.len() - head);
    let body = &rest[head..most];
    let n = match body.find("PRIVATE KEY-----") {
        Some(end) => head + end + "PRIVATE KEY-----".len(),
        None => head + run(body.as_bytes(), 0, |c| c.is_ascii_alphanumeric() || b"+/=\\ \r\n\t".contains(&c)),
    };
    Some((i, i + n))
}

/// A long value after "key", "token", "secret" or "password" and = or : (`DEEPSEEK_API_KEY=...`,
/// `"token": "..."`, `password: ...`), the word ending at or after `i`.
fn named(b: &[u8], i: usize) -> Option<(usize, usize)> {
    let word = ["key", "token", "secret", "password"].iter().find(|w| b.len() - i >= w.len() && b[i..i + w.len()].eq_ignore_ascii_case(w.as_bytes()))?;
    let mut at = i + word.len();
    // (a quote is escaped when this text is inside a page's JSON)
    let quote = |at: usize| run(b, at, |c| b"\"'\\`".contains(&c));
    let space = |at: usize| run(b, at, |c| c == b' ');
    at += quote(at);
    at += space(at);
    if !matches!(b.get(at), Some(b'=' | b':')) {
        return None;
    }
    at += 1;
    at += space(at);
    at += quote(at);
    if b.len() - at > 7 && b[at..at + 7].eq_ignore_ascii_case(b"bearer ") {
        at += 7;
    }
    let n = run(b, at, |c| c.is_ascii_alphanumeric() || b"+/=_-".contains(&c));
    looks_random(&b[at..at + n]).then_some((at, at + n))
}

/// Long hex or base64, and not a path, a branch, an id or a plain long word.
fn looks_random(v: &[u8]) -> bool {
    let any = |f: fn(&u8) -> bool| v.iter().any(f);
    if v.len() < 20 || !any(u8::is_ascii_digit) || !any(u8::is_ascii_alphabetic) || v[0] == b'/' {
        return false;
    }
    // (with - or / in it, it may be an id or a path: only a mix of cases tells a key)
    !any(|c| b"-/".contains(c)) || (any(u8::is_ascii_uppercase) && any(u8::is_ascii_lowercase))
}

/// The endings of the environment variables an agent's program isn't given.
pub const DROPPED: [&str; 3] = ["_API_KEY", "_TOKEN", "_SECRET"];

/// Claude Code's own sign-in, which its agents are always given: without it they'd start signed out.
pub const CLAUDE_SIGN_IN: &str = "ANTHROPIC_API_KEY,ANTHROPIC_AUTH_TOKEN,CLAUDE_CODE_OAUTH_TOKEN";

fn is_name(v: &str) -> bool {
    !v.is_empty() && !v.starts_with(|c: char| c.is_ascii_digit()) && v.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Whether an agent's program goes without this variable.
pub fn drops(name: &str, keep: &str) -> bool {
    is_name(name) && DROPPED.iter().any(|e| name.len() > e.len() && name.ends_with(e)) && !keep.split(',').any(|k| k == name)
}

/// `--keep-env`'s names, checked and tidied: "A, B" is "A,B".
pub fn keep_names(asked: &str) -> Result<String, String> {
    let names: Vec<&str> = asked.split(',').map(str::trim).filter(|n| !n.is_empty()).collect();
    match names.iter().find(|n| !is_name(n)) {
        Some(bad) => Err(format!("--keep-env takes variables' names, NAME[,NAME] (not their values): {:?} isn't one", redact(bad))),
        None => Ok(names.join(",")),
    }
}

/// What sh runs in front of an agent's program: the dropped variables unset, but those in `keep`
/// (as `keep_names` gave them). Done in the session itself, since tmux gives a new session its
/// server's environment and not that of whoever asks for it.
pub fn scrub_script(keep: &str) -> String {
    format!(
        "for v in $(env | sed -n 's/=.*//p' | grep -E '^[A-Za-z_][A-Za-z0-9_]*({})$'); do case ',{keep},' in *\",$v,\"*) ;; *) unset \"$v\" ;; esac; done; ",
        DROPPED.join("|")
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clean(t: &str) -> String {
        redact_with(&[], t)
    }

    // (put together here, so no whole key shape stands in the source for a scanner to find)
    fn sample(start: &str, n: usize) -> String {
        format!("{start}{}", "a1B2c3D4e5F6g7H8".repeat(8).chars().take(n).collect::<String>())
    }

    #[test]
    fn key_shapes_go_and_the_words_around_them_stay() {
        for key in [sample("sk-", 32), sample("sk-ant-api03-", 60), sample("ghp_", 36), sample("github_pat_", 60), format!("AKIA{}", "ABCD2345".repeat(2)), sample("xoxb-", 30)] {
            assert_eq!(clean(&format!("use {key}, then go")), "use [secret], then go", "{key}");
            assert_eq!(clean(&format!("é({key})")), "é([secret])");
        }
    }

    #[test]
    fn a_long_value_after_its_name_goes() {
        let hex = "0123456789abcdef".repeat(2);
        for (before, after) in [("DEEPSEEK_API_KEY=", ""), ("token: ", " ok"), ("\"secret\": \"", "\"}"), ("Password = '", "'"), ("token: Bearer ", ""), ("{\\\"token\\\":\\\"", "\\\"}")] {
            assert_eq!(clean(&format!("{before}{hex}{after}")), format!("{before}[secret]{after}"));
        }
        assert_eq!(clean(&format!("key={}\nnext", sample("", 40) + "+/=")), "key=[secret]\nnext");
    }

    #[test]
    fn a_private_key_goes_whole() {
        let (begin, end) = ("-----BEGIN OPENSSH PRIVATE KEY-----", "-----END OPENSSH PRIVATE KEY-----");
        assert_eq!(clean(&format!("here:\n{begin}\nb3BlbnNzaC1r\nZXktdjEA\n{end}\nbye")), "here:\n[secret]\nbye");
        // cut short, and inside a page's JSON, whose own quotes and braces must be left
        assert_eq!(clean(&format!("{{\"text\":\"{begin}\\nb3BlbnNzaC1r\",\"id\":\"{end}\"}}")), format!("{{\"text\":\"[secret]\",\"id\":\"{end}\"}}"));
        let public = "-----BEGIN PUBLIC KEY-----\nMFkwEwYH\n-----END PUBLIC KEY-----";
        assert_eq!(clean(public), public);
    }

    #[test]
    fn what_only_looks_a_little_like_a_key_stays() {
        let (commit, sum) = ("863ad038b27aed2b81e5c59b7530098de197b728", "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        for t in [
            format!("merged at {commit}, see {}", &commit[..7]),
            format!("sha256: {sum}  pingpong-linux"),
            format!("{sum}  pingpong.exe\n{sum} *notes.txt"),
            "task hp-18f3769e9800718a-717, token: hp-18f3769e9800718a-717".into(),
            "session key: 0b5ea9f6-6c3f-4f36-8e2f-0c8a1e2d3f4a".into(),
            "key: /home/you/.config/pingpong/api-keys/deepseek".into(),
            "token: see the settings page; password: ask me; keys: 12".into(),
            "tokens: 1234567890123456789012".into(),
            "a sk-learn-style-hyphenated-name-for-a-task and a disk-0123456789012345678901".into(),
            "key=value token=abc123 monkey: banana".into(),
            "-----BEGIN a note".into(),
            "[secret] and token: [secret]".into(),
        ] {
            assert_eq!(clean(&t), t);
        }
    }

    #[test]
    fn the_secret_files_values_are_found() {
        let dir = std::env::temp_dir().join(format!("pp-redact-{}", crate::control::token()));
        std::fs::create_dir_all(dir.join("api-keys")).unwrap();
        std::fs::create_dir_all(dir.join("api/bot")).unwrap();
        for (file, text) in [("control", "4242 control-value\n"), ("hosts.toml", "[settings]\nphone_token = \"phone-value\"\nguest_token = \"guest-value\"\nphone_port = 7464\n"), ("api-keys/openai", "openai-value\n"), ("api/bot/key", "botkey-value"), ("dsh-api-key", "dshkey-value\n"), ("chat-api-key", "short")] {
            std::fs::write(dir.join(file), text).unwrap();
        }
        let v = values(&dir);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(v.len(), 6, "{v:?}");
        assert_eq!(redact_with(&v, "http://desk:7464/phone-value/ control-value guest-value openai-value botkey-value dshkey-value short 7464"),
            "http://desk:7464/[secret]/ [secret] [secret] [secret] [secret] [secret] short 7464");
    }

    #[test]
    fn which_variables_an_agent_goes_without() {
        for n in ["OPENAI_API_KEY", "GH_TOKEN", "CLIENT_SECRET"] {
            assert!(drops(n, ""), "{n}");
            assert!(!drops(n, "X,OPENAI_API_KEY,GH_TOKEN,CLIENT_SECRET"), "{n}");
        }
        for n in CLAUDE_SIGN_IN.split(',') {
            assert!(drops(n, "") && !drops(n, CLAUDE_SIGN_IN), "{n}");
        }
        for n in ["PATH", "PINGPONG_AGENT", "CLAUDE_CODE_USE_BEDROCK", "CLAUDE_CODE_USE_VERTEX", "TOKEN_COUNT", "_TOKEN", "SSH_AUTH_SOCK"] {
            assert!(!drops(n, ""), "{n}");
        }
        assert_eq!(keep_names(" A_TOKEN, B_API_KEY ,"), Ok("A_TOKEN,B_API_KEY".into()));
        assert!(keep_names("A_TOKEN=x").is_err() && keep_names("x'; rm").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn the_script_unsets_them_and_passes_the_rest_on() {
        let run = |keep: &str| {
            let out = std::process::Command::new("sh").args(["-c", &format!("{}echo \"$A_TOKEN|$B_API_KEY|$C_SECRET|$PLAIN|$0\"", scrub_script(keep)), "me"])
                .env("A_TOKEN", "1").env("B_API_KEY", "2\nX_TOKEN=3").env("C_SECRET", "4").env("PLAIN", "5").output().unwrap();
            assert!(out.stderr.is_empty(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        assert_eq!(run(""), "|||5|me");
        assert_eq!(run("A_TOKEN,C_SECRET"), "1||4|5|me");
    }
}
