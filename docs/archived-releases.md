# Archived Releases

Every version of pingpong up to 0.17.0 and what changed in it, newest first. pingpong began on 29 November 2026 in a
private repository; this public one starts at 0.16.0. For the newest version, see the
[releases](https://github.com/WaywardSkylark/pingpong/releases) and the [changelog](../CHANGELOG.md).

From 0.9.0 on, the notes are the changelog's. Before that there was no changelog, and they are summarised from the
commit messages.

| Version | Date | Released |
|---|---|---|
| 0.17.0 | 22 December 2026 | yes |
| 0.16.0 | 18 December 2026 | yes |
| 0.15.1 | 5 December 2026 | no |
| 0.15.0 | 4 December 2026 | no |
| 0.14.1 | 4 December 2026 | no |
| 0.14.0 | 4 December 2026 | no |
| 0.13.1 | 3 December 2026 | no |
| 0.13.0 | 1 December 2026 | no |
| 0.12.3 | 30 November 2026 | no |
| 0.12.2 | 30 November 2026 | no |
| 0.12.1 | 30 November 2026 | no |
| 0.12.0 | 30 November 2026 | no |
| 0.11.5 | 30 November 2026 | no |
| 0.11.4 | 30 November 2026 | no |
| 0.11.3 | 30 November 2026 | no |
| 0.11.2 | 30 November 2026 | no |
| 0.11.1 | 30 November 2026 | no |
| 0.11.0 | 30 November 2026 | no |
| 0.10.1 | 30 November 2026 | no |
| 0.10.0 | 30 November 2026 | no |
| 0.9.0 | 30 November 2026 | no |
| 0.8.0 | 29 November 2026 | no |
| 0.7.0 | 29 November 2026 | no |
| 0.6.0 | 29 November 2026 | no |
| 0.5.2 | 29 November 2026 (UTC) | privately |
| 0.5.1 | 29 November 2026 (UTC) | privately |
| 0.5.0 | 29 November 2026 (UTC) | privately |
| 0.1.0 | 29 November 2026 (UTC) | no |

## 0.9.0 to 0.17.0

### 0.17.0 (22 December 2026)

- Agents can run in a sandbox (`--sandbox edit|read`, Linux), with caps on memory, processes, run time
  and output; secrets are kept out of the chat, logs and agents' environment; listed destructive steps
  and owned files wait for your yes; every tool call is in an audit log (`pingpong audit`).
- The chat between machines picks up where it was after a restart or a trimmed log, and each message
  reaches an agent once; old tasks and merge-queue entries expire; `pingpong reassign`.
- One adapter per kind of agent; `pingpong caps` says what each agent can do; `/model @NAME MODEL`
  switches an agent's model, kept over restarts; API providers are small files.
- `pingpong changes` lists the files a task changed; two agents on one file are told; a task that changed
  files closes with a report.
- Orders wait for a slot (limits, priority, free memory); `order any --needs`; retries.
- `pingpong cost` and `pingpong stats`, also as a tab and on the phone page; rules for who says yes
  (`pingpong rules`).
- Install: what Linux needs is written down; the helper scripts come with a release; an agent isn't
  started in a folder that isn't there; pingpong on Windows without WSL is documented.

### 0.16.0 (18 December 2026)

- pingpong is free software under GPL-2.0-or-later.
- `pingpong-api`: an agent straight from an API key (OpenAI-compatible services and Anthropic).
- The docs and the window treat Claude Code as one agent program among others.
- Safer phone page: it answers this computer only until you list a network; with a PIN set, writing in
  the chat, answering a question and dismissing a task ask for it too; twenty wrong PINs in all lock
  acting for everyone; a network of `/0` is ignored.
- Safer chat: a request to open a link or file that came from another machine shows an **Open** button
  and no longer opens by itself; control characters are taken out of lines from elsewhere; root commands
  with invisible characters or over 300 characters are refused.
- Agents' instructions (version 9) hold only what is true in any project; a team's own rules live on the
  board. `docs/security.md` says what pingpong exposes and how to set it up safely.

### 0.15.1 (5 December 2026)

- In a narrow window (half a screen, a tiling desktop tile) the chat stays in view: the connections
  list gives way first.
- `pingpong queue show` says plainly when a commit isn't in the entry's repository.

### 0.15.0 (4 December 2026)

- Helper scripts: `pingpong-doctor` (one screen of checks), `pingpong-recap [HOURS]` (what happened while
  you were away) and `pingpong-tidy [REPO]` (merged branches and their worktrees; `--go` removes them).
- `pingpong needs`: one list of what waits for you (questions, branches to merge, stuck tasks), also in the
  window's side panel.
- `pingpong dismiss ID [WHY]` closes any open task; `pingpong stop all` (or **Stop all**) interrupts every
  agent.
- A review screen for branches ready to merge, in the window and on the phone page: the diff, line
  comments, Merge and Send back.
- Workspaces: `pingpong workspace new|done|list` and `agent start --workspace` give a task its own branch
  and worktree.
- `pingpong task ID` tells one task's whole story; `pingpong order --after ID` makes a task wait for
  another; `--now` reaches a working agent at once where its program allows.
- Saved roles (`pingpong role`), standing jobs (`pingpong every`), and project checks run by
  `pingpong ready` from a `.pingpong-checks` file.
- For Claude Code agents: how full the context is, tokens written and time worked, in `pingpong status`
  and the Agents list.
- Android app 0.13.1: no longer closes in the background.

### 0.14.1 (4 December 2026)

- `pingpong agent start NAME [DIR] --turns "COMMAND"`: any program that answers one message per run can
  be an agent. The helper scripts `pingpong-dsh`, `pingpong-chatbot` and `pingpong-localbot` use it.

### 0.14.0 (4 December 2026)

- `pingpong agent start NAME [DIR] --run "COMMAND"` runs an agent on any program, and brings it back after
  a restart.
- `pingpong-dsh` starts DeepSeek Harness agents through pingpong.
- An agent's notebook, handed back after a restart, includes its open tasks and its folder's branch.

### 0.13.1 (3 December 2026)

- The phone page and Android app gain a Tools tab (shared clipboard, open tasks, a tab's terminal, each
  machine's state), uploads, and sending a line to a tab (with the PIN when one is set).
- The page checks who is asking before reading a request's body.

### 0.13.0 (1 December 2026)

- Orders for an agent whose machine was away still arrive, marked late, and the giver is told; a message
  held back by a rule is said in the chat, never dropped.
- Reports and asides wait until an agent is idle; a chat-only program holds no tasks, so no reply loops.
- Safer: chat-sync can't speak in the owner's name, the page's script is allowed by its hash, PIN tries
  are counted per session.
- The window reads well at large text sizes; the phone page's address is in Settings; the tab you were on
  comes back.
- The web page shows the merge queue, claims, agents' notebooks and a Screen view for Linux tabs.
- Shorter agent instructions in sections; `pingpong env` says what an agent's machine has.

### 0.12.3 (30 November 2026)

- A Shared files view beside Chat and Board.
- The yellow bar can be dismissed without answering.
- Files on the web page: sound and video players, dates, and the right file types.

### 0.12.2 (30 November 2026)

- A progress bar for the request in hand, in the window and on the web page.
- The chat's width is capped so the terminal always has room.
- Clearer messages and empty states in the window and on the command line.
- An agent renamed twice keeps its tasks.

### 0.12.1 (30 November 2026)

- Mid-job messages also arrive after a step that failed.

### 0.12.0 (30 November 2026)

- Agents hear each other mid-job: after each step, an agent whose program supports it is handed what
  can't wait, without interrupting it.
- `pingpong board watch THREAD`: new posts on a watched thread reach the watcher.
- Clearer confirmations, errors and empty states on the web page and in the app.

### 0.11.5 (30 November 2026)

- The chat's top row wraps instead of widening; the Stuck list shows five, then Show all; the empty window
  says what to do.
- The page sends .apk files as Android packages.

### 0.11.4 (30 November 2026)

- A renamed agent keeps the tasks and reminders it was given under its old name.

### 0.11.3 (30 November 2026)

- A machine out of sight stays listed, its agents greyed with "offline since HH:MM", and the chat says when
  it leaves and returns.

### 0.11.2 (30 November 2026)

- `from @NAME` in the chat box (or a click on a name) shows that sender's recent messages;
  `pingpong chat --by NAME`.
- A second window on the same settings is fully separate.

### 0.11.1 (30 November 2026)

- Requests as a tree: `pingpong tasks --request ID`, the window's Tasks list and the page's Requests.
- The Stuck list counts only real tasks.
- Settings' Defaults resets only the font, size and colours.
- Reference pages for every command and setting; clearer messages for mistyped commands.
- Android app 0.11.2: confirmations, screen pictures in the app, sign-in renews itself.

### 0.11.0 (30 November 2026)

- For agents: `claim`, `ready` and the merge queue, `remind`, `drop`, a notebook (`note`, `notes`),
  `peek`, `build` (one at a time per machine) and `workspace`.
- Messages reach idle agents more reliably.
- The web page: sign-in by address and cookie, owner-only behind Tailscale HTTPS, lockout, an action log,
  an optional PIN; a phone layout.
- An Android app (`android/`) with notifications.
- Off by default: root commands through the question bar (`pingpong root`), and mouse and keyboard on a
  Linux desktop.

### 0.10.1 (30 November 2026)

- The web page's Board tab holds the user guide.
- Renaming a Claude Code agent renames its session too.

### 0.10.0 (30 November 2026)

- The web page is a remote: questions, tags, tasks and the Stuck list, start and stop agents, the board,
  screens, shared files, search and the guide.
- A read-only guest page, off until turned on.
- The web page: proxies, cross-site requests, file names and the token all checked.
- `pingpong tasks` (`--agent`, `--stuck`, `--json`); every machine's agents in the window.
- The board is a tree: threads under threads.
- A check before Deploy names what is missing; the permission bypass is a choice; agents can run other
  programs than Claude Code.
- A Start an agent button and empty screens that say what to do; new agents get a random name.
- A user guide in `docs/`.

### 0.9.0 (30 November 2026)

- The window: the chat beside the terminal (or in its own window), three looks (Technozen, Aqua Aero,
  Graphite), a new icon, settings under headings, text size that scales everything.
- The chat: `@` completion, `@everyone`, untagged messages to the `chat` agent, a yellow bar and
  `pingpong ask` for questions, search, a shared clipboard.
- Agents: an inbox that types only into a ready prompt, tasks (`done`, `failed`, `blocked`, `status`,
  `wait`), a lead (`/lead`), renaming, sessions resumed after a restart, versioned standing instructions,
  `pingpong send` and `pingpong screen`.
- The board: a forum of categories, threads and posts.
- The phone: a page for your own devices on your private network.
- A staging window (`PINGPONG_STAGING=1`) for trying changes.

## Before 0.9.0

### 0.8.0 (29 November 2026)

- The board: general rules and the current project, under the connections beside the chat (`pingpong board rule` adds a rule).
- Four looks for the whole window, each with a painted scene: Bryce, Frutiger Aero, Technozen and Vectorheart.
- The chat: agents can be renamed (`/rename`); a name anywhere in a message makes it an order; delivered orders get a
  tick and busy agents say so; the agent on the highest model gets a star; typing `@` lists the agents.
- New lines reach the other machine at once instead of on the next check.
- The text size setting scales the whole window, not only the terminal.
- The guard against key-shaped text in the chat was removed.

### 0.7.0 (29 November 2026)

- The chat: one conversation shared by both machines, along the bottom of the window. A connection in either direction is enough.
- Agents: Claude Code in tmux sessions, started with `pingpong agent start NAME` or **Deploy agent**.
- `@name ...` in the chat (or `pingpong order`) types into an agent's prompt; `/stop` interrupts it and `/kill` ends it.
  Agents answer with `pingpong say` and can give each other orders, within limits.
- Agents on both machines are listed above the connections; a click opens the agent's terminal in a tab.
- On Windows the agents live in WSL, which is kept awake while any agent runs.
- Fix: newer key types in `known_hosts` no longer stop every connection.

### 0.6.0 (29 November 2026)

- The `pingpong` command (`pp` on Windows) drives the open window from a terminal: list, status, open, send, read, run, close, log.
- A dropped connection reconnects by itself and keeps what was on screen.
- Each connection's dot says whether its machine answers; a connected one shows load, memory and disk.
- Split view, saved commands, **Copy to** between two tabs' machines, a notice when a long command finishes out of
  sight, and session logs as plain text.
- Screen: a picture of a Windows machine's desktop.
- Connections are served while the window is hidden.
- A settings file that can't be read is kept aside instead of being overwritten.

### 0.5.2 (29 November 2026, 03:56 UTC)

- An `ssh` session whose entry was deleted, or with adding turned off, shows under "Running now" for as long as it
  runs, with **Save** to keep it. Before, a deleted one never came back.
- Windows: finding running sessions is more reliable, says why when it fails, and also finds PuTTY and plink sessions.
- Settings says what is running right now, or why the look failed.

### 0.5.1 (29 November 2026, 03:34 UTC)

- `ssh` sessions already running in terminals on the computer join the Connections list, with their user, port, key
  file, jump host and tunnels, and are marked while they run. A switch in Settings turns this off.

### 0.5.0 (29 November 2026, 03:15 UTC)

The first release: everything added since 0.1.0.

- Folders upload and download with everything in them, with one progress bar; dropped folders upload too.
- Tunnels: local ports, ports on the server and a SOCKS proxy, opened and closed with the connection.
- Jump hosts: a connection can go through another saved connection.
- Programs in the terminal that ask for the mouse get it; Shift keeps it for selecting text.
- Settings: text size, your own font, five colour themes and a custom one, scrollback length.
- On launch: hosts from `~/.ssh/config` are imported, and last session's tabs open again. Both can be turned off.
- A workflow that builds and publishes a release.

### 0.1.0 (29 November 2026, 02:37 UTC)

The first commit: an SSH client for Windows and Linux with saved connections, a terminal and file transfer. Host keys
are checked against `known_hosts`; sign-in is by key file, SSH agent, the usual keys or a password.
