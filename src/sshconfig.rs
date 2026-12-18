// SPDX-License-Identifier: GPL-2.0-or-later
//! Reads the hosts already set up for OpenSSH (~/.ssh/config), so they can be offered as connections.
//!
//! What's understood: `Host` blocks with HostName, User, Port, IdentityFile, ProxyJump and the three
//! forwards, `Include`, and patterns (`Host *`, `Host *.example.com`) whose options apply to the
//! hosts they match. As in ssh, the first value found for an option wins. `Match` blocks are skipped.
use crate::config::{Forward, ForwardKind, Host};
use std::path::{Path, PathBuf};

/// One `Host` block: its patterns and its options, lowercased keys, in order.
struct Block {
    patterns: Vec<String>,
    options: Vec<(String, String)>,
}

/// A line as a keyword and its value: `Key value`, `Key=value` or `Key = "value"`. None for
/// blanks and comments.
fn split_line(line: &str) -> Option<(String, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line.find(|c: char| c.is_whitespace() || c == '=').unwrap_or(line.len());
    let key = line[..end].to_lowercase();
    let value = line[end..].trim_start_matches(|c: char| c.is_whitespace() || c == '=').trim();
    Some((key, value.to_string()))
}

/// A value's words, with "quoted words" kept whole.
fn words(value: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in value.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// A pattern with * (anything) and ? (one character) against a name.
fn glob(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Does a block's pattern list take this host? One pattern must match and no `!pattern` may.
fn block_matches(patterns: &[String], alias: &str) -> bool {
    let mut hit = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(neg) if glob(neg, alias) => return false,
            Some(_) => {}
            None => hit |= glob(p, alias),
        }
    }
    hit
}

fn is_pattern(p: &str) -> bool {
    p.contains(['*', '?']) || p.starts_with('!')
}

/// "8080 localhost:80", "127.0.0.1:8080 db:5432" or "[::1]:8080 db:5432": the listening port and
/// where it leads. The address to listen on is dropped: pingpong's tunnels listen on this machine only.
fn forward(kind: ForwardKind, value: &str) -> Option<Forward> {
    let w = words(value);
    let listen_port = w.first()?.rsplit(':').next()?.parse().ok()?;
    if kind == ForwardKind::Dynamic {
        return Some(Forward { kind, listen_port, ..Default::default() });
    }
    let target = w.get(1)?;
    let (host, port) = target.rsplit_once(':')?;
    let host = host.trim_start_matches('[').trim_end_matches(']');
    Some(Forward { kind, listen_port, target_host: host.to_string(), target_port: port.parse().ok()? })
}

/// The first hop of a ProxyJump ("gate", "me@gate:2200", "a,b"), as a host name.
fn jump_name(value: &str) -> String {
    let first = value.split(',').next().unwrap_or("").trim();
    let first = first.rsplit('@').next().unwrap_or(first);
    if first.starts_with('[') {
        return first.trim_start_matches('[').split(']').next().unwrap_or("").to_string();
    }
    first.split(':').next().unwrap_or(first).to_string()
}

/// The hosts a config describes: one for each name in a `Host` line that isn't a pattern.
/// `default_user` is used where the config names none (ssh uses your own user name).
pub fn hosts_from(text: &str, default_user: &str) -> Vec<Host> {
    // options before the first Host line apply to every host
    let mut blocks = vec![Block { patterns: vec!["*".into()], options: Vec::new() }];
    let mut skipping = false; // inside a Match block
    for line in text.lines() {
        let Some((key, value)) = split_line(line) else { continue };
        match key.as_str() {
            "host" => {
                skipping = false;
                blocks.push(Block { patterns: words(&value), options: Vec::new() });
            }
            "match" => skipping = true,
            _ if skipping => {}
            _ => blocks.last_mut().unwrap().options.push((key, value)),
        }
    }
    let mut aliases: Vec<&String> = Vec::new();
    for b in &blocks {
        for p in &b.patterns {
            if !is_pattern(p) && !aliases.contains(&p) {
                aliases.push(p);
            }
        }
    }
    let mut hosts = Vec::new();
    for alias in &aliases {
        let mut h = Host { name: alias.to_string(), address: String::new(), port: 0, user: String::new(), ..Default::default() };
        let mut jump: Option<String> = None;
        for b in blocks.iter().filter(|b| block_matches(&b.patterns, alias)) {
            for (key, value) in &b.options {
                let one = words(value).into_iter().next().unwrap_or_default();
                match key.as_str() {
                    "hostname" if h.address.is_empty() => h.address = one.replace("%h", alias).replace("%%", "%"),
                    "user" if h.user.is_empty() => h.user = one,
                    "port" if h.port == 0 => h.port = one.parse().unwrap_or(0),
                    "identityfile" if h.key_file.is_empty() => h.key_file = one.replace("%d", "~").replace("%%", "%"),
                    "proxyjump" if jump.is_none() => jump = Some(one),
                    "localforward" => h.forwards.extend(forward(ForwardKind::Local, value)),
                    "remoteforward" => h.forwards.extend(forward(ForwardKind::Remote, value)),
                    "dynamicforward" => h.forwards.extend(forward(ForwardKind::Dynamic, value)),
                    _ => {}
                }
            }
        }
        if h.address.is_empty() {
            h.address = alias.to_string();
        }
        if h.user.is_empty() {
            h.user = default_user.to_string();
        }
        if h.port == 0 {
            h.port = 22;
        }
        h.forwards.dedup();
        // a jump is kept when it names another host here ("none" turns one off)
        if let Some(j) = jump.map(|j| jump_name(&j)) {
            if j != **alias && aliases.iter().any(|a| **a == j) {
                h.jump = j;
            }
        }
        hosts.push(h);
    }
    hosts
}

/// A config file's text with the files it includes put in their place.
fn read_with_includes(path: &Path, base: &Path, depth: usize) -> String {
    let Ok(text) = std::fs::read_to_string(path) else { return String::new() };
    let mut out = String::new();
    for line in text.lines() {
        match split_line(line) {
            Some((key, value)) if key == "include" && depth < 6 => {
                for pat in words(&value) {
                    for file in include_files(&pat, base) {
                        out.push_str(&read_with_includes(&file, base, depth + 1));
                        out.push('\n');
                    }
                }
            }
            _ => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }
    out
}

/// The files an Include names: relative to ~/.ssh, with ~ and with * and ? in the file name.
fn include_files(pattern: &str, base: &Path) -> Vec<PathBuf> {
    let path = match pattern.strip_prefix("~/") {
        Some(rest) => dirs::home_dir().unwrap_or_default().join(rest),
        None if Path::new(pattern).is_absolute() => PathBuf::from(pattern),
        None => base.join(pattern),
    };
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    if !name.contains(['*', '?']) {
        return vec![path];
    }
    let Some(dir) = path.parent() else { return Vec::new() };
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().filter(|e| glob(&name, &e.file_name().to_string_lossy())).map(|e| e.path()).filter(|p| p.is_file()).collect())
        .unwrap_or_default();
    files.sort();
    files
}

/// The hosts in the user's own ~/.ssh/config. Empty when there's no such file.
pub fn load() -> Vec<Host> {
    let Some(home) = dirs::home_dir() else { return Vec::new() };
    let base = home.join(".ssh");
    let text = read_with_includes(&base.join("config"), &base, 0);
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    hosts_from(&text, &user)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
# defaults before any Host line
ServerAliveInterval 30

Host gate
    HostName gate.example.com
    User alice
    Port 2200
    IdentityFile ~/.ssh/gate_key

Host web db
    HostName %h.internal
    ProxyJump gate

Host db
    LocalForward 5433 localhost:5432
    LocalForward 127.0.0.1:8080 "intranet":80
    DynamicForward 1080
    RemoteForward 9000 localhost:3000

Host=pi
  hostname=192.168.1.42
  user = pi
  ProxyJump bob@elsewhere.example.com:22

Host *.lab !secret.lab
    User labuser

Host one.lab secret.lab
    Port 2022

Match host something
    User nobody

Host *
    User fallback
    IdentityFile %d/.ssh/id_ed25519
"#;

    fn find<'a>(hosts: &'a [Host], name: &str) -> &'a Host {
        hosts.iter().find(|h| h.name == name).unwrap_or_else(|| panic!("no host {name}"))
    }

    #[test]
    fn hosts_come_out_as_ssh_would_use_them() {
        let hosts = hosts_from(SAMPLE, "me");
        let names: Vec<&str> = hosts.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(names, ["gate", "web", "db", "pi", "one.lab", "secret.lab"], "patterns aren't hosts");

        let gate = find(&hosts, "gate");
        assert_eq!((gate.address.as_str(), gate.user.as_str(), gate.port, gate.key_file.as_str()), ("gate.example.com", "alice", 2200, "~/.ssh/gate_key"));

        let web = find(&hosts, "web");
        assert_eq!(web.address, "web.internal", "%h is the name on the Host line");
        assert_eq!(web.jump, "gate");
        assert_eq!(web.user, "fallback", "Host * fills in what the host's own block leaves out");
        assert_eq!(web.key_file, "~/.ssh/id_ed25519");

        let db = find(&hosts, "db");
        assert_eq!(db.address, "db.internal", "a host named in two blocks gets both");
        assert_eq!(
            db.forwards,
            vec![
                Forward { kind: ForwardKind::Local, listen_port: 5433, target_host: "localhost".into(), target_port: 5432 },
                Forward { kind: ForwardKind::Local, listen_port: 8080, target_host: "intranet".into(), target_port: 80 },
                Forward { kind: ForwardKind::Dynamic, listen_port: 1080, ..Default::default() },
                Forward { kind: ForwardKind::Remote, listen_port: 9000, target_host: "localhost".into(), target_port: 3000 },
            ]
        );

        let pi = find(&hosts, "pi");
        assert_eq!((pi.address.as_str(), pi.user.as_str(), pi.port), ("192.168.1.42", "pi", 22), "the = form reads the same");
        assert_eq!(pi.jump, "", "a jump through a host that isn't in the file is left out");

        assert_eq!(find(&hosts, "one.lab").user, "labuser");
        assert_eq!(find(&hosts, "one.lab").port, 2022);
        assert_eq!(find(&hosts, "secret.lab").user, "fallback", "!secret.lab keeps the pattern off it");
        assert!(hosts.iter().all(|h| h.user != "nobody"), "Match blocks are skipped");
    }

    #[test]
    fn a_bare_host_gets_sensible_defaults() {
        let hosts = hosts_from("Host box\n", "me");
        assert_eq!(hosts.len(), 1);
        assert_eq!((hosts[0].address.as_str(), hosts[0].user.as_str(), hosts[0].port), ("box", "me", 22));
        assert!(hosts_from("", "me").is_empty());
        assert!(hosts_from("Host *\n  User x\n", "me").is_empty());
    }

    #[test]
    fn patterns() {
        assert!(glob("*", "anything"));
        assert!(glob("*.example.com", "a.example.com"));
        assert!(!glob("*.example.com", "example.com"));
        assert!(glob("web-??", "web-01"));
        assert!(!glob("web-??", "web-1"));
        assert!(glob("a*b*c", "aXXbYYc"));
        assert!(!glob("a*b*c", "aXXbYY"));
    }

    #[test]
    fn included_files_are_read_in_place() {
        let dir = std::env::temp_dir().join(format!("pingpong-sshconfig-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("conf.d")).unwrap();
        std::fs::write(dir.join("config"), "Include conf.d/*.conf\nHost main\n  User m\n").unwrap();
        std::fs::write(dir.join("conf.d/a.conf"), "Host inc-a\n  HostName a.example.com\n").unwrap();
        std::fs::write(dir.join("conf.d/b.conf"), "Host inc-b\n").unwrap();
        std::fs::write(dir.join("conf.d/skipped.txt"), "Host not-this\n").unwrap();
        let text = read_with_includes(&dir.join("config"), &dir, 0);
        let names: Vec<String> = hosts_from(&text, "me").into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["inc-a", "inc-b", "main"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
