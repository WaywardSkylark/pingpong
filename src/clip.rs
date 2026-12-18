// SPDX-License-Identifier: GPL-2.0-or-later
//! The clipboard both machines share, and opening a link or a file on the other machine.
//!
//! The shared clipboard is the newest Clip line in the conversation (hidden from the chat): its text,
//! or, past what a chat swap carries, a shared file holding it. Opening on the other machine is an
//! Open line `to` that machine: a link, or a shared file by its mark. The window there opens it at
//! once only when the person wrote the line; an agent's shows as a button for the person to press.

/// A clip longer than this (in bytes) goes as a shared file rather than in the line itself.
pub const INLINE_MAX: usize = 2000;
/// The biggest clip taken at all (the shared files' own limit applies to the file too).
pub const CLIP_MAX: usize = 1024 * 1024;

/// What a Clip line holds: the text itself, or the stored name of a shared file holding it.
#[derive(Debug, PartialEq)]
pub enum Body {
    Text(String),
    File(String),
}

/// A Clip line's text: "T" or "F" on the first line, then the text or the stored name.
pub fn clip_text(body: &Body) -> String {
    match body {
        Body::Text(t) => format!("T\n{t}"),
        Body::File(stored) => format!("F\n{stored}"),
    }
}

pub fn read_clip(text: &str) -> Option<Body> {
    let (kind, rest) = text.split_once('\n')?;
    match kind {
        "T" => Some(Body::Text(rest.to_string())),
        "F" if crate::chat::good_stored_name(rest.trim()) => Some(Body::File(rest.trim().to_string())),
        _ => None,
    }
}

/// Whether a text looks like what a password field holds: one short word with no spaces, mixing
/// kinds of characters the way passwords and keys do. Such a text is never shared by itself (only
/// when the person presses Share), whatever the setting.
pub fn looks_secret(text: &str) -> bool {
    let t = text.trim();
    let n = t.chars().count();
    if !(6..=128).contains(&n) || t.chars().any(char::is_whitespace) {
        return false;
    }
    // (a link, a path, an e-mail address or a plain word isn't one)
    if t.contains("://") || t.starts_with('/') || t.starts_with('~') || t.contains('\\') || (t.contains('@') && t.contains('.') && !t.chars().any(|c| c.is_ascii_digit())) {
        return false;
    }
    // (nor is a file's name: "README.md", "notes-2.txt")
    if let Some((name, ext)) = t.rsplit_once('.') {
        if (1..=5).contains(&ext.len()) && ext.chars().all(|c| c.is_ascii_alphabetic()) && !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.')) {
            return false;
        }
    }
    let lower = t.chars().any(|c| c.is_lowercase());
    let upper = t.chars().any(|c| c.is_uppercase());
    let digit = t.chars().any(|c| c.is_ascii_digit());
    let symbol = t.chars().any(|c| !c.is_alphanumeric());
    let kinds = [lower, upper, digit, symbol].iter().filter(|k| **k).count();
    // a long run of letters and digits mixed (an API key, a token) counts too
    kinds >= 3 || (n >= 20 && digit && (lower || upper) && !symbol)
}

/// Something to open: a link, or a shared file (by its stored name).
#[derive(Debug, PartialEq)]
pub enum Target {
    Url(String),
    File(String),
}

/// Only these are opened on a machine for someone else: web pages and mail. (A file:, a custom
/// scheme or anything else could run something there.)
pub fn safe_url(url: &str) -> bool {
    let u = url.trim();
    let lower = u.to_ascii_lowercase();
    (lower.starts_with("https://") || lower.starts_with("http://") || lower.starts_with("mailto:")) && u.len() > 8 && u.len() <= 4000 && !u.chars().any(|c| c.is_whitespace() || c.is_control() || c == '"')
}

/// An Open line's text: the link, or the file's mark (so the file is carried before the line).
pub fn open_text(target: &Target) -> String {
    match target {
        Target::Url(u) => u.clone(),
        Target::File(stored) => crate::chat::mark(stored),
    }
}

pub fn read_open(text: &str) -> Option<Target> {
    let t = text.trim();
    if let Some(stored) = t.strip_prefix("[file: ").and_then(|r| r.strip_suffix(']')) {
        return crate::chat::good_stored_name(stored).then(|| Target::File(stored.to_string()));
    }
    safe_url(t).then(|| Target::Url(t.to_string()))
}

/// The links in a message's text (web pages and mail), in order, each once.
pub fn links(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        let w = word.trim_start_matches(['(', '<', '[', '"', '\'']).trim_end_matches(['.', ',', ';', ':', ')', '>', ']', '"', '\'', '!', '?']);
        if safe_url(w) && !out.iter().any(|o| o == w) {
            out.push(w.to_string());
        }
    }
    out
}

/// Which machine "the other machine" is: the one asked for (it must be known), or, with none asked
/// for, the only other one there is.
pub fn other_machine(known: &[String], asked: &str) -> Result<String, String> {
    let asked = asked.trim().to_lowercase();
    if !asked.is_empty() {
        return if known.contains(&asked) { Ok(asked) } else { Err(format!("{asked} isn't connected to this one: {}", if known.is_empty() { "no other machine is".to_string() } else { format!("there's {}", known.join(", ")) })) };
    }
    match known {
        [one] => Ok(one.clone()),
        [] => Err("no other machine is connected to this one".into()),
        many => Err(format!("which machine? (--on {})", many.join(" or --on "))),
    }
}

/// Opens a link with this machine's own handler (the browser, the mail program).
pub fn open_url(url: &str) {
    if !safe_url(url) {
        return;
    }
    #[cfg(windows)]
    let mut c = {
        use std::os::windows::process::CommandExt;
        // (not cmd's start: a link's & would end the command there)
        let mut c = std::process::Command::new("rundll32.exe");
        c.args(["url.dll,FileProtocolHandler", url]);
        c.creation_flags(0x0800_0000);
        c
    };
    #[cfg(target_os = "macos")]
    let mut c = {
        let mut c = std::process::Command::new("open");
        c.arg(url);
        c
    };
    #[cfg(all(not(windows), not(target_os = "macos")))]
    let mut c = {
        let mut c = std::process::Command::new("xdg-open");
        c.arg(url);
        c
    };
    if let Ok(mut child) = c.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

/// This machine's real clipboard, as text. (Writing it is the window's: egui's copy_text, whose
/// clipboard lives as long as the window, as Linux needs.)
pub fn read_system() -> Result<String, String> {
    arboard::Clipboard::new().and_then(|mut c| c.get_text()).map_err(|e| format!("the clipboard can't be read ({e})"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_clip_line_holds_its_text_or_names_a_file() {
        for body in [Body::Text("hello\nthere\t!".into()), Body::Text(String::new()), Body::File("19c2-clipboard.txt".into())] {
            assert_eq!(read_clip(&clip_text(&body)), Some(body));
        }
        assert_eq!(read_clip("F\n../etc/passwd"), None);
        assert_eq!(read_clip("X\nwhat"), None);
        assert_eq!(read_clip("no kind"), None);
    }

    #[test]
    fn what_looks_like_a_password_isnt_shared_by_itself() {
        for secret in ["hunter2!X", "Tr0ub4dor&3", "s3cr3t-P@ss", "ghp_a1B2c3D4e5F6g7H8i9J0kLmNoPqRsTuV", "sk-ant-api03-AbC123xyz789QQQ", "a8f9c7d6e5b4a3f2e1d0c9b8"] {
            assert!(looks_secret(secret), "{secret}");
        }
        for plain in ["hello", "hello world", "make -j4", "https://example.com/a?b=C1", "/home/you/x.txt", "ap@example.com", "C:\\Users\\x", "README.md", "Password: hunter2 and more words", "12345", "pingpong-clip"] {
            assert!(!looks_secret(plain), "{plain}");
        }
    }

    #[test]
    fn only_web_pages_and_mail_are_opened_for_someone_else() {
        for ok in ["https://example.com", "http://localhost:8080/x?a=1&b=2", "mailto:ap@example.com", "HTTPS://EXAMPLE.COM/"] {
            assert!(safe_url(ok), "{ok}");
        }
        for bad in ["file:///etc/passwd", "javascript:alert(1)", "ms-settings:", "https://a b", "ftp://x", "https://", "C:\\x.exe", "https://x\"&calc"] {
            assert!(!safe_url(bad), "{bad}");
        }
        assert_eq!(read_open(&open_text(&Target::Url("https://example.com/x".into()))), Some(Target::Url("https://example.com/x".into())));
        assert_eq!(read_open(&open_text(&Target::File("19c2-shot.png".into()))), Some(Target::File("19c2-shot.png".into())));
        assert_eq!(read_open("[file: ../x]"), None);
        assert_eq!(read_open("file:///etc/passwd"), None);
        assert_eq!(links("see (https://example.com/a), and https://example.com/a. Mail mailto:x@y.z!"), vec!["https://example.com/a", "mailto:x@y.z"]);
        assert!(links("no links, just file:///x and www.example.com").is_empty());
    }

    /// Reads this machine's real clipboard (a desktop session is needed): cargo test -- --ignored
    #[test]
    #[ignore]
    fn this_clipboard_for_real() {
        let text = read_system().unwrap();
        // (only its size: what's on someone's clipboard isn't for printing)
        println!("clipboard: {} bytes", text.len());
    }

    #[test]
    fn the_other_machine_is_the_only_one_or_the_one_named() {
        let one = vec!["laptop".to_string()];
        let two = vec!["laptop".to_string(), "desk".to_string()];
        assert_eq!(other_machine(&one, ""), Ok("laptop".into()));
        assert_eq!(other_machine(&two, "Desk"), Ok("desk".into()));
        assert!(other_machine(&two, "").unwrap_err().contains("--on laptop or --on desk"));
        assert!(other_machine(&[], "").is_err());
        assert!(other_machine(&one, "desk").unwrap_err().contains("there's laptop"));
    }
}
