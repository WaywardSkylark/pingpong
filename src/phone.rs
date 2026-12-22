// SPDX-License-Identifier: GPL-2.0-or-later
//! The phone's way in: a small web page, served to the user's own devices on their private
//! network (Tailscale), showing the chat and taking what they type and their answers.
//!
//! One page, and a handful of requests: the chat, questions and their answers, the agents (and
//! starting and stopping them), the board, each machine's screen, the shared files and search.
//! Everything it does goes through the same requests the `pingpong` command makes of the window
//! (see control.rs).
//!
//! Who gets in (see `Gate`): the address with the secret signs a browser in once, and from then on a
//! cookie (HttpOnly, SameSite=Strict, Secure over HTTPS) stands for it, so the secret leaves the
//! address bar. Anything that ACTS (start, stop or end an agent; probe's root; merge or send back a
//! branch) also needs the PIN, each time. Wrong secrets and PINs lock sign-in for a while, each one a
//! line in the chat, and everything done from the page is written down in phone.log beside the settings.

use crate::control::Request;
use std::net::IpAddr;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// On every answer: the address (and its secret) never goes out as a Referer, and nothing is sniffed
/// into another type.
const HARDEN: &str = "Referrer-Policy: no-referrer\r\nX-Content-Type-Options: nosniff\r\n";
/// On the pages themselves: they load nothing from anywhere else, can't be framed, and talk only to
/// this machine.
/// The CSP for a page: its own scripts run, by their SHA-256 (not 'unsafe-inline': text that slipped past
/// esc() into the page can't run), and nothing else is loaded from anywhere but this machine.
fn csp(html: &str) -> String {
    let mut scripts = Vec::new();
    let mut rest = html;
    while let Some(at) = rest.find("<script") {
        let Some(open) = rest[at..].find('>') else { break };
        let body = &rest[at + open + 1..];
        let Some(end) = body.find("</script>") else { break };
        scripts.push(format!("'sha256-{}'", crate::ssh::base64(ring::digest::digest(&ring::digest::SHA256, body[..end].as_bytes()).as_ref())));
        rest = &body[end..];
    }
    let scripts = if scripts.is_empty() { "'none'".to_string() } else { scripts.join(" ") };
    format!("Content-Security-Policy: default-src 'none'; script-src {scripts}; style-src 'unsafe-inline'; img-src 'self' blob:; media-src 'self'; connect-src 'self'; base-uri 'none'; form-action 'self'; frame-ancestors 'none'\r\n")
}
const PAGE: &str = include_str!("../assets/phone.html");
const GUEST: &str = include_str!("../assets/guest.html");
/// The user guide, built from docs/ by scripts/docs-html.py (run it again when the docs change; smoke.sh checks).
pub const GUIDE: &str = include_str!("../assets/guide.html");

/// The networks the page answers besides the machine itself (Settings: phone_networks): address/bits,
/// separated by commas or spaces. Unreadable entries are left out.
pub fn networks(text: &str) -> Vec<(IpAddr, u8)> {
    text.split([',', ' ']).filter_map(|n| {
        let (a, bits) = n.trim().split_once('/')?;
        let (a, bits): (IpAddr, u8) = (a.parse().ok()?, bits.parse().ok()?);
        // (a /0 would be every address there is: the whole internet, not a network of one's own)
        (bits > 0 && bits <= if a.is_ipv4() { 32 } else { 128 }).then_some((a, bits))
    }).collect()
}

/// Only the machine itself and addresses in `nets` are answered: the port is open to nobody else,
/// whatever the firewall says.
pub fn allowed(peer: IpAddr, nets: &[(IpAddr, u8)]) -> bool {
    let peer = match peer {
        IpAddr::V6(v6) => v6.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(peer),
        v4 => v4,
    };
    peer.is_loopback() || nets.iter().any(|&(net, bits)| match (peer, net) {
        (IpAddr::V4(p), IpAddr::V4(n)) => bits == 0 || (u32::from(p) ^ u32::from(n)) >> (32 - bits as u32) == 0,
        (IpAddr::V6(p), IpAddr::V6(n)) => bits == 0 || (u128::from(p) ^ u128::from(n)) >> (128 - bits as u32) == 0,
        _ => false,
    })
}

/// A shared file's stored name as the page may ask for it: a plain name in the files folder, nothing
/// that climbs out of it.
pub fn plain_file_name(name: &str) -> bool {
    !name.is_empty() && !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.contains("..")
}

/// An uploaded file's own name, made safe to sit in a temp folder and be shared: letters, digits,
/// '.', '-' and '_' only (the rules a shared file's stored name follows), 80 characters at most, and
/// never empty.
pub fn upload_name(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let mut clean: String = base.chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') { c } else { '_' }).collect();
    clean = clean.trim_start_matches('.').to_string();
    if clean.is_empty() {
        return "upload.bin".to_string();
    }
    if clean.chars().count() > 80 {
        clean = clean.chars().skip(clean.chars().count() - 80).collect();
    }
    clean
}

fn kind_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "txt" | "md" | "log" => "text/plain; charset=utf-8",
        // (a phone saves a type it doesn't know as .bin: sound, video and documents say what they are)
        "wav" => "audio/wav",
        "mp3" => "audio/mpeg",
        "ogg" | "oga" => "audio/ogg",
        "flac" => "audio/flac",
        "m4a" => "audio/mp4",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        "json" => "application/json",
        "csv" => "text/csv; charset=utf-8",
        "html" | "htm" => "text/plain; charset=utf-8", // (shown as text: a shared page must not run in the page's own origin)
        "zip" => "application/zip",
        // (and a few more sound and video kinds, for the page's players and a phone's saving)
        "opus" => "audio/ogg",
        "aac" => "audio/aac",
        "mid" | "midi" => "audio/midi",
        "m4v" => "video/mp4",
        "mov" => "video/quicktime",
        // (Android saves an unknown type as .bin and then will not install it)
        "apk" => "application/vnd.android.package-archive",
        _ => "application/octet-stream",
    }
}

/// The part of a file of `len` bytes that a Range header asks for, as first and last byte: Ok(None) when
/// there's no header or it's not one form this answers (then the whole file is sent), Err when it asks
/// for nothing that's there (416).
pub fn byte_range(header: Option<&str>, len: u64) -> Result<Option<(u64, u64)>, ()> {
    let Some(spec) = header.and_then(|h| h.trim().strip_prefix("bytes=")) else { return Ok(None) };
    // (one range only: a list is answered with the whole file, which a client must accept)
    if spec.contains(',') {
        return Ok(None);
    }
    let (a, b) = spec.split_once('-').ok_or(())?;
    let (a, b) = (a.trim(), b.trim());
    let range = match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(a), Ok(b)) if a <= b => (a, b.min(len.saturating_sub(1))),
        (Ok(a), Err(_)) if b.is_empty() => (a, len.saturating_sub(1)),
        (Err(_), Ok(n)) if a.is_empty() && n > 0 => (len.saturating_sub(n), len.saturating_sub(1)),
        _ => return Ok(None),
    };
    if len == 0 || range.0 >= len {
        return Err(());
    }
    Ok(Some(range))
}

/// `n` bytes of a file from byte `at`.
fn read_part(path: &std::path::Path, at: u64, n: u64) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek};
    let mut f = std::fs::File::open(path)?;
    f.seek(std::io::SeekFrom::Start(at))?;
    let mut out = Vec::with_capacity(n as usize);
    f.take(n).read_to_end(&mut out)?;
    Ok(out)
}

/// %XX in a path back to bytes.
fn unescape(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(std::str::from_utf8(h).ok()?, 16).ok())) {
            (b'%', Some(v)) => { out.push(v); i += 3 }
            (c, _) => { out.push(c); i += 1 }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A request's method, its path after the token, and its body; None when the token is wrong or
/// the request is one this doesn't serve. (The token is compared in constant time.)
pub fn route<'a>(head: &'a str, token: &str) -> Option<(&'a str, &'a str)> {
    if token.is_empty() {
        return None;
    }
    let mut words = head.lines().next()?.split_whitespace();
    let (method, path) = (words.next()?, words.next()?);
    let path = path.strip_prefix('/')?;
    let path = path.split('?').next().unwrap_or(path);
    let (first, rest) = path.split_once('/').unwrap_or((path, ""));
    let same = first.len() == token.len() && first.bytes().zip(token.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
    same.then_some((method, rest))
}

/// A value from the request's query string (`?since=12`): digits only, or None.
pub fn query<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let path = head.lines().next()?.split_whitespace().nth(1)?;
    let (_, q) = path.split_once('?')?;
    q.split('&').find_map(|kv| kv.strip_prefix(name)?.strip_prefix('=')).filter(|v| !v.is_empty() && v.len() <= 12 && v.bytes().all(|b| b.is_ascii_digit()))
}

/// A value from the request's query string as text (`?tab=1`, `?tab=desk%20laptop`), %-escaped as
/// `encodeURIComponent` sends it: 120 characters at most, and no control characters (a tab's name
/// can hold spaces and marks, but a line break would only be a way to confuse what follows).
pub fn query_text(head: &str, name: &str) -> Option<String> {
    query_text_max(head, name, 120)
}

/// The same, with a length of its own (a branch name may be longer than a tab's).
fn query_text_max(head: &str, name: &str, most: usize) -> Option<String> {
    let path = head.lines().next()?.split_whitespace().nth(1)?;
    let (_, q) = path.split_once('?')?;
    q.split('&')
        .find_map(|kv| kv.strip_prefix(name)?.strip_prefix('='))
        .map(unescape)
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty() && v.chars().count() <= most && !v.chars().any(char::is_control))
}

/// A header's value (its name in any case).
fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    head.lines().skip(1).find_map(|l| l.split_once(':').filter(|(n, _)| n.trim().eq_ignore_ascii_case(name)).map(|(_, v)| v.trim()))
}

/// Who is asking, for the lockout and the record: the Tailscale login only on a request that came
/// through `tailscale serve` (from this machine, with the proxy's headers, after `refused` let it by);
/// otherwise its address. (A device on the networks can't write a name of its choosing.)
pub fn who_is(head: &str, from_loopback: bool, peer: IpAddr) -> String {
    let proxied = header(head, "x-forwarded-for").is_some() || header(head, "tailscale-user-login").is_some();
    match header(head, "tailscale-user-login") {
        Some(login) if from_loopback && proxied => format!("{login} (tailscale)"),
        _ => peer.to_string(),
    }
}

/// Why a request is refused before its token is even looked at, or None. `owners`: the Tailscale
/// logins that may come in through `tailscale serve` (empty: any of the tailnet's people).
/// - Host must be an address, a name without dots (the machine's own, or MagicDNS's short name),
///   localhost, or a *.ts.net name: another site's name pointed at this machine (DNS rebinding) is refused.
/// - Through `tailscale serve` every request comes from this machine itself; it then carries the
///   tailnet person's login, which must be there (Funnel's requests from the internet carry none)
///   and on the owners' list; with no owner known, nobody comes in that way.
/// - A POST from a browser must come from the page itself (its Origin), not from another site.
pub fn refused(head: &str, from_loopback: bool, owners: &[String]) -> Option<&'static str> {
    let Some(host) = header(head, "host") else { return Some("a request without a Host") };
    let name = if host.starts_with('[') { host.split(']').next().unwrap_or("").trim_start_matches('[') } else { host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host) };
    let name = name.to_ascii_lowercase();
    if !(name.parse::<IpAddr>().is_ok() || !name.contains('.') || name == "localhost" || name.ends_with(".ts.net")) {
        return Some("that name isn't this machine's");
    }
    let proxied = header(head, "x-forwarded-for").is_some() || header(head, "tailscale-user-login").is_some() || header(head, "tailscale-funnel-request").is_some();
    if from_loopback && proxied {
        match header(head, "tailscale-user-login") {
            // (no owner known, as when tailscaled wasn't up yet when the page started: nobody, until it's learnt)
            _ if owners.is_empty() => return Some("this page doesn't know its owner's Tailscale login yet: try again in a minute"),
            Some(login) if header(head, "tailscale-funnel-request").is_none() && owners.iter().any(|o| o.eq_ignore_ascii_case(login)) => {}
            _ => return Some("only the owner's tailnet logins come in through a proxy"),
        }
    }
    if head.starts_with("POST ") {
        if let Some(origin) = header(head, "origin") {
            let site = origin.split_once("://").map(|(_, s)| s).unwrap_or("");
            if !site.eq_ignore_ascii_case(host) {
                return Some("a request from another site");
            }
        }
    }
    None
}


// ---- the gate: sessions, the PIN, the lockout and the record ----

/// The requests that act: they need the PIN as well (probe: root goes here too). Typing a line into
/// a tab acts on that machine as much as starting an agent: it goes into a shell. Merging or sending
/// a branch back decides the queue for everyone, so it acts too. So does a chat message (it can order
/// an agent), an answer to an agent's question, and dismissing a task.
pub const ACTING: &[&str] = &["agent", "root-answer", "type", "queue/merge", "queue/sendback", "say", "answer", "dismiss"];
const SESSION_SECS: u64 = 30 * 24 * 3600;
/// Wrong secrets or PINs: this many within LOCK_SECS lock sign-in and acting for LOCK_SECS.
const MAX_FAILS: usize = 5;
const LOCK_SECS: u64 = 15 * 60;
/// Wrong PINs from all sources together: this many within LOCK_SECS lock acting for everyone, since
/// whoever holds the address can make a new session for every five guesses.
const MAX_PIN_FAILS_ALL: usize = 20;
const ALL_PINS: &str = "\0every wrong PIN";

pub struct Gate {
    token: String,
    /// The PIN's PBKDF2 hash (see pin_hash); empty: none set, and a signed-in browser acts without one.
    pin: String,
    /// A session cookie's SHA-256 -> (when it ends, who signed in).
    sessions: std::collections::HashMap<String, (u64, String)>,
    /// Wrong secrets and PINs, by who sent them (see who_is), and the locks they've earned: one
    /// source's tries never lock out another (the owner through serve has a login of its own).
    fails: std::collections::HashMap<String, Vec<u64>>,
    locks: std::collections::HashMap<String, u64>,
    /// Whether sessions are written down (phone-sessions); not in a test.
    keep: bool,
}

static GATE: std::sync::Mutex<Option<Gate>> = std::sync::Mutex::new(None);

fn gate<T>(f: impl FnOnce(&mut Gate) -> T) -> Option<T> {
    GATE.lock().ok()?.as_mut().map(f)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then(|| (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect::<Option<Vec<u8>>>()).flatten()
}

fn random_hex(n: usize) -> String {
    use ring::rand::SecureRandom;
    let mut b = vec![0u8; n];
    let _ = ring::rand::SystemRandom::new().fill(&mut b);
    hex(&b)
}

fn sha(s: &str) -> String {
    hex(ring::digest::digest(&ring::digest::SHA256, s.as_bytes()).as_ref())
}

const PIN_ROUNDS: u32 = 100_000;

/// A PIN as it is kept: a random salt and its PBKDF2-HMAC-SHA256, "salt$hash" in hex.
pub fn pin_hash(pin: &str) -> String {
    let salt = random_hex(16);
    let mut out = [0u8; 32];
    ring::pbkdf2::derive(ring::pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(PIN_ROUNDS).unwrap(), salt.as_bytes(), pin.as_bytes(), &mut out);
    format!("{salt}${}", hex(&out))
}

pub fn pin_ok(kept: &str, pin: &str) -> bool {
    let Some((salt, hash)) = kept.split_once('$') else { return false };
    let Some(hash) = unhex(hash) else { return false };
    ring::pbkdf2::verify(ring::pbkdf2::PBKDF2_HMAC_SHA256, std::num::NonZeroU32::new(PIN_ROUNDS).unwrap(), salt.as_bytes(), pin.as_bytes(), &hash).is_ok()
}

fn sessions_file() -> std::path::PathBuf {
    crate::config::path().with_file_name("phone-sessions")
}

fn sessions_save(g: &Gate) {
    if !g.keep {
        return;
    }
    let text: String = g.sessions.iter().map(|(k, (until, who))| format!("{k} {until} {who}\n")).collect();
    let file = sessions_file();
    let _ = std::fs::write(&file, text);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600));
    }
}

/// The sessions kept from before (a restart doesn't sign anyone out), the ended ones left out.
fn sessions_load(now: u64) -> std::collections::HashMap<String, (u64, String)> {
    std::fs::read_to_string(sessions_file()).unwrap_or_default().lines().filter_map(|l| {
        let mut w = l.splitn(3, ' ');
        let (k, until, who) = (w.next()?, w.next()?.parse::<u64>().ok()?, w.next().unwrap_or(""));
        (until > now && k.len() == 64).then(|| (k.to_string(), (until, who.to_string())))
    }).collect()
}

/// A new secret for the address: every session ends with the old one.
pub fn new_token(token: &str) {
    gate(|g| {
        if g.keep {
            let _ = std::fs::remove_file(sessions_file());
        }
        g.token = token.to_string();
        g.sessions.clear();
    });
}

pub fn set_pin(kept: &str) {
    gate(|g| g.pin = kept.to_string());
}

/// A wrong secret or PIN: counted, and Some(the lock's end) when this one locks.
pub(crate) fn failed(g: &mut Gate, who: &str, now: u64) -> Option<u64> {
    failed_max(g, who, now, MAX_FAILS)
}

fn failed_max(g: &mut Gate, who: &str, now: u64, most: usize) -> Option<u64> {
    // (the old ones forgotten, so the maps stay small)
    g.fails.retain(|_, ts| {
        ts.retain(|t| now.saturating_sub(*t) < LOCK_SECS);
        !ts.is_empty()
    });
    g.locks.retain(|_, until| *until > now);
    let tries = g.fails.entry(who.to_string()).or_default();
    tries.push(now);
    (tries.len() >= most).then(|| {
        g.fails.remove(who);
        g.locks.insert(who.to_string(), now + LOCK_SECS);
        now + LOCK_SECS
    })
}

pub(crate) fn locked(g: &Gate, who: &str, now: u64) -> bool {
    g.locks.get(who).is_some_and(|until| now < *until)
}

/// The record of what's done from the page: phone.log beside the settings, a line each.
pub(crate) fn record(who: &str, what: &str, outcome: &str) {
    use std::io::Write;
    let at = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
    let what: String = what.replace(['\n', '\r', '\t'], " ").chars().take(160).collect();
    let file = crate::config::path().with_file_name("phone.log");
    // (kept to its newest lines: a flood of wrong tries can't fill the disk)
    if std::fs::metadata(&file).is_ok_and(|m| m.len() > 512 * 1024) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        let lines: Vec<&str> = text.lines().collect();
        let _ = std::fs::write(&file, lines[lines.len().saturating_sub(2000)..].join("\n") + "\n");
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
        let _ = writeln!(f, "{at}  {who}  {what}  ({outcome})");
    }
}

/// The record's newest lines (`pingpong phone --log`).
pub fn record_tail(n: usize) -> String {
    let text = std::fs::read_to_string(crate::config::path().with_file_name("phone.log")).unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    let out = lines[lines.len().saturating_sub(n)..].join("\n");
    if out.is_empty() { "Nothing has been done from the phone's page yet.\n".to_string() } else { out + "\n" }
}

fn cookie<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    header(head, "cookie")?.split(';').find_map(|c| c.trim().strip_prefix(name)?.strip_prefix('='))
}

/// This machine's own Tailscale login and its tailnet name (from `tailscale status --json`): the
/// login is the one let in through `tailscale serve` when Settings name nobody.
pub fn tailscale_self(json: &str) -> (Option<String>, Option<String>) {
    let field = |text: &str, key: &str| -> Option<String> {
        let at = text.find(&format!("\"{key}\":"))? + key.len() + 3;
        let rest = text[at..].trim_start();
        if let Some(rest) = rest.strip_prefix('"') { rest.split('"').next().map(str::to_string) } else { rest.split([',', '}', '\n']).next().map(|v| v.trim().to_string()) }
    };
    let Some(me) = json.find("\"Self\":").map(|i| &json[i..]) else { return (None, None) };
    let id = field(me, "UserID");
    let dns = field(me, "DNSName").map(|d| d.trim_end_matches('.').to_string()).filter(|d| !d.is_empty());
    let login = id.and_then(|id| {
        let users = &json[json.find("\"User\":")?..];
        let entry = &users[users.find(&format!("\"{id}\":"))?..];
        field(entry, "LoginName")
    });
    (login, dns)
}

fn tailscale_status() -> String {
    std::process::Command::new("tailscale").args(["status", "--json"]).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// `pingpong phone`: where the page is behind `tailscale serve`, when this machine has a tailnet name.
pub fn serve_address() -> Option<String> {
    tailscale_self(&tailscale_status()).1.map(|d| format!("https://{d}/"))
}

/// What the gate makes of a request (after `refused`, and after the guest page's own secret).
#[derive(Debug, PartialEq)]
pub enum Admit {
    /// The owner, by the secret in the address or a session's cookie: the method and the path after it.
    Owner(String, String),
    /// The address with the secret, for the page: a new session (its cookie's value).
    SignIn(String),
    /// Refused: the status line, what to say, and a line for the chat (a wrong secret or PIN).
    Refuse(&'static str, String, Option<String>),
    /// Nobody this answers.
    Nobody,
}

pub fn admit(head: &str, who: &str, now: u64) -> Admit {
    let Ok(mut lock) = GATE.lock() else { return Admit::Nobody };
    let Some(g) = lock.as_mut() else { return Admit::Nobody };
    let mut words = head.lines().next().unwrap_or("").split_whitespace();
    let (method, path) = (words.next().unwrap_or(""), words.next().unwrap_or(""));
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.split('?').next().unwrap_or(path);
    let (first, after) = path.split_once('/').unwrap_or((path, ""));
    let until_for = |g: &Gate, key: &str| chrono::DateTime::from_timestamp(g.locks.get(key).copied().unwrap_or(0) as i64, 0).map(|t| t.with_timezone(&chrono::Local).format("%H:%M").to_string()).unwrap_or_default();
    let until = |g: &Gate| until_for(g, who);
    // wrong PINs count against the signed-in session when there is one, else against the source: a local
    // process can pass as any source through serve, but not as a session it doesn't hold
    let mut pin_key = who.to_string();
    let by_token = !g.token.is_empty() && first.len() == g.token.len() && first.bytes().zip(g.token.bytes()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0;
    let rest = if by_token {
        if locked(g, who, now) {
            return Admit::Refuse("429 Too Many Requests", format!("too many wrong tries: locked until {}", until(g)), None);
        }
        if method == "GET" && after.is_empty() {
            let sid = random_hex(32);
            g.sessions.retain(|_, (u, _)| *u > now);
            g.sessions.insert(sha(&sid), (now + SESSION_SECS, who.to_string()));
            sessions_save(g);
            return Admit::SignIn(sid);
        }
        after
    } else if let Some(sid) = cookie(head, "pp_session").filter(|sid| g.sessions.get(&sha(sid)).is_some_and(|(u, _)| *u > now)) {
        pin_key = format!("session {}", &sha(sid)[..12]);
        path
    } else {
        // (something shaped like the secret but wrong: counted; anything else is just not here)
        if first.len() == 32 && first.bytes().all(|b| b.is_ascii_hexdigit()) {
            // (one line in the chat per lock, not per try; while locked, nothing more is counted)
            if locked(g, who, now) {
                return Admit::Refuse("404 Not Found", "not found".into(), None);
            }
            let note = failed(g, who, now).map(|_| format!("the phone's page: five wrong secrets from {who}; it can't sign in or act until {}", until(g)));
            return Admit::Refuse("404 Not Found", "not found".into(), note);
        }
        return Admit::Nobody;
    };
    // (a custom header can't be sent from another site without the browser asking first, and nothing here says yes)
    if method == "POST" && header(head, "x-pingpong") != Some("1") {
        return Admit::Refuse("403 Forbidden", "a change needs the page's own header (X-Pingpong: 1)".into(), None);
    }
    // (no PIN set: the signed-in owner acts as is; one set is asked each time)
    if method == "POST" && ACTING.contains(&rest) && !g.pin.is_empty() {
        for key in [pin_key.as_str(), ALL_PINS] {
            if locked(g, key, now) {
                return Admit::Refuse("429 Too Many Requests", format!("too many wrong tries: locked until {}", until_for(g, key)), None);
            }
        }
        // (none sent isn't a wrong try: the page asks for it after this)
        if header(head, "x-pingpong-pin").is_none() {
            return Admit::Refuse("403 Forbidden", "a PIN is needed".into(), None);
        }
        if !header(head, "x-pingpong-pin").is_some_and(|p| pin_ok(&g.pin, p)) {
            let mut note = failed(g, &pin_key, now).map(|_| format!("the phone's page: five wrong PINs from {who}; that browser can't act until {}", until_for(g, &pin_key)));
            if failed_max(g, ALL_PINS, now, MAX_PIN_FAILS_ALL).is_some() {
                note = Some(format!("the phone's page: {MAX_PIN_FAILS_ALL} wrong PINs; nothing can act from the page until {}", until_for(g, ALL_PINS)));
            }
            return Admit::Refuse("403 Forbidden", "wrong PIN".into(), note);
        }
    }
    Admit::Owner(method.to_string(), rest.to_string())
}

async fn ask(tx: &mpsc::Sender<Request>, wake: &Arc<dyn Fn() + Send + Sync>, verb: &str, tab: &str, arg: &[u8]) -> Result<String, String> {
    let (reply, got) = tokio::sync::oneshot::channel();
    tx.send(Request { verb: verb.into(), tab: tab.into(), arg: arg.to_vec(), reply }).map_err(|_| "the window has closed".to_string())?;
    wake();
    match tokio::time::timeout(Duration::from_secs(20), got).await {
        // (the clipboard is fetched to be used, and the screen is a picture's name)
        Ok(Ok(r)) if matches!(verb, "clip" | "screen") => r,
        Ok(Ok(r)) => r.map(|t| crate::redact::redact(&t)),
        _ => Err("the window didn't answer".to_string()),
    }
}

/// A request's announced body size, from its head (so it's known before any of the body is read).
fn content_length(head: &str) -> Option<usize> {
    head.lines().find_map(|l| l.to_lowercase().strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok()))
}

/// How much of a request's body the page reads: 21 MB for an admitted owner's upload, a little over
/// the shared clipboard's limit for its /clip, and 64 KB for everything else.
fn body_room(method: &str, route: &str) -> usize {
    match (method, route) {
        ("POST", "upload") => 21 << 20,
        ("POST", "clip") => (1 << 20) + 4096,
        _ => 65536,
    }
}

/// Reads a body the request announced as 64 KB at most, so a client that is still sending sees the
/// answer it's about to get rather than a reset; a bigger one is not waited for at all.
async fn read_small(tcp: &mut tokio::net::TcpStream, buf: &mut Vec<u8>, head_end: usize, head: &str, chunk: &mut [u8]) {
    let n = content_length(head).unwrap_or(0);
    if n > 65536 {
        return;
    }
    while buf.len() < head_end + n {
        match tokio::time::timeout(Duration::from_secs(10), tcp.read(chunk)).await {
            Ok(Ok(k)) if k > 0 => buf.extend_from_slice(&chunk[..k]),
            _ => return,
        }
    }
}

/// An upload from the phone: its name on the first line, then its bytes. It goes into a temp folder
/// under its own (made-safe) name, and the window's file request copies it among the shared files and
/// says so in the chat; then the temp folder goes. The file's size and the shared files' rules are the
/// window's (chat::FILE_MAX), so there's one limit, not two.
async fn share_upload(tx: &mpsc::Sender<Request>, wake: &Arc<dyn Fn() + Send + Sync>, raw: &[u8]) -> Result<String, String> {
    let at = raw.iter().position(|b| *b == b'\n').ok_or_else(|| "an upload needs its name on a first line, then its bytes".to_string())?;
    let name = String::from_utf8_lossy(&raw[..at]).trim().to_string();
    if name.is_empty() {
        return Err("an upload needs a file name".into());
    }
    let bytes = &raw[at + 1..];
    if bytes.len() as u64 > crate::chat::FILE_MAX {
        return Err(format!("that file is {}: the chat carries files of {} at most", crate::chat::file_size(bytes.len() as u64), crate::chat::file_size(crate::chat::FILE_MAX)));
    }
    let clean = upload_name(&name);
    let dir = std::env::temp_dir().join(format!("pingpong-upload-{}", random_hex(8)));
    let path = dir.join(&clean);
    // (the folder is this user's only until the window has the file: nothing else on the machine
    // can look inside it, even though the temp folder itself is shared)
    #[cfg(unix)]
    let made = {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new().mode(0o700).create(&dir)
    };
    #[cfg(not(unix))]
    let made = std::fs::create_dir_all(&dir);
    made.map_err(|e| e.to_string())?;
    if let Err(e) = std::fs::write(&path, bytes) {
        let _ = std::fs::remove_dir_all(&dir);
        return Err(e.to_string());
    }
    let arg = format!("\n{}\nfrom the phone", path.display());
    let r = ask(tx, wake, "file", "", arg.as_bytes()).await;
    let _ = std::fs::remove_dir_all(&dir);
    r.map(|_| format!("Shared {clean} ({}).\n", crate::chat::file_size(bytes.len() as u64)))
}

/// Starts answering on `port`. Err: the port can't be had.
pub fn serve(rt: &tokio::runtime::Handle, tx: mpsc::Sender<Request>, wake: Arc<dyn Fn() + Send + Sync>, port: u16, token: String, guest: String, pin: String, nets: &str, owners: &str) -> anyhow::Result<()> {
    let nets = networks(nets);
    let listed: Vec<String> = owners.split([',', ' ']).map(str::trim).filter(|o| !o.is_empty()).map(str::to_string).collect();
    // (named nobody: this machine's own Tailscale login, asked of tailscale now and, while it hasn't
    // answered, again at most once a minute when a request comes through serve)
    let fixed = !listed.is_empty();
    let owners = if fixed { listed } else { tailscale_self(&tailscale_status()).0.into_iter().collect() };
    let owners = Arc::new(std::sync::Mutex::new((owners, std::time::Instant::now())));
    *GATE.lock().map_err(|_| anyhow::anyhow!("the phone's gate is broken"))? = Some(Gate { token, pin, sessions: sessions_load(crate::chat::now()), fails: Default::default(), locks: Default::default(), keep: true });
    // (no networks: this machine only, which is all `tailscale serve` needs)
    let listener = std::net::TcpListener::bind((if nets.is_empty() { "127.0.0.1" } else { "0.0.0.0" }, port))?;
    listener.set_nonblocking(true)?;
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        while let Ok((mut tcp, peer)) = listener.accept().await {
            if !allowed(peer.ip(), &nets) {
                continue;
            }
            let (tx, wake, guest, owners) = (tx.clone(), wake.clone(), guest.clone(), owners.clone());
            const TEXT: &str = "text/plain; charset=utf-8";
            tokio::spawn(async move {
                // the head, then as much body as it says (64 KB at most)
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i + 4;
                    }
                    match tokio::time::timeout(Duration::from_secs(10), tcp.read(&mut chunk)).await {
                        Ok(Ok(n)) if n > 0 && buf.len() < 16384 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let from_loopback = peer.ip().is_loopback() || matches!(peer.ip(), IpAddr::V6(v6) if v6.to_ipv4_mapped().is_some_and(|v| v.is_loopback()));
                let (mut known, asked) = owners.lock().map(|o| (o.0.clone(), o.1)).unwrap_or_else(|_| (Vec::new(), std::time::Instant::now()));
                if !fixed && known.is_empty() && from_loopback && header(&head, "x-forwarded-for").is_some() && asked.elapsed() > Duration::from_secs(60) {
                    known = tokio::task::spawn_blocking(|| tailscale_self(&tailscale_status()).0).await.ok().flatten().into_iter().collect();
                    if let Ok(mut o) = owners.lock() {
                        *o = (known.clone(), std::time::Instant::now());
                    }
                }
                if let Some(why) = refused(&head, from_loopback, &known) {
                    // (who is asking comes from the head; a small announced body is let through so the
                    // client, still sending, sees this answer rather than a reset, but a big one isn't
                    // waited for at all)
                    read_small(&mut tcp, &mut buf, head_end, &head, &mut chunk).await;
                    let out = format!("HTTP/1.1 403 Forbidden\r\nContent-Type: {TEXT}\r\nContent-Length: {}\r\n{HARDEN}Connection: close\r\n\r\n{why}", why.len());
                    let _ = tcp.write_all(out.as_bytes()).await;
                    return;
                }
                let who = who_is(&head, from_loopback, peer.ip());
                let secure = header(&head, "x-forwarded-proto").is_some_and(|p| p.eq_ignore_ascii_case("https")) || header(&head, "host").is_some_and(|h| h.to_ascii_lowercase().split(':').next().unwrap_or("").ends_with(".ts.net"));
                // the guest page: its page and its data, and nothing else
                let guest_asks = route(&head, &guest);
                let admitted = if guest_asks.is_some() { Admit::Nobody } else { admit(&head, &who, crate::chat::now()) };
                let owner: Option<(String, String)> = match admitted {
                    Admit::Owner(m, r) => Some((m, r)),
                    Admit::SignIn(sid) => {
                        // signed in: the cookie stands for the secret from now on, and the address loses it
                        record(&who, "signed in", "ok");
                        let out = format!("HTTP/1.1 303 See Other\r\nLocation: /\r\nSet-Cookie: pp_session={sid}; Path=/; Max-Age={SESSION_SECS}; HttpOnly; SameSite=Strict{}\r\nContent-Length: 0\r\n{HARDEN}Cache-Control: no-store\r\nConnection: close\r\n\r\n", if secure { "; Secure" } else { "" });
                        let _ = tcp.write_all(out.as_bytes()).await;
                        return;
                    }
                    Admit::Refuse(status, why, note) => {
                        read_small(&mut tcp, &mut buf, head_end, &head, &mut chunk).await;
                        if let Some(note) = &note {
                            let _ = ask(&tx, &wake, "phone-alarm", "", note.as_bytes()).await;
                        }
                        // (never the address: it may hold the secret)
                        record(&who, &format!("refused: {why}"), status);
                        let out = format!("HTTP/1.1 {status}\r\nContent-Type: {TEXT}\r\nContent-Length: {}\r\n{HARDEN}Connection: close\r\n\r\n{why}", why.len());
                        let _ = tcp.write_all(out.as_bytes()).await;
                        return;
                    }
                    Admit::Nobody => None,
                };
                // (only an admitted owner may make this window hold a big body: 21 MB for an upload, a
                // little over the shared clipboard's limit for /clip. Anyone else is answered from the
                // head: a body they say is bigger than 64 KB is not read at all, and a smaller one is
                // drained so the refusal reaches them.)
                let announced = content_length(&head).unwrap_or(0);
                let take = match &owner {
                    Some((m, r)) => announced.min(body_room(m, r)),
                    None if announced <= 65536 => announced,
                    None => 0,
                };
                while buf.len() < head_end + take {
                    match tokio::time::timeout(Duration::from_secs(10), tcp.read(&mut chunk)).await {
                        Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&chunk[..n]),
                        _ => return,
                    }
                }
                let raw = &buf[head_end..(head_end + take).min(buf.len())];
                let body = String::from_utf8_lossy(raw).to_string();
                // (what a POST did, for phone.log: not the text of a clipboard, which may be anyone's;
                // a typed line is logged with the tab it went to, since that's what was done)
                let doing = owner.as_ref().filter(|(m, _)| m == "POST").map(|(_, r)| match r.as_str() {
                    "clip" => "POST clip".to_string(),
                    "type" => {
                        let mut w = body.splitn(2, '\n');
                        let tab = w.next().unwrap_or("").trim();
                        let line = w.next().unwrap_or("").lines().next().unwrap_or("");
                        format!("POST type {tab}: {line}")
                    }
                    _ => format!("POST {r}: {}", body.lines().next().unwrap_or("")),
                });
                let (status, kind, text): (&str, &str, String) = if let Some(r) = guest_asks {
                    match r {
                        ("GET", "") => ("200 OK", "text/html; charset=utf-8", GUEST.to_string()),
                        ("GET", "data") => match ask(&tx, &wake, "guest", "", b"").await {
                            Ok(t) => ("200 OK", "application/json", t),
                            Err(e) => ("503 Service Unavailable", TEXT, e),
                        },
                        _ => ("404 Not Found", TEXT, "not found".to_string()),
                    }
                } else if owner.is_none() {
                    ("404 Not Found", TEXT, "not found".to_string())
                } else { match owner.as_ref().map(|(m, r)| (m.as_str(), r.as_str())) {
                    // (always the built-in page: one from a file could be planted to catch the PIN)
                    Some(("GET", "")) => ("200 OK", "text/html; charset=utf-8", PAGE.to_string()),
                    Some(("GET", "board")) => match ask(&tx, &wake, "board", "", b"").await {
                        Ok(t) => ("200 OK", "text/plain; charset=utf-8", t),
                        Err(e) => ("503 Service Unavailable", "text/plain; charset=utf-8", e),
                    },
                    Some(("POST", "thread")) => match ask(&tx, &wake, "forum", "read", format!("\n{}", body.trim()).as_bytes()).await {
                        Ok(t) => ("200 OK", "text/plain; charset=utf-8", t),
                        Err(e) => ("400 Bad Request", "text/plain; charset=utf-8", e),
                    },
                    Some(("POST", "reply")) => {
                        let (id, words) = body.split_once('\n').unwrap_or((&body, ""));
                        match ask(&tx, &wake, "forum", "reply", format!("\n{}\n{}", id.trim(), words.trim()).as_bytes()).await {
                            Ok(_) => ("200 OK", "text/plain; charset=utf-8", "ok".to_string()),
                            Err(e) => ("400 Bad Request", "text/plain; charset=utf-8", e),
                        }
                    }
                    Some(("GET", "state")) => {
                        let asks = ask(&tx, &wake, "asks-open", "", b"").await.unwrap_or_default();
                        let agents = ask(&tx, &wake, "status", "", b"").await.unwrap_or_default();
                        let agents = agents.split_once("agents:\n").map(|(_, a)| a.to_string()).unwrap_or_default();
                        match ask(&tx, &wake, "chat", "", b"150").await {
                            Ok(chat) => ("200 OK", "text/plain; charset=utf-8", format!("==ASKS\n{asks}==AGENTS\n{agents}==CHAT\n{chat}")),
                            Err(e) => ("503 Service Unavailable", "text/plain; charset=utf-8", e),
                        }
                    }
                    Some(("POST", "say")) if !body.trim().is_empty() => match ask(&tx, &wake, "post", "say", format!("\n\n{}", body.trim()).as_bytes()).await {
                        Ok(_) => ("200 OK", "text/plain; charset=utf-8", "ok".to_string()),
                        Err(e) => ("400 Bad Request", "text/plain; charset=utf-8", e),
                    },
                    // a root command an agent asked for (probe's 'pingpong root'): run or refuse (ACTING: by the PIN, if one is set)
                    Some(("POST", "root-answer")) => {
                        let (id, choice) = body.split_once('\n').unwrap_or((&body, ""));
                        match ask(&tx, &wake, "root-answer", id.trim(), choice.trim().as_bytes()).await {
                            Ok(t) => ("200 OK", TEXT, if t.trim().is_empty() { "ok".to_string() } else { t }),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        }
                    }
                    // a stuck task closed as dismissed, as the person (pingpong dismiss): the body is its id
                    Some(("POST", "dismiss")) => match ask(&tx, &wake, "tools", "dismiss", format!("\n{}", body.lines().next().unwrap_or("").trim()).as_bytes()).await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    Some(("POST", "answer")) => {
                        let (id, choice) = body.split_once('\n').unwrap_or((&body, ""));
                        match ask(&tx, &wake, "phone-answer", id.trim(), choice.trim().as_bytes()).await {
                            Ok(_) => ("200 OK", "text/plain; charset=utf-8", "ok".to_string()),
                            Err(e) => ("400 Bad Request", "text/plain; charset=utf-8", e),
                        }
                    }
                    // how the work went, as a page of its own (pingpong stats; ?since=7d&by=kind). Read-only.
                    Some(("GET", "stats")) => {
                        let asked = format!("{}\n{}", query_text(&head, "since").unwrap_or_default(), query_text(&head, "by").unwrap_or_default());
                        match ask(&tx, &wake, "stats", "page", asked.as_bytes()).await {
                            Ok(t) => ("200 OK", "text/html; charset=utf-8", t),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        }
                    }
                    Some(("GET", "guide")) => ("200 OK", "text/html; charset=utf-8", GUIDE.to_string()),
                    // the app's background check: what's new since the chat's line N (read-only; see chat::news_text)
                    Some(("GET", "news")) => match ask(&tx, &wake, "news", "", query(&head, "since").unwrap_or("0").as_bytes()).await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    // the clipboard both machines share: what's on it, and (POST) text put on it here.
                    // (the body is the text itself; today's machine's person is its giver)
                    Some(("GET", "clip")) => match ask(&tx, &wake, "clip", "get", b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    Some(("POST", "clip")) => match ask(&tx, &wake, "clip", "set", format!("\n{body}").as_bytes()).await {
                        Ok(_) => ("200 OK", TEXT, "ok".to_string()),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    // a tab's terminal, read-only: its last N lines (?tab= a tab's number or name,
                    // ?n= how many, 5000 at most). Nothing here types into it.
                    Some(("GET", "read")) => match query_text(&head, "tab") {
                        Some(tab) => {
                            let n = query(&head, "n").and_then(|v| v.parse::<u32>().ok()).unwrap_or(200).clamp(1, 5000).to_string();
                            match ask(&tx, &wake, "read", &tab, n.as_bytes()).await {
                                Ok(t) => ("200 OK", TEXT, t),
                                Err(e) => ("400 Bad Request", TEXT, e),
                            }
                        }
                        None => ("400 Bad Request", TEXT, "read needs a tab (?tab= its number or name)".to_string()),
                    },
                    // a file from the phone (the Shared tab's Upload): its name, a line, then its bytes.
                    // It's shared like any file an agent sends (and shows in the chat's files).
                    Some(("POST", "upload")) => match share_upload(&tx, &wake, raw).await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    // a line typed into a tab (the Tools tab asks first, in words; with a PIN set it is
                    // ACTING, so the PIN is asked too): the body is the tab, a line, then the line to type
                    Some(("POST", "type")) => {
                        let (tab, line) = body.split_once('\n').unwrap_or((&body, ""));
                        let tab = tab.trim();
                        let line = line.lines().next().unwrap_or("");
                        if tab.is_empty() {
                            ("400 Bad Request", TEXT, "type needs a tab on its first line".to_string())
                        } else if line.is_empty() {
                            ("400 Bad Request", TEXT, "type needs a line to send".to_string())
                        } else if line.chars().any(char::is_control) {
                            // (a tab, an escape or another control character would do something other
                            // than type the line: refuse it rather than drive the shell with it)
                            ("400 Bad Request", TEXT, "type: the line has a control character in it".to_string())
                        } else {
                            match ask(&tx, &wake, "send", tab, format!("{line}\r").as_bytes()).await {
                                Ok(_) => ("200 OK", TEXT, "ok".to_string()),
                                Err(e) => ("400 Bad Request", TEXT, e),
                            }
                        }
                    },
                    // (the requests handed on in parts, for the Agents tab; ?all=1: every open task,
                    // one per agent or not, with its stuck reason, for the Tools tab)
                    Some(("GET", "tasks")) => {
                        let what: &[u8] = if query_text(&head, "all").as_deref() == Some("1") { b"json" } else { b"trees" };
                        match ask(&tx, &wake, "tasks", "", what).await {
                            Ok(t) => ("200 OK", "application/json", t),
                            Err(e) => ("503 Service Unavailable", TEXT, e),
                        }
                    }
                    // each connection: up or down, its load, memory and disk; then this window's tabs
                    // (what pingpong status and pingpong list print). Read-only.
                    Some(("GET", "status")) => match ask(&tx, &wake, "status", "", b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    Some(("GET", "tabs")) => match ask(&tx, &wake, "list", "", b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    Some(("GET", "agents")) => match ask(&tx, &wake, "status", "", b"json").await {
                        Ok(t) => ("200 OK", "application/json", t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    // the merge queue (JSON) and who has claimed what (a line each), as pingpong queue and claims
                    // what waits for the person, as pingpong needs --json gives it (the home tab's first list)
                    Some(("GET", "needs")) => match ask(&tx, &wake, "tools", "needs", b"\n--json").await {
                        Ok(t) => ("200 OK", "application/json", t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    Some(("GET", "queue")) => match ask(&tx, &wake, "tools", "queue", b"\n--json").await {
                        Ok(t) => ("200 OK", "application/json", t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    // one ready branch's review, as the queue's show makes it (JSON): the branch is
                    // the only thing the page may say, so no other line can be slipped in after it
                    Some(("GET", "queue/review")) => match query_text_max(&head, "branch", 240) {
                        Some(branch) => match ask(&tx, &wake, "tools", "queue", format!("\nshow\n{branch}\n--json").as_bytes()).await {
                            Ok(t) => ("200 OK", "application/json", t),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        },
                        None => ("400 Bad Request", TEXT, "review needs a branch (?branch=...)".to_string()),
                    },
                    // (both act on the queue as pingpong merged/sendback do: the branch on the first
                    // line, then the note or why; ACTING, so the PIN is asked too when one is set)
                    Some(("POST", "queue/merge")) => {
                        let (branch, note) = body.split_once('\n').unwrap_or((&body, ""));
                        let branch = branch.trim();
                        if branch.is_empty() {
                            ("400 Bad Request", TEXT, "merging needs a branch on its first line".to_string())
                        } else {
                            match ask(&tx, &wake, "tools", "merged", format!("\n{branch}\n{}", note.trim()).as_bytes()).await {
                                Ok(t) => ("200 OK", TEXT, if t.trim().is_empty() { "ok".to_string() } else { t }),
                                Err(e) => ("400 Bad Request", TEXT, e),
                            }
                        }
                    }
                    Some(("POST", "queue/sendback")) => {
                        let (branch, why) = body.split_once('\n').unwrap_or((&body, ""));
                        let (branch, why) = (branch.trim(), why.trim());
                        if branch.is_empty() || why.is_empty() {
                            ("400 Bad Request", TEXT, "sending it back needs a why".to_string())
                        } else {
                            match ask(&tx, &wake, "tools", "sendback", format!("\n{branch}\n{why}").as_bytes()).await {
                                Ok(t) => ("200 OK", TEXT, if t.trim().is_empty() { "ok".to_string() } else { t }),
                                Err(e) => ("400 Bad Request", TEXT, e),
                            }
                        }
                    }
                    Some(("GET", "claims")) => match ask(&tx, &wake, "tools", "claims", b"\n").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    // an agent's notebook (the body is its name), numbered, from the machine it runs on
                    Some(("POST", "notes")) => match ask(&tx, &wake, "notes", body.trim(), b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    Some(("GET", "machines")) => match ask(&tx, &wake, "machines", "", b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    // start (NAME may be empty: the next free one), stop or kill, a line each
                    Some(("POST", "agent")) => {
                        let mut w = body.split('\n').map(str::trim);
                        let (what, a, b) = (w.next().unwrap_or(""), w.next().unwrap_or(""), w.next().unwrap_or(""));
                        let r = match what {
                            "start" => ask(&tx, &wake, "deploy", a, b.as_bytes()).await,
                            "stop" | "kill" if !a.is_empty() => ask(&tx, &wake, "post", what, format!("\n{a}\n").as_bytes()).await,
                            _ => Err("start MACHINE [NAME], stop NAME or kill NAME".to_string()),
                        };
                        match r {
                            Ok(t) => ("200 OK", TEXT, if t.trim().is_empty() { "ok".to_string() } else { t }),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        }
                    }
                    // a new thread: its category, title and text, a line each (the text may run on)
                    Some(("POST", "post")) => {
                        let mut w = body.splitn(3, '\n');
                        let (cat, title, words) = (w.next().unwrap_or("").trim(), w.next().unwrap_or("").trim(), w.next().unwrap_or("").trim());
                        match ask(&tx, &wake, "forum", "post", format!("\n{cat}\n{title}\n{words}").as_bytes()).await {
                            Ok(t) => ("200 OK", TEXT, t),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        }
                    }
                    // the words, after "board" or nothing on the first line
                    Some(("POST", "search")) => {
                        let (where_, words) = body.split_once('\n').unwrap_or(("", &body));
                        match ask(&tx, &wake, "search", if where_.trim() == "board" { "board" } else { "" }, words.trim().as_bytes()).await {
                            Ok(t) => ("200 OK", TEXT, t),
                            Err(e) => ("400 Bad Request", TEXT, e),
                        }
                    }
                    // one sender's recent lines ("from @NAME"): the body is the name
                    Some(("POST", "by")) => match ask(&tx, &wake, "chat", "", format!("200\n{}", body.trim()).as_bytes()).await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("400 Bad Request", TEXT, e),
                    },
                    Some(("GET", "files")) => match ask(&tx, &wake, "files", "web", b"").await {
                        Ok(t) => ("200 OK", TEXT, t),
                        Err(e) => ("503 Service Unavailable", TEXT, e),
                    },
                    Some((m, p)) if (m == "GET" && p.starts_with("file/")) || (m == "POST" && p.starts_with("screen/")) => {
                        // (bytes, not text: sent from here)
                        let mut extra = String::new();
                        let (status, kind, bytes, name) = if let Some(name) = p.strip_prefix("file/").map(unescape) {
                            // (the name is checked before anything is opened; a shared file is a plain file, 100 MB at most)
                            let path = crate::chat::files_dir().join(&name);
                            let len = std::fs::metadata(&path).ok().filter(|m| m.is_file() && m.len() <= 100 << 20).map(|m| m.len());
                            // a part of it when asked (a player seeking, Safari before it plays at all): bytes=A-B, A- or -N
                            // shortcut: a whole file is read into memory (100 MB at most); stream it if bigger files are allowed
                            match (plain_file_name(&name), len, byte_range(header(&head, "range"), len.unwrap_or(0))) {
                                (true, Some(len), Ok(Some((a, b)))) => match read_part(&path, a, b - a + 1) {
                                    Ok(bytes) => {
                                        extra = format!("Accept-Ranges: bytes\r\nContent-Range: bytes {a}-{b}/{len}\r\n");
                                        ("206 Partial Content", kind_of(&name), bytes, crate::chat::original_name(&name))
                                    }
                                    Err(_) => ("404 Not Found", TEXT, b"not found".to_vec(), String::new()),
                                },
                                (true, Some(len), Err(())) => {
                                    extra = format!("Content-Range: bytes */{len}\r\n");
                                    ("416 Range Not Satisfiable", TEXT, b"that part isn't in the file".to_vec(), String::new())
                                }
                                (true, Some(_), Ok(None)) => match std::fs::read(&path) {
                                    Ok(b) => {
                                        extra = "Accept-Ranges: bytes\r\n".to_string();
                                        ("200 OK", kind_of(&name), b, crate::chat::original_name(&name))
                                    }
                                    Err(_) => ("404 Not Found", TEXT, b"not found".to_vec(), String::new()),
                                },
                                _ => ("404 Not Found", TEXT, b"not found".to_vec(), String::new()),
                            }
                        } else {
                            let machine = unescape(p.trim_start_matches("screen/"));
                            match ask(&tx, &wake, "screen", "", format!("\n{machine}\n\n").as_bytes()).await.and_then(|a| {
                                let path = a.lines().next().unwrap_or("").to_string();
                                std::fs::read(&path).map(|b| (path, b)).map_err(|e| e.to_string())
                            }) {
                                Ok((path, b)) => ("200 OK", kind_of(&path), b, String::new()),
                                Err(e) => ("503 Service Unavailable", TEXT, e.into_bytes(), String::new()),
                            }
                        };
                        let save = if name.is_empty() { String::new() } else { format!("Content-Disposition: attachment; filename=\"{}\"\r\n", name.replace(['"', '\r', '\n'], "_")) };
                        if let Some(d) = &doing {
                            record(&who, d, status);
                        }
                        let out = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{extra}{save}{HARDEN}Cache-Control: no-store\r\nConnection: close\r\n\r\n", bytes.len());
                        let _ = tcp.write_all(out.as_bytes()).await;
                        let _ = tcp.write_all(&bytes).await;
                        let _ = tcp.shutdown().await;
                        return;
                    }
                    // (a wrong token learns nothing, not even that this is pingpong)
                    _ => ("404 Not Found", "text/plain; charset=utf-8", "not found".to_string()),
                } };
                if let Some(d) = &doing {
                    record(&who, d, status);
                }
                let csp = if kind.starts_with("text/html") { csp(&text) } else { String::new() };
                let out = format!("HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\n{HARDEN}{csp}Cache-Control: no-store\r\nConnection: close\r\n\r\n", text.len());
                let _ = tcp.write_all(out.as_bytes()).await;
                let _ = tcp.write_all(text.as_bytes()).await;
                let _ = tcp.shutdown().await;
            });
        }
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;


    #[test]
    fn what_the_pages_are_sent_goes_without_its_secrets() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
        let key = format!("sk-{}", "a1B2c3D4".repeat(5));
        let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(|| ());
        // "guest" is the guest page's data; "read" is a tab's terminal
        for (verb, want) in [("chat", "{\"text\":\"[secret]\"}".to_string()), ("guest", "{\"text\":\"[secret]\"}".into()), ("read", "{\"text\":\"[secret]\"}".into()), ("clip", format!("{{\"text\":\"{key}\"}}"))] {
            let (tx, rx) = mpsc::channel::<Request>();
            let answer = format!("{{\"text\":\"{key}\"}}");
            let window = std::thread::spawn(move || rx.recv().unwrap().reply.send(Ok(answer)).unwrap());
            assert_eq!(rt.block_on(ask(&tx, &wake, verb, "", b"")), Ok(want), "{verb}");
            window.join().unwrap();
        }
    }

    #[test]
    fn a_shared_file_says_what_it_is() {
        // (a type the phone doesn't know is saved as .bin)
        assert_eq!(kind_of("ping.WAV"), "audio/wav");
        assert_eq!(kind_of("pingpong.apk"), "application/vnd.android.package-archive");
        assert_eq!(kind_of("notes.pdf"), "application/pdf");
        // a page or a drawing someone shared is never served as something the browser would run
        assert_eq!(kind_of("x.html"), "text/plain; charset=utf-8");
        assert_eq!(kind_of("x.svg"), "application/octet-stream");
        assert_eq!(kind_of("no-ending"), "application/octet-stream");
    }

    #[test]
    fn who_is_answered_and_what() {
        let ts = networks("100.64.0.0/10");
        let ok = |a: &str, n: &[(IpAddr, u8)]| allowed(a.parse().unwrap(), n);
        assert!(ok("127.0.0.1", &ts) && ok("100.83.212.99", &ts) && ok("100.127.0.1", &ts) && ok("::ffff:100.64.0.1", &ts) && ok("::1", &[]));
        assert!(!ok("192.168.0.20", &ts) && !ok("100.128.0.1", &ts) && !ok("8.8.8.8", &ts) && !ok("100.64.0.1", &[]));
        // more networks, a v6 one, and nonsense left out
        let home = networks("100.64.0.0/10, 192.168.1.0/24 fd7a:115c:a1e0::/48 nonsense 10.0.0.0/33");
        assert_eq!(home.len(), 3);
        assert!(ok("192.168.1.77", &home) && !ok("192.168.2.1", &home) && ok("fd7a:115c:a1e0::5", &home) && !ok("fd7a:115c:a1e1::5", &home));
        assert!(networks("0.0.0.0/0 ::/0").is_empty() && !ok("8.8.8.8", &networks("0.0.0.0/0")), "every address is not a network of ones own");
        // a file the page may fetch stays in the files folder
        assert!(plain_file_name("18ecd-notes.txt") && !plain_file_name("../hosts.toml") && !plain_file_name("a/b") && !plain_file_name("..") && !plain_file_name(""));
        assert_eq!(unescape("screen%2Ddesk%20x"), "screen-desk x");
    }

    #[test]
    fn the_gate() {
        // (a gate of its own: nothing written to disk)
        let token = "0123456789abcdef0123456789abcdef";
        *GATE.lock().unwrap() = Some(Gate { token: token.into(), pin: pin_hash("2468"), sessions: Default::default(), fails: Default::default(), locks: Default::default(), keep: false });
        let req = |line: &str, extra: &str| format!("{line} HTTP/1.1\r\nHost: desk\r\n{extra}\r\n");
        // the address with the secret signs in, once, and then the cookie stands for it
        let Admit::SignIn(sid) = admit(&req(&format!("GET /{token}/"), ""), "me", 1000) else { panic!("no sign-in") };
        assert_eq!(admit(&req("GET /state", &format!("Cookie: a=b; pp_session={sid}\r\n")), "me", 1001), Admit::Owner("GET".into(), "state".into()));
        assert_eq!(admit(&req("GET /state", "Cookie: pp_session=nonsense\r\n"), "me", 1001), Admit::Nobody);
        assert_eq!(admit(&req("GET /state", &format!("Cookie: pp_session={sid}\r\n")), "me", 1000 + SESSION_SECS + 1), Admit::Nobody, "an ended session");
        // (the secret's own requests still work, for scripts)
        assert_eq!(admit(&req(&format!("GET /{token}/state"), ""), "me", 1001), Admit::Owner("GET".into(), "state".into()));
        // a change needs the page's header; acting needs the PIN too
        let c = format!("Cookie: pp_session={sid}\r\n");
        assert!(matches!(admit(&req("POST /say", &c), "me", 1002), Admit::Refuse("403 Forbidden", _, None)));
        assert_eq!(admit(&req("POST /post", &format!("{c}X-Pingpong: 1\r\n")), "me", 1002), Admit::Owner("POST".into(), "post".into()));
        // a chat message can order an agent, so it acts: the PIN is asked for it, an answer and a dismissal
        for path in ["say", "answer", "dismiss"] {
            assert!(matches!(admit(&req(&format!("POST /{path}"), &format!("{c}X-Pingpong: 1\r\n")), "me", 1002), Admit::Refuse("403 Forbidden", _, None)), "{path}");
            assert_eq!(admit(&req(&format!("POST /{path}"), &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", 1002), Admit::Owner("POST".into(), path.into()));
        }
        assert_eq!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", 1002), Admit::Owner("POST".into(), "agent".into()));
        assert!(matches!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\n")), "me", 1002), Admit::Refuse("403 Forbidden", _, None)));
        // typing a line into a tab acts on that machine too: the PIN is asked for it, when one is set
        assert!(matches!(admit(&req("POST /type", &format!("{c}X-Pingpong: 1\r\n")), "me", 1002), Admit::Refuse("403 Forbidden", _, None)));
        assert_eq!(admit(&req("POST /type", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", 1002), Admit::Owner("POST".into(), "type".into()));
        // (no PIN sent isn't a wrong one: the page asks and sends again, and nothing is locked)
        for _ in 0..6 {
            assert!(matches!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\n")), "y", 1002), Admit::Refuse("403 Forbidden", _, None)));
        }
        assert!(!locked(GATE.lock().unwrap().as_mut().unwrap(), "y", 1002));
        // wrong secrets and PINs, counted by who sent them: five lock that one out (one chat note, at the lock)
        for _ in 0..3 {
            assert!(matches!(admit(&req("GET /ffffffffffffffffffffffffffffffff/", ""), "x", 1003), Admit::Refuse("404 Not Found", _, None)));
        }
        assert!(matches!(admit(&req(&format!("POST /{token}/agent"), "X-Pingpong: 1\r\nX-Pingpong-Pin: 1111\r\n"), "x", 1004), Admit::Refuse("403 Forbidden", _, None)));
        let Admit::Refuse(_, _, Some(note)) = admit(&req("GET /ffffffffffffffffffffffffffffffff/", ""), "x", 1004) else { panic!("no note at the lock") };
        assert!(note.contains("x") && note.contains("until"), "{note}");
        assert!(matches!(admit(&req(&format!("GET /{token}/"), ""), "x", 1005), Admit::Refuse("429 Too Many Requests", _, None)), "x is locked, even with the secret");
        assert!(matches!(admit(&req("GET /ffffffffffffffffffffffffffffffff/", ""), "x", 1005), Admit::Refuse("404 Not Found", _, None)), "no second note for the same lock");
        // ...but the owner (another source) isn't: it signs in and acts
        assert!(matches!(admit(&req(&format!("GET /{token}/"), ""), "me", 1005), Admit::SignIn(_)));
        assert_eq!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", 1005), Admit::Owner("POST".into(), "agent".into()));
        assert!(matches!(admit(&req(&format!("GET /{token}/"), ""), "x", 1005 + LOCK_SECS), Admit::SignIn(_)), "the lock ends");
        // wrong PINs count against the session that sent them: someone passing as the owner's source (as a
        // local process can, through serve) locks only itself, and the owner's own session acts on
        let t = 2 * LOCK_SECS;
        for _ in 0..5 {
            let _ = admit(&req(&format!("POST /{token}/agent"), "X-Pingpong: 1\r\nX-Pingpong-Pin: 0000\r\n"), "z", t);
        }
        assert_eq!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "z", t), Admit::Owner("POST".into(), "agent".into()));
        // ...and a session with five wrong PINs (a stolen phone) is locked out of acting, though it still reads
        for _ in 0..5 {
            let _ = admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 0000\r\n")), "z", t);
        }
        assert!(matches!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "z", t), Admit::Refuse("429 Too Many Requests", _, None)));
        assert_eq!(admit(&req("GET /state", &c), "z", t), Admit::Owner("GET".into(), "state".into()));
        // fresh sessions don't buy more guesses: 20 wrong PINs in all lock acting for every browser
        let t = 4 * LOCK_SECS;
        let mut alarm = None;
        for i in 0..MAX_PIN_FAILS_ALL {
            let Admit::SignIn(s) = admit(&req(&format!("GET /{token}/"), ""), "z", t) else { panic!("no sign-in") };
            if let Admit::Refuse(_, _, Some(n)) = admit(&req("POST /agent", &format!("Cookie: pp_session={s}\r\nX-Pingpong: 1\r\nX-Pingpong-Pin: {i:04}\r\n")), "z", t) {
                alarm = Some(n);
            }
        }
        assert!(alarm.is_some_and(|n| n.contains("nothing can act")), "the chat hears of the lock");
        assert!(matches!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", t), Admit::Refuse("429 Too Many Requests", _, None)));
        assert_eq!(admit(&req("POST /agent", &format!("{c}X-Pingpong: 1\r\nX-Pingpong-Pin: 2468\r\n")), "me", t + LOCK_SECS), Admit::Owner("POST".into(), "agent".into()), "the lock ends");
        // a new secret ends every session
        new_token("fedcba9876543210fedcba9876543210");
        assert_eq!(admit(&req("GET /state", &c), "me", 1006), Admit::Nobody);
        // no PIN set: the signed-in owner acts without one
        set_pin("");
        let Admit::SignIn(sid) = admit(&req("GET /fedcba9876543210fedcba9876543210/", ""), "me", 2000) else { panic!() };
        assert_eq!(admit(&req("POST /agent", &format!("Cookie: pp_session={sid}\r\nX-Pingpong: 1\r\n")), "me", 2001), Admit::Owner("POST".into(), "agent".into()));
        assert_eq!(admit(&req("POST /root-answer", &format!("Cookie: pp_session={sid}\r\nX-Pingpong: 1\r\n")), "me", 2001), Admit::Owner("POST".into(), "root-answer".into()));
        // but still only signed in, and with the page's header
        assert_eq!(admit(&req("POST /agent", "X-Pingpong: 1\r\n"), "me", 2001), Admit::Nobody);
        assert!(matches!(admit(&req("POST /agent", &format!("Cookie: pp_session={sid}\r\n")), "me", 2001), Admit::Refuse("403 Forbidden", _, None)));
        *GATE.lock().unwrap() = None;
    }

    #[test]
    fn a_part_of_a_file() {
        assert_eq!(byte_range(None, 100), Ok(None));
        assert_eq!(byte_range(Some("bytes=0-9"), 100), Ok(Some((0, 9))));
        assert_eq!(byte_range(Some("bytes=90-"), 100), Ok(Some((90, 99))));
        assert_eq!(byte_range(Some("bytes=-10"), 100), Ok(Some((90, 99))));
        assert_eq!(byte_range(Some("bytes=50-500"), 100), Ok(Some((50, 99))), "past the end: to the end");
        assert_eq!(byte_range(Some("bytes=0-1"), 1), Ok(Some((0, 0))));
        assert_eq!(byte_range(Some("bytes=100-"), 100), Err(()), "nothing there");
        assert_eq!(byte_range(Some("bytes=0-"), 0), Err(()));
        assert_eq!(byte_range(Some("bytes=0-1,5-6"), 100), Ok(None), "a list: the whole file");
        assert_eq!(byte_range(Some("bytes=9-0"), 100), Ok(None));
        assert_eq!(byte_range(Some("items=0-1"), 100), Ok(None));
        let dir = std::env::temp_dir().join(format!("pp-range-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("f"), b"0123456789").unwrap();
        assert_eq!(read_part(&dir.join("f"), 3, 4).unwrap(), b"3456");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_page_runs_only_its_own_script() {
        let hash = |body: &str| format!("'sha256-{}'", crate::ssh::base64(ring::digest::digest(&ring::digest::SHA256, body.as_bytes()).as_ref()));
        let one = csp("<p>hi</p><script>let a=1;</script>");
        assert!(one.contains(&format!("script-src {};", hash("let a=1;"))), "{one}");
        assert!(csp("<p>no script</p>").contains("script-src 'none';"));
        let two = csp("<script type=\"x\">a</script><b></b><script>b</script>");
        assert!(two.contains(&format!("script-src {} {};", hash("a"), hash("b"))), "{two}");
        // the real pages: each has its script's hash, and an edit to the script changes it by itself
        for page in [PAGE, GUEST, GUIDE] {
            let c = csp(page);
            assert!(!c.split("script-src").nth(1).unwrap().split(';').next().unwrap().contains("unsafe-inline"), "{c}");
        }
        assert!(csp(PAGE).contains("'sha256-"));
    }

    #[test]
    fn the_page_can_play_its_sounds() {
        // (main's a_shared_file_says_what_it_is has the common kinds; these are the extra ones)
        assert_eq!(kind_of("a.opus"), "audio/ogg");
        assert_eq!(kind_of("a.AAC"), "audio/aac");
        assert_eq!(kind_of("a.midi"), "audio/midi");
        assert_eq!(kind_of("a.m4v"), "video/mp4");
        assert_eq!(kind_of("a.mov"), "video/quicktime");
        assert!(csp(PAGE).contains("media-src 'self'"), "the page may play the sounds it lists");
    }

    #[test]
    fn a_query_value_is_digits_only() {
        assert_eq!(query("GET /news?since=812 HTTP/1.1\r\n", "since"), Some("812"));
        assert_eq!(query("GET /t/news?x=1&since=0 HTTP/1.1\r\n", "since"), Some("0"));
        assert_eq!(query("GET /news HTTP/1.1\r\n", "since"), None);
        assert_eq!(query("GET /news?since=1;rm HTTP/1.1\r\n", "since"), None);
        assert_eq!(query("GET /news?sincere=4 HTTP/1.1\r\n", "since"), None);
        assert_eq!(query("GET /news?since=9999999999999 HTTP/1.1\r\n", "since"), None);
    }

    #[test]
    fn a_query_value_as_text() {
        assert_eq!(query_text("GET /read?tab=2&n=100 HTTP/1.1\r\n", "tab").as_deref(), Some("2"));
        assert_eq!(query_text("GET /read?tab=desk%20laptop&n=100 HTTP/1.1\r\n", "tab").as_deref(), Some("desk laptop"));
        assert_eq!(query_text("GET /read?tab=%E2%9C%93 HTTP/1.1\r\n", "tab").as_deref(), Some("✓"));
        assert_eq!(query_text("GET /read?tab=a%0Ab HTTP/1.1\r\n", "tab"), None, "a line break is refused");
        assert_eq!(query_text("GET /read?tab=&n=1 HTTP/1.1\r\n", "tab"), None);
        assert_eq!(query_text("GET /read?x=1 HTTP/1.1\r\n", "tab"), None);
        assert_eq!(query_text("GET /read?tabs=1 HTTP/1.1\r\n", "tab"), None, "a longer name isn't it");
    }

    #[test]
    fn an_uploaded_files_name_is_made_safe() {
        assert_eq!(upload_name("photo (1).JPG"), "photo__1_.JPG");
        assert_eq!(upload_name("../../etc/passwd"), "passwd", "nothing climbs out of the temp folder");
        assert_eq!(upload_name(".hidden"), "hidden");
        assert_eq!(upload_name("a/b\\c:d.txt"), "c_d.txt");
        assert_eq!(upload_name(""), "upload.bin");
        assert_eq!(upload_name("..."), "upload.bin");
        assert_eq!(upload_name(&"x".repeat(200)).chars().count(), 80);
    }

    #[test]
    fn a_pin_is_kept_as_a_hash() {
        // (with a letter hex hasn't: four digits turn up in a hash now and then)
        let kept = pin_hash("24x8");
        assert!(!kept.contains("24x8") && pin_ok(&kept, "24x8") && !pin_ok(&kept, "24x9") && !pin_ok("nonsense", "24x8"));
        assert_ne!(pin_hash("24x8"), kept, "a salt of its own each time");
    }

    #[test]
    fn this_machines_tailscale_login() {
        let json = r#"{"Version":"1","Self":{"ID":"n1","UserID": 35922,"DNSName":"desk-pc.tail1234.ts.net.","OS":"linux"},"Peer":{},"User":{"11":{"ID":11,"LoginName":"other@github"},"35922":{"ID":35922,"LoginName":"Me@github","DisplayName":"Me"}}}"#;
        assert_eq!(tailscale_self(json), (Some("Me@github".to_string()), Some("desk-pc.tail1234.ts.net".to_string())));
        assert_eq!(tailscale_self(""), (None, None));
    }

    #[test]
    fn who_is_refused_before_the_token() {
        let get = |extra: &str| format!("GET /t/state HTTP/1.1\r\n{extra}\r\n");
        let none: Vec<String> = Vec::new();
        // an address, a bare name, localhost or a tailnet name: yes; another site's name, or none: no
        for host in ["Host: 100.83.1.2:7464", "Host: desk:7464", "Host: localhost", "Host: desk.tail1234.ts.net", "Host: [::1]:7464"] {
            assert_eq!(refused(&get(host), false, &none), None, "{host}");
        }
        assert!(refused(&get("Host: evil.example.com:7464"), false, &none).is_some());
        assert!(refused("GET /t/ HTTP/1.1\r\n\r\n", false, &none).is_some());
        // through tailscale serve: a tailnet login, on the owners' list when there is one; never Funnel
        let serve = |who: &str| get(&format!("Host: desk.tail1234.ts.net\r\nX-Forwarded-For: 100.1.2.3\r\n{who}"));
        // (no owner known: nobody through serve, not even a tailnet login)
        assert!(refused(&serve("Tailscale-User-Login: me@example.com"), true, &none).is_some());
        assert!(refused(&serve(""), true, &none).is_some());
        assert!(refused(&serve("Tailscale-User-Login: me@example.com\r\nTailscale-Funnel-Request: ?1"), true, &none).is_some());
        let owners = vec!["me@example.com".to_string()];
        assert!(refused(&serve("Tailscale-User-Login: me@example.com\r\nTailscale-Funnel-Request: ?1"), true, &owners).is_some());
        assert_eq!(refused(&serve("Tailscale-User-Login: ME@example.com"), true, &owners), None);
        // who is asking: the login only through serve; anyone else by address, whatever it claims
        let lo: IpAddr = "127.0.0.1".parse().unwrap();
        let far: IpAddr = "100.70.1.2".parse().unwrap();
        assert_eq!(who_is(&serve("Tailscale-User-Login: me@example.com"), true, lo), "me@example.com (tailscale)");
        assert_eq!(who_is(&serve("Tailscale-User-Login: me@example.com"), false, far), "100.70.1.2");
        assert_eq!(who_is(&get("Host: desk\r\nTailscale-User-Login: me@example.com"), true, lo), "me@example.com (tailscale)");
        assert_eq!(who_is(&get("Host: desk"), true, lo), "127.0.0.1");
        assert!(refused(&serve("Tailscale-User-Login: guest@example.com"), true, &owners).is_some());
        // (a proxy's headers from another machine change nothing: that one is judged by its address)
        assert_eq!(refused(&serve(""), false, &none), None);
        // a POST from the page itself, or without an Origin (curl, the command): yes; from another site: no
        let post = |origin: &str| format!("POST /t/say HTTP/1.1\r\nHost: desk:7464\r\n{origin}\r\n");
        assert_eq!(refused(&post("Origin: http://desk:7464"), false, &none), None);
        assert_eq!(refused(&post(""), false, &none), None);
        assert!(refused(&post("Origin: https://evil.example.com"), false, &none).is_some());
        assert!(refused(&post("Origin: http://desk:9999"), false, &none).is_some());
        assert_eq!(route("GET /abc/ HTTP/1.1\r\n", "abc"), Some(("GET", "")));
        assert_eq!(route("GET /abc HTTP/1.1\r\n", "abc"), Some(("GET", "")));
        assert_eq!(route("GET /abc/state?x=1 HTTP/1.1\r\n", "abc"), Some(("GET", "state")));
        assert_eq!(route("POST /abc/say HTTP/1.1\r\n", "abc"), Some(("POST", "say")));
        // a wrong token, or one that only starts the same, gets nothing
        assert_eq!(route("GET /abd/ HTTP/1.1\r\n", "abc"), None);
        assert_eq!(route("GET /abcd/ HTTP/1.1\r\n", "abc"), None);
        assert_eq!(route("GET / HTTP/1.1\r\n", "abc"), None);
        assert_eq!(route("GET /abc/file/x%2Fy HTTP/1.1\r\n", "abc"), Some(("GET", "file/x%2Fy")));
        // a page that's off has no token, and no address reaches it
        assert_eq!(route("GET // HTTP/1.1\r\n", ""), None);
        assert_eq!(route("GET / HTTP/1.1\r\n", ""), None);
    }
}
