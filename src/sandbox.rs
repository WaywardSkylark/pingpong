// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong agent start NAME DIR --sandbox read|edit [--no-net]`: the agent's program runs under
//! bubblewrap (bwrap), on Linux (WSL included). It sees the system read-only, without the person's keys.
//!
//! What runs in the agent's tmux session is `pingpong sandbox-run`, outside the sandbox. It starts
//! bwrap with the program and answers a socket that is the only way from inside to pingpong: the
//! `pingpong` in there passes its words on (`forward`), and only the chat's own commands are run,
//! always as that agent. So neither the window's token nor pingpong's settings are in the sandbox.
use std::path::Path;

/// Where the sandbox finds its `pingpong` and the socket (/run is its own in there).
const INSIDE: &str = "/run/pingpong";

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    /// Its folder is writable (`edit`), or nothing of the person's is (`read`).
    pub edit: bool,
    pub net: bool,
}

impl Profile {
    /// "edit", "read", either with ",no-net"; "none" or nothing: no sandbox. Anything else is an
    /// error, so an agent whose kept profile can't be read doesn't start without one.
    pub fn read(text: &str) -> Result<Option<Profile>, String> {
        let (mode, net) = match text.trim().split_once(',') {
            Some((mode, "no-net")) => (mode, false),
            Some(_) => ("?", true),
            None => (text.trim(), true),
        };
        match mode {
            "edit" | "read" => Ok(Some(Profile { edit: mode == "edit", net })),
            "" | "none" if net => Ok(None),
            _ => Err(format!("'{text}' isn't a sandbox: --sandbox read, edit or none, and --no-net")),
        }
    }

    pub fn write(&self) -> String {
        format!("{}{}", if self.edit { "edit" } else { "read" }, if self.net { "" } else { ",no-net" })
    }

    pub fn shown(&self) -> String {
        format!("{}, {}", if self.edit { "edit (writes only in its folder)" } else { "read (writes nothing of yours)" }, if self.net { "with the network" } else { "without the network" })
    }
}

/// Takes `--sandbox MODE`, `--net` and `--no-net` out of `agent start`'s words. None: not said.
pub fn asked(words: &mut Vec<String>) -> Result<Option<String>, String> {
    let take = |words: &mut Vec<String>, flag: &str| words.iter().position(|w| w == flag).map(|i| (words.remove(i), i).1);
    let (net, no_net) = (take(words, "--net").is_some(), take(words, "--no-net").is_some());
    let Some(i) = take(words, "--sandbox") else {
        return if net || no_net { Err("--net and --no-net go with --sandbox read or --sandbox edit".into()) } else { Ok(None) };
    };
    if i >= words.len() || (net && no_net) {
        return Err("--sandbox read, edit or none, with --net (the default) or --no-net".into());
    }
    let mode = words.remove(i);
    let text = if no_net { format!("{mode},no-net") } else { mode };
    Ok(Some(Profile::read(&text)?.map(|p| p.write()).unwrap_or_else(|| "none".into())))
}

/// The commands an agent in a sandbox may have run for it: the chat, tasks, the merge queue, the
/// board and its notebook. The rest would lead out: tabs and shells (send, run, read, open), agents
/// (agent, role, workspace, build, peek, stop, kill), the screen, files, settings and root.
const RELAYED: [&str; 34] = [
    "agents", "ask", "asks", "blocked", "board", "caps", "chat", "claim", "claims", "done", "drop", "failed", "inbox", "list", "merged", "model", "needs", "note", "notes", "order", "queue",
    "ready", "remind", "say", "sendback", "stats", "status", "task", "tasks", "unclaim", "wait", "builds", "load", "search",
];

/// Why a command from inside isn't run; None: it may be.
pub fn refused(args: &[String]) -> Option<String> {
    let verb = args.first().map(String::as_str).unwrap_or("");
    // (its hook adds each tool call to the audit log; reading the log would show the other agents' too)
    // (and its hook before a shell command waits for the person's yes to a destructive one)
    // (and it may say what it used itself; what the others did isn't its to see)
    if args.starts_with(&["cost".to_string(), "add".to_string()]) || args == ["audit", "--record"] || args == ["approve", "--check"] || args == ["approve", "--ask"] {
        return None;
    }
    if !RELAYED.contains(&verb) {
        return Some(format!("pingpong {verb} isn't there for an agent in a sandbox (the chat, tasks, the merge queue, the board and notes are)"));
    }
    // (--file would be opened outside, with everything the person can read)
    args.iter().any(|a| a == "--file").then(|| "--file isn't there for an agent in a sandbox: say it as text".into())
}

/// Whether this program runs inside a sandbox.
pub fn inside() -> bool {
    cfg!(target_os = "linux") && Path::new(INSIDE).join("sock").exists()
}

#[cfg(not(target_os = "linux"))]
mod on_linux {
    use super::*;
    pub fn wrapped(_: &str, _: &str, _: Profile, _: &str) -> Result<Vec<String>, String> {
        Err(if cfg!(windows) {
            "sandboxes aren't there yet for agents started from pingpong for Windows: they need the Linux pingpong. Start it with --sandbox none, or without --sandbox".into()
        } else {
            "sandboxes need Linux (bubblewrap). Start it with --sandbox none, or without --sandbox".into()
        })
    }
    pub fn run(_: &[String]) -> i32 {
        eprintln!("pingpong: sandboxes need Linux");
        1
    }
    pub fn forward(_: &[String]) -> i32 {
        1
    }
}

#[cfg(target_os = "linux")]
mod on_linux {
    use super::*;
    use std::io::{Read, Write};
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::os::unix::process::CommandExt;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};

    /// Never in a sandbox, from a home folder (the person's, and in WSL each Windows user's).
    const SECRETS: [&str; 30] = [
        ".ssh", ".gnupg", ".aws", ".azure", ".kube", ".docker", ".config/gcloud", ".config/gh", ".config/git/credentials", ".git-credentials", ".netrc", ".npmrc", ".pypirc",
        ".cargo/credentials.toml", ".cargo/credentials", ".password-store", ".local/share/keyrings", ".mozilla", ".config/google-chrome", ".config/chromium", ".Xauthority",
        ".bash_history", ".zsh_history", ".config/pingpong", ".config/pingpong-staging", ".local/share/pingpong", "AppData/Roaming/pingpong", "AppData/Roaming/pingpong-staging",
        "AppData/Roaming/gcloud", ".claude/.credentials.json",
    ];

    /// What of the person's Claude Code folder is there, read-only: their settings and add-ons. The
    /// rest (sign-in, history, other folders' conversations) isn't.
    const CLAUDE_KEPT: [&str; 12] = ["settings.json", "settings.local.json", "CLAUDE.md", "skills", "plugins", "agents", "commands", "hooks", "rules", "output-styles", "themes", "keybindings.json"];

    /// Ways out that are named in the environment: other programs' sockets and displays.
    const DROPPED: [&str; 10] = ["TMUX", "TMUX_PANE", "SSH_AUTH_SOCK", "GPG_AGENT_INFO", "DBUS_SESSION_BUS_ADDRESS", "WSL_INTEROP", "DISPLAY", "WAYLAND_DISPLAY", "XAUTHORITY", "PINGPONG_CONFIG_DIR"];

    fn home() -> PathBuf {
        dirs::home_dir().unwrap_or_else(|| "/".into())
    }

    /// The agent's own folder outside: its Claude Code folder, its cache and the socket.
    fn state(name: &str) -> PathBuf {
        crate::config::path().with_file_name("sandbox").join(name)
    }

    fn claude_folder() -> PathBuf {
        std::env::var_os("CLAUDE_CONFIG_DIR").filter(|d| !d.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".claude"))
    }

    /// The name Claude Code gives a folder under projects/.
    pub fn project_name(dir: &Path) -> String {
        dir.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect()
    }

    /// Everything that's hidden, as it really lies on the disk (links followed).
    fn hidden(dir: &Path) -> Vec<PathBuf> {
        let mut homes = vec![home()];
        for drive in std::fs::read_dir("/mnt").into_iter().flatten().flatten() {
            homes.extend(std::fs::read_dir(drive.path().join("Users")).into_iter().flatten().flatten().map(|u| u.path()));
        }
        let mut all: Vec<PathBuf> = homes.iter().flat_map(|h| SECRETS.iter().map(move |s| h.join(s))).collect();
        all.push(home().join(".claude.json"));
        all.extend(crate::config::path().parent().map(Path::to_path_buf));
        let mut all: Vec<PathBuf> = all.iter().filter_map(|p| p.canonicalize().ok()).collect();
        // (another agent's folder, unless this one's is the same or in it, or it holds the whole home)
        let home = home().canonicalize().unwrap_or_else(|_| home());
        let others = crate::chat::remembered().into_iter().filter(|a| !a.dir.is_empty()).filter_map(|a| Path::new(&a.dir).canonicalize().ok());
        all.extend(others.filter(|o| !dir.starts_with(o) && !home.starts_with(o)));
        all.sort();
        all.dedup();
        all
    }

    fn real_folder(dir: &str) -> Result<PathBuf, String> {
        let real = Path::new(dir).canonicalize().ok().filter(|d| d.is_dir() && !dir.is_empty());
        real.ok_or_else(|| format!("a sandbox is made round a folder, and '{dir}' isn't one: pingpong agent start NAME DIR --sandbox edit"))
    }

    /// Why a sandbox round `dir` would hold nothing back; None: it can be made.
    pub fn unfit(dir: &Path, home: &Path, hidden: &[PathBuf]) -> Option<String> {
        if home.starts_with(dir) {
            return Some(format!("{} holds your whole home folder: give a sandboxed agent a project's folder", dir.display()));
        }
        hidden.iter().find(|h| dir.starts_with(h)).map(|h| format!("{} is hidden from sandboxed agents: give it another folder", h.display()))
    }

    /// Why the kernel would let what's in the sandbox type into its terminal (TIOCSTI), whose shell is
    /// outside. `setting`: /proc/sys/dev/tty/legacy_tiocsti (None: a kernel before 6.2, which always does).
    /// (bwrap's --new-session stops it too, but then Claude Code isn't told when its terminal is resized)
    pub fn types_out(setting: Option<&str>) -> Option<String> {
        let fix = match setting.map(str::trim) {
            Some("0") => return None,
            Some(_) => "Turn that off: sudo sysctl dev.tty.legacy_tiocsti=0 (and put dev.tty.legacy_tiocsti=0 in a file in /etc/sysctl.d, to keep it off)",
            None => "Linux 6.2 or later can turn that off",
        };
        Some(format!("this system lets a program type into its own terminal (TIOCSTI), and so get out of a sandbox. {fix}"))
    }

    /// The command that starts `program` for the agent in its sandbox, up to and with the "--" before
    /// it. Err: why it can't be made (looked at here, where it can be said, not in the agent's session).
    pub fn wrapped(name: &str, dir: &str, profile: Profile, program: &str) -> Result<Vec<String>, String> {
        let dir = real_folder(dir)?;
        if let Some(why) = unfit(&dir, &home().canonicalize().unwrap_or_else(|_| home()), &hidden(&dir)) {
            return Err(why);
        }
        let program = program.rsplit('/').next().unwrap_or(program);
        if !profile.net && program == "claude" {
            return Err("Claude Code can't work without the network: leave out --no-net".into());
        }
        match Command::new("bwrap").args(["--ro-bind", "/", "/", "--unshare-pid", "--proc", "/proc", "true"]).stdin(Stdio::null()).output() {
            Ok(o) if o.status.success() => {}
            Ok(o) => return Err(format!("bubblewrap is here but can't make a sandbox ({}): the system may not let programs make user namespaces", String::from_utf8_lossy(&o.stderr).trim())),
            Err(_) => return Err("a sandbox needs bubblewrap (bwrap), which isn't installed: sudo apt install bubblewrap (Debian, Ubuntu), sudo dnf install bubblewrap (Fedora), sudo pacman -S bubblewrap (Arch)".into()),
        }
        if let Some(why) = types_out(std::fs::read_to_string("/proc/sys/dev/tty/legacy_tiocsti").ok().as_deref()) {
            return Err(why);
        }
        let me = std::env::current_exe().map_err(|e| e.to_string())?.display().to_string();
        Ok(vec![me, "sandbox-run".into(), name.into(), dir.display().to_string(), profile.write(), program.into(), "--".into()])
    }

    /// bwrap's options for the agent. Later ones lie over earlier ones.
    fn options(name: &str, dir: &Path, profile: Profile) -> Vec<String> {
        let mut o: Vec<String> = Vec::new();
        let mut add = |words: &[&str]| o.extend(words.iter().map(|w| w.to_string()));
        // (its own process list: nobody else's environment is there to read, and it ends with this one)
        add(&["--unshare-pid", "--unshare-ipc", "--unshare-uts", "--die-with-parent"]);
        if !profile.net {
            add(&["--unshare-net"]);
        }
        // (/tmp and /run of its own: tmux's, D-Bus's, Docker's and WSL's sockets each lead out)
        add(&["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--tmpfs", "/tmp", "--tmpfs", "/var/tmp", "--tmpfs", "/run"]);
        for d in ["/mnt/wsl", "/mnt/wslg"].iter().filter(|d| Path::new(d).is_dir()) {
            add(&["--tmpfs", d]);
        }
        if let Some(resolv) = Path::new("/etc/resolv.conf").canonicalize().ok().filter(|r| r.starts_with("/run") || r.starts_with("/mnt/wsl")) {
            let r = resolv.display().to_string();
            add(&["--ro-bind", &r, &r]);
        }
        let (state, d) = (state(name), dir.display().to_string());
        add(&[if profile.edit { "--bind" } else { "--ro-bind" }, &d, &d]);
        for h in hidden(dir) {
            let h_ = h.display().to_string();
            if h.is_dir() { add(&["--tmpfs", &h_]) } else { add(&["--ro-bind", "/dev/null", &h_]) }
        }
        // the files shared in the chat, which its messages name
        let files = crate::chat::files_dir();
        if files.is_dir() {
            let f = files.display().to_string();
            add(&["--ro-bind", &f, &f]);
        }
        // a Claude Code folder of its own, with the person's settings and this folder's conversations
        let claude = claude_folder();
        if claude.is_dir() {
            let at = |p: &Path| p.display().to_string();
            add(&["--bind", &at(&state.join("claude")), &at(&claude), "--setenv", "CLAUDE_CONFIG_DIR", &at(&claude)]);
            for kept in CLAUDE_KEPT.iter().map(|k| claude.join(k)).filter(|k| k.exists()) {
                add(&["--ro-bind", &at(&kept), &at(&kept)]);
            }
            let talks = claude.join("projects").join(project_name(dir));
            add(&["--bind-try", &at(&talks), &at(&talks)]);
        }
        let cache = home().join(".cache");
        if cache.is_dir() {
            let c = cache.display().to_string();
            if profile.edit { add(&["--bind", &state.join("cache").display().to_string(), &c]) } else { add(&["--tmpfs", &c]) }
        }
        let me = std::env::current_exe().unwrap_or_default().display().to_string();
        add(&["--ro-bind", &me, &format!("{INSIDE}/pingpong"), "--ro-bind", &state.join("sock").display().to_string(), &format!("{INSIDE}/sock")]);
        for v in DROPPED {
            add(&["--unsetenv", v]);
        }
        add(&["--setenv", "PATH", &format!("{INSIDE}:{}", std::env::var("PATH").unwrap_or_default()), "--chdir", &d]);
        o
    }

    /// Claude Code's sign-in without what renews it: `{"claudeAiOauth":{...}}` with an empty refresh
    /// token, and nothing else from the file (sign-ins to other services are in it too).
    pub fn sign_in(file: &str) -> Option<String> {
        let mut own = serde_json::from_str::<serde_json::Value>(file).ok()?.get_mut("claudeAiOauth")?.take();
        *own.get_mut("refreshToken")? = "".into();
        Some(serde_json::json!({ "claudeAiOauth": own }).to_string())
    }

    /// Writes a file in a folder the agent can write in: made aside and moved there, so a link the
    /// agent left under that name is replaced, never followed.
    fn put(state: &Path, file: &Path, text: &str) -> std::io::Result<()> {
        let aside = state.join("aside");
        let _ = std::fs::remove_file(&aside);
        std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&aside)?.write_all(text.as_bytes())?;
        std::fs::rename(aside, file)
    }

    /// Runs what came in from inside, if it may be, as the agent; ended when who asked is gone (a
    /// question to the person isn't left standing for nobody). The answer: its exit status and what it printed.
    fn relay(name: &str, args: &[String], stdin: &[u8], asker: &UnixStream) -> std::io::Result<(u8, Vec<u8>, Vec<u8>)> {
        if let Some(why) = refused(args) {
            return Ok((1, Vec::new(), format!("pingpong: {why}\n").into_bytes()));
        }
        let who = crate::chat::own_name().unwrap_or_else(|| name.to_string());
        // (from /: git isn't to run out here on a repository the agent can write in)
        let mut child = Command::new(std::env::current_exe()?).args(["--from", &who]).args(args).current_dir("/").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        let (mut input, mut out, mut err) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let child = std::sync::Mutex::new(child);
        std::thread::scope(|t| {
            t.spawn(|| {
                // (nothing more is sent: this ends when the asker does, or when the answer is ready)
                let _ = (&mut &*asker).read(&mut [0u8]);
                let _ = child.lock().unwrap_or_else(|e| e.into_inner()).kill();
            });
            let errors = t.spawn(move || {
                let mut text = Vec::new();
                let _ = err.as_mut().map(|e| e.read_to_end(&mut text));
                text
            });
            if let Some(i) = input.as_mut() {
                let _ = i.write_all(stdin);
            }
            drop(input);
            let mut text = Vec::new();
            let _ = out.as_mut().map(|o| o.read_to_end(&mut text));
            let errors = errors.join().unwrap_or_default();
            let status = child.lock().unwrap_or_else(|e| e.into_inner()).wait();
            let _ = asker.shutdown(std::net::Shutdown::Read);
            Ok((status?.code().unwrap_or(1) as u8, text, errors))
        })
    }

    fn put_part(s: &mut impl Write, part: &[u8]) -> std::io::Result<()> {
        s.write_all(&(part.len() as u32).to_le_bytes())?;
        s.write_all(part)
    }

    fn take_part(s: &mut impl Read, most: u32) -> std::io::Result<Vec<u8>> {
        let mut n = [0u8; 4];
        s.read_exact(&mut n)?;
        let n = u32::from_le_bytes(n);
        if n > most {
            return Err(std::io::ErrorKind::InvalidData.into());
        }
        let mut part = vec![0; n as usize];
        s.read_exact(&mut part)?;
        Ok(part)
    }

    /// One request: standard input, how many words, the words; the answer: status, output, errors.
    fn answer(mut s: UnixStream, name: &str) -> std::io::Result<()> {
        let mut asked = (&mut s).take(16 << 20);
        let stdin = take_part(&mut asked, 16 << 20)?;
        let mut args = Vec::new();
        let mut count = [0u8; 4];
        asked.read_exact(&mut count)?;
        for _ in 0..u32::from_le_bytes(count) {
            args.push(String::from_utf8_lossy(&take_part(&mut asked, 16 << 20)?).to_string());
        }
        let (code, out, err) = relay(name, &args, &stdin, &s).unwrap_or_else(|e| (1, Vec::new(), format!("pingpong: {e}\n").into_bytes()));
        s.write_all(&[code])?;
        put_part(&mut s, &out)?;
        put_part(&mut s, &err)
    }

    /// The `pingpong` command inside a sandbox: passes its words out and prints the answer.
    pub fn forward(args: &[String]) -> i32 {
        // (who is speaking is known out there)
        let args = if args.first().is_some_and(|a| a == "--from") { args.get(2..).unwrap_or_default() } else { args };
        let go = || -> std::io::Result<i32> {
            let mut stdin = Vec::new();
            if args.last().is_some_and(|a| ["-", "--record", "--check", "--ask", "--stdin"].contains(&a.as_str())) {
                std::io::stdin().read_to_end(&mut stdin)?;
            }
            let _pause = (args == ["approve", "--ask"]).then(crate::limits::approval_pause);
            let mut s = UnixStream::connect(format!("{INSIDE}/sock"))?;
            put_part(&mut s, &stdin)?;
            s.write_all(&(args.len() as u32).to_le_bytes())?;
            for a in args {
                put_part(&mut s, a.as_bytes())?;
            }
            let mut code = [0u8];
            s.read_exact(&mut code)?;
            std::io::stdout().write_all(&take_part(&mut s, u32::MAX)?)?;
            std::io::stderr().write_all(&take_part(&mut s, u32::MAX)?)?;
            Ok(code[0] as i32)
        };
        go().unwrap_or_else(|e| {
            eprintln!("pingpong: the way out of this sandbox didn't answer ({e})");
            // (2 is Claude Code's "don't run it": a step that couldn't be asked about isn't let through)
            if args.first().is_some_and(|a| a == "approve") { 2 } else { 1 }
        })
    }

    /// `pingpong sandbox-run NAME DIR PROFILE PROGRAM -- COMMAND...`: what runs in the agent's session.
    pub fn run(args: &[String]) -> i32 {
        let fail = |why: String| {
            eprintln!("pingpong: {why}");
            1
        };
        let ([name, dir, profile, program, dashes], Some(command)) = (args.get(..5).unwrap_or_default(), args.get(5..).filter(|c| !c.is_empty())) else {
            return fail("sandbox-run is what pingpong agent start --sandbox runs".into());
        };
        let (Ok(Some(profile)), true, true) = (Profile::read(profile), dashes == "--", crate::chat::good_name(name)) else {
            return fail("sandbox-run: that isn't a sandbox".into());
        };
        // tmux names a session's program by its first process, and pingpong knows Claude Code by that
        // name: this one takes the program's
        if std::env::args().next().as_deref() != Some(program) {
            let e = Command::new("/proc/self/exe").arg0(program).arg("sandbox-run").args(args).exec();
            return fail(format!("the sandbox can't start ({e})"));
        }
        let made = (|| -> Result<(), String> {
            let dir = real_folder(dir)?;
            let state = state(name);
            let io = |e: std::io::Error| format!("the sandbox's own folder {}: {e}", state.display());
            for d in ["claude", "cache"] {
                std::fs::DirBuilder::new().recursive(true).mode(0o700).create(state.join(d)).map_err(io)?;
            }
            let (claude, own) = (claude_folder(), state.join("claude"));
            let keys = own.join(".credentials.json");
            if program == "claude" {
                std::fs::create_dir_all(claude.join("projects").join(project_name(&dir))).map_err(io)?;
                if own.join(".claude.json").symlink_metadata().is_err() {
                    put(&state, &own.join(".claude.json"), "{\"hasCompletedOnboarding\":true,\"bypassPermissionsModeAccepted\":true}\n").map_err(io)?;
                }
                // (the sign-in is renewed outside, by the person's own Claude Code: each new one is passed in)
                let (state, from, keys) = (state.clone(), claude.join(".credentials.json"), keys.clone());
                let pass = move |seen: &mut Option<std::time::SystemTime>| {
                    let now = std::fs::metadata(&from).and_then(|m| m.modified()).ok();
                    if now.is_some() && now != *seen {
                        if let Some(text) = std::fs::read_to_string(&from).ok().as_deref().and_then(sign_in) {
                            if put(&state, &keys, &text).is_ok() {
                                *seen = now;
                            }
                        }
                    }
                };
                let mut seen = None;
                pass(&mut seen);
                std::thread::spawn(move || loop {
                    std::thread::sleep(std::time::Duration::from_secs(5));
                    pass(&mut seen);
                });
            }
            let sock = state.join("sock");
            let _ = std::fs::remove_file(&sock);
            let listener = UnixListener::bind(&sock).map_err(io)?;
            let who = name.clone();
            std::thread::spawn(move || {
                for s in listener.incoming().flatten() {
                    let who = who.clone();
                    std::thread::spawn(move || answer(s, &who));
                }
            });
            // (Ctrl+C in the session is for the program: this only waits. A handler, unlike ignoring, isn't handed on)
            extern "C" fn nothing(_: i32) {}
            unsafe extern "C" {
                fn signal(signal: i32, handler: extern "C" fn(i32)) -> usize;
            }
            unsafe {
                signal(2, nothing);
                signal(3, nothing);
            }
            let status = Command::new("bwrap").args(options(name, &dir, profile)).arg("--").args(command).status();
            let _ = std::fs::remove_file(&sock);
            let _ = std::fs::remove_file(&keys);
            std::process::exit(status.map_err(|e| format!("bwrap: {e}"))?.code().unwrap_or(1));
        })();
        fail(made.err().unwrap_or_default())
    }
}

pub use on_linux::{forward, run, wrapped};

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split_whitespace().map(str::to_string).collect()
    }

    #[test]
    fn a_profile_is_read_from_the_flags_and_kept() {
        let mut w = words("~/app --sandbox edit --no-net --ask");
        assert_eq!(asked(&mut w), Ok(Some("edit,no-net".into())));
        assert_eq!(w, words("~/app --ask"), "the rest is left as it was");
        assert_eq!(asked(&mut words("--net --sandbox read")), Ok(Some("read".into())));
        assert_eq!(asked(&mut words("dir --sandbox none")), Ok(Some("none".into())), "said, so a kept one goes");
        assert_eq!(asked(&mut words("dir")), Ok(None));
        for bad in ["--sandbox", "--sandbox all", "--no-net", "--sandbox edit --net --no-net", "--sandbox none --no-net"] {
            assert!(asked(&mut words(bad)).is_err(), "{bad}");
        }
        for kept in ["read", "edit", "read,no-net", "edit,no-net"] {
            assert_eq!(Profile::read(kept).unwrap().unwrap().write(), kept);
        }
        assert!(Profile::read("edit,nonet").is_err() && Profile::read("eidt").is_err(), "a slip never means no sandbox");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_terminal_that_can_be_typed_into_is_refused() {
        assert_eq!(on_linux::types_out(Some("0\n")), None);
        assert!(on_linux::types_out(Some("1\n")).unwrap().contains("sudo sysctl dev.tty.legacy_tiocsti=0"));
        assert!(on_linux::types_out(None).unwrap().contains("6.2"), "an older kernel has no such setting, and allows it");
    }

    #[test]
    fn only_the_chats_commands_go_out() {
        for ok in ["say hello", "done x-1 it's in", "board read", "inbox --step", "note --drop 2", "audit --record", "approve --check", "approve --ask", "cost add kite in=1"] {
            assert_eq!(refused(&words(ok)), None, "{ok}");
        }
        for no in ["", "send tab ls", "run tab ls", "agent start x", "open /etc/passwd", "screen", "root id", "phone", "workspace new", "audit", "audit other", "cost", "cost --by agent", "approve", "--from claude say hi", "say --file /etc/passwd hi"] {
            assert!(refused(&words(no)).is_some(), "{no}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_sign_in_goes_in_without_what_renews_it() {
        let file = r#"{"mcpOAuth":{"x":{"accessToken":"other"}},"claudeAiOauth":{"accessToken":"a","refreshToken":"long-lived","scopes":["s"]},"z":1}"#;
        let given: serde_json::Value = serde_json::from_str(&on_linux::sign_in(file).unwrap()).unwrap();
        assert_eq!(given, serde_json::json!({"claudeAiOauth": {"accessToken": "a", "refreshToken": "", "scopes": ["s"]}}));
        assert_eq!(on_linux::sign_in("{}"), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_folder_that_would_undo_the_sandbox_is_refused() {
        let (home, ssh) = (Path::new("/home/you"), std::path::PathBuf::from("/home/you/.ssh"));
        for bad in ["/", "/home", "/home/you", "/home/you/.ssh", "/home/you/.ssh/x"] {
            assert!(on_linux::unfit(Path::new(bad), home, std::slice::from_ref(&ssh)).is_some(), "{bad}");
        }
        assert_eq!(on_linux::unfit(Path::new("/home/you/app"), home, &[ssh]), None);
        assert_eq!(on_linux::project_name(Path::new("/home/you/my.app_2")), "-home-you-my-app-2");
    }
}
