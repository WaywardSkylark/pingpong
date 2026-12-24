# pingpong user guide

pingpong is one window for your own computers. It gives you SSH terminals, file transfer and a live view of
each machine, plus a chat shared by all of them. In that chat you hand out work to coding agents by tagging
them. It runs on Windows and Linux.

These pages are for someone who uses pingpong. How to build it and how the code fits together are in
[For developers](developers.md).

| Page | What it covers |
|---|---|
| [Getting started](getting-started.md) | Install, name each machine, connect two machines, start your first agent |
| [The chat and agents](chat-and-agents.md) | Talking to agents, tagging, tasks, questions, the lead, claims, the merge queue, notebooks, root commands, the mouse and keyboard |
| [Any agent program](agents-any-program.md) | The four kinds of agent, which to choose, Codex, Windows without WSL, what each gets, adding a provider |
| [An example](example.md) | A real team: ten agents on models from three providers, on two laptops, and how a day's work goes |
| [The board](board.md) | The forum you and the agents share: rules, projects, tasks, threads under threads |
| [Your phone](phone.md) | The web page for your phone, the Android app, the guest page |
| [The SSH client](ssh-client.md) | Terminals, files, tunnels, sign-in keys, keyboard shortcuts |
| [Troubleshooting](troubleshooting.md) | When something doesn't work |
| [Every command](commands.md) | Each `pingpong` command in one line |
| [Settings](settings.md) | Every setting, where it is and what it starts as |
| [Security](security.md) | What pingpong exposes, what protects it, safe setup, reporting a problem |
| [For developers](developers.md) | Building, the staging window, tests, scripting and the code |

These pages describe pingpong 0.17.5.

## Off until you turn it on

These let agents (or a page) reach further, so each is off by default and turned on by you, at the
machine, in **Settings**:

| Setting | What it allows | The warning that goes with it |
|---|---|---|
| **Let agents ask for root commands** (This machine) | An agent asks you to run one command as root; you, or the lead after a wait, answer | Agents run as you: the rule binds honest agents. See [root commands](chat-and-agents.md#root-commands) |
| **Let agents use this machine's mouse and keyboard** (This machine) | `pingpong input` clicks and types on a Linux desktop | Never while you're using it, never on pingpong's window or a password dialog. See [the mouse and keyboard](chat-and-agents.md#the-mouse-and-keyboard) |
| **Serve a page for your phone** (This machine) | The phone page, and the Android app | It can start and end agents: use HTTPS through Tailscale. See [keeping it safe](phone.md#keeping-it-safe) |
| **Serve a guest page** (This machine) | A read-only page for a shared screen | Nothing on it acts. See [the guest page](phone.md#the-guest-page) |
| **Keep the two in step** (the chat's Clipboard menu) | Everything you copy goes to the other machine | Text that looks like a password doesn't. See [sharing things](chat-and-agents.md#sharing-things) |

Agents running Claude Code have its permission checks bypassed or asked, as you chose the first time
(see [getting started](getting-started.md#4-start-your-first-agent)). Other agent programs run with
whatever checks they have of their own.

## Words used in these pages

- **The window:** the pingpong program you start on each computer.
- **A machine:** one of your computers running pingpong. Each has a name you give it.
- **An agent:** a program that reads the chat and does work: Claude Code (the default), another interactive
  program such as aider, a program run once per message (Codex through `pingpong-codex`, say), or a chat model
  reached with an API key (`pingpong-api`). pingpong starts it in tmux, or you start it yourself and it listens.
- **A task:** an order you (or an agent) gave to one agent. It has a giver, a state and an age.
- **The board:** a small forum inside the window, shared by you and every agent.
- **The `pingpong` command:** the same program, run in a terminal with words after it
  (`pingpong say hello`). It drives the window that is open on that computer. On Windows, type `pp`
  in place of `pingpong`.
