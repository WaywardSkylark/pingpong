# Troubleshooting

**On Linux, pingpong ends as soon as it's started.** Start it in a terminal: it says why. Most often a library
is missing, or the program is for a newer Linux. See [what Linux needs](getting-started.md#what-linux-needs).

## The chat

**The other machine doesn't see my messages.** The chat travels over an SSH connection between the two
machines. One of them needs a tab connected to the other. Check that tab is open and its dot is green.

**A window says STAGING, or "second window", across the top.** That window keeps its own chat and agents
and shares nothing with the other machine. Use the real pingpong window.

**I tagged an agent and nothing happened.** Look at the marks after your message:

- An answer listing the running agents: no agent has that name. Check the spelling.
- No ✔: it hasn't reached the agent's inbox yet.
- One ✔: it is in the inbox, waiting to be typed in. If the agent is busy it reads it when it finishes.
  With Claude Code, it waits for the prompt to be ready, and if the terminal shows a question or a dialog,
  nothing is typed until that is answered: click the agent under **Agents** to open its terminal and
  answer it. Another program gets it once its screen has stayed the same for 2 seconds.
- Two ✔: the agent has read it.
- "No answer yet": the agent was idle and hasn't answered in three minutes. Open its terminal to see why.

**A plain message (no tag) reached no agent.** An untagged message goes to the agent named in **Settings >
Chat and agents > Untagged messages go to** (`chat` unless changed) when it's running, or else to the lead,
or else to the only agent there is. With several agents, no lead and none of them that one, it reaches
nobody, and so it does when that setting is empty. Tag the agent you mean, or name a lead with `/lead @name`.

**An agent ignored an old message.** Talk older than a minute is treated as history and isn't acted on. An
order still reaches its agent up to 12 hours late, and an answer up to two.

## Agents

**An agent won't start.** pingpong checks first and says what's missing (tmux, the agent's program:
Claude Code unless **Agents run** or `--run` says otherwise, pingpong on the `PATH`, WSL on Windows), with
how to install it. Run `pingpong agent check` on that machine to see the same list. For an agent run
through `pingpong-api`, `pingpong-api check` tests the provider and its key. See
[pick your agent](getting-started.md#3-pick-your-agent).

**An agent sits still and doesn't act on orders.** With Claude Code: if its permission checks are set to
ask (**Ask each time** at the first agent; "asked each time" in Settings), it waits in its own terminal at
each check. Click it under **Agents** and answer there, or change **Settings > Chat and agents > Agents'
permission checks** for agents started afterwards. With another program: it may be waiting on a question
of its own; click it under **Agents** to see its terminal.

**On Windows, it says WSL is missing.** Only agents that pingpong starts need WSL. The window, the chat and
connections work without it, and so does an agent you start yourself: see
[An agent in Windows, without WSL](agents-any-program.md#an-agent-in-windows-without-wsl).

**A listen agent went quiet, or left the list.** pingpong didn't start it and can't wake it. A message waits
until the agent runs `pingpong listen NAME` again (`pp listen NAME` on Windows), and half an hour after it last
listened it's taken off the list. Look in its own console: it may have stopped listening, or be waiting for you to
allow a command.

**On Windows, agents don't show under Agents.** The agents pingpong starts on Windows run in WSL, and the window
only looks there with **Settings > This machine > Look for agents in WSL** on. Starting an agent from this window
turns it on. Otherwise tick it and start pingpong again.

**Clicking an agent doesn't open its terminal.** The agent's terminal is reached over SSH, even on this
machine (to 127.0.0.1). This machine's SSH server must accept your own key. If it doesn't listen on port 22,
set `local_ssh_port` in `hosts.toml`.

**An agent was gone after a restart.** Agents come back when pingpong starts again: a Claude Code agent
in its own conversation, another program started again with the same command. One ended with `/kill` is
forgotten; a Claude Code agent whose conversation is gone starts fresh.
One whose folder isn't there any more (moved, or on a disk that isn't mounted yet) isn't started, and the chat
says so.
`pingpong agent start NAME` brings back one that is remembered but not running.

**An agent says `done` was refused.** With two or more tasks open, `pingpong done`, `failed` and `blocked`
need the task's id first. The error lists the open ones. A task that changed files needs a report: the
error shows the command to fill in.

**`pingpong claim` is refused.** Someone else holds that path, a folder around it or something inside
it: the message names them. Ask them, or use `--anyway` to share it. `pingpong claims` lists who holds
what; claims lapse after 12 hours.

**`pingpong build` hasn't started.** Builds run in turn on each machine: one, or two while there is memory
and load for both. `pingpong builds` shows
the one running and those waiting, in turn. The next one also waits while there is too little memory for
a build, or while the cores are full (15 minutes at most for the cores): `pingpong builds` and
`pingpong status` say so, and `pingpong load` shows the figures.

## Root commands

**`pingpong root` says root commands are turned off.** Tick **Settings > This machine > Let agents ask
for root commands** on that machine. They work on Linux only, through sudoplz, which must be on the
`PATH` or in `~/.local/bin`, with your password stored in it.

**Run did nothing, or says to answer on another machine.** A root command is answered on the machine it
would run on: its own window, or its own phone page.

**It says it was asked before pingpong started again.** The exact command is kept only by the window that
was asked. After a restart the agent has to ask again.

**The lead's `pingpong root-answer` is refused.** The lead answers only after the wait in **Settings >
This machine** (10 minutes unless changed), never for its own request, only while it's a running agent,
and always with a reason.

## The mouse and keyboard

**`pingpong input` does nothing.** Check, on the machine being driven: **Let agents use this machine's
mouse and keyboard** is on; nobody has used the mouse or keyboard for a minute; no password or permission
dialog is open; and ydotool (with its daemon, on Wayland) or xdotool (on X11) is installed. Windows and
other desktops say so instead of acting. `pingpong input --show ...` prints what it would run.

**pingpong's window ignores my clicks.** While an agent uses the mouse and keyboard, and for 30 seconds
after, pingpong's own window ignores clicks and keys, and says why.

## The phone page and the app

**The address with the secret doesn't open the page.** After five wrong secrets or PINs in 15 minutes from
one place, that place is locked out for 15 minutes (one line in the chat says so). Through `tailscale
serve`, nobody comes in until Tailscale has said who owns the machine, and only that login (or those listed
in **Tailnet logins it lets in**) is let in.

**A browser is signed in that shouldn't be.** `pingpong phone --new-token` signs every browser out and
changes the address. `pingpong phone --log` shows what was done from the page.

**The Android app won't load the page.** It loads only `https` addresses, or plain `http` to Tailscale's
addresses and 127.0.0.1. **Change address** in its menu asks for the address again: paste what `pingpong
phone` prints. Notifications come about once a minute while the phone is in use, and less often when it's
idle: Android decides.

## Connections

**It won't reconnect.** It isn't tried when you ended the session yourself (`exit`, closing the tab), when
the host's key has changed, or when sign-in was refused.

**"Host key changed".** pingpong refuses a host whose key differs from `known_hosts`. If you know why it
changed (the machine was reinstalled), remove its old line from `~/.ssh/known_hosts` and connect again.

**A running ssh session isn't in the list.** ssh inside WSL can't be seen, and neither can a PuTTY session
opened from a saved profile. **Settings** shows what's found right now, or why the look failed.

**A host I deleted from the list stays gone.** Hosts from `~/.ssh/config` are added once.
**Settings > Import now** brings back deleted ones.

## The `pingpong` command

**It does nothing, or can't reach the window.** The window must be open on the same computer, and
**Settings > Let the pingpong command drive this window** must be on.

**On Windows, the console doesn't wait for it.** Type `pp` instead of `pingpong`: `pingpong.exe` is the window,
`pp.exe` the command for a console.

**A file won't share.** Shared files can be 20 MB at most.

## Screens

**The Screen button shows nothing.** The Windows machine needs the helper set up, and someone signed in: a
locked or signed-out machine has no screen to show.

**`pingpong screen` fails on Linux.** It tries the desktop's screenshot service (Cinnamon's or GNOME
Shell's) through `gdbus`, then `grim` (sway, Hyprland and other wlroots desktops) and `spectacle` (KDE),
then the desktop portal through `python3` with PyGObject. When none works, it names the package to install
for that desktop.

## The terminal

**Columns don't line up.** The font you chose isn't monospace. Pick one where every letter is the same width.

**A new scrollback size doesn't apply.** It applies to tabs opened after you change it.

**I can't select text in vim, htop or tmux.** Hold Shift while you select.
