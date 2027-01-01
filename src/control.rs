// SPDX-License-Identifier: GPL-2.0-or-later
//! The `pingpong` command: the same program, run with words after its name, drives the window that's
//! already open. `pingpong send laptop "make test"` types into the laptop tab, `pingpong read laptop`
//! prints what its terminal shows, `pingpong run laptop "ls"` does both and waits for the output.
//!
//! The window listens on a port of this computer only (127.0.0.1) and writes the port and a random
//! token to a file only the user can read, in the config folder; the command reads them from there.
//! A request is three lines (token, verb, tab) and then the argument's bytes, to the end; the answer is
//! "ok" or "error: why" on a line, then the text.
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, mpsc};
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

/// One thing asked of the window. `reply` takes Ok(text) or Err(why).
pub struct Request {
    pub verb: String,
    pub tab: String,
    pub arg: Vec<u8>,
    pub reply: tokio::sync::oneshot::Sender<Result<String, String>>,
}

pub fn endpoint_file() -> PathBuf {
    crate::config::path().with_file_name("control")
}

/// 128 bits nobody else can guess: the system's randomness (on Windows, by way of the hasher's
/// seeds, which come from it).
pub(crate) fn token() -> String {
    use std::hash::{BuildHasher, Hasher};
    #[cfg(unix)]
    {
        use std::io::Read;
        let mut bytes = [0u8; 16];
        if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_ok() {
            return bytes.iter().map(|b| format!("{b:02x}")).collect();
        }
    }
    let part = || {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        h.write_u32(std::process::id());
        h.finish()
    };
    format!("{:016x}{:016x}", part(), part())
}

/// Starts listening. Requests go down `tx`, and `wake` is called so the window looks at them.
pub fn serve(rt: &tokio::runtime::Handle, tx: mpsc::Sender<Request>, wake: Arc<dyn Fn() + Send + Sync>) -> anyhow::Result<()> {
    // a second window (a test, a slip) mustn't take the commands away from the first: while the
    // window the file names still answers, this one runs without them
    if let Some(port) = std::fs::read_to_string(endpoint_file()).ok().and_then(|t| t.split_whitespace().next().and_then(|p| p.parse::<u16>().ok())) {
        if std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), std::time::Duration::from_millis(300)).is_ok() {
            anyhow::bail!("another pingpong window is answering the pingpong command already");
        }
    }
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0))?;
    listener.set_nonblocking(true)?;
    let port = listener.local_addr()?.port();
    let token = token();
    let file = endpoint_file();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    {
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        opts.open(&file)?.write_all(format!("{port} {token}\n").as_bytes())?;
    }
    rt.spawn(async move {
        let Ok(listener) = tokio::net::TcpListener::from_std(listener) else { return };
        while let Ok((mut tcp, _)) = listener.accept().await {
            let (tx, wake, token) = (tx.clone(), wake.clone(), token.clone());
            tokio::spawn(async move {
                let mut req = Vec::new();
                let read = tokio::time::timeout(Duration::from_secs(10), (&mut tcp).take(4 << 20).read_to_end(&mut req)).await;
                let answer = match read {
                    Ok(Ok(_)) => match parse(&req, &token) {
                        // (a root command's yes comes only from the window itself or the phone page at
                        // its acting level, never through this channel: anything running as the user
                        // can reach it)
                        Ok((verb, _, _)) if verb == "root-answer" => Err("the phone's root-answer comes only from the phone page (the lead uses pingpong root-answer)".to_string()),
                        Ok((verb, _, _)) if verb == "phone-answer" => Err("phone-answer comes only from the phone page".to_string()),
                        Ok((verb, tab, arg)) => {
                            let (reply, got) = tokio::sync::oneshot::channel();
                            if tx.send(Request { verb, tab, arg, reply }).is_err() {
                                Err("the window has closed".to_string())
                            } else {
                                wake();
                                match tokio::time::timeout(Duration::from_secs(30), got).await {
                                    Ok(Ok(r)) => r,
                                    _ => Err("the window didn't answer".to_string()),
                                }
                            }
                        }
                        Err(e) => Err(e),
                    },
                    _ => Err("the request didn't arrive".to_string()),
                };
                let text = match answer {
                    Ok(t) => format!("ok\n{t}"),
                    Err(e) => format!("error: {e}\n"),
                };
                let _ = tcp.write_all(text.as_bytes()).await;
                let _ = tcp.shutdown().await;
            });
        }
    });
    Ok(())
}

fn parse(req: &[u8], token: &str) -> Result<(String, String, Vec<u8>), String> {
    let mut parts = req.splitn(4, |b| *b == b'\n');
    let mut line = || parts.next().map(|l| String::from_utf8_lossy(l).trim_end_matches('\r').to_string());
    let (Some(t), Some(verb), Some(tab)) = (line(), line(), line()) else { return Err("a request is: token, verb, tab, then the argument".into()) };
    if t != token {
        return Err("this command's key doesn't match the window's (did pingpong restart just now?): run it again".into());
    }
    Ok((verb, tab, parts.next().unwrap_or(&[]).to_vec()))
}

/// The branch and the last commit of the folder this runs in ("develop, 306a7bf 0.13.1: lock file"), when it's a repository.
fn git_state() -> Option<String> {
    // (on Windows the folder and git are WSL's: Windows itself often has no git at all)
    let git = |args: &[&str]| {
        let mut c = if cfg!(windows) {
            let here = std::env::current_dir().map(|d| crate::chat::wsl_path(&d.display().to_string())).unwrap_or_else(|_| "~".into());
            let mut c = std::process::Command::new("wsl");
            c.args(["--cd", &here, "--exec", "git"]);
            c
        } else {
            std::process::Command::new("git")
        };
        c.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    Some(format!("{}, {}", git(&["rev-parse", "--abbrev-ref", "HEAD"])?, git(&["log", "-1", "--format=%h %s"])?))
}

/// What goes with a notebook that's handed back: the agent's open tasks (as `pingpong tasks` lists
/// them; None: no window to ask) and where its folder's repository stands. Empty when there's neither.
pub fn handed_state(name: &str, tasks: Option<String>, git: Option<String>) -> String {
    let tasks = tasks.filter(|t| !t.trim().is_empty() && !t.starts_with("no open tasks"));
    if tasks.is_none() && git.is_none() {
        return String::new();
    }
    let mut out = format!("[chat: from pingpong] Where you (\"{name}\") stood, as pingpong has it:\n");
    if let Some(t) = tasks {
        out += &format!("Your open tasks:\n{}\n", t.trim_end());
    }
    if let Some(g) = git {
        out += &format!("This folder's repository: on {g}\n");
    }
    out
}

/// What's said when the system refuses the connection itself: a sandbox without network does.
const BOXED_IN: &str = "this program isn't allowed to connect to pingpong's window (127.0.0.1): it runs in a sandbox without network. The window itself may be fine. What to allow: https://github.com/WaywardSkylark/pingpong/blob/HEAD/docs/agents-any-program.md#programs-with-a-sandbox-of-their-own";

/// Asks the open window. Err: there's no window, or it said no.
pub fn call(verb: &str, tab: &str, arg: &[u8]) -> Result<String, String> {
    let file = endpoint_file();
    let no_window = || "pingpong isn't running (open its window first), or its Settings have the pingpong command turned off".to_string();
    let text = std::fs::read_to_string(&file).map_err(|_| no_window())?;
    let mut words = text.split_whitespace();
    let (Some(port), Some(token)) = (words.next().and_then(|p| p.parse::<u16>().ok()), words.next()) else { return Err(no_window()) };
    let mut tcp = std::net::TcpStream::connect_timeout(&std::net::SocketAddr::from(([127, 0, 0, 1], port)), Duration::from_secs(3)).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => BOXED_IN.to_string(),
        _ => no_window(),
    })?;
    let _ = tcp.set_read_timeout(Some(Duration::from_secs(40)));
    let mut req = format!("{token}\n{verb}\n{tab}\n").into_bytes();
    req.extend_from_slice(arg);
    // (what went wrong on the way, in words: not the system's error codes)
    tcp.write_all(&req).and_then(|_| tcp.shutdown(std::net::Shutdown::Write)).map_err(|e| format!("the command couldn't reach the window ({}): is pingpong closing? Run it again in a moment", e.kind()))?;
    let mut answer = String::new();
    tcp.read_to_string(&mut answer).map_err(|e| match e.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "the window didn't answer within 40 s: it may be busy or stuck. Look at it, then run the command again".to_string(),
        k => format!("the window's answer was cut off ({k}): run the command again"),
    })?;
    match answer.split_once('\n') {
        // (the commands that say where a shared file is)
        Some(("ok", body)) if cfg!(windows) && matches!(verb, "files" | "screen" | "chat" | "inbox" | "inbox-step" | "listen" | "board") => {
            Ok(for_caller(body, &crate::chat::files_dir().display().to_string(), called_from_wsl))
        }
        Some(("ok", body)) => Ok(body.to_string()),
        Some((first, _)) => Err(first.strip_prefix("error: ").unwrap_or(first).to_string()),
        None => Err("the window closed without answering (was it closing?): run the command again".into()),
    }
}

/// The window names shared files as WSL sees them, since the agents it starts on Windows run there. For
/// one in Windows itself they're put back as Windows has them (`dir`: the folder they're in).
fn for_caller(text: &str, dir: &str, from_wsl: impl FnOnce() -> bool) -> String {
    let there = format!("{}/", crate::chat::wsl_path(dir));
    if !text.contains(&there) || from_wsl() { text.to_string() } else { text.replace(&there, &format!("{dir}\\")) }
}

/// Whether this command was run from inside WSL, by the program that started it (wslhost.exe or
/// wsl.exe). When that can't be told: yes, as the agents pingpong starts are.
#[cfg(windows)]
fn called_from_wsl() -> bool {
    #[repr(C)]
    struct Entry {
        size: u32,
        usage: u32,
        id: u32,
        heap: usize,
        module: u32,
        threads: u32,
        parent: u32,
        priority: i32,
        flags: u32,
        exe: [u16; 260],
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateToolhelp32Snapshot(flags: u32, id: u32) -> isize;
        fn Process32FirstW(snapshot: isize, entry: *mut Entry) -> i32;
        fn Process32NextW(snapshot: isize, entry: *mut Entry) -> i32;
        fn CloseHandle(handle: isize) -> i32;
    }
    let mut all: Vec<(u32, u32, String)> = Vec::new();
    // SAFETY: Entry is laid out as PROCESSENTRY32W and says its own size; the handle is checked, and closed once
    unsafe {
        let snapshot = CreateToolhelp32Snapshot(2, 0); // (TH32CS_SNAPPROCESS)
        if snapshot == -1 {
            return true;
        }
        let mut e: Entry = std::mem::zeroed();
        e.size = std::mem::size_of::<Entry>() as u32;
        let mut more = Process32FirstW(snapshot, &mut e);
        while more != 0 {
            let end = e.exe.iter().position(|c| *c == 0).unwrap_or(e.exe.len());
            all.push((e.id, e.parent, String::from_utf16_lossy(&e.exe[..end])));
            more = Process32NextW(snapshot, &mut e);
        }
        CloseHandle(snapshot);
    }
    started_by_wsl(&all, std::process::id())
}

#[cfg(not(windows))]
fn called_from_wsl() -> bool {
    true
}

/// `called_from_wsl`, from every process's id, its parent's and its program.
#[cfg_attr(not(windows), allow(dead_code))]
fn started_by_wsl(all: &[(u32, u32, String)], me: u32) -> bool {
    let parent = all.iter().find(|(id, ..)| *id == me).map(|(_, parent, _)| *parent);
    all.iter().find(|(id, ..)| Some(*id) == parent).is_none_or(|(.., exe)| exe.to_lowercase().starts_with("wsl"))
}

pub const HELP: &str = "pingpong: with nothing after it, opens the window (or brings the open one forward). With a
command, drives the window that's open. pingpong help COMMAND: only that command's part of this.

  pingpong list                      the open tabs, and the saved connections
  pingpong status [--json]           each connection: up or down, and its load, memory and disk; then
                                     every agent on both machines: working or not, its open task (id,
                                     from whom, how long, state, its text), its unread messages and how
                                     many tasks it has open, and for Claude Code how full its context
                                     is, tokens written and time worked today; then the stuck tasks (see
                                     pingpong tasks). --json: the agents and the stuck list, as JSON
  pingpong tasks [--agent NAME]      every open task of the running agents, oldest first: its id, agent,
          [--request ID] [--stuck] [--json]
                                     giver, age, state, when it last moved and the start of its text; STUCK
                                     and why when it's blocked, given but never taken (10 min), taken by an
                                     idle agent silent past the health check's minutes, or abandoned (no
                                     move in 12 h: it stays listed until it's closed). Grouped by request:
                                     a part an agent handed on sits under the task it was on, and a closed
                                     task with parts still open says so. --agent: only that agent's;
                                     --stuck: only the stuck ones; --json: as JSON (with parent and
                                     request); --request ID: the whole request that task is part of, every
                                     part open or closed
  pingpong task ID [--json]          one task's whole story, oldest first, from the chat's own lines: who
                                     gave it and its words, when it was taken, every line its agent said
                                     while it was open, blocked and unblocked, the parts it handed on
                                     (each with its own story, indented), branches its agent made ready
                                     and whether they were merged or sent back, and how it closed. It
                                     changes nothing. --json: the same as JSON
  pingpong open NAME                 open a saved connection in a new tab
  pingpong open LINK|FILE [--on M]   open a web link, or a file (sent there first), on the other machine: at
                                     once when you ask, on the person's click there when an agent does
  pingpong clip [TEXT | -]           the clipboard both machines share: put TEXT (- : standard input) on it,
                                     or with nothing after it, print what's on it
  pingpong close TAB                 close a tab
  pingpong send TAB [--no-enter] TEXT...   type TEXT into the tab and press Enter (--no-enter: don't)
  pingpong send FILE [CAPTION]       share a file in the chat (20 MB at most): it's copied to both machines
  pingpong read TAB [-n LINES]       print what the tab's terminal shows (or its last LINES lines)
  pingpong run TAB [OPTIONS] COMMAND...   send COMMAND, wait for its output to stop, print it
                                     (options go before COMMAND, or they're part of it:
                                      --quiet SECONDS: how long 'stopped' is, default 1.5;
                                      --timeout SECONDS: give up after this long, default 120)
  pingpong log TAB                   where the tab's session log is kept

The chat (shared with the pingpong on your other machine) and the agents:

  pingpong say TEXT...               say something in the chat (over 1500 characters: the first sentence,
                                     and the whole of it in a shared file)
  pingpong say --file REPORT [TEXT]  share a report: TEXT (or its first line) in the chat, and where it is
  pingpong files                     the files shared in the chat, with where each is on this machine
  pingpong screen [MACHINE]          a picture of a machine's screen (this one, or the other through its
                                     tab: Windows only), kept with the shared files; says its path, its size
                                     and how a pixel maps to the screen (--grid: a labelled grid over it;
                                     --area X,Y,W,H: only that part; -o FILE: a copy there too)
  pingpong chat [-n LINES]           print the conversation's last lines (30); --by NAME: only what NAME
                                     wrote (its lines under an older name too; you: the person)
  pingpong search WORDS [--board]    the chat's lines (or, --board, the board's posts) with every word in
                                     them, whatever the case, each with its time and who wrote it
  pingpong asks                      every question agents have asked the user, newest first, and its answer
  pingpong needs [--json]            what waits for you, oldest first, each with what settles it: questions
                                     not yet answered (a root command's among them), branches in the merge
                                     queue and stuck tasks; or: nothing needs you
  pingpong order NAME TEXT...        give the agent NAME (or all of them: all) a task: it goes to its inbox,
                                     and a short one alone is typed into its prompt once that's ready
  pingpong order NAME --after ID TEXT...   a task that waits: listed as waiting on task ID, handed over
                                     once ID is done; if ID fails or is taken back, you're told, and it's
                                     held until you drop it or order it again
  pingpong order NAME --now TEXT...  urgent: typed into the agent at once, while it works too (never over a
                                     dialog or a question); in the window, !@NAME TEXT. A program agent
                                     (--turns, --run) has no way in mid-run: it gets it when it next takes input
  pingpong order NAME --priority high|normal|low TEXT...   which goes first when orders wait for a slot
                                     (Settings: how many agents work at once, how much memory stays
                                     free); it's on the front of the order's text
  pingpong order any --needs edits,runs,images TEXT...   to the least busy agent known to do all of
                                     these (or network, tools, streaming, midjob: see pingpong caps);
                                     it says which
  pingpong inbox                     (an agent) print the messages waiting for you in full, and mark them read
  pingpong listen NAME [--timeout S] wait for the next message for NAME, print it (marked read) and exit;
                                     for a session pingpong didn't start: while it listens now and then
                                     (within 30 minutes), NAME counts as an agent on this machine and
                                     what's for it waits in an inbox (exit 1 after S seconds; no limit
                                     by default)
  pingpong instructions [TOPIC]      the agents' standing instructions in full, with their version, or
                                     one section of them (TOPIC: chat, tasks, work, board, user, house,
                                     notebook, tools); --changes: what changed in each version
  pingpong env                       (an agent) what this machine has and lacks: its system, where work
                                     goes, the tools found, a display, root, the mouse and keyboard
  pingpong stop NAME                 interrupt what the agent is doing (Esc); pingpong kill NAME ends it
  pingpong stop all                  interrupt every agent on both machines (you, or the lead)
  pingpong agents                    the agents running on this machine
  pingpong model TEXT...             (an agent) say which model it runs on: the highest gets a star
  pingpong stats [--since 7d] [--by agent|kind|provider] [--json]
                                     how the work went: how tasks ended, how long they took, what was done
                                     again, what waited, and what needed you
  pingpong caps [NAME] [--json]      what the agents can do (edit files, run commands, see pictures, how
                                     much context...) and how that's known; with NAME, all of it
  pingpong caps set KEY=VALUE...     (an agent) say it of itself, where pingpong can't know: images=yes
                                     context=200k; KEY= takes one back
  pingpong done [ID] SUMMARY         (an agent) close a task: the order with that id, or with no id its
  pingpong failed [ID] WHY           only open one (two or more open: refused, listing their ids); shown
                                     in the chat and the board's Tasks list. A task that changed files
                                     is done only with a report after the summary: --tests \"WHICH RAN\"
                                     --results \"WHICH PASSED, WHICH FAILED\" --unverified \"WHAT WASN'T
                                     CHECKED\" (pingpong task ID shows it). --no-report: the person only
  pingpong blocked [ID] WHY          (an agent) say a task is stuck: it stays open, marked blocked, and
                                     whoever gave it is told; done, failed or anything you say clears it
  pingpong drop ID [WHY]             take back a task you gave (whoever gave it, not its agent): it's
                                     closed as dropped, and its agent is told to stop work on it
  pingpong dismiss ID [WHY]          (you, or the lead) close any open task, whoever gave it or holds it:
                                     it's closed as dismissed, said in the chat, and its agent is told to
                                     stop work on it
  pingpong reassign ID NAME          (whoever gave it, you or the lead) give the task of an agent that
                                     isn't running any more to NAME: the same words, as a new task
  pingpong claim AREA... [NOTE]      say you're working on AREA (a path such as src/app.rs or a folder, or a
                                     name such as release-notes; several files at once) until the task
                                     you're on closes, 12 hours at most: refused, naming who, when
                                     someone else holds it or something in it or around it (--anyway:
                                     share it). pingpong unclaim [AREA] lets it go (no AREA: all of yours);
                                     pingpong claims lists who holds what,
                                     and the files two agents have both changed
  pingpong queue [--json]            the merge queue, oldest first: each ready branch with how its checks
                                     went
  pingpong queue show BRANCH-or-ID [--json]
                                     what a queued branch changes against its base, and how its checks
                                     went
  pingpong ready BRANCH COMMIT TESTS (an agent) put a branch in the merge queue, with how its tests went:
                                     in a repository with a .pingpong-checks file, its command runs on the
                                     branch and its result is the tests (TESTS not needed then); the lead
                                     is told; pingpong merged BRANCH [NOTE] or pingpong sendback BRANCH WHY
                                     (the lead) takes it out, and whoever said it was ready is told
  pingpong remind WHEN TEXT          (an agent) TEXT comes to your inbox after WHEN (90s, 20m, 2h, 1h30m);
                                     with nothing after it, your reminders to come; --cancel ID drops one
  pingpong every WHEN order NAME TEXT   a standing job: TEXT ordered to NAME at each WHEN (10m at least),
                                     skipped while the last one is still open; alone: the jobs, and when each
                                     fires next; --cancel ID ends one. Fired by the machine it was made on
  pingpong wait NAME [--timeout S]   wait until NAME next says something or closes a task, and print
                                     that line (exit status 1 after S seconds; 600 by default)
  pingpong ask QUESTION -- CHOICE... (an agent) ask the user: both windows chime and show a button per
                                     choice; the answer comes into the agent's prompt as
                                     [chat: answer from you@MACHINE] QUESTION -> CHOICE. No choices: they
                                     answer in the chat (@agent and their answer). Prints the ask's id
  pingpong root COMMAND [ARGS...]    (an agent) ask the user to run one command as root: the exact
                                     command shows as a question (Run / Refuse); on their yes, in the
                                     window or on the phone page (or, after a wait, the lead), it runs once through
                                     sudoplz, and what it printed comes back to the agent. Linux only;
                                     Settings turns it on (off by default)
  pingpong rules [--project DIR]     who says yes to what (merge, push, release, install...) in this
                                     folder's project, and by which rule
  pingpong approve --ask             request one approval with JSON on stdin (what, cwd, why). Only run means yes
  pingpong approve ID run|refuse WHY (the lead) answer a step that a rule leaves to the lead
  pingpong root-answer ID run|refuse WHY   (the lead) answer a root command for the user, once they
                                     haven't for the minutes Settings give (10); never your own; said
                                     in the chat with WHY
  pingpong phone                     the address that opens pingpong on your phone (Settings turns it on)
  pingpong phone --new-token         a new secret for the page's address: every signed-in browser is signed out
  pingpong phone --pin PIN           the PIN that starting, stopping and ending agents from the page asks for
                                     (the first time; after that, the window's Settings)
  pingpong phone --log               what has been done from the page: who, when, what
  pingpong board [--all]             agents see Rules titles, watches and recent threads. Use --all for
                                     the full board with open tasks and the Rules text.
  pingpong board read THREAD [--oldest]   a thread: the threads under it, its card, then the replies
                                     newest first (--oldest: oldest first); THREAD: its #name or its
                                     title; marks them read
  pingpong board post CATEGORY TITLE TEXT... [--under THREAD]   start a thread (TEXT - : from standard
                                     input); --under: it sits under that thread, in its category
  pingpong board reply THREAD TEXT...          reply in a thread (TEXT - : from standard input)
  pingpong board category NAME       add a category
  pingpong board edit POST TEXT...   edit a post (POST: its #name, from board read; an agent: its own only)
  pingpong board delete POST         delete a post (an agent: its own replies only); it's hidden, not erased
  pingpong board pin|unpin|close|open THREAD   (the user only) pin a thread on top, or close it to replies
  pingpong board rename THREAD TITLE (the user only) a new title; board move THREAD CATEGORY moves it
  pingpong board move THREAD --under PARENT   put a thread under another (--top: back on top); the
                                     user's, the thread's author's or the lead's to do
  pingpong board who [THREAD]        running agents, watches, unread posts and last reads
  pingpong board watch THREAD        bring a thread's new posts to you as they come (unwatch THREAD
                                     to stop; board watching lists yours)
  pingpong board add TEXT...         (as before) reply in the current project's thread
  pingpong board rule TEXT...        (as before) reply in the Rules thread
  pingpong board set TEXT...         (as before) the old two halves: each replied to its thread
  pingpong input [--on MACHINE] ACTION...   (when that machine's Settings allow it, and nobody has
                                     used it for a minute) the mouse and keyboard of a Linux desktop:
                                     move X,Y | click [X,Y] [right|middle|double] | key COMBO (ctrl+s,
                                     enter, alt+tab...) | scroll N (down; -N up) | type TEXT... (the rest).
                                     Positions are the screen's pixels, as pingpong screen gives them;
                                     --show prints the script instead. Each use is a line in the chat
  pingpong note TEXT...              (an agent) keep a line in your notebook (30 lines, 300 characters
                                     each): what must survive a compaction or a restart, like the task,
                                     the branch, a decision, what's next. It's handed back to you then
  pingpong note --drop N | --clear   take line N out of the notebook, or empty it
  pingpong notes                     (an agent) your notebook, numbered
  pingpong audit [NAME] [--since 2h] [--task ID]
                                     what Claude Code agents' tools did, from audit.log in the settings
                                     folder: time, agent, open task, tool, command or file paths, ok or
                                     fail. --since takes a span like 2h, 30m or 90s; --task one task.
                                     --record reads a hook's JSON from standard input (run by the tool hook)
  pingpong cost [--by task|agent|project|model] [--since 1d] [--json]
                                     what this machine's agents used (tokens) and what it cost, over the
                                     last 7 days or --since: reported by the provider, estimated from a
                                     table of prices, covered by a subscription, or unknown
  pingpong cost add NAME in=1200 out=300 [cached=900] [model=NAME] [usd=0.004]
                                     (a program's own agent) what one answer used, where pingpong can't
                                     know: cached= is part of in=; usd= what the provider said it cost
  pingpong changes [ID|NAME] [--json]
                                     which files an agent changed for a task (its edit tools' files, and
                                     what git shows changed meanwhile where it ran shell commands): of
                                     task ID, of NAME's open tasks, or of all open ones on this machine
  pingpong agent start NAME [DIR] [--bypass | --ask] [--approve on|off] [--run \"COMMAND\" | --turns \"COMMAND\"]
                                     [--keep-env NAME[,NAME]] [--mem 4G] [--procs 512] [--minutes 30] [--retries 2]
          [--sandbox read|edit|none [--no-net]]
  pingpong agent start NAME --role ROLE   start an agent as a saved role, and order it the role's brief
  pingpong role save ROLE --dir DIR [--run \"C\" | --turns \"C\"] [--bypass | --ask] [--brief TEXT | --brief-file FILE]
                                     keep an agent's setup under a name; pingpong role list, pingpong role drop ROLE
                                     start an agent in a tmux session, in DIR (or here): the program set
                                     in Settings, or Claude Code when none is (a Remote Control session;
                                     --bypass/--ask, for Claude Code only, override Settings' permission
                                     checks). --approve (Claude Code only, on unless you say off, kept
                                     with its name): whether the steps listed in Settings (git push,
                                     rm outside its folder...) wait for your yes.
                                     --run: this agent's own program instead (any that reads a line and
                                     answers with pingpong say); kept with its name, so a restart of the
                                     agent or the machine runs it again. --turns: a program run once per
                                     message, the message its last argument, what it prints said in the
                                     chat (--turns \"claude -p --continue\"): it runs as pingpong turns.
                                     --keep-env: environment variables it's given though their names
                                     end in _API_KEY, _TOKEN or _SECRET (the others are left out,
                                     but Claude Code's own sign-in); kept with its name too.
                                     --sandbox read|edit [--no-net]: the program runs in a sandbox (Linux,
                                     with bubblewrap): edit writes only in DIR, read writes nothing of
                                     yours; your keys, pingpong's settings and the other agents' folders
                                     are hidden. Kept with its name; --sandbox none takes it away.
                                     --model-command \"C\": what switches the program's model, the model
                                     added at its end: typed in for --run, run for --turns
                                     --mem, --procs: the most memory, and processes and threads, it and
                                     all it starts may use (Linux and WSL): over it, the agent is stopped
                                     and the chat says why. --minutes: the longest one --turns run may
                                     take. Over Settings' caps, kept with its name; off: no cap.
                                     --retries: how often a --turns run that crashed without an answer, or
                                     passed its time limit, is started again (none unless you say)
  pingpong agent start NAME --workspace REPO BRANCH
                                     the same, in a workspace of its own made first (see pingpong
                                     workspace new): a new branch and worktree for its task
  pingpong turns NAME COMMAND...     what such an agent's session runs: reads the messages typed in, runs
                                     COMMAND for each, says the answer as NAME; reports get no answer
  pingpong agent check               what an agent here would run, and what's missing for it (tmux,
                                     the agent's program, WSL on Windows), with how to get it; and which
                                     of the environment's secrets it's given
  pingpong agent model NAME MODEL    switch the model an agent runs on (/model @name MODEL in the chat)
  pingpong agent rename OLD NEW      give an agent a new name, and tell it so (/rename @old new in the chat)
  pingpong agent attach NAME         open the agent's own terminal in a tab (the same as clicking it
                                     under Agents in the window), on whichever machine it runs
  pingpong peek NAME [-n LINES]      what agent NAME's terminal shows now, on whichever machine it runs
                                     (-n: with that many lines of what scrolled past)
  pingpong build [--wait] COMMAND... run COMMAND here when it's its turn: one build at a time on this
                                     machine, or two when there is room for both, at low priority; you're told in your prompt when it's
                                     over (--wait: wait for it, and print the end of its log). For && or a
                                     pipe, give it in quotes as one: pingpong build 'cd x && make'
  pingpong build --drop ID           end a build that waits or runs here: your own (the user and the
                                     lead: any; whoever asked for it is told)
  pingpong builds                    the builds running and waiting here, in turn, and the last ones
  pingpong load [--for build|tests|light] [--json]
                                     how loaded each machine is (cores, load, free memory, swap, builds,
                                     big programs and whose), and where to work: here, on the machine
                                     named, or wait (about how long). Ask before heavy work. --for: what
                                     the work is (build unless given). Exit status: 0 here, 3 another
                                     machine, 4 wait
  pingpong workspace NAME [--base REF] [--window [BINARY]]
                                     in a git repository: a worktree at ~/build/REPO-NAME on branch
                                     NAME (from REF, or main), a settings folder of its own, and with
                                     --window a staging window on it (BINARY, or the worktree's debug
                                     build, or this pingpong)
  pingpong workspace new REPO BRANCH [--base B]
                                     a workspace for one task: branch BRANCH, made from B (else develop,
                                     else main or master), and its worktree at ~/build/REPONAME-BRANCH;
                                     prints the folder. A branch or folder that's there is refused. REPO:
                                     a path, or a name under ~/projects. Linux and WSL (on Windows, the
                                     repository is in WSL)
  pingpong workspace done BRANCH [REPO]
                                     remove that workspace's worktree and branch, with git's safe forms
                                     only: unsaved files, a branch not merged into what the repository
                                     has checked out, or a running program in the folder keep it, and it
                                     says why. pingpong merged BRANCH does this too, for a workspace
                                     made on this machine
  pingpong workspace list            the workspaces made, each with its folder, the agent working
                                     there (if one is), and whether its branch is merged

--from NAME, before the command, says who a message is from (an agent's is set for it). Options go
right after the command's first word or two: further on, they're taken as part of the text.

TAB is a tab's name (as on the tab), or its number from `pingpong list`.
In a Windows console, use `pp` in place of `pingpong` (pp list, pp run TAB ...): it comes with pingpong.";

/// The commands the help lists: each entry's word after "pingpong", in the help's order.
fn command_names() -> Vec<&'static str> {
    let mut out: Vec<&str> = Vec::new();
    for w in HELP.lines().filter_map(|l| l.strip_prefix("  pingpong ")).filter_map(|l| l.split_whitespace().next()) {
        let w = w.trim_end_matches(':');
        if w.chars().all(|c| c.is_ascii_lowercase() || c == '-') && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

/// `pingpong help COMMAND`: that command's entries in the help, each with the lines under it.
fn help_for(word: &str) -> Option<String> {
    let mut out = String::new();
    let mut taking = false;
    for l in HELP.lines() {
        if let Some(rest) = l.strip_prefix("  pingpong ") {
            taking = rest.split_whitespace().next().map(|w| w.trim_end_matches(':')) == Some(word);
        } else if !l.starts_with("   ") {
            taking = false;
        }
        if taking {
            out += l;
            out.push('\n');
        }
    }
    (!out.is_empty()).then_some(out)
}

/// How many letters to add, drop or change to make one word the other.
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for j in 0..b.len() {
            let here = row[j + 1];
            row[j + 1] = (prev + (ca != b[j]) as usize).min(row[j] + 1).min(here + 1);
            prev = here;
        }
    }
    row[b.len()]
}

/// What a mistyped command most likely meant: the commands within two letters of it, closest first.
fn meant(word: &str) -> String {
    let mut near: Vec<(usize, &str)> = command_names().into_iter().map(|c| (edits(word, c), c)).filter(|(d, _)| *d <= 2).collect();
    near.sort();
    match near.as_slice() {
        [] => String::new(),
        [(_, one)] => format!(" Did you mean pingpong {one}?"),
        [(_, a), (_, b), ..] => format!(" Did you mean pingpong {a} or pingpong {b}?"),
    }
}

/// Every machine's load, from the window; without one, this machine alone is looked at.
fn machines() -> Result<Vec<crate::load::Machine>, String> {
    let said = call("load", "", b"").or_else(|why| {
        crate::load::look(true);
        let settings = crate::config::Config::load().settings;
        let (l, age) = crate::load::here(&settings).ok_or("this machine's load can't be read")?;
        eprintln!("pingpong: only this machine is known: {why}");
        Ok::<String, String>(format!("here this-machine {}\n", crate::load::packed(&l, age)))
    })?;
    Ok(crate::load::read_machines(&said))
}

/// `pingpong load [--for build|tests|light] [--json]`.
fn load(words: &[String]) -> Result<(String, i32), String> {
    const FORM: &str = "pingpong load [--for build|tests|light] [--json]";
    let (mut work, mut json, mut words) = (crate::load::Work::Build, false, words.iter());
    while let Some(w) = words.next() {
        match w.as_str() {
            "--json" => json = true,
            "--for" => work = words.next().and_then(|w| crate::load::Work::read(w)).ok_or(FORM)?,
            _ => return Err(FORM.into()),
        }
    }
    Ok(crate::load::shown(&machines()?, work, json))
}

// An explicit refusal has already been explained in the chat. Distinguish
// it from losing contact with the window, including through the sandbox.
pub(crate) const REFUSED: &str = "message refused: ";
pub(crate) const SAY_REFUSED: i32 = 3;
pub(crate) const LIMITED: &str = "minute limit: ";
pub(crate) const SAY_LIMITED: i32 = 4;

/// The command line. Returns the exit status.
pub fn client(args: &[String]) -> i32 {
    let fail = |e: String| {
        eprintln!("pingpong: {e}");
        1
    };
    // what runs in the session of an agent in a sandbox; and in there, all but a few go out through it
    if args.first().is_some_and(|a| a == "sandbox-run") {
        return crate::sandbox::run(&args[1..]);
    }
    if crate::sandbox::inside() && !args.first().is_some_and(|a| ["turns", "help", "--help", "-h", "instructions", "env"].contains(&a.as_str())) {
        return crate::sandbox::forward(args);
    }
    // (its exit status is the advice)
    // (`second`: beside the build that runs)
    // (an agent's command has its name before it)
    let words = if args.first().is_some_and(|a| a == "--from") { args.get(2..).unwrap_or_default() } else { args };
    let beside = words.iter().map(String::as_str).eq(["build", "--room", "second"]);
    let room = beside || words.iter().map(String::as_str).eq(["build", "--room"]);
    if room || words.first().is_some_and(|a| a == "load") {
        return match if room { machines().map(|m| crate::load::room(&m, beside)) } else { load(&words[1..]) } {
            Ok((text, status)) => {
                print!("{text}");
                status
            }
            Err(e) => fail(e),
        };
    }
    let mut args: Vec<String> = args.to_vec();
    // (the words as given: build's command and workspace's options are its own, whatever they say)
    let raw = args.clone();
    let own_words = |verb: &str| -> Vec<String> { raw.iter().position(|a| a == verb).map(|i| raw[i + 1..].to_vec()).unwrap_or_default() };
    // options, wherever they are before the free text
    // --grid and -o are only pingpong screen's: elsewhere they could be words of a message
    let screen = args.iter().position(|a| a == "screen").is_some_and(|i| i == 0 || (i == 2 && args[0] == "--from"));
    let opening = args.iter().position(|a| a == "open").is_some_and(|i| i == 0 || (i == 2 && args[0] == "--from"));
    let ordering = args.iter().position(|a| a == "order").is_some_and(|i| i == 0 || (i == 2 && args[0] == "--from"));
    let mut take = |name: &str, with_value: bool| -> Option<String> {
        let i = args.iter().take(3).position(|a| a == name)?;
        args.remove(i);
        Some(if with_value && i < args.len() { args.remove(i) } else { String::new() })
    };
    let no_enter = take("--no-enter", false).is_some();
    // who a chat message is from: an agent's session has its name in PINGPONG_AGENT; nobody: the person
    // (inside an agent's tmux session, the session's name: it follows a rename)
    let from = take("--from", true).or_else(crate::chat::own_name).or_else(|| std::env::var("PINGPONG_AGENT").ok()).unwrap_or_default();
    let lines = take("-n", true);
    // (-n is a count of lines, for chat and peek: a word there is a slip, said, not ignored)
    if let Some(n) = lines.as_deref().filter(|n| n.parse::<usize>().is_err()) {
        return fail(format!("-n wants a number of lines, like -n 50, not '{n}'"));
    }
    // (pingpong chat --by NAME: whose lines; --from already says who is asking)
    let by = take("--by", true);
    let report = take("--file", true);
    // (screen's three options in any order: taking one moves the next into the first three words)
    let (mut grid, mut out_file, mut area) = (false, None, None);
    for _ in 0..3 {
        if screen {
            grid |= take("--grid", false).is_some();
            out_file = out_file.or_else(|| take("-o", true));
            area = area.or_else(|| take("--area", true));
        }
    }
    let on = if opening { take("--on", true) } else { None };
    // (pingpong order NAME --after ID TEXT: the order waits until that task is done)
    // (pingpong order NAME --now TEXT: typed into the agent at once, while it works too; the two in
    // either order: taking one moves the next into the first three words)
    // (--priority high|normal|low; --needs WHAT, for the agent called any: whoever can do WHAT)
    let (mut after, mut now, mut priority, mut needs) = (None, false, None, None);
    for _ in 0..4 {
        if ordering {
            priority = priority.or_else(|| take("--priority", true));
            needs = needs.or_else(|| take("--needs", true));
            after = after.or_else(|| take("--after", true));
            now |= take("--now", false).is_some();
        }
    }
    if now && priority.is_some() {
        return fail("--now or --priority, not both: an urgent order goes before all of them".into());
    }
    let priority = match priority.as_deref().map(crate::schedule::Priority::read) {
        Some(None) => return fail("--priority is high, normal or low".into()),
        given => given.flatten().unwrap_or(crate::schedule::Priority::Normal),
    };
    if now && after.is_some() {
        return fail("--now or --after, not both: one goes at once, the other waits".into());
    }
    if let Some(id) = after.as_deref().filter(|id| !crate::chat::looks_like_id(id)) {
        return fail(format!("--after wants a task's id, like desk-18ee235d490f54cc-77 (pingpong tasks lists them), not '{id}'"));
    }
    let quiet = take("--quiet", true).and_then(|v| v.parse::<f64>().ok()).unwrap_or(1.5);
    let timeout_given = take("--timeout", true).and_then(|v| v.parse::<f64>().ok());
    let timeout = timeout_given.unwrap_or(120.0);
    let json = take("--json", false).is_some();
    let verb = args.first().map(String::as_str).unwrap_or("help");
    let tab = args.get(1).cloned().unwrap_or_default();
    let rest = args.iter().skip(2).cloned().collect::<Vec<_>>().join(" ");
    let need_tab = |what: &str| if tab.is_empty() { Err(format!("which tab? ({what})")) } else { Ok(()) };
    let need_agent = |what: &str| if tab.is_empty() { Err(format!("which agent? ({what}; pingpong status lists them)")) } else { Ok(()) };
    // pingpong wait NAME: until NAME next says something or closes a task (exit 1 when it doesn't in
    // time); asks the window every second and a half, so the window never spins on it
    if verb == "wait" {
        if tab.is_empty() {
            return fail("pingpong wait NAME [--timeout SECONDS]".into());
        }
        let limit = Duration::from_secs_f64(timeout_given.unwrap_or(600.0).max(0.0));
        let started = Instant::now();
        let mut mark = match call("wait", &tab, b"") {
            Ok(n) => n.trim().to_string(),
            Err(e) => return fail(e),
        };
        loop {
            std::thread::sleep(Duration::from_millis(1500));
            match call("wait", &tab, mark.as_bytes()) {
                Ok(text) => {
                    let (len, heard) = text.split_once('\n').unwrap_or((text.as_str(), ""));
                    if !heard.trim().is_empty() {
                        print!("{heard}");
                        return 0;
                    }
                    mark = len.trim().to_string();
                }
                Err(e) => return fail(e),
            }
            if started.elapsed() >= limit {
                eprintln!("pingpong: {tab} said nothing and closed no task in {} s", limit.as_secs());
                return 1;
            }
        }
    }
    // pingpong listen NAME: the next message for NAME (asks every second and a half; the asking is
    // what keeps NAME on the window's list of agents)
    if verb == "listen" {
        let name = if tab.is_empty() { from.clone() } else { tab.clone() };
        if name.is_empty() {
            return fail("pingpong listen NAME [--timeout SECONDS]".into());
        }
        let limit = timeout_given.map(|t| Duration::from_secs_f64(t.max(0.0)));
        let started = Instant::now();
        loop {
            match call("listen", &name, b"") {
                Ok(text) if !text.trim().is_empty() => {
                    print!("{text}");
                    return 0;
                }
                Ok(_) => {}
                Err(e) => return fail(e),
            }
            if limit.is_some_and(|l| started.elapsed() >= l) {
                eprintln!("pingpong: nothing for {name} in {} s", limit.unwrap_or_default().as_secs());
                return 1;
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
    }
    let result = match verb {
        "help" | "--help" | "-h" if tab.is_empty() => Ok(HELP.to_string() + "\n"),
        // pingpong help COMMAND: only that command's part of the help
        "help" | "--help" | "-h" => help_for(&tab).ok_or_else(|| format!("there's no '{tab}' command.{} The commands: {}", meant(&tab), command_names().join(", "))),
        // (compiled in: the same text the window gives a new agent)
        "instructions" if tab == "--changes" => Ok(crate::instructions::INSTRUCTION_CHANGES.iter().map(|(v, t)| format!("version {v}: {t}\n")).collect::<String>() + &format!("(version 1: the text when versions began; now version {})\n", crate::instructions::INSTRUCTIONS_VERSION)),
        // (TOPIC: one section; Claude Code sets CLAUDECODE in its sessions, so the text fits the program)
        "instructions" => crate::instructions::instructions_shown(if from.is_empty() { "NAME" } else { &from }, &tab, std::env::var_os("CLAUDECODE").is_some()),
        // what this machine has and lacks, for an agent: worked out here, in the agent's own shell
        "env" => Ok(crate::instructions::env_card()),
        "--version" | "-V" => Ok(format!("pingpong {}\n", env!("CARGO_PKG_VERSION"))),
        "list" => call(verb, "", b""),
        "status" if json => call(verb, "", b"json"),
        // (then the machines' load, and why the next build waits, if it does)
        "status" => call(verb, "", b"").map(|text| {
            let machines = call("load", "", b"").map(|said| crate::load::rows(&crate::load::read_machines(&said))).unwrap_or_default();
            format!("{text}Machines (pingpong load says where to work)\n{machines}{}", crate::tools::next_held())
        }),
        // pingpong tasks [--agent NAME] [--stuck] [--json]: the open tasks (options in any order)
        "tasks" => {
            let mut words: Vec<String> = Vec::new();
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "--agent" => match it.next() {
                        Some(name) => words.push(format!("agent {name}")),
                        None => return fail("pingpong tasks --agent NAME: whose?".into()),
                    },
                    "--stuck" => words.push("stuck".into()),
                    "--json" => words.push("json".into()),
                    "--request" => match it.next() {
                        Some(id) => words.push(format!("request {id}")),
                        None => return fail("pingpong tasks --request ID: which task's request?".into()),
                    },
                    other => return fail(format!("pingpong tasks takes --agent NAME, --request ID, --stuck and --json, not {other}")),
                }
            }
            if json {
                words.push("json".into());
            }
            call(verb, "", words.join("\n").as_bytes())
        }
        // pingpong task ID [--json]: one task's story (read-only)
        "task" if tab.is_empty() || tab.starts_with('-') => Err("pingpong task ID: which task? (pingpong tasks lists the open ones with their ids)".to_string()),
        "task" => call(verb, "", format!("{tab}{}", if json { "\njson" } else { "" }).as_bytes()),
        // (its --by isn't chat's)
        "stats" => crate::stats::client(&own_words("stats"), json),
        // pingpong search WORDS [--board]: the matching chat lines (or the board's posts)
        "search" => {
            let words: Vec<&String> = args[1..].iter().filter(|a| *a != "--board").collect();
            let board = args[1..].iter().any(|a| a == "--board");
            call("search", if board { "board" } else { "" }, words.iter().map(|w| w.as_str()).collect::<Vec<_>>().join(" ").as_bytes())
        }
        "asks" => call("asks", "", b""),
        // pingpong done [ID] SUMMARY / pingpong failed [ID] WHY: an agent closes a task (the one with that id, or its only open one)
        // pingpong blocked [ID] WHY: the task stays open, marked blocked, and whoever gave it is told
        // claims, the merge queue, reminders, dropping a task: the window works them out (the words
        // go a line each, so a branch or an id stays one word)
        "claim" | "unclaim" | "claims" | "ready" | "queue" | "merged" | "sendback" | "remind" | "every" | "drop" | "dismiss" | "reassign" | "needs" => {
            let mut words: Vec<String> = args[1..].to_vec();
            if json {
                words.push("--json".into());
            }
            // (files named one after another are each claimed; what follows them is the note. Where they
            // are is worked out here: the window may be on Windows, and the files in WSL)
            if matches!(verb, "claim" | "unclaim") {
                let anyway = words.iter().any(|w| w == "--anyway");
                words.retain(|w| w != "--anyway");
                if words.first().is_some_and(|w| !w.trim().is_empty()) {
                    let cwd = std::env::current_dir().unwrap_or_default();
                    let more = if verb == "claim" { words[1..].iter().take_while(|w| cwd.join(w.as_str()).is_file()).count() } else { 0 };
                    let mut repo = String::new();
                    for w in &mut words[..=more] {
                        (*w, repo) = crate::claims_files::area(w, &cwd.display().to_string());
                    }
                    if verb == "claim" {
                        words.insert(0, format!("@files={}:{repo}", more + 1));
                    }
                }
                if anyway {
                    words.push("--anyway".into());
                }
            }
            // (a repository with .pingpong-checks runs its command on ready, in a worktree of its own)
            let repo = crate::checks::repo_root(&std::env::current_dir().unwrap_or_default());
            if verb == "ready" {
                if let Some(dir) = &repo {
                    if let Some(path) = crate::checks::file(dir) {
                        let text = match std::fs::read_to_string(&path) {
                            Ok(t) => t,
                            Err(e) => return fail(format!("{}: {e}", path.display())),
                        };
                        let Some(cmd) = crate::checks::command(&text) else {
                            return fail(format!("{} is empty: put the command that checks a branch in it, like \"cargo test\"", path.display()));
                        };
                        if words.len() >= 2 {
                            // (the full commit id: what the checks ran on is what a review later shows,
                            // even if HEAD has moved or the short id has become ambiguous)
                            if let Some(id) = crate::checks::resolve(dir, &words[1]) {
                                words[1] = id;
                            }
                            let outcome = crate::checks::run(dir, &words[1], &cmd);
                            words.truncate(2);
                            words.push(crate::checks::summary(&outcome));
                        }
                    }
                }
            }
            if let Some(dir) = &repo {
                words.push(format!("@repo={}", dir.display()));
            }
            let said = call("tools", verb, format!("{from}\n{}", words.join("\n")).as_bytes());
            // (merged: the branch's workspace goes too, when it was made on this machine and nothing keeps it)
            match (verb, &said) {
                ("merged", Ok(text)) => {
                    let branch = text.split_whitespace().next().unwrap_or("").to_string();
                    Ok(match crate::tools::workspaces_run("done-if-any", &[&branch], None) {
                        Ok(gone) => text.clone() + &gone,
                        Err(why) => format!("{text}Its workspace is kept: {why}\n"),
                    })
                }
                _ => said,
            }
        }
        "done" | "failed" | "blocked" if args[1..].iter().any(|a| a == "--help" || a == "-h") => {
            help_for(verb).ok_or_else(|| format!("pingpong {verb}: there's no help for it (pingpong help)"))
        }
        "done" | "failed" | "blocked"
            if args.get(1).is_some_and(|w| w.starts_with('-') && !(verb == "done" && ["--no-report", "--tests", "--results", "--unverified"].contains(&w.as_str()))) =>
        {
            Err(format!("pingpong {verb}: {} is not an option, so nothing was closed (pingpong help {verb})", args.get(1).map(String::as_str).unwrap_or_default()))
        }
        "done" | "failed" | "blocked" if from.is_empty() => Err(format!("pingpong {verb} is for an agent with a task (--from NAME)")),
        "done" | "failed" | "blocked" => {
            let said = if verb == "done" { crate::report::done(&args[1..], &from) } else { call("close-task", verb, format!("{from}\n{}", args[1..].join(" ")).as_bytes()) };
            // (which files it changed, now: later git shows what has become of them since)
            if let (Ok(said), "done" | "failed") = (&said, verb) {
                crate::changes::keep(said);
            }
            said
        }
        // what the agents used and what it cost: read here, on their machine (its --by isn't chat's)
        "cost" => crate::cost::client(&own_words("cost"), &from, json),
        // which files each task's agent changed: worked out here, on the agent's machine
        "changes" => crate::changes::client(&args[1..], &from, json),
        // (a link, or a file that's there, is opened on the other machine; anything else names a saved connection)
        "open" if crate::clip::safe_url(&tab) || tab.contains("://") || local_file(&tab).is_some() => {
            let what = local_file(&tab).map(|p| p.display().to_string()).unwrap_or_else(|| tab.clone());
            call("open-on", "", format!("{from}\n{}\n{what}", on.clone().unwrap_or_default()).as_bytes())
        }
        "open" => need_tab("pingpong open NAME").and_then(|_| call("open", &args[1..].join(" "), b"")),
        "clip" if args.len() == 1 => call("clip", "get", from.as_bytes()).map(|t| if t.ends_with('\n') { t } else { t + "\n" }),
        "clip" => {
            let mut text = args[1..].join(" ");
            let read = if text == "-" {
                text.clear();
                std::io::stdin().read_to_string(&mut text).map(|_| ()).map_err(|e| e.to_string())
            } else {
                Ok(())
            };
            read.and_then(|_| call("clip", "set", format!("{from}\n{text}").as_bytes()))
        }
        "close" | "log" => need_tab(&format!("pingpong {verb} TAB")).and_then(|_| call(verb, &tab, b"")),
        "read" => need_tab("pingpong read TAB").and_then(|_| call("read", &tab, lines.unwrap_or_default().as_bytes())),
        // (a file that's there is shared; anything else names a tab, as it always did)
        "send" if local_file(&tab).is_some() => {
            let path = local_file(&tab).unwrap_or_default();
            call("file", "", format!("{from}\n{}\n{rest}", path.display()).as_bytes())
        }
        "send" => need_tab("pingpong send TAB TEXT").and_then(|_| {
            let mut text = rest.into_bytes();
            if !no_enter {
                text.push(b'\r');
            }
            call("send", &tab, &text)
        }),
        "say" if args == ["say", "--stdin"] => {
            let mut text = String::new();
            let reply = std::io::stdin().read_to_string(&mut text).map_err(|e| e.to_string()).and_then(|_| call("post", "say", format!("{from}\n\n{text}").as_bytes()));
            if let Err(e) = &reply && (e.starts_with(REFUSED) || e.starts_with(LIMITED)) {
                eprintln!("pingpong: {e}");
                return if e.starts_with(LIMITED) { SAY_LIMITED } else { SAY_REFUSED };
            }
            reply
        }
        "say" if report.is_some() => match report.as_deref().and_then(local_file) {
            Some(path) => call("report", "", format!("{from}\n{}\n{}", path.display(), args[1..].join(" ")).as_bytes()),
            None => Err(format!("{}: there's no such file", report.unwrap_or_default())),
        },
        "say" => call("post", "say", format!("{from}\n\n{}", args[1..].join(" ")).as_bytes()),
        "order" => need_agent("pingpong order NAME TEXT").and_then(|_| {
            let to = match needs.as_deref().map(crate::schedule::read_needs) {
                Some(_) if tab != "any" => return Err("--needs picks the agent: pingpong order any --needs edits,images TEXT".into()),
                Some(needs) => format!("any {}", needs?.join(",")),
                None => tab.clone(),
            };
            // (an order without words stays one: refused, not sent as a priority alone)
            let rest = if rest.trim().is_empty() { rest } else { priority.text(&rest) };
            let text = after.as_deref().map(|id| crate::chat::after_text(id, &rest)).unwrap_or(rest);
            let text = if now { crate::chat::urgent_text(&text) } else { text };
            call("post", "order", format!("{from}\n{to}\n{text}").as_bytes())
        }),
        "stop" | "kill" => need_agent(&format!("pingpong {verb} NAME")).and_then(|_| call("post", verb, format!("{from}\n{tab}\n").as_bytes())),
        // pingpong ask QUESTION -- CHOICE...: the question, then a choice an argument (none: free text)
        "ask" if from.is_empty() => Err("pingpong ask is for an agent to ask you something (--from NAME)".into()),
        "ask" => {
            let words = &args[1..];
            let (question, choices) = match words.iter().position(|w| w == "--") {
                Some(i) => (words[..i].join(" "), words[i + 1..].to_vec()),
                None => (words.join(" "), Vec::new()),
            };
            if question.trim().is_empty() {
                Err("pingpong ask \"the question\" -- CHOICE CHOICE... (no choices: answered in free text)".into())
            } else {
                call("post", "ask", format!("{from}\nyou\n{}", crate::chat::ask_text(&question, &choices)).as_bytes())
            }
        }
        // pingpong root COMMAND...: one command as root, run through sudoplz once the user says yes to it
        // pingpong root-answer ID run|refuse "why": the lead, for the user, once they've had their time
        // (inside an agent's own tmux session, --from can't name another agent: the asker can't pass as the lead)
        "root-answer" | "root" if crate::chat::own_name().is_some_and(|own| own != from) => Err(format!("in {}'s session, --from must be {} (it was {from})", crate::chat::own_name().unwrap_or_default(), crate::chat::own_name().unwrap_or_default())),
        "root-answer" => match (args.get(1), args.get(2)) {
            (Some(id), Some(choice)) => call("root-lead", id, format!("{from}\n{choice}\n{}", args[3..].join(" ")).as_bytes()),
            _ => Err("pingpong root-answer ID run|refuse \"why\" (the lead, for the user, after the wait)".into()),
        },
        // (a staging window only: set the lead, for testing; the real one takes /lead @NAME in the chat box)
        "lead" => call("lead", &tab, b""),
        "root" if from.is_empty() => Err("pingpong root is for an agent, to ask the user for one root command (--from NAME)".into()),
        "root" => {
            let words = &args[1..];
            let here = std::env::current_dir().unwrap_or_default().display().to_string();
            let rule = crate::rules::Rules::of(&[&here]).root(&from);
            match rule {
                Some(v) if v.who == crate::rules::Who::Nobody => Err(format!("the rules let nobody run a root command here ({}): nothing was asked", v.why)),
                // (whose yes it takes goes first, in a word no command can have in front: it starts with a -)
                rule => crate::chat::root_words(words).and_then(|_| call("root", &from, format!("{}{}", rule.map_or(String::new(), |v| format!("--{}\n", v.who)), words.join("\n")).as_bytes())),
            }
        }
        "model" if from.is_empty() => Err("pingpong model is for an agent to say what it runs on (--from NAME)".into()),
        "model" => call("post", "model", format!("{from}\n{from}\n{}", args[1..].join(" ")).as_bytes()),
        "caps" if tab == "set" && from.is_empty() => Err("pingpong caps set is for an agent to say what it can do (--from NAME)".into()),
        "caps" if tab == "set" => crate::caps::declared_text(&args[2..]).and_then(|text| call("caps", &from, text.as_bytes())),
        "caps" => call("caps", "", format!("{}\n{}", tab.trim_start_matches('@').to_lowercase(), if json { "json" } else { "" }).as_bytes()),
        "chat" => {
            // (-n and --by in any order: whichever wasn't among the first words is still here)
            let (mut lines, mut by) = (lines, by);
            let mut it = args[1..].iter();
            while let Some(a) = it.next() {
                match a.as_str() {
                    "-n" => match it.next() {
                        Some(n) if n.parse::<usize>().is_ok() => lines = Some(n.clone()),
                        other => return fail(format!("pingpong chat -n wants a number of lines, like -n 50, not {}", other.map(|o| format!("'{o}'")).unwrap_or_else(|| "nothing".into()))),
                    },
                    "--by" => by = it.next().cloned(),
                    other => return fail(format!("pingpong chat takes -n LINES and --by NAME, not {other}")),
                }
            }
            call("chat", &from, format!("{}\n{}", lines.unwrap_or_default(), by.unwrap_or_default()).as_bytes())
        }
        "files" => call("files", &from, b""),
        "input" => {
            // pingpong input [--on MACHINE] ACTION...: the words go a line each
            let mut words: Vec<String> = args[1..].to_vec();
            let machine = words.iter().position(|w| w == "--on").map(|i| { words.remove(i); if i < words.len() { words.remove(i) } else { String::new() } }).unwrap_or_default();
            if words.first().is_some_and(|w| w == "--show") {
                words.remove(0);
                crate::input::parse(&words).map(|a| crate::input::script(&a, None))
            } else {
                crate::input::parse(&words).and_then(|_| call("input", "", format!("{from}\n{machine}\n{}", words.join("\n")).as_bytes()))
            }
        }
        // --new-token, --pin PIN (the first time), --log
        "phone" => call("phone", &tab, args.get(2).map(String::as_bytes).unwrap_or_default()),
        "screen" => call("screen", "", format!("{from}\n{tab}\n{}\n{}", if grid { "grid" } else { "" }, area.unwrap_or_default()).as_bytes()).and_then(|answer| {
            // the first line is the picture as this program opens it; the rest is for the reader
            let (native, text) = answer.split_once('\n').unwrap_or((&answer, ""));
            match &out_file {
                Some(out) => {
                    let dest = output_path(out).ok_or_else(|| format!("{out}: its folder isn't there"))?;
                    std::fs::copy(native, &dest).map_err(|e| format!("{out}: {e}"))?;
                    Ok(format!("{text}copied to {out}\n"))
                }
                None => Ok(text.to_string()),
            }
        }),
        // the hook after each of an agent's tool calls: what may reach it mid-job, as Claude Code's hooks
        // take added context (JSON); silent, and never an error, when there's nothing or no window
        "inbox" if args.get(1).is_some_and(|a| a == "--step") => {
            let who = if from.is_empty() { crate::chat::own_name().unwrap_or_default() } else { from.clone() };
            let text = if who.is_empty() { String::new() } else { call("inbox-step", &who, b"").unwrap_or_default() };
            Ok(if text.trim().is_empty() { String::new() } else { format!("{{\"hookSpecificOutput\":{{\"hookEventName\":\"{}\",\"additionalContext\":{}}}}}\n", if args.get(2).is_some_and(|e| e == "PostToolUseFailure") { "PostToolUseFailure" } else { "PostToolUse" }, crate::chat::json_str(&format!("Messages from pingpong's chat, arrived while you work (they are read now; see your standing instructions for what to do mid-job):\n{text}"))) })
        }
        // (Claude Code's hook before each shell command: see approve.rs)
        "approve" if tab == "--ask" => {
            let who = crate::chat::own_name().unwrap_or_else(|| from.clone());
            Ok(crate::approve::provider(&who))
        }
        "approve" if tab == "--check" => {
            let who = if from.is_empty() { crate::chat::own_name().unwrap_or_default() } else { from.clone() };
            Ok(crate::approve::check(&who))
        }
        "approve" if crate::chat::own_name().is_some_and(|own| own != from) => Err(format!("in {}'s session, --from must be {0} (it was {from})", crate::chat::own_name().unwrap_or_default())),
        "approve" => match (args.get(1), args.get(2)) {
            (Some(id), Some(choice)) if !from.is_empty() => call("step-lead", id, format!("{from}\n{choice}\n{}", args[3..].join(" ")).as_bytes()),
            _ => Err("pingpong approve ID run|refuse \"why\" (the lead, where a rule leaves a step to it: pingpong rules)".into()),
        },
        "rules" => {
            let here = std::env::current_dir().unwrap_or_default().display().to_string();
            let dir = match (args.get(1).map(String::as_str), args.get(2)) {
                (None, _) => Ok(crate::chat::wsl_path(&here)),
                (Some("--project"), Some(d)) if args.len() == 3 => Ok(crate::claims_files::whole(d, &crate::chat::wsl_path(&here))),
                _ => Err("pingpong rules [--project DIR]: who says yes to what there".to_string()),
            };
            dir.map(|d| crate::rules::shown(&crate::rules::Rules::of(&[&d]), &from, &crate::config::Config::load().settings.approve_steps))
        }
        "inbox" if from.is_empty() => Err("pingpong inbox is for an agent: whose? (--from NAME)".into()),
        "inbox" => call("inbox", &from, b""),
        "board" => match tab.as_str() {
            // (the unread counts are the asker's)
            "" | "--all" => call("board", &from, tab.as_bytes()),
            // the forum: a word, then its parts as lines (text from standard input with -)
            "read" | "post" | "reply" | "category" | "pin" | "unpin" | "close" | "open" | "edit" | "delete" | "rename" | "move" | "watch" | "unwatch" | "watching" | "who" => {
                let mut rest: Vec<String> = args[2..].to_vec();
                // (post --under THREAD: the new thread sits under that one)
                let mut under: Vec<String> = Vec::new();
                if tab == "post" {
                    if let Some(i) = rest.iter().position(|w| w == "--under") {
                        if i + 1 >= rest.len() {
                            return fail("pingpong board post CATEGORY \"title\" \"text\" --under THREAD".into());
                        }
                        under = vec!["--under".to_string(), rest[i + 1].clone()];
                        rest.drain(i..i + 2);
                    }
                }
                let fields: Vec<String> = match tab.as_str() {
                    "post" if rest.len() >= 2 => {
                        let mut body = rest[2..].join(" ");
                        if body == "-" {
                            body.clear();
                            let _ = std::io::stdin().read_to_string(&mut body);
                        }
                        under.iter().cloned().chain([rest[0].clone(), rest[1].clone(), body]).collect()
                    }
                    "post" => return fail("pingpong board post CATEGORY \"title\" \"text\"".into()),
                    "reply" if !rest.is_empty() => {
                        let mut body = rest[1..].join(" ");
                        if body == "-" {
                            body.clear();
                            let _ = std::io::stdin().read_to_string(&mut body);
                        }
                        vec![rest[0].clone(), body]
                    }
                    "reply" => return fail("pingpong board reply THREAD \"text\"".into()),
                    "edit" if rest.len() >= 2 => {
                        let mut body = rest[1..].join(" ");
                        if body == "-" {
                            body.clear();
                            let _ = std::io::stdin().read_to_string(&mut body);
                        }
                        vec![rest[0].clone(), body]
                    }
                    "edit" => return fail("pingpong board edit POST \"the new text\"".into()),
                    "move" if rest.len() == 1 || rest.first().is_some_and(|w| w.starts_with("--")) => return fail("pingpong board move THREAD CATEGORY, board move THREAD --under PARENT, or board move THREAD --top".into()),
                    "rename" | "move" if rest.len() >= 2 => vec![rest[0].clone(), rest[1..].join(" ")],
                    "category" => vec![rest.join(" ")],
                    _ => rest,
                };
                call("forum", &tab, format!("{from}\n{}", fields.join("\n")).as_bytes())
            }
            "add" | "rule" | "set" => {
                let mut text = rest.clone();
                if tab == "set" && rest == "-" {
                    text.clear();
                    let _ = std::io::stdin().read_to_string(&mut text);
                }
                // (add: the window puts the line under what's there, in one step)
                call("post", match tab.as_str() { "add" => "board-add", "rule" => "board-rule", _ => "board" }, format!("{from}\n\n{text}").as_bytes())
            }
            // (a word board doesn't know: which one, and the nearest it does)
            other => {
                let words = ["read", "post", "reply", "category", "pin", "unpin", "close", "open", "edit", "delete", "rename", "move", "watch", "unwatch", "watching", "add", "rule", "set"];
                let near = words.iter().filter(|w| edits(other, w) <= 2).min_by_key(|w| edits(other, w)).map(|w| format!(" Did you mean pingpong board {w}?")).unwrap_or_default();
                Err(format!("pingpong board has no '{other}'.{near} It takes: {} (pingpong help board tells more)", words.join(", ")))
            }
        },
        // what runs in the session of an agent that is a program run once per message
        "turns" => {
            let words = own_words("turns");
            return match words.split_first() {
                Some((name, command)) if crate::chat::good_name(name) => crate::turns::run(name, command),
                _ => fail("pingpong turns NAME COMMAND...: each message for NAME is one run of COMMAND with the message as its last argument; what it prints is said in the chat as NAME".into()),
            };
        }
        // what runs beside an agent that has a memory or process cap
        "limits" => return crate::limits::client(&own_words("limits")),
        "agents" => Ok(crate::chat::agents().iter().map(|a| format!("{a}\n")).collect()),
        // an agent's notebook: kept on its own machine, beside the settings (no window needed)
        "note" => crate::chat::note(&crate::chat::notes_dir(), &from, &args[1..], &chrono::Local::now().format("%-d %b %H:%M").to_string()),
        "notes" => {
            if from.is_empty() {
                Err("a notebook is an agent's: run pingpong notes in an agent's session (or with --from NAME)".into())
            } else {
                let notes = crate::chat::notes_shown(&crate::chat::notes_dir(), &from, tab == "--handed");
                // handed back after a compaction or a restart: with where it stood, which it didn't have to write down
                Ok(if tab == "--handed" { notes + &handed_state(&from, call("tasks", "", format!("agent {from}").as_bytes()).ok(), git_state()) } else { notes })
            }
        }
        // the audit log: every Claude Code tool call of an agent (written by its hook), read back here;
        // no window needed (the log is beside the settings)
        "audit" => {
            let usage = "pingpong audit [NAME] [--since 2h] [--task ID]";
            let words = &args[1..];
            if words.iter().any(|w| w == "--record") {
                if words.len() != 1 {
                    return fail("pingpong audit --record reads a tool hook's JSON from standard input and takes no other words".into());
                }
                let agent = if from.is_empty() { "unknown".to_string() } else { from.clone() };
                let mut text = String::new();
                if let Err(e) = std::io::stdin().read_to_string(&mut text) {
                    return fail(format!("reading the tool hook's JSON from standard input: {e}"));
                }
                let task = crate::audit::open_task_id(&agent);
                let now = crate::chat::now();
                let noted = crate::audit::record_hook(&text, &agent, &task, now, &crate::audit::audit_path());
                // (a file it wrote: the window tells who else is on it)
                if let (Ok(true), Some((_, path)), false) = (noted.as_ref().map(|e| e.ok), crate::claims_files::written(&text), from.is_empty()) {
                    // (on Windows the agents, and their temporary folder, are WSL's)
                    let temp = if cfg!(windows) { "/tmp".into() } else { std::env::temp_dir() };
                    if !std::path::Path::new(&path).starts_with(temp) {
                        let at = crate::claims_files::place(&path);
                        let _ = call("wrote", &from, format!("{task}\n{}\n{}\n{}", at.repo, at.copy, at.path).as_bytes());
                    }
                }
                noted.map(|_| String::new())
            } else {
                let (mut name, mut since, mut task): (Option<String>, Option<u64>, Option<String>) = (None, None, None);
                let mut it = words.iter();
                while let Some(a) = it.next() {
                    match a.as_str() {
                        "--since" => match it.next() {
                            Some(v) => match crate::chat::parse_span(v) {
                                Some(secs) => since = Some(secs),
                                None => return fail(format!("pingpong audit --since wants a span like 2h, 30m or 90s, not '{v}'")),
                            },
                            None => return fail(format!("{usage}: --since wants a span like 2h, 30m or 90s")),
                        },
                        "--task" => match it.next() {
                            Some(v) => task = Some(v.clone()),
                            None => return fail(format!("{usage}: --task wants a task id")),
                        },
                        w if w.starts_with('-') => return fail(usage.into()),
                        _ if name.is_some() => return fail(usage.into()),
                        w => name = Some(w.to_string()),
                    }
                }
                crate::audit::query(&crate::audit::audit_path(), name.as_deref(), since, task.as_deref(), crate::chat::now()).map(|entries| crate::audit::shown(&entries))
            }
        }
        // what an agent's terminal shows now: here straight from tmux, or through the window from the
        // machine it runs on (--here: only this machine, as the window asks the other one)
        "peek" => {
            let words = own_words("peek");
            let here = words.iter().any(|w| w == "--here");
            let name = words.iter().find(|w| !w.starts_with('-') && w.parse::<u32>().is_err()).map(|w| w.trim_start_matches('@').to_lowercase()).unwrap_or_default();
            let n = words.iter().position(|w| w == "-n").and_then(|i| words.get(i + 1)).map(String::as_str).or(lines.as_deref());
            match crate::tools::peek_lines(n) {
                Err(e) => Err(e),
                Ok(_) if !crate::chat::good_name(&name) => Err("pingpong peek NAME [-n LINES]: what NAME's terminal shows now (-n: with that many lines of what scrolled past)".into()),
                Ok(n) if crate::chat::agents().contains(&name) => crate::tools::peek_local(&name, n),
                Ok(_) if here => Err(format!("there's no agent called {name} on this machine")),
                Ok(n) => call("peek", &name, n.map(|n| n.to_string()).unwrap_or_default().as_bytes()),
            }
        }
        // one build at a time on this machine: in turn, and who asked is told when it's over
        "build" => {
            let words = own_words("build");
            match words.first().map(String::as_str) {
                Some("--held") => crate::tools::build_held(words.get(1).map(String::as_str).unwrap_or("")),
                Some("--done") => crate::tools::build_done(words.get(1).map(String::as_str).unwrap_or("")),
                Some("--drop") => crate::tools::build_drop(&from, words.get(1).map(String::as_str).unwrap_or(""), || call("lead-name", "", b"").unwrap_or_default().trim().to_string()),
                Some("--list") => Ok(crate::tools::builds_shown()),
                _ => {
                    let wait = words.first().is_some_and(|w| w == "--wait");
                    let command = crate::tools::command_text(&words[usize::from(wait)..]);
                    let dir = std::env::current_dir().unwrap_or_default();
                    match machines().ok().as_deref().and_then(crate::load::refused) {
                        Some(why) if !command.is_empty() => Err(why),
                        _ => crate::tools::build(&from, &dir, &command, wait),
                    }
                }
            }
        }
        "builds" => Ok(crate::tools::builds_shown()),
        // a workspace per task: new REPO BRANCH [--base B], done BRANCH [REPO], list (see tools::WORKSPACES_SCRIPT)
        "workspace" if matches!(tab.as_str(), "new" | "done" | "list") => {
            let words = own_words("workspace");
            let base = words.iter().position(|w| w == "--base").and_then(|i| words.get(i + 1)).cloned().unwrap_or_default();
            let plain: Vec<&str> = words.iter().enumerate().filter(|(i, w)| !w.starts_with("--") && (*i == 0 || words[i - 1] != "--base")).map(|(_, w)| w.as_str()).collect();
            let at = |i: usize| plain.get(i).copied().unwrap_or("");
            match tab.as_str() {
                "new" => crate::tools::workspace_new(at(1), at(2), &base).map(|p| p + "\n"),
                "done" if at(1).is_empty() => Err("pingpong workspace done BRANCH [REPO]: which branch's workspace?".into()),
                "done" => crate::tools::workspaces_run("done", &[at(1), at(2)], None),
                _ => crate::tools::workspaces_run("list", &[], None),
            }
        }
        // a worktree, its own settings folder, and (--window) a staging window on it
        "workspace" => {
            let words = own_words("workspace");
            let value = |flag: &str| words.iter().position(|w| w == flag).map(|i| words.get(i + 1).filter(|v| !v.starts_with("--")).cloned().unwrap_or_default());
            let base = value("--base").unwrap_or_default();
            let window = value("--window");
            let name = words.iter().enumerate().find(|(i, w)| !w.starts_with("--") && (*i == 0 || !matches!(words[i - 1].as_str(), "--base" | "--window"))).map(|(_, w)| w.clone()).unwrap_or_default();
            crate::tools::workspace(&std::env::current_dir().unwrap_or_default(), &name, &base, window.as_deref())
        }
        "role" => {
            let words = own_words("role");
            let value = |flag: &str| words.iter().position(|w| w == flag).and_then(|i| words.get(i + 1)).cloned();
            match (words.first().map(String::as_str), words.get(1)) {
                (Some("list"), _) => Ok(crate::chat::roles_shown(&crate::chat::roles())),
                (Some("drop"), Some(name)) => crate::chat::role_drop(name).map(|_| format!("dropped the role {name}\n")),
                (Some("save"), Some(name)) if !name.starts_with("--") => {
                    let brief = match (value("--brief"), value("--brief-file")) {
                        (Some(_), Some(_)) => return fail("--brief or --brief-file, not both".into()),
                        (Some(text), None) => text,
                        (None, Some(file)) => match local_file(&file).map(std::fs::read_to_string) {
                            Some(Ok(text)) => text.trim().to_string(),
                            _ => return fail(format!("{file}: there's no such file to read the brief from")),
                        },
                        (None, None) => String::new(),
                    };
                    let (run, turns) = (value("--run").unwrap_or_default(), value("--turns").unwrap_or_default());
                    if !run.is_empty() && !turns.is_empty() {
                        return fail("--run or --turns, not both".into());
                    }
                    let Some(dir) = value("--dir").filter(|d| !d.is_empty()) else {
                        return fail("pingpong role save ROLE --dir DIR ...: which folder does it work in?".into());
                    };
                    let permissions = ["--bypass", "--ask"].into_iter().find(|f| words.iter().any(|w| w == f)).map(|f| f.trim_start_matches('-').to_string()).unwrap_or_default();
                    crate::chat::role_save(crate::chat::Role { name: name.clone(), dir, run, turns, permissions, brief }).map(|_| format!("saved the role {name} (pingpong agent start NAME --role {name} starts one)\n"))
                }
                _ => Err("pingpong role save ROLE --dir DIR [--run \"COMMAND\" | --turns \"COMMAND\"] [--bypass | --ask] [--brief TEXT | --brief-file FILE], pingpong role list, or pingpong role drop ROLE".into()),
            }
        }
        "agent" => match (tab.as_str(), args.get(2)) {
            ("start", Some(name)) => {
                // --bypass or --ask: how its permission checks go, for this one (over the setting)
                let mut rest: Vec<String> = args[3..].to_vec();
                // --role ROLE: a saved role's folder, program, permissions and brief (what's given here wins)
                let role = match rest.iter().position(|a| a == "--role") {
                    Some(i) if i + 1 < rest.len() => {
                        rest.remove(i);
                        let wanted = rest.remove(i);
                        match crate::chat::roles().into_iter().find(|r| r.name == wanted) {
                            Some(r) => Some(r),
                            None => return fail(format!("there's no role {wanted} (pingpong role list shows them)")),
                        }
                    }
                    Some(_) => return fail("pingpong agent start NAME --role ROLE: which role?".into()),
                    None => None,
                };
                let asked = rest.iter().position(|a| a == "--bypass" || a == "--ask").map(|i| rest.remove(i).trim_start_matches('-').to_string());
                // --sandbox read|edit|none, --net or --no-net: kept with its name too
                let sandbox = match crate::sandbox::asked(&mut rest) {
                    Ok(s) => s,
                    Err(e) => return fail(e),
                };
                // --run COMMAND: this agent's own program, kept with its name (a restart runs it again)
                let command = match rest.iter().position(|a| a == "--run") {
                    Some(i) if i + 1 < rest.len() => { rest.remove(i); Some(rest.remove(i)) }
                    Some(_) => return fail("pingpong agent start NAME [DIR] --run \"COMMAND\": which command?".into()),
                    None => None,
                };
                // --turns COMMAND: a program run once per message (pingpong turns), as this agent's own
                let command = match rest.iter().position(|a| a == "--turns") {
                    Some(i) if i + 1 < rest.len() => { rest.remove(i); Some(crate::adapter::Turns::command(name, &rest.remove(i))) }
                    Some(_) => return fail("pingpong agent start NAME [DIR] --turns \"COMMAND\": which command?".into()),
                    None => command,
                };
                // --approve on|off: whether its destructive steps wait for the user's yes, kept with its name
                let approve = match rest.iter().position(|a| a == "--approve") {
                    Some(i) => match rest.get(i + 1).map(String::as_str) {
                        Some(v @ ("on" | "off")) => { let on = v == "on"; rest.drain(i..i + 2); Some(on) }
                        _ => return fail("pingpong agent start NAME [DIR] --approve on|off".into()),
                    },
                    None => None,
                };
                if approve == Some(true) && command.is_some() {
                    return fail("--approve on works for Claude Code agents only (not with --run or --turns)".into());
                }
                // --model-command COMMAND: how its program's model is switched, kept with its name (see Adapter::set_model)
                let model_command = match rest.iter().position(|a| a == "--model-command") {
                    Some(i) if i + 1 < rest.len() => { rest.remove(i); Some(rest.remove(i)) }
                    Some(_) => return fail("pingpong agent start NAME [DIR] --model-command \"COMMAND\": which command?".into()),
                    None => None,
                };
                // --keep-env NAME[,NAME]: secrets of the environment this agent is given (the rest are dropped)
                let keep = match rest.iter().position(|a| a == "--keep-env") {
                    Some(i) if i + 1 < rest.len() => {
                        rest.remove(i);
                        match crate::redact::keep_names(&rest.remove(i)) {
                            Ok(names) => Some(names),
                            Err(why) => return fail(why),
                        }
                    }
                    Some(_) => return fail("pingpong agent start NAME [DIR] --keep-env NAME[,NAME]: which variables?".into()),
                    None => None,
                };
                // --mem 4G, --procs 512, --minutes 30: its own caps, over the settings (kept with its name)
                let limits = match crate::limits::take_flags(&mut rest) {
                    Ok(l) => l,
                    Err(e) => return fail(e),
                };
                // --workspace REPO BRANCH: a branch and worktree of its own, made first, and the agent started in it
                let made = match rest.iter().position(|a| a == "--workspace") {
                    Some(i) if i + 2 < rest.len() => {
                        let (repo, branch) = (rest[i + 1].clone(), rest[i + 2].clone());
                        rest.drain(i..i + 3);
                        match crate::tools::workspace_new(&repo, &branch, "") {
                            Ok(path) => Some((path, branch)),
                            Err(e) => return fail(e),
                        }
                    }
                    Some(_) => return fail("pingpong agent start NAME --workspace REPO BRANCH: which repository and branch?".into()),
                    None => None,
                };
                // (on Windows the agent lives in WSL: a Windows folder means nothing there)
                let here = if cfg!(windows) { None } else { std::env::current_dir().ok().map(|d| d.display().to_string()) };
                let (role_asked, role_command) = role.as_ref().map(|r| crate::chat::role_launch(r, name)).unwrap_or_default();
                let (asked, command) = (asked.or(role_asked), command.or(role_command));
                // (a name that was an agent before goes on as it was, one that was ended too: its program, and its folder unless one is given)
                let running = crate::chat::agents().iter().any(|a| a == name);
                let (before, mut end) = if role.is_some() || running { None } else { crate::chat::revive(name) }.unzip();
                let kept = before.map(|a| a.dir).filter(|d| !d.is_empty());
                let dir = made.as_ref().map(|(p, _)| p.clone()).or_else(|| rest.first().cloned()).or_else(|| role.as_ref().map(|r| r.dir.clone()).filter(|d| !d.is_empty())).or(kept).or(here).unwrap_or_default();
                let mut started = crate::chat::start_as(name, &dir, asked.as_deref(), command.as_deref(), keep.as_deref(), sandbox.as_deref(), limits);
                let (dir, program) = crate::chat::remembered().into_iter().find(|a| a.name == *name).map(|a| (a.dir, a.command)).unwrap_or((dir, String::new()));
                let program = Some(program).filter(|c| !c.is_empty());
                if let (Ok(()), Some(c)) = (&started, &program) {
                    if crate::adapter::started_by(c).kind() == "interactive" && !crate::chat::stayed(name, Duration::from_secs(3)) {
                        started = Err(format!("{name} ended as soon as it started. To see why, run its command yourself in {dir}: {c}"));
                        end = Some(true);
                    }
                }
                if let Err(why) = started {
                    // (not brought back by the next window either)
                    if end == Some(true) {
                        crate::chat::forget(name);
                    }
                    return fail(match &made {
                        Some((p, b)) => format!("{why} (its workspace {p} is kept: pingpong workspace done {b} removes it)"),
                        None => why,
                    });
                }
                if let Some(c) = model_command {
                    crate::chat::remember_extra(name, "model-command", &c);
                }
                if let Some(on) = approve {
                    if let Err(e) = crate::approve::set(name, on) {
                        return fail(format!("{name} is starting, but --approve couldn't be kept: {e}"));
                    }
                }
                // (the role's brief: its first order, from the person; it waits in the inbox until the agent is ready)
                let brief = role.map(|r| r.brief).filter(|b| !b.is_empty());
                let ordered = match brief {
                    Some(b) => call("post", "order", format!("\n{name}\n{b}").as_bytes()).map(|_| " Its brief is its first order.").unwrap_or(" (Its brief couldn't be ordered: is the window open?)"),
                    None => "",
                };
                let without = crate::chat::started_without(name);
                let what = program.map(|c| format!(" ({c})")).unwrap_or_default();
                let place = if dir.is_empty() { String::new() } else { format!(" in {dir}") };
                Ok(format!("{}{name} is starting{place}{what}.{ordered} To see it: tmux attach -t pp-{name} (Ctrl+B then D leaves it running)\n{without}", made.as_ref().map(|(p, _)| format!("Made its workspace: {p}\n")).unwrap_or_default()))
            }
            ("check", _) => Ok(crate::chat::check_shown()),
            ("attach", Some(name)) => call("attach", name, b""),
            ("model", Some(_)) if !from.is_empty() => Err("only the user can switch an agent's model (pingpong model MODEL says what you run on)".into()),
            ("model", Some(name)) if args.len() == 4 => call("post", "model", format!("\n{name}\n{}", args[3]).as_bytes()).map(|_| format!("{name}'s model is switched once it's idle: the chat says when.\n")),
            ("model", _) => Err("pingpong agent model NAME MODEL".into()),
            ("rename", Some(old)) if args.len() == 5 && args[4] == "--here" => call("post", "rename-here", format!("{from}\n{old}\n{}", args[3]).as_bytes()),
            ("rename", Some(old)) if args.len() == 4 => call("post", "rename", format!("{from}\n{old}\n{}", args[3]).as_bytes()),
            ("start", None) => Err("pingpong agent start NAME [DIR] [--bypass | --ask] [--run \"COMMAND\"]".into()),
            ("attach", None) => Err("pingpong agent attach NAME (pingpong status lists them)".into()),
            ("rename", _) => Err("pingpong agent rename OLD NEW".into()),
            _ => Err("pingpong agent start NAME [DIR] [--bypass | --ask] [--run \"COMMAND\" | --turns \"COMMAND\"], pingpong agent check, pingpong agent attach NAME, pingpong agent model NAME MODEL, or pingpong agent rename OLD NEW".into()),
        },
        // the other machine's pingpong, over ssh: its new lines (hex, or -) in, ours from line N out (hex)
        "chat-sync" => {
            // after the lines: the asking machine's name, and its agents
            let mut words = rest.split_whitespace();
            let hex = words.next().unwrap_or("-");
            let who = words.collect::<Vec<_>>().join(" ");
            let lines = if hex == "-" { Some(Vec::new()) } else { crate::chat::unhex(hex) };
            match lines {
                Some(lines) => {
                    // (who: the asking machine's name, its agents, and the busy ones)
                    let mut arg = format!("{tab} {who}\n").into_bytes();
                    arg.extend(lines);
                    call("chatsync", "", &arg).map(|a| crate::chat::hex(a.as_bytes()) + "\n")
                }
                None => Err("chat-sync wants a line number, then hex".into()),
            }
        }
        "run" => need_tab("pingpong run TAB COMMAND").and_then(|_| run(&tab, &rest, quiet, timeout)),
        other => Err(format!("there's no '{other}' command.{} pingpong help lists them all.", meant(other))),
    };
    match result {
        Ok(text) => {
            print!("{text}");
            let _ = std::io::stdout().flush();
            0
        }
        Err(e) => fail(e),
    }
}

/// The file a command line names, as this program can open it, if it's there. From WSL on Windows
/// (an agent's pingpong runs pp.exe) a Linux path is turned into the Windows one by `wslpath`.
fn local_file(arg: &str) -> Option<PathBuf> {
    if arg.is_empty() {
        return None;
    }
    let path = if cfg!(windows) && arg.starts_with('/') {
        let mut c = std::process::Command::new("wsl");
        c.args(["--exec", "wslpath", "-w", arg]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        let out = c.stdin(std::process::Stdio::null()).output().ok()?;
        PathBuf::from(String::from_utf8_lossy(&out.stdout).trim())
    } else {
        std::path::absolute(arg).ok()?
    };
    path.is_file().then_some(path)
}

/// Where to write a file a command line names (it needn't be there yet, its folder must). From WSL
/// on Windows, a Linux path's folder is turned into the Windows one by `wslpath`.
fn output_path(arg: &str) -> Option<PathBuf> {
    let p = std::path::Path::new(arg);
    let name = p.file_name()?.to_owned();
    let parent = p.parent().map(|d| d.to_string_lossy().to_string()).filter(|d| !d.is_empty()).unwrap_or_else(|| ".".into());
    let dir = if cfg!(windows) && parent.starts_with('/') {
        let mut c = std::process::Command::new("wsl");
        c.args(["--exec", "wslpath", "-w", &parent]);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.creation_flags(0x0800_0000);
        }
        PathBuf::from(String::from_utf8_lossy(&c.stdin(std::process::Stdio::null()).output().ok()?.stdout).trim())
    } else {
        std::path::absolute(&parent).ok()?
    };
    dir.is_dir().then(|| dir.join(name))
}

/// Sends a command and collects what the tab prints until it's been quiet for `quiet` seconds.
fn run(tab: &str, command: &str, quiet: f64, timeout: f64) -> Result<String, String> {
    let mark: u64 = call("mark", tab, b"")?.trim().parse().map_err(|_| "bad mark".to_string())?;
    call("send", tab, format!("{command}\r").as_bytes())?;
    let start = Instant::now();
    let (mut total, mut last_change, mut text) = (mark, Instant::now(), String::new());
    loop {
        std::thread::sleep(Duration::from_millis(150));
        let answer = call("since", tab, mark.to_string().as_bytes())?;
        let (now, body) = answer.split_once('\n').unwrap_or((&answer, ""));
        let now: u64 = now.trim().parse().unwrap_or(total);
        if now != total {
            total = now;
            last_change = Instant::now();
            text = body.to_string();
        }
        if total != mark && last_change.elapsed().as_secs_f64() >= quiet {
            break;
        }
        if start.elapsed().as_secs_f64() >= timeout {
            return Err(format!("still printing (or nothing printed) after {timeout} seconds. So far:\n{text}"));
        }
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    #[test]
    fn an_agent_in_windows_is_shown_windows_paths() {
        let dir = r"C:\Users\you\AppData\Roaming\pingpong\files";
        let text = "a picture: /mnt/c/Users/you/AppData/Roaming/pingpong/files/7-a.png, and /mnt/c/Users/you/b.png\n";
        assert_eq!(for_caller(text, dir, || true), text);
        assert_eq!(for_caller(text, dir, || false), "a picture: C:\\Users\\you\\AppData\\Roaming\\pingpong\\files\\7-a.png, and /mnt/c/Users/you/b.png\n");
        assert_eq!(for_caller("no file", dir, || panic!("asked for nothing")), "no file");
    }

    #[test]
    fn a_command_run_from_wsl_is_told_by_what_started_it() {
        let all = [(10, 4, "wslhost.exe"), (11, 10, "pp.exe"), (20, 4, "powershell.exe"), (21, 20, "pp.exe"), (31, 30, "pp.exe"), (41, 10, "cmd.exe"), (42, 41, "pp.exe")].map(|(id, parent, exe)| (id, parent, exe.to_string()));
        assert!(started_by_wsl(&all, 11));
        assert!(!started_by_wsl(&all, 21));
        assert!(!started_by_wsl(&all, 42), "a Windows program run from WSL is in Windows all the same");
        assert!(started_by_wsl(&all, 31) && started_by_wsl(&all, 99), "not known: as before");
    }

    #[test]
    fn help_for_one_command_and_a_nearest_guess() {
        let tasks = help_for("tasks").unwrap();
        assert!(tasks.starts_with("  pingpong tasks [--agent NAME]") && tasks.contains("--request ID: the whole request"), "{tasks}");
        assert!(!tasks.contains("pingpong open"), "only that command's part: {tasks}");
        let task = help_for("task").unwrap();
        assert!(task.starts_with("  pingpong task ID [--json]") && !task.contains("pingpong tasks"), "{task}");
        assert!(help_for("board").unwrap().lines().filter(|l| l.starts_with("  pingpong board")).count() > 3, "every entry of board");
        let audit = help_for("audit").unwrap();
        assert!(audit.contains("--since") && audit.contains("--task") && audit.contains("--record"), "{audit}");
        assert!(help_for("nothing-like-it").is_none());
        let names = command_names();
        assert!(names.contains(&"status") && names.contains(&"workspace") && !names.contains(&"[--agent"), "{names:?}");
        assert_eq!(edits("stauts", "status"), 2);
        assert_eq!(meant("stauts"), " Did you mean pingpong stats or pingpong status?");
        assert_eq!(meant("zzzzzzzz"), "");
        assert!(meant("taks").contains("pingpong tasks"));
    }

    use super::*;

    #[test]
    fn a_request_needs_the_token() {
        assert_eq!(parse(b"tok\nsend\nlaptop\nls -l\r", "tok").unwrap(), ("send".to_string(), "laptop".to_string(), b"ls -l\r".to_vec()));
        assert_eq!(parse(b"tok\nlist\n\n", "tok").unwrap(), ("list".to_string(), String::new(), Vec::new()));
        assert!(parse(b"nope\nlist\n\n", "tok").is_err());
        assert!(parse(b"tok\nlist", "tok").is_err());
        assert_ne!(token(), token());
        assert_eq!(token().len(), 32);
    }

    #[test]
    fn a_handed_notebook_comes_with_the_open_tasks_and_the_branch() {
        assert_eq!(handed_state("mew", None, None), "");
        assert_eq!(handed_state("mew", Some("no open tasks for mew\n".into()), None), "");
        let all = handed_state("mew", Some("desk-1  mew  from you, 2 h ago, taken  fix it\n".into()), Some("docs, abc1234 a commit".into()));
        assert!(all.starts_with("[chat: from pingpong] Where you (\"mew\") stood") && all.contains("Your open tasks:\ndesk-1  mew") && all.ends_with("on docs, abc1234 a commit\n"));
        assert!(!handed_state("mew", None, Some("main, abc1234 x".into())).contains("open tasks"));
    }
}
