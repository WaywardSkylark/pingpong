// SPDX-License-Identifier: GPL-2.0-or-later
//! Saved connections and settings, kept as TOML in the user's config folder.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_port() -> u16 {
    22
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum ForwardKind {
    /// A port on this computer leads to a host and port reached from the server (ssh -L).
    #[default]
    Local,
    /// A port on the server leads to a host and port reached from this computer (ssh -R).
    Remote,
    /// A SOCKS proxy on this computer that reaches anything the server can (ssh -D).
    Dynamic,
}

/// A tunnel that opens with the connection.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct Forward {
    pub kind: ForwardKind,
    /// The port that listens: on this computer (local, dynamic) or on the server (remote).
    pub listen_port: u16,
    #[serde(default)]
    pub target_host: String,
    #[serde(default)]
    pub target_port: u16,
}

impl Forward {
    pub fn describe(&self) -> String {
        match self.kind {
            ForwardKind::Local => format!("This computer's port {} leads to {}:{} (as the server sees it)", self.listen_port, self.target_host, self.target_port),
            ForwardKind::Remote => format!("The server's port {} leads to {}:{} (as this computer sees it)", self.listen_port, self.target_host, self.target_port),
            ForwardKind::Dynamic => format!("SOCKS proxy on this computer's port {}", self.listen_port),
        }
    }
}

/// A command kept with a connection, to send with one click.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
pub struct SavedCommand {
    pub name: String,
    pub command: String,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Host {
    pub name: String,
    pub address: String,
    #[serde(default = "default_port")]
    pub port: u16,
    pub user: String,
    /// A private key file. Empty: the agent and the usual files in ~/.ssh are tried.
    #[serde(default)]
    pub key_file: String,
    /// Another saved connection (by its title) to go through first. Empty: connect directly.
    #[serde(default)]
    pub jump: String,
    #[serde(default)]
    pub forwards: Vec<Forward>,
    /// Commands to send with one click (the Commands menu under the terminal).
    #[serde(default)]
    pub commands: Vec<SavedCommand>,
}

impl Default for Host {
    fn default() -> Self {
        Host { name: String::new(), address: String::new(), port: 22, user: String::new(), key_file: String::new(), jump: String::new(), forwards: Vec::new(), commands: Vec::new() }
    }
}

impl Host {
    pub fn title(&self) -> String {
        if self.name.trim().is_empty() { format!("{}@{}", self.user, self.address) } else { self.name.clone() }
    }
}

pub type Rgb = [u8; 3];

/// The terminal's colours.
#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Colours {
    pub background: Rgb,
    pub text: Rgb,
    pub cursor: Rgb,
    pub selection: Rgb,
    /// The 16 named colours: black, red, green, yellow, blue, magenta, cyan, white, then the bright ones.
    pub palette: [Rgb; 16],
}

const fn hex(v: u32) -> Rgb {
    [(v >> 16) as u8, (v >> 8) as u8, v as u8]
}

const fn colours(bg: u32, fg: u32, cursor: u32, sel: u32, p: [u32; 16]) -> Colours {
    let mut palette = [[0u8; 3]; 16];
    let mut i = 0;
    while i < 16 {
        palette[i] = hex(p[i]);
        i += 1;
    }
    Colours { background: hex(bg), text: hex(fg), cursor: hex(cursor), selection: hex(sel), palette }
}

/// The built-in colour themes.
pub const THEMES: [(&str, Colours); 8] = [
    // the window's own look (see app.rs, `SKINS` and `scene`)
    // charcoal and sage with one orange
    (
        "Technozen",
        colours(0x151812, 0xd4d8c4, 0xff7a2a, 0x3f4a34, [
            0x23271e, 0xe0694a, 0x9fba7c, 0xd9c27a, 0x7fa6b0, 0xb497a8, 0x8cc0a8, 0xd4d8c4, 0x6a7360, 0xff8a66, 0xbcd699, 0xf0dc98, 0xa3c8d0, 0xd2b6c6, 0xaedcc4,
            0xffffff,
        ]),
    ),
    // Helvetica, aqua and gloss, kept soft: the look of about 2007, light
    (
        "Aqua Aero",
        colours(0xfbfcfe, 0x1f2a36, 0x1f6fbf, 0xc4e1f8, [
            0x1f2a36, 0xb0213a, 0x1d6b37, 0x8a5300, 0x0a5bb5, 0x7a3a9e, 0x0b6470, 0x8693a0, 0x55636f, 0xc8354f, 0x27824a, 0xa06800, 0x2a78d0, 0x9150b8, 0x10808d,
            0x0e151d,
        ]),
    ),
    // graphite with one soft blue, for long sessions
    (
        "Graphite",
        colours(0x1b1d20, 0xd5d8dc, 0x8ab4f8, 0x34506e, [
            0x26292d, 0xe8848f, 0x9cc89a, 0xdcc285, 0x8ab4f8, 0xc5a3e0, 0x80c5cc, 0xc4c7cc, 0x6c727a, 0xf09aa4, 0xb2d8ae, 0xe9d3a0, 0xa9c8fa, 0xd5bbea, 0x9dd6dc,
            0xeef0f2,
        ]),
    ),
    (
        "Pingpong dark",
        colours(0x15171c, 0xd4d7dd, 0xd4d7dd, 0x2f4f7f, [
            0x1d1f25, 0xe05f65, 0x8cc570, 0xe5c07b, 0x61afef, 0xc678dd, 0x56b6c2, 0xc8ccd4, 0x5c6370, 0xf07a80, 0xa5dc8a, 0xf2d393, 0x80c4ff, 0xd995ec, 0x74d0dc,
            0xffffff,
        ]),
    ),
    (
        "Gruvbox dark",
        colours(0x282828, 0xebdbb2, 0xebdbb2, 0x504945, [
            0x282828, 0xcc241d, 0x98971a, 0xd79921, 0x458588, 0xb16286, 0x689d6a, 0xa89984, 0x928374, 0xfb4934, 0xb8bb26, 0xfabd2f, 0x83a598, 0xd3869b, 0x8ec07c,
            0xebdbb2,
        ]),
    ),
    (
        "Dracula",
        colours(0x282a36, 0xf8f8f2, 0xf8f8f2, 0x44475a, [
            0x21222c, 0xff5555, 0x50fa7b, 0xf1fa8c, 0xbd93f9, 0xff79c6, 0x8be9fd, 0xf8f8f2, 0x6272a4, 0xff6e6e, 0x69ff94, 0xffffa5, 0xd6acff, 0xff92df, 0xa4ffff,
            0xffffff,
        ]),
    ),
    (
        "Nord",
        colours(0x2e3440, 0xd8dee9, 0xd8dee9, 0x434c5e, [
            0x3b4252, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x88c0d0, 0xe5e9f0, 0x4c566a, 0xbf616a, 0xa3be8c, 0xebcb8b, 0x81a1c1, 0xb48ead, 0x8fbcbb,
            0xeceff4,
        ]),
    ),
    (
        "Light",
        colours(0xfafafa, 0x383a42, 0x383a42, 0xc9d8f5, [
            0x383a42, 0xe45649, 0x50a14f, 0xc18401, 0x4078f2, 0xa626a4, 0x0184bc, 0xa0a1a7, 0x4f525e, 0xd9382a, 0x3e8a3d, 0xa06d00, 0x2a5fd6, 0x8e1f8c, 0x016f9e,
            0x1e1f24,
        ]),
    ),
];

pub const CUSTOM_THEME: &str = "Custom";

fn default_font_size() -> f32 {
    14.0
}
fn default_theme() -> String {
    // (the first: Technozen, the look the window is dressed in)
    THEMES[0].0.to_string()
}
fn default_scrollback() -> usize {
    5000
}
fn default_custom() -> Colours {
    THEMES[0].1.clone()
}
fn yes() -> bool {
    true
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct Settings {
    #[serde(default = "default_font_size")]
    pub font_size: f32,
    /// A .ttf or .otf file for the terminal. Empty: the built-in monospace font.
    #[serde(default)]
    pub font_file: String,
    /// The rest of the window's lettering (the chat, the panels, the bars, the buttons): "" the look's
    /// own, "bold" a bold sans-serif found on this machine, or a .ttf/.otf file.
    #[serde(default)]
    pub ui_font: String,
    /// The chat panel's tab as it was left ("chat", "board", "shared" or "stats"), and Shared's "By type".
    #[serde(default)]
    pub chat_tab: String,
    #[serde(default)]
    pub shared_by_type: bool,
    /// One of THEMES by name, or "Custom".
    #[serde(default = "default_theme")]
    pub theme: String,
    /// The colours used when the theme is "Custom".
    #[serde(default = "default_custom")]
    pub custom: Colours,
    /// Lines of earlier output kept (for tabs opened from now on).
    #[serde(default = "default_scrollback")]
    pub scrollback: usize,
    /// On launch, add the hosts in ~/.ssh/config that aren't in the list yet.
    #[serde(default = "yes")]
    pub import_ssh_config: bool,
    /// On launch, reconnect the tabs that were open when pingpong was last closed.
    #[serde(default = "yes")]
    pub restore_tabs: bool,
    /// Add the ssh connections running on this computer (an `ssh user@host` in a terminal).
    #[serde(default = "yes")]
    pub import_running: bool,
    /// A connection that drops (the machine restarted, the network went) connects again by itself.
    #[serde(default = "yes")]
    pub auto_reconnect: bool,
    /// Say so when a long command finishes in a tab that isn't being looked at.
    #[serde(default = "yes")]
    pub notify_done: bool,
    /// Keep each tab's output in a text file (see `logs_dir`).
    #[serde(default)]
    pub log_sessions: bool,
    /// Let the `pingpong` command (send, read, run...) drive this window.
    #[serde(default = "yes")]
    pub control: bool,
    /// Agents may give each other orders through the chat (`pingpong order`).
    #[serde(default = "yes")]
    pub agent_orders: bool,
    /// This machine's name in the chat; empty: the computer's own name.
    #[serde(default)]
    pub machine_name: String,
    /// On Windows: look for agents (tmux sessions) in WSL. Off unless agents run there, because
    /// asking keeps WSL awake.
    #[serde(default)]
    pub wsl_agents: bool,
    /// This machine's own ssh port: a tab on a local agent's terminal connects to 127.0.0.1 on it.
    #[serde(default = "default_port")]
    pub local_ssh_port: u16,
    /// The chat's panel as it was left: open or not, and its height (the board, under the connections, is as tall).
    /// (open on the first run: the chat is where agents are given work)
    #[serde(default = "yes")]
    pub chat_open: bool,
    #[serde(default = "default_chat_height")]
    pub chat_height: f32,
    /// The chat's width, to the right of the terminal (chat_height is the board's height now).
    #[serde(default = "default_chat_width")]
    pub chat_width: f32,
    /// The phone's way in (a web page for your own devices on the private network): on or off,
    /// its port, and the secret in its address (made the first time).
    #[serde(default)]
    pub phone: bool,
    #[serde(default = "default_phone_port")]
    pub phone_port: u16,
    #[serde(default)]
    pub phone_token: String,
    /// The networks the phone's page answers besides this machine itself (address/bits, by commas):
    /// none unless set, so the page answers this machine only (it is plain HTTP).
    #[serde(default = "default_phone_networks")]
    pub phone_networks: String,
    /// Through `tailscale serve`: the Tailscale logins (by commas) the page lets in. Empty: this
    /// machine's own Tailscale login, and nobody until Tailscale has said who that is (never Funnel's visitors).
    #[serde(default)]
    pub phone_owners: String,
    /// The PIN that acting from the page needs (starting, stopping or ending an agent, typing into a
    /// tab, a root answer, merging), as its PBKDF2 hash (see phone::pin_hash). Empty: none, and a
    /// signed-in browser acts without one.
    #[serde(default)]
    pub phone_pin: String,
    /// A second, read-only page for showing others what the agents are doing (on the phone page's
    /// port, under its own secret, never the phone's): on or off, and its secret (made the first time).
    #[serde(default)]
    pub guest: bool,
    #[serde(default)]
    pub guest_token: String,
    /// Agents may ask for one command as root (`pingpong root`), run through sudoplz once the person
    /// says yes to that exact command (Linux only). Off by default: with it on, the phone page's
    /// address (with its acting level) is worth root on this machine.
    #[serde(default)]
    pub root_requests: bool,
    /// How long the person has to answer a root command before the lead (the agent /lead names, never
    /// the one that asked) may answer it in their place, in minutes.
    #[serde(default = "default_root_lead_minutes")]
    pub root_lead_minutes: u64,
    /// The agent that's handed what the person says without tagging anyone. Empty: nobody.
    #[serde(default = "default_untagged_to")]
    pub untagged_to: String,
    /// The window as it was left: its size (0: never kept) and whether it filled the screen.
    #[serde(default)]
    pub window: [f32; 2],
    #[serde(default)]
    pub maximised: bool,
    /// A sound when an agent needs you (it tagged @you).
    #[serde(default = "yes")]
    pub attention_sound: bool,
    /// The board: replies (and threads in the list) newest first; off: oldest first.
    #[serde(default = "yes")]
    pub board_newest_first: bool,
    /// Keep this machine's clipboard and the other's in step by themselves (off: only on a click).
    #[serde(default)]
    pub clipboard_sync: bool,
    /// Watch this machine's agents for one sitting on a task without a word (see chat::health).
    #[serde(default = "yes")]
    pub health_watch: bool,
    /// How many minutes without a word count as gone quiet.
    #[serde(default = "default_health_minutes")]
    pub health_minutes: u64,
    /// An open task with nothing on it for this many days closes as expired (0: never); so does a
    /// branch waiting to be merged for longer than `queue_days`.
    #[serde(default = "default_task_days")]
    pub task_days: u64,
    #[serde(default = "default_queue_days")]
    pub queue_days: u64,
    /// The context window agents' fullness is measured against, in tokens. 0: worked out (see
    /// usage::limit_for): a transcript names the model, not its window.
    #[serde(default)]
    pub context_limit: u64,
    /// How an agent's Claude Code treats its permission checks: "bypass" (skipped: it acts on an
    /// order without asking), "ask" (it asks in its own terminal, and waits there), or "" (not
    /// chosen yet: Deploy agent asks first). A settings file from before this setting was there
    /// means agents have been running with the checks bypassed: it stays so.
    #[serde(default = "default_agent_permissions")]
    pub agent_permissions: String,
    /// What an agent runs instead of Claude Code (a shell command, e.g. "aider" or "codex"); empty:
    /// Claude Code.
    #[serde(default)]
    pub agent_command: String,
    /// What one agent (and all it started) may use, for agents started from now on: memory in MB,
    /// and processes and threads. 0: no cap. `pingpong agent start --mem --procs` says otherwise for one.
    #[serde(default)]
    pub agent_memory_mb: u64,
    #[serde(default)]
    pub agent_procs: u64,
    /// One run of a --turns agent: how long it may take (0: as long as it likes), and how much of
    /// what it prints is said.
    #[serde(default = "default_turn_minutes")]
    pub turn_minutes: u64,
    #[serde(default = "default_turn_output_kb")]
    pub turn_output_kb: u64,
    /// How many agents may be at work at once: on this machine, and on one provider's models (0: no
    /// limit). An order past that waits (see schedule.rs), and so does one that comes while less
    /// than `headroom_mb` of memory is free here (0: never).
    #[serde(default)]
    pub working_most: u64,
    #[serde(default)]
    pub provider_most: u64,
    #[serde(default = "default_headroom_mb")]
    pub headroom_mb: u64,
    /// Builds and tests go to another machine first (`pingpong load`): this one hosts the lead, say.
    /// It takes them only when this much memory stays free after what they need.
    #[serde(default)]
    pub protect_machine: bool,
    #[serde(default = "default_protect_mb")]
    pub protect_mb: u64,
    /// The most of one chat message or order from an agent; the rest is cut, and that's marked.
    #[serde(default = "default_message_kb")]
    pub message_kb: u64,
    /// Agents may use this machine's mouse and keyboard (`pingpong input`), while nobody is using it.
    /// Off unless the person turns it on.
    #[serde(default)]
    pub input_control: bool,
    /// What an agent's shell command must not do without the person's yes, a rule a line (see
    /// approve.rs). Empty: nothing is asked.
    #[serde(default = "default_approve_steps")]
    pub approve_steps: String,
    /// Who says yes to what, in every project, a rule a line (see rules.rs). Empty: as the list above.
    #[serde(default)]
    pub rules: String,
}

fn default_approve_steps() -> String {
    crate::approve::DEFAULT_LIST.to_string()
}

fn default_agent_permissions() -> String {
    "bypass".to_string()
}

fn default_turn_minutes() -> u64 {
    0 // (no limit unless set: a long --turns agent's run must not be ended by an update)
}
fn default_turn_output_kb() -> u64 {
    16
}
fn default_headroom_mb() -> u64 {
    500
}
fn default_protect_mb() -> u64 {
    1000
}
fn default_message_kb() -> u64 {
    64
}
fn default_health_minutes() -> u64 {
    10
}
fn default_task_days() -> u64 {
    3
}
fn default_queue_days() -> u64 {
    7
}

pub fn default_phone_networks() -> String {
    String::new()
}
fn default_phone_port() -> u16 {
    7464
}
fn default_root_lead_minutes() -> u64 {
    10
}

fn default_untagged_to() -> String {
    "chat".to_string()
}
fn default_chat_width() -> f32 {
    420.0
}
fn default_chat_height() -> f32 {
    220.0
}

impl Default for Settings {
    fn default() -> Self {
        Settings { font_size: default_font_size(), font_file: String::new(), ui_font: String::new(), theme: default_theme(), custom: default_custom(), scrollback: default_scrollback(), import_ssh_config: true, restore_tabs: true, import_running: true, auto_reconnect: true, notify_done: true, log_sessions: false, control: true, agent_orders: true, machine_name: String::new(), wsl_agents: false, local_ssh_port: default_port(), chat_open: true, chat_height: default_chat_height(), attention_sound: true, board_newest_first: true, clipboard_sync: false, chat_width: default_chat_width(), untagged_to: default_untagged_to(), phone: false, phone_port: default_phone_port(), phone_token: String::new(), phone_networks: default_phone_networks(), phone_owners: String::new(), phone_pin: String::new(), guest: false, guest_token: String::new(), root_requests: false, root_lead_minutes: default_root_lead_minutes(), window: [0.0, 0.0], maximised: false, health_watch: true, health_minutes: default_health_minutes(), task_days: default_task_days(), queue_days: default_queue_days(), context_limit: 0, agent_permissions: String::new(), agent_command: String::new(), agent_memory_mb: 0, agent_procs: 0, turn_minutes: default_turn_minutes(), turn_output_kb: default_turn_output_kb(), working_most: 0, provider_most: 0, headroom_mb: default_headroom_mb(), protect_machine: false, protect_mb: default_protect_mb(), message_kb: default_message_kb(), input_control: false, approve_steps: default_approve_steps(), rules: String::new(), chat_tab: String::new(), shared_by_type: false }
    }
}

impl Settings {
    /// The colours in use.
    pub fn colours(&self) -> Colours {
        if self.theme == CUSTOM_THEME {
            return self.custom.clone();
        }
        THEMES.iter().find(|(n, _)| *n == self.theme).map(|(_, c)| c.clone()).unwrap_or_else(default_custom)
    }

    /// Values a hand-edited file could get wrong, brought back in range.
    pub fn tidy(&mut self) {
        if !self.font_size.is_finite() {
            self.font_size = default_font_size();
        }
        self.font_size = self.font_size.clamp(8.0, 40.0);
        self.scrollback = self.scrollback.clamp(100, 200_000);
        // (caps too small for any agent program to start under)
        if self.agent_memory_mb > 0 {
            self.agent_memory_mb = self.agent_memory_mb.clamp(64, 1 << 30);
        }
        if self.agent_procs > 0 {
            self.agent_procs = self.agent_procs.max(8);
        }
        self.turn_minutes = self.turn_minutes.min(1_000_000);
        self.turn_output_kb = self.turn_output_kb.clamp(1, 100); // (an answer is one argument of pingpong say, 128 KB at most)
        self.message_kb = self.message_kb.clamp(2, 1024);
    }
}

#[derive(Serialize, Deserialize, Default)]
pub struct Config {
    #[serde(default)]
    pub hosts: Vec<Host>,
    #[serde(default)]
    pub settings: Settings,
    /// The tabs open when pingpong was last used, by connection title, and which was showing.
    #[serde(default)]
    pub open_tabs: Vec<String>,
    #[serde(default)]
    pub active_tab: usize,
    /// Names already brought in from ~/.ssh/config, so one you delete doesn't come back.
    #[serde(default)]
    pub imported: Vec<String>,
    /// The saved file was there but couldn't be read: what was wrong, and where a copy of it was put.
    #[serde(skip)]
    pub unreadable: Option<String>,
}

/// Where session logs are kept.
pub fn logs_dir() -> PathBuf {
    dirs::data_dir().unwrap_or_else(|| PathBuf::from(".")).join("pingpong").join("logs")
}

pub fn path() -> PathBuf {
    // (a settings folder named outright: a workspace's staging window, see tools::workspace)
    if let Some(dir) = std::env::var_os("PINGPONG_CONFIG_DIR").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir).join("hosts.toml");
    }
    let folder = if staging() { "pingpong-staging" } else { "pingpong" };
    dirs::config_dir().unwrap_or_else(|| PathBuf::from(".")).join(folder).join("hosts.toml")
}

/// A staging run (PINGPONG_STAGING set, for trying a build before it's installed): its own settings
/// folder (so its own chat, board, inbox and command channel), its own tmux names (pps-), and it starts,
/// restores and watches no agents and swaps no chat with the other machine. The window says so.
pub fn staging() -> bool {
    std::env::var_os("PINGPONG_STAGING").is_some_and(|v| !v.is_empty() && v != "0")
}

impl Config {
    /// The saved connections and settings. A file that's there but can't be read (edited by hand
    /// into something that isn't TOML) is copied aside before anything is saved over it.
    pub fn load() -> Config {
        let mut c = match std::fs::read_to_string(path()) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Config::default(),
            Err(e) => Config { unreadable: Some(format!("Couldn't read {} ({e}). Settings cannot be saved until the file is readable again.", path().display())), ..Default::default() },
            Ok(text) => Self::parse(&text).unwrap_or_else(|why| {
                let aside = path().with_extension("toml.unreadable");
                let kept = std::fs::copy(path(), &aside).is_ok();
                Config { unreadable: Some(format!("Your saved connections ({}) couldn't be read: {why}\n\npingpong has started with none. Nothing will be saved until the file is repaired or removed.{}", path().display(), if kept { format!(" The file was kept as {}.", aside.display()) } else { String::new() })), ..Default::default() }
            }),
        };
        c.settings.tidy();
        // (one written before it was kept private becomes so)
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if std::fs::metadata(path()).is_ok_and(|m| m.permissions().mode() & 0o077 != 0) {
                let _ = std::fs::set_permissions(path(), std::fs::Permissions::from_mode(0o600));
            }
        }
        c
    }

    pub fn parse(text: &str) -> Result<Config, String> {
        toml::from_str(text).map_err(|e| e.message().to_string())
    }

    /// Adds the hosts given (from ~/.ssh/config) that are new: not brought in before, and not
    /// already in the list under that name. Returns how many were added.
    pub fn import(&mut self, found: Vec<Host>) -> usize {
        let mut added = 0;
        for h in found {
            if self.imported.contains(&h.name) {
                continue;
            }
            self.imported.push(h.name.clone());
            if !self.hosts.iter().any(|x| x.title() == h.name) {
                self.hosts.push(h);
                added += 1;
            }
        }
        added
    }

    /// Adds the connections ssh has running on this computer that are new: not added before, and
    /// not already in the list (the same user, address and port). Returns how many were added.
    pub fn import_running(&mut self, found: &[Host]) -> usize {
        let mut added = 0;
        for h in found {
            let key = format!("running:{}@{}:{}", h.user, h.address.to_lowercase(), h.port);
            if self.imported.contains(&key) {
                continue;
            }
            self.imported.push(key);
            if self.hosts.iter().any(|x| crate::running::same_place(x, h)) {
                continue;
            }
            let mut h = h.clone();
            // a name someone else has would make two entries look alike: it goes by user@address
            if self.hosts.iter().any(|x| x.title() == h.title()) {
                h.name.clear();
            }
            // a jump is kept when it names a connection in the list
            if !self.hosts.iter().any(|x| x.title() == h.jump) {
                h.jump.clear();
            }
            self.hosts.push(h);
            added += 1;
        }
        added
    }

    pub fn save(&self) -> anyhow::Result<()> {
        // Replace the file in its own directory, preserving a dotfiles link.
        // A dangling link must not be mistaken for absent settings.
        let p = match std::fs::symlink_metadata(path()) {
            Ok(meta) if meta.is_symlink() => std::fs::canonicalize(path())?,
            Ok(_) => path(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => path(),
            Err(e) => return Err(e.into()),
        };
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // Never replace an unreadable file with the defaults shown at startup.
        match std::fs::read_to_string(&p) {
            Ok(text) => { Self::parse(&text).map_err(|e| anyhow::anyhow!("Repair {} first: {e}", p.display()))?; }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
        let bytes = toml::to_string_pretty(self)?;
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos();
        let tmp = p.with_extension(format!("toml.{}.{nonce}", std::process::id()));
        let mut options = std::fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        let result = (|| -> std::io::Result<()> {
            use std::io::Write;
            file.write_all(bytes.as_bytes())?;
            file.sync_all()?;
            drop(file);
            std::fs::rename(&tmp, &p)
        })();
        if result.is_err() { let _ = std::fs::remove_file(tmp); }
        Ok(result?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mouse_and_keyboard_are_off_unless_turned_on() {
        assert!(!Settings::default().input_control);
        let c: Config = toml::from_str("[settings]\ntheme = \"Technozen\"\n").unwrap();
        assert!(!c.settings.input_control);
    }

    #[test]
    fn the_chat_is_open_on_the_first_run_and_stays_as_it_was_left() {
        assert!(Settings::default().chat_open);
        let fresh: Config = toml::from_str("[settings]\ntheme = \"Technozen\"\n").unwrap();
        assert!(fresh.settings.chat_open && !fresh.settings.wsl_agents);
        let closed: Config = toml::from_str("[settings]\nchat_open = false\n").unwrap();
        assert!(!closed.settings.chat_open);
    }

    #[test]
    fn a_file_from_the_first_version_still_loads() {
        let c: Config = toml::from_str("[[hosts]]\nname = \"a\"\naddress = \"b\"\nuser = \"c\"\n").unwrap();
        assert_eq!(c.hosts[0].port, 22);
        assert!(c.hosts[0].forwards.is_empty() && c.hosts[0].jump.is_empty());
        assert_eq!(c.settings, Settings::default());
    }

    #[test]
    fn everything_survives_a_save() {
        let mut c = Config::default();
        c.hosts.push(Host {
            name: "x".into(),
            address: "h".into(),
            port: 2200,
            user: "u".into(),
            key_file: "~/k".into(),
            jump: "gate".into(),
            forwards: vec![
                Forward { kind: ForwardKind::Local, listen_port: 8080, target_host: "localhost".into(), target_port: 80 },
                Forward { kind: ForwardKind::Dynamic, listen_port: 1080, ..Default::default() },
            ],
            commands: vec![SavedCommand { name: "Free space".into(), command: "df -h /".into() }],
        });
        c.settings.theme = CUSTOM_THEME.into();
        c.settings.custom.background = [1, 2, 3];
        c.settings.font_size = 17.0;
        let back: Config = toml::from_str(&toml::to_string_pretty(&c).unwrap()).unwrap();
        assert_eq!(back.hosts, c.hosts);
        assert_eq!(back.settings, c.settings);
        assert_eq!(back.settings.colours().background, [1, 2, 3]);
    }

    #[test]
    fn hosts_are_imported_once() {
        let found = || vec![Host { name: "a".into(), address: "a.example".into(), user: "u".into(), ..Default::default() }, Host { name: "b".into(), ..Default::default() }];
        let mut c = Config::default();
        c.hosts.push(Host { name: "b".into(), address: "mine".into(), ..Default::default() });
        assert_eq!(c.import(found()), 1, "one is new; b is already there and is left as it is");
        assert_eq!(c.hosts.len(), 2);
        assert_eq!(c.hosts[0].address, "mine");
        c.hosts.retain(|h| h.name != "a");
        assert_eq!(c.import(found()), 0, "a deleted one doesn't come back");
        c.imported.clear();
        assert_eq!(c.import(found()), 1, "until it's asked for again");
    }

    #[test]
    fn running_connections_are_added_once() {
        let live = vec![Host { name: "example.com".into(), address: "example.com".into(), user: "alice".into(), jump: "nowhere".into(), ..Default::default() }];
        let mut c = Config::default();
        assert_eq!(c.import_running(&live), 1);
        assert_eq!(c.hosts[0].jump, "", "a jump that isn't a saved connection is dropped");
        assert_eq!(c.import_running(&live), 0, "seen again every few seconds, added once");
        c.hosts.clear();
        assert_eq!(c.import_running(&live), 0, "deleted: it stays deleted");

        // one already saved under another name isn't doubled
        let mut c = Config::default();
        c.hosts.push(Host { name: "Work".into(), address: "EXAMPLE.com".into(), user: "alice".into(), ..Default::default() });
        assert_eq!(c.import_running(&live), 0);
        // the same machine as someone else is its own entry, told apart by its title
        let bob = vec![Host { name: "Work".into(), address: "example.com".into(), user: "bob".into(), ..Default::default() }];
        assert_eq!(c.import_running(&bob), 1);
        assert_eq!(c.hosts[1].title(), "bob@example.com");
    }

    #[test]
    fn a_broken_file_is_said_to_be_broken() {
        assert!(Config::parse("[[hosts]]\nname = \"a\"\naddress = \"b\"\nuser = \"c\"\n").is_ok());
        assert!(Config::parse("[[hosts]]\nname = \"a\"\naddress = \"b\"\nuser = \"c\"\ncommands = []\n[[hosts.commands]]\nname = \"x\"\ncommand = \"y\"\n").is_err());
        assert!(Config::parse("this isn't toml").is_err());
    }

    #[test]
    fn an_unknown_theme_falls_back() {
        let s = Settings { theme: "Nope".into(), ..Default::default() };
        assert_eq!(s.colours(), THEMES[0].1);
    }

    #[test]
    fn agents_permission_checks_stay_bypassed_on_an_old_install_and_are_asked_on_a_new_one() {
        let old = Config::parse("[settings]\nmachine_name = \"x\"\n").unwrap();
        assert_eq!((old.settings.agent_permissions.as_str(), old.settings.agent_command.as_str()), ("bypass", ""));
        assert_eq!(Settings::default().agent_permissions, "");
        // (a new install's choice, not made yet, is kept as that)
        let fresh = toml::to_string(&Config::default()).unwrap();
        assert_eq!(Config::parse(&fresh).unwrap().settings.agent_permissions, "");
    }
}
