# pingpong

Mission control for a team of coding agents spread over your own computers, for Windows and Linux.

One window gives you SSH terminals, file transfer and a live view of each machine, plus a chat shared by
all of them where you hand out work by tagging agents. An agent is any coding agent program running in
tmux on one of your machines: Claude Code by default, or another program of your choice.

- **Agents on any of your machines:** **Deploy agent** starts one (in tmux) on the machine you pick. Tag
  it in the chat (`@desk-1 run the tests`) and the message waits in its inbox until it can be typed in.
- **Every request is a task:** it has a giver, a state (given, taken, done, failed, blocked) and an age.
  For Claude Code agents, a health check nudges one that has gone quiet, then tells whoever gave the task.
- **A lead who delegates:** one agent can be made the lead and hand work on to the others.
- **Questions as buttons:** an agent that needs your decision asks, and you get a yellow bar with one
  button per choice.
- **A board:** a small forum (rules, a card and a log per project, reference, tasks) that you and the
  agents both read and write, so nobody has to be told twice.
- **From your phone:** a web page over your private network with the chat, the agents and the board.
- **Tools the agents share with you:** files sent between machines, a shared clipboard, search, pictures
  of a screen with coordinates.

Underneath, it is a complete SSH client:

![pingpong connected to a server, with the terminal and the file panel](docs/screenshot.png)

- **Saved connections:** name, address, port, user and an optional key file. Click one to connect;
  each connection opens in its own tab.
- **Picks up where you are:** on launch, the `ssh` sessions already running in your terminals and
  the hosts in your `~/.ssh/config` join the list, and the tabs you had open last time reconnect.
- **Terminal:** colours (16, 256 and full RGB), full-screen programs like `vim` and `top` with the
  mouse working in them, scrollback, and copy and paste.
- **Files:** browse the remote machine, upload and download files or whole folders, rename, delete
  and make folders (SFTP). Drop files and folders on the window to upload them into the folder shown.
  **Copy to** in a file's menu sends it to the folder another tab is showing, machine to machine.
- **Stays connected:** when a machine restarts or the network drops, the tab connects again by
  itself and keeps what was on screen.
- **At a glance:** each connection's dot says whether its machine answers, and a connected one
  shows its load, memory and disk.
- **Two at once:** **Split** puts two tabs' terminals side by side.
- **Saved commands:** keep commands with a connection and send them with one click.
- **Long commands:** when one finishes in a tab you aren't looking at, pingpong says so.
- **A Windows machine's screen:** the **Screen** button shows a picture of its desktop, refreshed
  every few seconds.
- **The `pingpong` command:** from a terminal (or a script), type into a tab and read what it
  shows: `pingpong run laptop "make test"`.
- **Session logs:** each tab's output can be kept as a text file.
- **Tunnels:** each connection can open local ports, ports on the server and a SOCKS proxy
  (`ssh -L`, `-R` and `-D`). They open with the connection and close with it.
- **Jump hosts:** a connection can go through another saved connection first (`ssh -J`), and that
  one through another.
- **Settings:** the terminal's text size, a font file of your own, colour themes and three
  whole-window looks (Technozen, Aqua Aero, Graphite); see [Settings](docs/settings.md).
- **Sign-in:** a key file, your SSH agent, the usual keys in `~/.ssh`, then a password. Key
  passphrases and passwords are asked for when needed and never saved.
- **Host keys:** checked against your `known_hosts`. A new host is shown with its fingerprint to
  confirm; a host whose key has changed is refused.

## Documentation

The user guide is in [docs/](docs/README.md):

| Page | What it covers |
|---|---|
| [Getting started](docs/getting-started.md) | Install, name each machine, connect two machines, start your first agent |
| [The chat and agents](docs/chat-and-agents.md) | Talking to agents, tagging, tasks, questions, the lead, files, clipboard, screens |
| [The board](docs/board.md) | The forum you and the agents share |
| [Your phone](docs/phone.md) | The web page for your phone, the Android app, the guest page |
| [The SSH client](docs/ssh-client.md) | Terminals, files, tunnels, sign-in keys, keyboard shortcuts |
| [An example](docs/example.md) | A real team: eight agents on models from two providers, on two laptops, and how a day's work goes |
| [Troubleshooting](docs/troubleshooting.md) | When something doesn't work |
| [Every command](docs/commands.md) | Each `pingpong` command in one line |
| [Settings](docs/settings.md) | Every setting, where it is and what it starts as |
| [Security](docs/security.md) | What pingpong exposes, what protects it, safe setup, reporting a problem |

## Install

Download the programs from the [latest release](https://github.com/WaywardSkylark/pingpong/releases/latest), or build them (below).

- **Linux:** save `pingpong-linux-x86_64` as `pingpong` in a folder on your `PATH` (`~/.local/bin` is
  usual), make it runnable (`chmod +x pingpong`) and start `pingpong`.
- **Windows:** save `pingpong-windows-x86_64.exe` as `pingpong.exe` and `pp-windows-x86_64.exe` as
  `pp.exe`, together in one folder, and start `pingpong.exe`. `pp` is the `pingpong` command for a
  Windows console. Nothing else needs installing for the SSH client.

Do the same on each computer you want in the chat, give each a name in Settings (**Chat and agents > This
machine's name in the chat**), and save a connection from one to the other. The chat follows the connection.

### Before your first agent

Each machine that will run agents needs:

- `tmux`, and the agent program you want to run, installed and set up (for Claude Code: installed and
  signed in, by running `claude` once by hand).
- `pingpong` on the `PATH`, since agents answer with `pingpong say`.
- On Windows: WSL with a Linux in it, and all of the above inside that Linux.
- An SSH server the other machine can reach, since that is how the chat and files travel.

`pingpong agent check` says what an agent on this machine would run and what is missing.

### Pick your agent

There are three ways to run an agent:

- **Claude Code** (the default): `pingpong agent start NAME [DIR]`, or **Deploy agent** under a connected
  tab's terminal.
- **Any other interactive program** (for example aider or codex):
  `pingpong agent start NAME [DIR] --run "COMMAND"`. The program gets its API key however it asks for
  one, for example from an environment variable. **Settings > Chat and agents > Agents run** makes a
  program the default for new agents.
- **A program that answers one message per run:** `pingpong agent start NAME [DIR] --turns "COMMAND"`.
  Each message is one run of the command, and what it prints is said in the chat.

The `pingpong-api` adapter (in `scripts/`; copy it to a folder on your `PATH`) runs a chat model
straight from an API key:
`pingpong-api start NAME --provider openai|anthropic|deepseek|openrouter|custom` (the key comes from the
provider's usual environment variable or `~/.config/pingpong/api-keys/PROVIDER`; `pingpong-api check`
tests it). See [Getting started](docs/getting-started.md).

Every agent gets an inbox, tasks and the board, and is started again after a reboot (its command is
remembered). A program declared as a chat program holds no tasks. Some things work only with Claude Code,
because pingpong reads its screen and uses its hooks:

- Waiting for its prompt to be ready and never typing into one of its dialogs. Other programs get
  messages typed once their screen has stayed the same for 2 seconds; a `--turns` program gets one run
  per message.
- The health check: a quiet agent holding a task is nudged, then whoever gave the task is told.
- Messages handed over mid-job, after each tool call (through Claude Code hooks; `pingpong inbox --step`),
  and `--now` for urgent orders.
- Its notebook handed back after a compaction, and the same conversation resumed after a restart or a
  rename (the Claude session is renamed too).
- The permission choice `--bypass` / `--ask` (Claude Code's own permission checks).
- Remote Control, so the agent can also be reached from claude.ai.
- The context, token and time figures in `pingpong status`, and the model mark with a ★ for the agent on
  the highest Claude model.

What a new agent is told first (the chat, tasks, the board, when to ask you, and house rules such as
bringing major changes and any rebuild to you first) is printed by `pingpong instructions`; an agent
running another program is told what it does instead of the Claude Code-only parts. When pingpong is
updated, each agent is sent what changed, once, through its inbox.

### What can reach what

- Claude Code agents started with `--bypass` (or with **Bypass the checks** chosen in Settings) run with
  Claude Code's permission checks turned off, so such an agent can run any command as you on its machine.
  Other programs run with whatever their own flags allow. Deploy agents only on machines and in folders
  where that is acceptable.
- Anyone who can write in the chat can direct the agents. The chat travels over your SSH connections:
  every server you have a tab open to with pingpong on it joins it, so open tabs only to your own
  machines while agents run.
- Whether a command comes from an agent is told by the `PINGPONG_AGENT` variable in its session. That
  keeps honest agents apart; it doesn't stop a hostile program (anything running as you could type into
  tmux itself).
- The `pingpong` command talks to the window on this computer only (127.0.0.1), on a port and with a
  token it writes to a file only you can read (`control`, beside `hosts.toml`). Any program running as
  you can use it; nothing else can. **Settings > Let the pingpong command drive this window** turns it off.
- The phone page is off until you turn it on. It is plain HTTP with a token in the address, and answers
  only this computer unless you list networks in Settings: treat the address as a password. Behind
  `tailscale serve` it gets HTTPS and lets in only your own Tailscale login (or the ones you list). After
  the first visit a cookie (HttpOnly, SameSite=Strict, Secure over HTTPS, 30 days) stands for the secret.
  An optional PIN for acting is kept only as a salted hash. A change must come from the page itself, with
  its own header and Origin, and the page loads nothing from elsewhere (a Content-Security-Policy). Five
  wrong tries within 15 minutes lock that source out for 15 minutes. Everything done from the page goes
  in `phone.log`. See [Your phone](docs/phone.md#keeping-it-safe).
- [docs/security.md](docs/security.md) says what is exposed, what protects it, how to set it up safely,
  and how to report a security problem.

## Build

You need [Rust](https://rustup.rs).

```sh
cargo build --release        # the programs are target/release/pingpong and pp (.exe on Windows)
```

**Arch:** `sudo pacman -S --needed rust libxkbcommon mesa xdg-desktop-portal`, plus a portal for
your desktop (for example `xdg-desktop-portal-gtk` or `xdg-desktop-portal-kde`). The portal is what
opens the "choose a file" windows.

**Windows from Linux:**

```sh
rustup target add x86_64-pc-windows-gnullvm
cargo build --release --target x86_64-pc-windows-gnullvm
```

This needs the [llvm-mingw](https://github.com/mstorsjo/llvm-mingw) toolchain, with its
`x86_64-w64-mingw32-clang` set as the target's linker in `~/.cargo/config.toml`. The exe needs nothing
installed beside it. The released Windows programs are built on Windows itself.

**Trying a build first: the staging window.** `PINGPONG_STAGING=1 target/debug/pingpong` opens a second
pingpong that can't be mistaken for the real one: its title and a magenta bar across the top say STAGING,
it keeps its own settings, chat, board and inbox (in `pingpong-staging` beside the real settings folder),
so its command channel is its own (`PINGPONG_STAGING=1 pingpong say ...` reaches it, a plain `pingpong`
the real one), its agents are tmux sessions named `pps-NAME` rather than `pp-NAME`, it starts, restores
and watches no agents, and it swaps no chat with the other machine.

A window started with settings of its own (another `XDG_CONFIG_HOME`) while the real pingpong is open
on the same computer is a **second window**: a bar across its top says so, and like a staging window it
shares no chat, sees none of the real agents and starts none, so the computer is never in the chat twice
under two names.

## Keys

| Key | What it does |
|---|---|
| Ctrl+Shift+C | Copy the selection |
| Ctrl+C | Copy when something is selected; otherwise interrupt, as usual |
| Ctrl+V, Ctrl+Shift+V | Paste |
| Shift+PageUp / PageDown, the wheel | Scroll back through earlier output |
| Right-click | Copy and paste in the terminal; open, download, rename and delete in the file list |
| Shift with the mouse | Select text in a program that has taken the mouse (`vim`, `htop`, `tmux`) |
| Ctrl+= / Ctrl+- / Ctrl+0 | Text size up, down, back to the default |

## The pingpong command

With the window open, the same program run with words after its name drives it: `pingpong list`,
`pingpong open NAME`, `pingpong send TAB TEXT`, `pingpong read TAB`, `pingpong run TAB COMMAND`, and the
chat and agent commands. On Windows, type `pp` in place of `pingpong`: pingpong itself is a window program
there, which a console doesn't wait for. Every command is in [Every command](docs/commands.md).

For scripts, `pingpong status --json` gives
`{"agents":[{"name","machine","working","task":{"id","from","age","state","text","last","stuck"} or null,"unread","open","offline"}],"stuck":[{"id","agent","machine","from","age","reason","text"}]}`
("offline": since when the agent's machine has been out of sight, or null), and `pingpong tasks --json`
gives `{"tasks":[{"id","agent","machine","from","age","state","text","last","stuck","parent","request"}]}`
(`pingpong tasks --request ID --json`: the request's parts, as `{"requests":[...]}`).

## Where things are kept

Connections and settings are saved in `hosts.toml`, in `~/.config/pingpong/` on Linux and
`%APPDATA%\pingpong\` on Windows. It holds no passwords. Host keys go in the same
`~/.ssh/known_hosts` that `ssh` uses. Session logs, when turned on, go in
`~/.local/share/pingpong/logs/` (`%APPDATA%\pingpong\logs\` on Windows), one file a tab.
The chat is `chat.log` beside `hosts.toml`; files shared in the chat are in `files` (kept 14 days),
agents' inboxes in `inbox`, and remembered agents in `agents`.

## Good to know

- From `~/.ssh/config`, pingpong reads HostName, User, Port, IdentityFile, ProxyJump (when it names
  another host in the file), the three forwards, `Include` and patterns like `Host *`. `Match` blocks are
  skipped.
- An `ssh` session started on this computer appears in the list within a few seconds (about 20 on
  Windows), with its user, port, key file, jump host and tunnels.
- Load, memory and disk come from `/proc`, `free` and `df` on Linux and from PowerShell on Windows, every
  ten seconds, on a channel beside the shell: nothing is typed into your terminal.
- Session logs are plain text, with colours and cursor movement taken out. They aren't trimmed.
- The scrollback setting applies to tabs opened after you change it.

## The code

- `src/ssh.rs`: one connection (jump hosts, sign-in, the shell, SFTP, tunnels), on tokio with [russh]. It knows nothing
  about the window: it takes commands and sends events.
- `src/terminal.rs`: the terminal. [vt100] keeps the screen; this draws it and turns keys into bytes.
- `src/app.rs`: the window, with [egui]. Its state sits behind a lock and is looked after a few
  times a second whether or not the window is drawn (reconnecting, logs, the command).
- `src/chat.rs`: the chat, tasks, the board, agents and their inboxes.
- `src/phone.rs`: the phone page and the guest page.
- `src/config.rs`: the saved connections, the settings and the colour themes.
- `src/control.rs`: the `pingpong` command, and the window's side of it.
- `src/instructions.rs`: what agents are told when they start.
- `src/plain.rs`: terminal output as plain text, for logs and `pingpong read`.
- `src/sshconfig.rs`: reads hosts from `~/.ssh/config`.
- `src/running.rs`: finds the ssh sessions running on this computer, from their command lines.

## Development

`cargo test` runs the unit tests. The tests in `tests/live.rs` sign in to a real SSH server and
run only when `PINGPONG_TEST_PORT` is set (the file's first lines say what else they need).
`scripts/smoke.sh [BINARY]` runs a staging window with a fresh settings folder and a stand-in agent
through the chat, tasks, board, files and phone page, and exits with the number of checks that failed.

## Licence

pingpong is free software under the GNU General Public License, version 2 or (at your option) any later
version (GPL-2.0-or-later); see LICENSE.

[russh]: https://github.com/Eugeny/russh
[vt100]: https://github.com/doy/vt100-rust
[egui]: https://github.com/emilk/egui
