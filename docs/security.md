# Security

This page says what pingpong exposes, what protects each part, how to set it up safely, and how to
report a problem. Read it before you start agents or turn on the phone page.

## The one rule behind everything

**Agents run as you.** An agent is a program (Claude Code by default, or any other you set under
**Agents run**) started under your own user account. Claude Code's own permission checks are bypassed
unless you choose otherwise in Settings; other programs follow their own settings, which pingpong does
not control. An agent can read and change everything you can: your files, your SSH keys, pingpong's
settings (including the phone page's secret), and the `pingpong` command itself. pingpong's rules about
who may order, answer or approve bind agents that follow them. They are not a wall against an agent that
has been tricked (by a web page, a file in a repository, or a message) into working against you.

So the real protection is where agents run:

- Run agents only on machines, and in folders, where "this program can do anything I can" is acceptable.
- On Linux, start them in a sandbox (below).
- Better still: give agents their own user account (or a virtual machine or container) that holds none of your
  personal keys or files.
- Don't keep sudo or root access within an agent's reach (see **Root commands** below).

## Codex approvals

The Codex helper asks through pingpong when the app-server requests permission to go beyond its
workspace sandbox. **Commands already allowed inside Codex's sandbox are not checked against
pingpong's destructive-step list**, including commands such as `git push`. No Codex command hook is
installed. A hook error or timeout could otherwise let a command proceed without a decision.
The [provider approval command](agents-any-program.md#asking-permission-from-any-program) requires
an explicit yes even when the destructive-step hook is off.

## Agents in a sandbox

On Linux (WSL included), `pingpong agent start NAME FOLDER --sandbox edit` runs the agent's program
under [bubblewrap](https://github.com/containers/bubblewrap) (`bwrap`), which must be installed. The
sandbox is kept with the agent's name: a restart keeps it, `--sandbox none` takes it away, and
`pingpong agent check` lists the agents that have one. It needs `dev.tty.legacy_tiocsti=0`
(Linux 6.2 or later; `sudo sysctl dev.tty.legacy_tiocsti=0` sets it): without it a program could type
its way out through its terminal, so pingpong refuses to start the agent and says why.

| | `edit` | `read` |
|---|---|---|
| Its folder | can be changed | can be read |
| The rest of the disk | can be read, except what is hidden | the same |
| `/tmp` | its own, gone when it ends | the same |
| `~/.cache` | its own, kept | its own, gone when it ends |

- **Hidden in both:** `~/.ssh`, `~/.gnupg`, the sign-ins of AWS, Google Cloud, Azure, Kubernetes, Docker,
  GitHub's `gh`, git, npm, PyPI and cargo, `.netrc`, password stores and keyrings, Firefox's, Chrome's and
  Chromium's profiles, shell history, pingpong's settings folder, and the folders of the other agents
  pingpong remembers (as they are when this one starts). In WSL, the same goes for the Windows users'
  folders. A secret kept anywhere else, a project's `.env` for one, can still be read.
- **pingpong:** the agent gets no token. Its `pingpong` command passes its words to a small helper
  outside, which runs only the chat, tasks, merge queue, board and notebook commands, always as that
  agent (and adds its tool calls to the audit log, which it can't read, and asks you about its
  destructive steps as for any agent). It can't open tabs, type into shells, start agents, take screenshots or ask for root. `--file`
  isn't passed on either.
- **Claude Code** gets a settings folder of its own, with your settings, skills and plugins read-only, and
  the conversations of its own folder. It is given a copy of your sign-in without the part that renews
  it, so what it could leak stops working within hours. Your own Claude Code outside renews it; if that
  isn't used for a long time, the agent has to wait until it is.
- **`--no-net`** cuts the network off, this computer's own ports included. Claude Code needs the network,
  so it is for other programs.
- Its folder can't be your home folder, or one that holds it.

What a sandbox does not do:

- With the network on, the agent can send out anything it can read, and reach programs that listen on
  this computer.
- It can still write in the chat, and so give orders to agents that have no sandbox.
- In `edit`, what it leaves in its folder (a script, a git hook, a build file) runs with your rights when
  you run it.
- A git worktree keeps its history in the main repository, outside the folder: there, an agent in
  `edit` can change files but not commit.
- Agents started from pingpong for Windows can't have a sandbox yet: pingpong says so and doesn't start
  them.

## Caps on an agent

An agent that runs away (a build that eats all memory, a script that keeps starting itself) can take the
whole machine with it. Give agents a cap in Settings > Chat and agents (**Each agent may use**), or one
agent its own: `pingpong agent start NAME --mem 4G --procs 512`. There is no cap until you set one.

- A cap counts the agent and everything it started. Over it, that agent is stopped with all it started,
  the others go on, and a line in the chat says which cap it was. `pingpong agent start NAME` brings it
  back with its conversation.
- Where systemd runs user sessions, the agent starts in a systemd scope and the kernel holds it to the
  cap. Over the process cap there, new processes simply fail and the agent goes on; the chat says so once.
- Elsewhere on Linux (WSL without systemd), pingpong adds up the agent's memory and processes once a
  second. Something that grows very fast can go past the cap for up to a second before it's stopped.
- A program that detaches itself completely within that second can slip out of the count. Caps
  protect against accidents; they are no wall against a program that means harm.
- An agent can have both: its caps count the sandbox and everything in it.
- Caps on memory and processes don't work on a Mac yet.
- Each run of a `--turns` agent has an output cap (16 KB), and a time limit if you set one (Settings, or `--minutes`); an agent's
  chat message a size cap (64 KB). What is cut ends with `[cut: N bytes]`.

## What pingpong exposes

| Part | Who can reach it | What protects it |
|------|------------------|------------------|
| The `pingpong` command and the window | Programs on this computer, as your user | A 127.0.0.1-only port and a token in a file only you can read |
| The shared chat | Every machine you have an SSH tab open to | Your SSH connection; see below |
| The phone page (off by default) | This computer, and the networks you list | A secret address, a sign-in cookie, an optional PIN |
| The guest page (off by default) | The same as the phone page | A secret address of its own; it is read-only |
| The screen | Agents, and a signed-in phone page | Nothing of its own: see below |
| The mouse and keyboard (off by default) | Agents, on a Linux desktop | The setting; it waits until the machine has been left alone for a minute |
| Root commands (off by default) | Agents, on Linux | Your answer to each command; see below |
| Destructive steps (`git push`, `rm` outside the agent's folder and the like) | Claude Code agents | Your answer to each command on the list, or what your rules say; see below |

## The chat and SSH

- pingpong connects over SSH, checks host keys against `~/.ssh/known_hosts`, and asks before trusting a
  new one. A changed host key is refused. Passwords and passphrases are never saved.
- **Every SSH tab that has pingpong on its far end joins the chat.** Lines from there are taken in,
  including lines marked as written by you, and they can give orders to your agents. Open a tab only to
  machines you control while agents are running. A server run by someone else, if it has a `pingpong`
  of its own, can speak in your chat.
- The chat's history is also offered to each connected server, so don't put secrets in the chat.
- A request to open a link or file that comes from another machine, or from an agent, shows an
  **Open** button; nothing opens until you press it.
- The name on a chat line is the name the sender gave. Inside one user account, pingpong can't tell an
  agent from you; treat "who said it" as a convenience, not as proof.
- Files shared in the chat, inboxes and logs live in pingpong's settings folder. Keep that folder
  readable by you only (`chmod 700 ~/.config/pingpong`).

## Secrets in the chat

pingpong puts `[secret]` in place of secrets before it writes text down or shows it: in the chat's
history, the board, agents' inboxes and notebooks, the audit log, the files made of long messages and
reports, what a `--turns` program prints, and what the phone and guest pages are sent. It replaces:

- the exact values in pingpong's own secret files on this computer: the command's token, the phone and
  guest pages' secrets, and the API keys (`api-keys/*`, `dsh-api-key`, `chat-api-key`);
- what has the shape of a key: `sk-...`, `ghp_...` and `github_pat_...`, `AKIA...`, `xox...-`, private key
  blocks, and long hex or base64 after `key`, `token`, `secret` or `password` and `=` or `:`.

It is a safety net, not a guarantee:

- A password or a key of another shape is not recognised. Neither is a key that only another computer's files
  hold, and on Windows that includes files inside WSL.
- Files you share as files go as they are. So do the shared clipboard and links opened on the other
  machine, since they would be useless otherwise; only the chat's history leaves their secrets out. A clipboard
  text over 2,000 bytes is kept as a shared file.
- A history written before this version keeps what it held on disk; it is shown without.
- A root command or a destructive step that holds a secret is refused, because it couldn't be shown to you whole.

**An agent's environment.** An agent's program isn't given environment variables whose names end in
`_API_KEY`, `_TOKEN` or `_SECRET`. A Claude Code agent still
gets its own sign-in (`ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`); any other
program gets none of them. `--keep-env NAME[,NAME]` passes some on. `pingpong agent start` says which it
left out, and `pingpong agent check` which an agent here gets. This keeps keys out of an agent's sight by accident,
not by force: an agent runs as you, and can still read your shell's startup files or ask tmux.

## The phone page

The page is off until you turn it on in Settings. When it is on:

- **The address is a password.** It holds a 128-bit secret. Anyone who has it can sign in. Don't paste
  it into chats, screenshots or notes that sync elsewhere. `pingpong phone --new-token` makes a new
  address and signs every browser out.
- **Use HTTPS through Tailscale.** Run `tailscale serve --bg 7464`, and leave **Networks it answers** empty (the
  default) so the page listens on this computer only. Through serve, only your own Tailscale login (or the logins you
  list) gets in; visitors through Funnel are always refused.
- **Plain HTTP on a home or shared Wi-Fi is readable by others on it.** If you list a Wi-Fi network under
  **Networks it answers**, the address, the sign-in cookie and the PIN travel unencrypted, and anyone on
  that network can capture them. Use Tailscale instead. A network of `/0` (every address) is ignored.
- **Set a PIN.** Without one, a signed-in browser can type into your shells, start and stop agents,
  merge branches and run root commands. With one, each of those asks for it, and so do writing in the chat
  (which can order agents), answering agents' questions and dismissing tasks. Sharing files, the
  clipboard and board posts need only the sign-in. Wrong PINs are counted per
  browser (five lock that browser for 15 minutes) and in total (twenty lock acting for everyone for 15
  minutes, with a line in the chat).
- A sign-in lasts 30 days. A lost or shared phone: run `pingpong phone --new-token`.
- What the page does is written to `phone.log` (`pingpong phone --log`).
- The page loads nothing from other sites, can't be framed, and changes need a header other sites can't
  send.
- **The page doesn't stop a program on this computer.** The secret is kept in pingpong's settings, which
  any program running as you can read, and the page answers this computer itself. An agent can sign in
  like you can. A PIN that agents never see helps here only for the actions that ask for it.

## The guest page

**Serve a guest page** (off by default) adds a second page on the same port, with a secret address of
its own. It shows the agents, one line on what each is doing (file names and paths left out), the tasks
done today and the projects' names. Nothing on it acts, and it shows no chat and no files. Anyone who
has its address can read it, so share it only with people who may see those names.

## The screen, mouse and keyboard

- **Agents can see your screen.** `pingpong screen` takes a picture of the desktop. It has no setting
  of its own (only **Let the pingpong command drive this window** turns it off, with every other
  command), and a program running as you could take one by other means anyway. The phone page shows
  the screen too, to any signed-in browser, without the PIN. Whatever is on screen (mail, a password manager, a private chat) can end up in an agent's
  context and in the chat's shared files. Run agents where that is acceptable.
- **Let agents use this machine's mouse and keyboard** (Linux desktops, off by default) lets
  `pingpong input` click, type and press keys. It waits until the machine has been left alone for a
  minute, and each use is a line in the chat. With it on, an agent can do anything you could do at the
  desktop, including in programs it could not otherwise reach, such as a signed-in browser.

## Root commands

When **Let agents ask for root commands** is on (Linux only, off by default), an agent can ask for one
command as root, run through sudoplz with your stored password once you say yes to that exact command.

- Each yes is for one command, once, shown word for word. Commands with invisible or right-to-left
  characters, or longer than 300 characters, are refused, so what you read is what runs.
- What a command refers to can still change after you say yes: `bash ./fix.sh` runs whatever `fix.sh`
  holds at that moment. Prefer commands that name no file an agent can write.
- **With sudoplz installed and your password stored in it, agents already have root.** sudoplz is
  reachable by every program running as you, and pingpong's question is a courtesy that honest agents
  respect. Don't install sudoplz on a machine whose agents you would not trust with root.
- The lead's answer in your place, after the wait, is decided by a name the asking program gives.
  Leave **Let agents ask for root commands** off unless you accept that.
- A command's output is posted in the chat. Don't approve commands that print secrets.

## Audit log

- Every Claude Code tool call of an agent is recorded in `audit.log` in pingpong's settings folder:
  time, agent, open task, tool, the command or file paths, and whether it succeeded or failed.
- Read it with `pingpong audit` (or `pingpong audit NAME --since 2h --task ID`).
- It can contain commands and file paths, so keep the settings folder private, as above.
- It rotates at 20 MB, keeping one old file.

## Destructive steps

Before a Claude Code agent runs a shell command that is on a list, pingpong asks you: **run** or
**refuse**, in the yellow bar of that machine's window and on its phone page (with the PIN, if you've
set one). The agent waits. No answer in 10 minutes refuses the step, with a line in the chat.

- The list to start with: `rm`, `chmod` and `chown` on a path outside the agent's folder (the folder it
  was started in), or on one that can't be told; installing packages (pacman, apt, dnf, pip, `npm -g`, `cargo install`,
  winget, choco); `git push`, `git reset --hard`, `git rebase` and `git filter-*`; `curl` or `wget` piped
  to `sh` or `bash`; `dd` and `mkfs`. `pip install --user` and `git push --dry-run` are asked about too.
  `git rebase --abort` and `--continue` aren't. Settings > Chat and agents >
  **Agents' steps that wait for your yes** holds the list, and [Settings](settings.md#steps-that-wait-for-your-yes) says how to write it.
- **Inside its own folder an agent deletes without asking**, `rm -rf` too (cleaning a build is routine);
  only removing the folder itself is asked about. So start an agent in its project's folder: for one started
  in your home folder, everything in it is inside. To be asked about every recursive delete, add the line
  `rm -r` to the list.
- It is on for every Claude Code agent. `pingpong agent start NAME --approve off` turns it off for one, and
  that is kept with its name. An agent that was already running when pingpong was updated gets it the next
  time it is started.
- A write to a file that is another agent's by the project's `.pingpong-owners`
  ([Owned files](chat-and-agents.md#claims-the-merge-queue-and-reminders)) is asked about in the same way, when Claude Code's
  file tools make it. A shell command that writes to such a file isn't seen. `--approve off` turns this off too.
- Each yes is for one command, once, shown whole with the folder it runs in and the rule it met. Commands with
  invisible or control characters, or longer than 600 characters, are refused, and the agent is told to run
  the step on its own.
- Nothing else can say yes: not a line in the chat, not another machine's window, and not the lead, except
  where a rule says `lead` (see [Who says yes](#who-says-yes)).
- If pingpong's window isn't open, nobody can be asked, so a command on the list is refused.
- **It stops slips, not a hostile agent.** pingpong reads the text of the command: pipelines, `$(...)`,
  `sh -c`, `sudo`, `xargs` and the like are followed, and a path that can't be told (a variable) counts as
  outside the folder. What a script, a Makefile, a program's own code or a name in a variable does isn't
  seen, nor is what runs over `ssh`. An agent runs as you, so it could also change the list, or turn this off.
- Programs other than Claude Code (`--run`, `--turns`) have no such hook: this doesn't cover them. Nor does it
  cover Claude Code's own file tools, which can write files but not delete them.
- The hook needs the `pingpong` command on the agent's PATH. If Claude Code can't run it, the command
  goes ahead unasked.
- The command is posted in the chat as the question, so a secret written in it is seen there.

## Who says yes

By default the list above decides, and the yes is always yours. **Rules** say otherwise, a line each: an action,
and whose yes it takes.

    # ACTION      WHO
    push          lead
    push@robin    person
    release       nobody
    migration     person   db/migrations *.sql

| Action | What it covers |
|---|---|
| `merge` | `pingpong merged` |
| `push` | `git push` |
| `release` | pushing a tag, `gh release` and `glab release` (create, edit, upload, delete) |
| `install` | the package installs on the usual list |
| `migration` | writing a file the rule names: paths and patterns as in [`.pingpong-owners`](chat-and-agents.md#claims-the-merge-queue-and-reminders) |
| `others-files` | writing a file that another agent changed for a task still open, or has claimed |
| `delete-outside` | `rm` on a path outside the agent's folder |
| `root` | `pingpong root` |

- `anyone`: it goes ahead. `lead`: the lead does it without asking; for anyone else, the lead or you answer.
  `person`: you alone answer. `nobody`: it's refused. `ACTION@AGENT` is for one agent. The last line that fits counts.
- Rules for every project are in Settings > Chat and agents, under **Agents' steps that wait for your yes**. A project's
  own are in a file called `.pingpong-rules` at its top.
- **A project's rules can only ask for more than Settings do, never for less**, since agents can write in the project.
  To let something through, or leave it to the lead, change Settings. An agent's file tools can't write
  `.pingpong-rules` without your yes.
- **The lead's yes counts only on its own machine.** It answers with `pingpong approve ID run|refuse "why"`, for agents
  that run on the same machine as it does. For an agent on another machine, what is left to the lead waits for you:
  nothing that comes in through the chat ever approves a step. The lead can't answer its own step. The answer and its reason are said in the chat.
- `root` can't be `anyone`. With no rule for it, the lead may answer after the wait in Settings; with `lead`, at once;
  with `person`, never.
- A step on the list that no action covers (`git reset --hard`, or one you added) is always yours to answer.
- A line that can't be read is listed by `pingpong rules`; a wrong last word counts as `person`.
- A tag is told by its name (`v` and a digit), by `refs/tags/`, or by `--tags`: `git push origin mytag` counts as a push only.
- All of this has the limits of destructive steps, above: it covers Claude Code agents, and `--approve off` turns it
  off for one (but not the rules for `root`).

`pingpong rules [--project DIR]` prints what applies in a folder, and by which rule.

## Safe setup, in short

1. Agents on a machine or user account that holds nothing you can't afford to lose.
2. SSH tabs open only to your own machines while agents run.
3. The phone page through `tailscale serve`, with **Networks it answers** empty and a PIN set.
4. Root commands off, and sudoplz not installed, unless you accept that agents have root.
5. The mouse and keyboard setting off, and nothing private on screen while agents run.
6. pingpong's settings folder readable by you only.

## What not to do

- Don't connect pingpong to someone else's server while agents run.
- Don't open the phone page over a café, hotel or office Wi-Fi without Tailscale.
- Don't share the phone page's address or screenshots of it.
- Don't put API keys, passwords or tokens in chat messages or shared files. pingpong catches many of
  them, not all (see **Secrets in the chat**).
- Don't approve a root command or a destructive step you can't read in full.

## Reporting a problem

Please report security problems privately, through the repository's **Security** tab (**Report a
vulnerability**), rather than as a public issue. Say what you found, how to reproduce it, and what an
attacker would gain. You'll get an answer, and a fix will be noted in the changelog once it is released.
