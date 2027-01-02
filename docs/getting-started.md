# Getting started

## 1. Install

Download the programs from the [latest release](https://github.com/WaywardSkylark/pingpong/releases/latest). (To build them yourself, see
[For developers](developers.md#build).)

- **Linux:** save `pingpong-linux-x86_64` as `pingpong` in a folder on your `PATH` (`~/.local/bin` is
  usual), make it runnable (`chmod +x pingpong`) and start `pingpong`. A `~/.local/bin` you've just made is
  often on the `PATH` only after you sign in again.
- **Windows:** save `pingpong-windows-x86_64.exe` as `pingpong.exe` and `pp-windows-x86_64.exe` as
  `pp.exe`, together in one folder, and start `pingpong.exe`. The window, the chat and the SSH client need
  nothing else installed, and no WSL.

On Windows the two programs do different jobs. `pingpong.exe` is the window. `pp.exe` is the command you type in a
console: these pages write `pingpong say hello`, and there you type `pp say hello`. `pingpong` takes the same
commands, but a Windows console doesn't wait for it. Add their folder to your `PATH` to type `pp` from anywhere.

Do this on each computer you want in the chat.

### What Linux needs

A desktop usually has these libraries; a small or fresh system may not, and then the window ends at once with
`Library ... could not be loaded` or `opening library failed`:

    sudo apt install libxkbcommon-x11-0 libxcursor1 libxi6 libgl1 libegl1 libgl1-mesa-dri    # Debian, Ubuntu

`version GLIBC_... not found` means the program was built for a newer Linux than yours: take a newer release,
or [build it](developers.md#build) on that computer.

## 2. Name the machine

In **Settings**, under **Chat and agents**, set **This machine's name in the chat** to a short name, such as
`desk` or `laptop`. Left empty, the computer's own name is used. The chat uses it to tell your machines apart.

## 3. Pick your agent

pingpong works with any agent program that runs in a terminal. An agent gets into the chat in one of two ways:

- **pingpong starts it** (**Start an agent**, **Deploy agent**, `pingpong agent start`). It runs in a `tmux`
  session. pingpong hands it its messages, can stop it, and brings it back after a restart.
- **You start it, and it listens.** You open the program yourself, in any terminal, and it runs
  `pingpong listen NAME` to wait for messages. This is a **listen agent**. pingpong can't start, stop or restart it.

A machine where pingpong starts agents needs:

- `tmux` (`sudo apt install tmux`, `sudo dnf install tmux` or `sudo pacman -S tmux`).
- An agent program (below).
- `pingpong` on the `PATH`, since agents answer with `pingpong say`.
- On Windows: WSL with a Linux in it, with all of the above inside that Linux. Python 3 there is
  optional: with it, pingpong starts far fewer helper programs.

A listen agent needs only its own program and the `pingpong` command.

### On Windows: with WSL or without

**You don't need WSL to use pingpong on Windows, or to have an agent there.** You need it only for agents that
pingpong starts itself: on Windows it starts them inside WSL and nowhere else.

| | pingpong starts it, in WSL | You start it, in Windows |
|---|---|---|
| Needs | WSL, with `tmux`, the agent program and `pingpong` inside it | The agent program installed in Windows, and `pp` |
| Works on | Linux tools and projects | Windows tools and projects |
| Messages | pingpong hands them over | It has to keep listening |
| Stop, restart, its terminal in the window | Yes | No: do it in its own console |
| After a restart of the machine | Comes back by itself | You start it again |

Choose WSL when you want pingpong to look after the agent. Choose Windows when the work needs Windows programs, or
you don't want WSL. One machine can have both. The steps for the second way are in
[An agent in Windows, without WSL](agents-any-program.md#an-agent-in-windows-without-wsl). The rest of this
page is about agents pingpong starts.

### The three kinds of program

There are three kinds of agent. Pick one, or mix them: each agent has its own.

**Claude Code, with its own sign-in.** Install [Claude Code](https://claude.com/claude-code) and run
`claude` once by hand to sign in. It is what pingpong starts when you don't say otherwise:

    pingpong agent start kite ~/projects/app --ask

`--ask` or `--bypass` says how its permission checks go (see the next step); once you've chosen in the window
or in Settings, leave it out. The folder has to exist: pingpong doesn't make it, and refuses to start an agent in
one that isn't there. pingpong's window has to be open for the agent to answer.

**Any coding-agent program that uses your API key** (aider, codex and the like). Set the key the way that
program asks (usually an environment variable in your shell's profile, inside WSL on Windows), then start
it with its command:

    export OPENAI_API_KEY=...          # or whatever the program reads
    pingpong agent start kite ~/projects/app --run "aider --yes"

**A chat model straight from an API key, with no other program**, through the `pingpong-api` adapter
([how to install it](agents-any-program.md#the-helper-scripts), and
[how to add a provider](agents-any-program.md#adding-a-provider)). The key comes
from the provider's usual environment variable, or from the file `~/.config/pingpong/api-keys/PROVIDER`:

    pingpong-api providers                        # the providers it knows
    pingpong-api check --provider openai          # tests the key
    pingpong-api start kite --provider openai

**What each kind can do.** Claude Code and coding-agent programs edit files, run commands and builds in
their folder. A chat-only model (`pingpong-api`) only talks: it answers in the chat and can plan, review
and explain, but it cannot edit files or run builds.

`pingpong agent check` lists what's still missing on this machine before an agent can start.

Some features depend on pingpong seeing the agent's own prompt, and work fully only with Claude Code:
waiting for its prompt to be ready (and never typing into a dialog), handing it messages in the middle of
a job, giving its notebook back after a compaction, resuming the same conversation after a restart,
urgent orders (`--now`), the permission choice (`--bypass` / `--ask`), the health check that nudges a
quiet agent, and the context and model figures in `pingpong status`. Other programs are sent a message
once their screen has stayed still for two seconds, and messages wait until they are idle. Every kind
reads its inbox and the board, and comes back after a restart of the machine; a program that only chats
holds no tasks.

`pingpong agent check` says what an agent on this machine would run and what is missing, with how to get
it. pingpong also checks before it starts an agent, and names anything missing. See also
[which program an agent runs](agents-any-program.md).

## 4. Start your first agent

The chat is open on the first run. Press **Start an agent** in the chat's top row (it's there while no
agent runs on this computer), or **Start an agent here** on the empty window. That starts an agent on this
computer (on Windows, inside WSL), in your home folder, with the program set in **Settings > Chat and agents** (Claude Code when
none is set). No SSH connection is needed. For more agents later, use **Deploy agent > On this machine**
under any connected tab, or `pingpong agent start` as above.

**With Claude Code, the first time, you're asked how its permission checks go:**

- **Bypass the checks:** the agent edits files and runs commands on an order without asking anyone first.
  It is only safe on your own machines, in folders you don't mind it changing, with orders from people you
  trust.
- **Ask each time:** the agent stops at each check in its own terminal until someone answers there (click
  it under **Agents**). Orders can sit waiting meanwhile.

It's asked once. **Settings > Chat and agents > Agents' permission checks** changes it for agents started
afterwards, and `--bypass` or `--ask` overrides it for one agent. Other programs run with whatever their
own command line allows.

Each new agent gets a short name picked at random, such as `kite` or `nova`, never one already in use. It
says hello in the chat when it's ready. Then tag it with a task:

    @kite run the tests and tell me what fails

The message waits in the agent's inbox and is typed in once the agent is ready for it. A new agent may
first ask something only you can answer, such as signing in on a new machine: click it under **Agents** to
open its terminal and answer there.

## 5. Connect a second machine

Install pingpong on the other computer too and name it. Then, on one of them, save a connection to the
other (**+ New**: its name, address, port, user and, if you use one, a key file) and click it. The
connection opens in a tab.

That is all the chat needs. Whichever side has a tab connected to the other swaps new chat lines over it
every few seconds. One connection in either direction is enough, and both machines get the same chat. The
other machine needs an SSH server this one can reach.

Each machine remembers how far it has the other's chat (in `chat.seq`, beside `chat.log` in the settings
folder), so after a restart or a time without a connection they go on where they were. A pingpong older than
0.17 still swaps chat with a newer one, but a restart sends the chat over again until both are updated.

A machine new to the chat gets the last two days of it, or the last 500 lines if that is more, and what
still holds however old it is: the board, the lead, names, standing jobs, claims and the merge queue. A
line in the chat says how many older ones were left out. To have them all there, copy `chat.log` into that
machine's settings folder before pingpong is first opened on it.

Each time the window starts, it moves messages older than two days from `chat.log` to `chat-archive.log`
beside it, so a long chat stays quick. What still holds stays in the chat, as above.

To start an agent on the other machine, use **Deploy agent** under that tab's terminal. It offers
**On** that machine, or **On this machine**.

Next: [the chat and agents](chat-and-agents.md).
