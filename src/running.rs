// SPDX-License-Identifier: GPL-2.0-or-later
//! Finds the ssh connections already running on this computer (an `ssh user@host` in a terminal),
//! so they can be offered as connections. It reads each ssh process's command line: where it
//! connects, as whom, and with which port, key, jump host and tunnels.
use crate::config::{Forward, ForwardKind, Host};

/// ssh's options that take a value (`-p 22`), as opposed to switches (`-v`).
const WITH_VALUE: &str = "BbcDEeFIiJLlmOoPpQRSWw";

/// "[bind:]port:host:hostport" (the -L and -R form): the listening port and where it leads.
fn cli_forward(kind: ForwardKind, spec: &str) -> Option<Forward> {
    let mut parts: Vec<&str> = Vec::new();
    let mut rest = spec;
    // an address in [brackets] may hold colons of its own
    while !rest.is_empty() {
        if let Some(inner) = rest.strip_prefix('[') {
            let end = inner.find(']')?;
            parts.push(&inner[..end]);
            rest = inner[end + 1..].strip_prefix(':').unwrap_or(&inner[end + 1..]);
        } else {
            let end = rest.find(':').unwrap_or(rest.len());
            parts.push(&rest[..end]);
            rest = rest.get(end + 1..).unwrap_or("");
        }
    }
    if kind == ForwardKind::Dynamic {
        return Some(Forward { kind, listen_port: parts.last()?.parse().ok()?, ..Default::default() });
    }
    let n = parts.len();
    if n < 3 {
        return None;
    }
    Some(Forward { kind, listen_port: parts[n - 3].parse().ok()?, target_host: parts[n - 2].to_string(), target_port: parts[n - 1].parse().ok()? })
}

/// The first hop of a -J value ("gate", "me@gate:2200", "a,b"), as a host name.
fn jump_host(value: &str) -> String {
    let first = value.split(',').next().unwrap_or("").trim();
    let first = first.rsplit('@').next().unwrap_or(first);
    first.split(':').next().unwrap_or(first).to_string()
}

/// What an ssh command line connects to. `args` are the arguments after the program's name.
/// None when it isn't a connection to offer: no destination, a helper that ssh starts for itself
/// (`-W`, a jump's inner hop), a control command, or git talking to a server.
pub fn parse(args: &[String], default_user: &str) -> Option<Host> {
    let mut h = Host { port: 0, ..Default::default() };
    let mut dest: Option<String> = None;
    let mut command: Option<&str> = None;
    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        i += 1;
        if dest.is_some() {
            command = Some(a); // what follows the destination is the command to run there
            break;
        }
        if a == "--" {
            continue;
        }
        let Some(flags) = a.strip_prefix('-').filter(|f| !f.is_empty()) else {
            dest = Some(a.clone());
            continue;
        };
        // a group like -vAp may end in an option that takes a value: "-p22", or "-p" then "22"
        for (k, c) in flags.char_indices() {
            if !WITH_VALUE.contains(c) {
                continue;
            }
            let attached = &flags[k + c.len_utf8()..];
            let value = if attached.is_empty() {
                let v = args.get(i)?.clone();
                i += 1;
                v
            } else {
                attached.to_string()
            };
            match c {
                'p' => h.port = value.parse().unwrap_or(0),
                'l' => h.user = value,
                'i' if h.key_file.is_empty() => h.key_file = value,
                'J' => h.jump = jump_host(&value),
                'L' => h.forwards.extend(cli_forward(ForwardKind::Local, &value)),
                'R' => h.forwards.extend(cli_forward(ForwardKind::Remote, &value)),
                'D' => h.forwards.extend(cli_forward(ForwardKind::Dynamic, &value)),
                'o' => {
                    let (key, val) = value.split_once('=').or_else(|| value.split_once(' ')).unwrap_or((&value, ""));
                    let val = val.trim().to_string();
                    match key.trim().to_lowercase().as_str() {
                        "port" => h.port = val.parse().unwrap_or(0),
                        "user" => h.user = val,
                        "hostname" => h.address = val,
                        "identityfile" if h.key_file.is_empty() => h.key_file = val,
                        "proxyjump" => h.jump = jump_host(&val),
                        _ => {}
                    }
                }
                'W' | 'O' | 'Q' => return None, // a helper or a control command, not a session
                _ => {}
            }
            break;
        }
    }
    let dest = dest?;
    if command.is_some_and(|c| c.starts_with("git-") || c.starts_with("git ")) {
        return None;
    }
    // [user@]host, or ssh://[user@]host[:port]
    let (user, host) = match dest.strip_prefix("ssh://") {
        Some(url) => {
            let url = url.split('/').next().unwrap_or(url);
            let (user, rest) = url.rsplit_once('@').map(|(u, r)| (u, r)).unwrap_or(("", url));
            let host = match rest.rsplit_once(':') {
                Some((hst, port)) if !rest.ends_with(']') => {
                    if h.port == 0 {
                        h.port = port.parse().unwrap_or(0);
                    }
                    hst
                }
                _ => rest,
            };
            (user.to_string(), host.trim_start_matches('[').trim_end_matches(']').to_string())
        }
        None => match dest.rsplit_once('@') {
            Some((u, hst)) => (u.to_string(), hst.to_string()),
            None => (String::new(), dest.clone()),
        },
    };
    if host.is_empty() {
        return None;
    }
    // the name typed stays as the name; -o HostName, if given, is the real address
    h.name = host.clone();
    if h.address.is_empty() {
        h.address = host;
    }
    if !user.is_empty() {
        h.user = user;
    }
    if h.user.is_empty() {
        h.user = default_user.to_string();
    }
    if h.port == 0 {
        h.port = 22;
    }
    Some(h)
}

/// What a PuTTY or plink command line connects to (`putty -ssh me@host -P 2200`). None for a
/// saved session opened by name (`-load`), which says nothing about where it goes, and for
/// anything that isn't SSH.
pub fn parse_putty(args: &[String], default_user: &str) -> Option<Host> {
    const WITH_VALUE: [&str; 12] = ["-P", "-l", "-i", "-pw", "-pwfile", "-load", "-m", "-L", "-R", "-D", "-proxycmd", "-hostkey"];
    let mut h = Host { port: 0, ..Default::default() };
    let mut dest: Option<String> = None;
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        i += 1;
        if matches!(a, "-telnet" | "-serial" | "-raw" | "-rlogin" | "-supdup") {
            return None;
        }
        if WITH_VALUE.contains(&a) {
            let v = args.get(i)?.clone();
            i += 1;
            match a {
                "-P" => h.port = v.parse().unwrap_or(0),
                "-l" => h.user = v,
                "-i" => h.key_file = v,
                "-L" => h.forwards.extend(cli_forward(ForwardKind::Local, &v)),
                "-R" => h.forwards.extend(cli_forward(ForwardKind::Remote, &v)),
                "-D" => h.forwards.extend(cli_forward(ForwardKind::Dynamic, &v)),
                _ => {}
            }
        } else if !a.starts_with('-') && dest.is_none() {
            dest = Some(a.to_string());
        } else if dest.is_some() && !a.starts_with('-') {
            break; // plink: a command to run there
        }
    }
    let dest = dest?;
    let (user, host) = match dest.rsplit_once('@') {
        Some((u, hst)) => (u.to_string(), hst.to_string()),
        None => (String::new(), dest),
    };
    if host.is_empty() {
        return None;
    }
    h.name = host.clone();
    h.address = host;
    if !user.is_empty() {
        h.user = user;
    }
    if h.user.is_empty() {
        h.user = default_user.to_string();
    }
    if h.port == 0 {
        h.port = 22;
    }
    // a PuTTY key (.ppk) is in a form of its own: leave the key to the agent and the usual files
    if h.key_file.to_lowercase().ends_with(".ppk") {
        h.key_file.clear();
    }
    Some(h)
}

/// A Windows command line cut into arguments (quotes keep spaces together).
#[cfg_attr(not(windows), allow(dead_code))]
fn split_command_line(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in line.chars() {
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

/// A program's name without its folder or ".exe", lowercased: "ssh", "putty", "plink".
fn program(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path).to_lowercase();
    name.strip_suffix(".exe").unwrap_or(&name).to_string()
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const PROGRAMS: [&str; 3] = ["ssh", "putty", "plink"];

/// The command lines of the SSH programs running now, as argument lists (the program first).
#[cfg(target_os = "linux")]
fn ssh_command_lines() -> Result<Vec<Vec<String>>, String> {
    let mut out = Vec::new();
    use std::os::unix::fs::MetadataExt;
    let dir = std::fs::read_dir("/proc").map_err(|e| format!("/proc can't be read: {e}"))?;
    // (only this user's own: another user's ssh must not land in this one's saved connections)
    let me = std::fs::metadata("/proc/self").map(|m| m.uid()).ok();
    for e in dir.flatten() {
        if !e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if me.is_none() || std::fs::metadata(e.path()).map(|m| m.uid()).ok() != me {
            continue;
        }
        let Ok(raw) = std::fs::read(e.path().join("cmdline")) else { continue };
        let mut args: Vec<String> = raw.split(|b| *b == 0).filter(|a| !a.is_empty()).map(|a| String::from_utf8_lossy(a).to_string()).collect();
        if args.is_empty() {
            continue;
        }
        // by the name it was started as, or failing that the name the system has for it
        let comm = std::fs::read_to_string(e.path().join("comm")).unwrap_or_default();
        if PROGRAMS.contains(&program(&args[0]).as_str()) {
            out.push(args);
        } else if comm.trim() == "ssh" {
            args[0] = "ssh".into();
            out.push(args);
        }
    }
    Ok(out)
}

#[cfg(windows)]
fn ssh_command_lines() -> Result<Vec<Vec<String>>, String> {
    use std::os::windows::process::CommandExt;
    // ask Windows for each program's command line, without a console window flashing up
    let script = "Get-CimInstance Win32_Process | Where-Object { $_.Name -eq 'ssh.exe' -or $_.Name -eq 'putty.exe' -or $_.Name -eq 'plink.exe' } | ForEach-Object { $_.CommandLine -replace '\\s+', ' ' }";
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", script])
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("PowerShell couldn't be started: {e}"))?;
    if !out.status.success() {
        let why = String::from_utf8_lossy(&out.stderr);
        return Err(format!("Windows wouldn't list the running programs: {}", why.lines().next().unwrap_or("no reason given")));
    }
    Ok(String::from_utf8_lossy(&out.stdout).lines().map(split_command_line).filter(|a| !a.is_empty()).collect())
}

#[cfg(not(any(target_os = "linux", windows)))]
fn ssh_command_lines() -> Result<Vec<Vec<String>>, String> {
    Err("Looking for running ssh sessions isn't supported on this system".into())
}

/// What a look for running sessions found.
#[derive(Clone, PartialEq, Default, Debug)]
pub struct Report {
    /// The connections open right now.
    pub hosts: Vec<Host>,
    /// How many ssh, PuTTY and plink programs are running (some aren't connections to offer).
    pub programs: usize,
    /// Why the look failed, if it did.
    pub error: Option<String>,
}

/// The connections ssh (or PuTTY) has open on this computer right now. A destination that's a
/// name from ~/.ssh/config (`known`) comes back as that host, with everything the config says.
pub fn connections(known: &[Host]) -> Report {
    let user = std::env::var("USER").or_else(|_| std::env::var("USERNAME")).unwrap_or_default();
    let lines = match ssh_command_lines() {
        Ok(l) => l,
        Err(e) => return Report { error: Some(e), ..Default::default() },
    };
    let mut out: Vec<Host> = Vec::new();
    for args in &lines {
        let parsed = if program(&args[0]) == "ssh" { parse(&args[1..], &user) } else { parse_putty(&args[1..], &user) };
        let Some(mut h) = parsed else { continue };
        if let Some(k) = known.iter().find(|k| k.name == h.name) {
            // the command line's own choices stay; the config fills in the rest
            let typed = h.clone();
            h = k.clone();
            if typed.port != 22 {
                h.port = typed.port;
            }
            if typed.user != user {
                h.user = typed.user;
            }
            if !typed.key_file.is_empty() {
                h.key_file = typed.key_file;
            }
            for f in typed.forwards {
                if !h.forwards.contains(&f) {
                    h.forwards.push(f);
                }
            }
        }
        if !out.iter().any(|o| same_place(o, &h)) {
            out.push(h);
        }
    }
    Report { hosts: out, programs: lines.len(), error: None }
}

/// Two entries for the same account on the same machine.
pub fn same_place(a: &Host, b: &Host) -> bool {
    a.address.eq_ignore_ascii_case(&b.address) && a.port == b.port && a.user == b.user
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(line: &str) -> Option<Host> {
        let args: Vec<String> = line.split_whitespace().map(String::from).collect();
        parse(&args, "me")
    }

    fn p_putty(line: &str) -> Option<Host> {
        parse_putty(&split_command_line(line), "me")
    }

    #[test]
    fn where_a_command_line_connects() {
        let h = p("alice@example.com").unwrap();
        assert_eq!((h.name.as_str(), h.address.as_str(), h.user.as_str(), h.port), ("example.com", "example.com", "alice", 22));

        let h = p("box").unwrap();
        assert_eq!((h.user.as_str(), h.port), ("me", 22), "no user given: your own, as ssh does");

        let h = p("-p 2200 -i ~/.ssh/k -l bob 10.0.0.5").unwrap();
        assert_eq!((h.address.as_str(), h.user.as_str(), h.port, h.key_file.as_str()), ("10.0.0.5", "bob", 2200, "~/.ssh/k"));

        let h = p("-vAp2200 -oUser=carol -o IdentityFile=/k host.example").unwrap();
        assert_eq!((h.user.as_str(), h.port, h.key_file.as_str()), ("carol", 2200, "/k"), "bundled switches and both -o forms");

        let h = p("-o HostName=10.1.1.1 nick").unwrap();
        assert_eq!((h.name.as_str(), h.address.as_str()), ("nick", "10.1.1.1"));

        let h = p("ssh://dave@server.example:2022").unwrap();
        assert_eq!((h.address.as_str(), h.user.as_str(), h.port), ("server.example", "dave", 2022));

        let h = p("-J me@gate:22,other -L 8080:localhost:80 -L 127.0.0.1:5433:db:5432 -R 9000:localhost:3000 -D 1080 -N inner").unwrap();
        assert_eq!(h.jump, "gate");
        assert_eq!(
            h.forwards,
            vec![
                Forward { kind: ForwardKind::Local, listen_port: 8080, target_host: "localhost".into(), target_port: 80 },
                Forward { kind: ForwardKind::Local, listen_port: 5433, target_host: "db".into(), target_port: 5432 },
                Forward { kind: ForwardKind::Remote, listen_port: 9000, target_host: "localhost".into(), target_port: 3000 },
                Forward { kind: ForwardKind::Dynamic, listen_port: 1080, ..Default::default() },
            ]
        );
        assert_eq!(p("-L [::1]:8080:[fe80::1]:80 h").unwrap().forwards[0], Forward { kind: ForwardKind::Local, listen_port: 8080, target_host: "fe80::1".into(), target_port: 80 });

        let h = p("-t alice@example.com tmux attach -t main").unwrap();
        assert_eq!(h.address, "example.com", "a command after the destination isn't part of it");
    }

    #[test]
    fn what_isnt_offered() {
        assert!(p("").is_none());
        assert!(p("-V").is_none());
        assert!(p("-W [inner]:22 gate").is_none(), "the helper a jump starts");
        assert!(p("-O check host").is_none(), "a control command");
        assert!(p("git@github.com git-upload-pack 'me/repo.git'").is_none(), "git fetching");
        assert!(p("-p").is_none(), "an option missing its value");
    }

    #[test]
    fn putty_and_plink() {
        let h = p_putty("-ssh alice@example.com -P 2200").unwrap();
        assert_eq!((h.address.as_str(), h.user.as_str(), h.port), ("example.com", "alice", 2200));
        let h = p_putty("-l bob -i C:\\keys\\k.ppk -L 8080:localhost:80 host.example uptime").unwrap();
        assert_eq!((h.address.as_str(), h.user.as_str(), h.port, h.key_file.as_str()), ("host.example", "bob", 22, ""), "a .ppk key isn't one pingpong can read");
        assert_eq!(h.forwards.len(), 1);
        assert!(p_putty("-load \"My session\"").is_none(), "a saved session by name doesn't say where it goes");
        assert!(p_putty("-telnet host").is_none());
        assert!(p_putty("").is_none());
        assert_eq!(program("C:\\Program Files\\PuTTY\\PuTTY.exe"), "putty");
        assert_eq!(program("/usr/bin/ssh"), "ssh");
    }

    #[test]
    fn windows_command_lines_split_on_quotes() {
        assert_eq!(split_command_line(r#""C:\Program Files\OpenSSH\ssh.exe" -i "C:\My Keys\id" me@host"#), ["C:\\Program Files\\OpenSSH\\ssh.exe", "-i", "C:\\My Keys\\id", "me@host"]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_running_ssh_is_found() {
        // something named ssh, with ssh's arguments, that just waits
        let dir = std::env::temp_dir().join(format!("pingpong-running-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("ssh");
        std::fs::copy("/bin/sh", &fake).unwrap();
        // (another test forking just then can hold the copy open for writing a moment: "text file busy")
        let spawn = || std::process::Command::new(&fake).args(["-c", "sleep 30; true", "tester@running.example"]).spawn();
        let mut child = (0..20).find_map(|_| spawn().map_err(|_| std::thread::sleep(std::time::Duration::from_millis(50))).ok()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(200));
        let lines = ssh_command_lines().unwrap();
        let _ = child.kill();
        let _ = child.wait();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(lines.iter().any(|a| a.last().map(String::as_str) == Some("tester@running.example")), "{lines:?}");
    }
}
