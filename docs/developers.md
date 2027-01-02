# For developers

How to build pingpong, try a build safely, run the tests, and where things are in the code.

## Build

You need [Rust](https://rustup.rs), git and a C compiler (Debian, Ubuntu: `sudo apt install git gcc libc6-dev`), and
to run it, [these libraries](getting-started.md#what-linux-needs).

```sh
git clone https://github.com/WaywardSkylark/pingpong && cd pingpong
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

## Tests

`cargo test` runs the unit tests. The tests in `tests/live.rs` sign in to a real SSH server and
run only when `PINGPONG_TEST_PORT` is set (the file's first lines say what else they need).
`scripts/smoke.sh [BINARY]` runs a staging window with a fresh settings folder and a stand-in agent
through the chat, tasks, board, files and phone page, and exits with the number of checks that failed.
`scripts/sync-test.sh run [BINARY [BINARY_B]]` (Linux) runs two windows, each with its own home, settings,
display and tmux socket, that swap chat over a private SSH server. It cuts the link, loses an answer,
restarts each side and trims a `chat.log`, then checks that both sides have every line once, in order,
and that nothing was sent again. With a second binary the two sides run different versions.
`scripts/sync-test.sh once` sends everything again after restarts and checks that each message reaches
its agent once, for an agent run per message and for one that reads its inbox. `scripts/sync-test.sh
expiry` starts the windows on a chat with old tasks in it and checks that they expire and that it's said once; `expiry-off` does it with the machine that made them switched off, in 6 minutes.
`scripts/sync-test.sh` alone lists the commands for doing the same step by step.

## Scripting

For scripts, `pingpong status --json` gives
`{"agents":[{"name","machine","working","task":{"id","from","age","state","text","last","stuck"} or null,"unread","open","offline"}],"stuck":[{"id","agent","machine","from","age","reason","text"}]}`
("offline": since when the agent's machine has been out of sight, or null), and `pingpong tasks --json`
gives `{"tasks":[{"id","agent","machine","from","age","state","text","last","stuck","parent","request"}]}`
(`pingpong tasks --request ID --json`: the request's parts, as `{"requests":[...]}`).

## What can reach what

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
  in `phone.log`. See [Your phone](phone.md#keeping-it-safe).
- [Security](security.md) says what is exposed, what protects it, how to set it up safely,
  and how to report a security problem.

## Reading `~/.ssh/config` and the machines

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
- `src/cost.rs`: what agents used and what it cost, from session and usage files and the prices in `assets/models.toml`.
- `src/stats.rs`: how the work went, worked out from the chat's lines: for the command, the window's Stats tab and
  the phone's `/stats`.
- `src/changes.rs`: which files an agent changed for a task, from the audit log and git.
- `src/adapter.rs`: what differs between the kinds of agent (Claude Code, `--run`, `--turns`, `pingpong listen`): starting,
  stopping, handing over a message, telling whether it's working. A new kind is one `impl Adapter` with its tests, and a
  line in `KINDS`; the test-only `Kite` there is an example.
- `src/schedule.rs`: which orders are handed over now and which wait (limits, priority, free memory), and which agent
  `order any` picks.
- `src/turns.rs`: what a `--turns` agent's session runs.
- `src/load.rs`: how loaded each machine is, and where heavy work should go.
- `src/tools.rs`: `pingpong peek`, `build` and `workspace`.
- `src/approve.rs`, `src/rules.rs`: the steps that wait for a yes, and whose yes it takes.
- `src/sandbox.rs`, `src/limits.rs`: an agent's sandbox, and its caps on memory, processes, time and output.
- `src/audit.rs`, `src/redact.rs`: the audit log, and secrets kept out of what is stored and shown.
- `src/caps.rs`, `src/usage.rs`: what each agent can do, and how full a Claude Code agent's context is.
- `src/claims_files.rs`, `src/checks.rs`, `src/review.rs`, `src/winreview.rs`, `src/report.rs`: two agents on one file,
  a branch's checks, the review of a branch, and the report a task closes with.
- `src/shot.rs`, `src/input.rs`, `src/clip.rs`: the screen's picture, the mouse and keyboard, the shared clipboard.
- `src/phone.rs`: the phone page and the guest page.
- `src/config.rs`: the saved connections, the settings and the colour themes.
- `src/control.rs`: the `pingpong` command, and the window's side of it.
- `src/instructions.rs`: what agents are told when they start.
- `src/plain.rs`: terminal output as plain text, for logs and `pingpong read`.
- `src/sshconfig.rs`: reads hosts from `~/.ssh/config`.
- `src/running.rs`: finds the ssh sessions running on this computer, from their command lines.
- `src/wsl_read.rs`: one WSL process, kept open for the window's regular checks on Windows.

[russh]: https://github.com/Eugeny/russh
[vt100]: https://github.com/doy/vt100-rust
[egui]: https://github.com/emilk/egui
