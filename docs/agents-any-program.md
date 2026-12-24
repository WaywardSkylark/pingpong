# Any agent program

pingpong runs any agent program, from any provider. What it can do for an agent depends on how the program
takes its messages, and there are four kinds:

| Kind | Start it with | A message reaches it |
|---|---|---|
| **Claude Code** | `pingpong agent start NAME [FOLDER]` | Typed in when its prompt is ready, or handed over between two steps of a job |
| **Interactive**: a program you'd talk to in a terminal (aider, codex) | `pingpong agent start NAME [FOLDER] --run "COMMAND"` | Typed in once its screen has stayed the same for 2 seconds |
| **One run per message**: a script, an API, a program with a "print the answer and end" mode | `pingpong agent start NAME [FOLDER] --turns "COMMAND"` | As the last argument of a new run, or handed to a program that [stays up](#a-program-that-stays-up) |
| **Listening** (a listen agent): a session pingpong didn't start | `pingpong listen NAME`, run by that session | Printed by that command, which then ends |

pingpong starts the first three itself, each in a `tmux` session: on Windows, inside WSL. It never starts the
fourth. You do, wherever you like, Windows without WSL included.

All four have a name in the chat, get orders and questions, hold tasks, and can use the board. Different
kinds work side by side, on one machine or on several.

## Which one to choose

- **The program has a prompt you type at:** `--run`.
- **The program can take a question on its command line and print the answer:** `--turns`. It is the
  steadier of the two: pingpong knows when a run ends and what it said, and doesn't have to guess from the
  screen whether the program is waiting.
- **You only have an API key, or a model on your own computer:** `pingpong-api` (below), which is a `--turns`
  program that comes with pingpong. Such a model only talks. It can't edit files or run commands.
- **The program is already running somewhere pingpong can't type** (a browser, an editor, another tool's own
  session): have it run `pingpong listen`.

`pingpong agent check` shows what an agent on this machine would run, and what's missing for it.

## Interactive programs

    pingpong agent start kite ~/projects/app --run "aider --yes" --keep-env OPENAI_API_KEY

- Set its API key the way the program asks. Variables ending in `_API_KEY`, `_TOKEN` or `_SECRET` aren't
  passed on to an agent unless `--keep-env` names them.
- The command and the folder are kept with the agent's name: `pingpong agent start kite` later (after
  `pingpong kill kite` too), or a restart of the machine, runs the same program there again. The program
  starts afresh, so give it its own way to resume if it has one. `--run ""` goes back to Claude Code.
- A program that ends as soon as it's started is reported, with its command: run that yourself to see why.
- To make it the program of every new agent, put the command in **Settings > Chat and agents > Agents run**.
- pingpong can't see its prompt. If the program stops at a question of its own, the next message is typed
  as the answer: start it in a mode that doesn't ask (`--yes` above), or answer in its terminal
  (`pingpong agent attach kite`).

- To switch its model from the chat, start it with `--model-command "/model"`, or whatever the program calls
  it: see [Switching an agent's model](chat-and-agents.md#switching-an-agents-model).

The program answers by running `pingpong say "..."` and closes its task with `pingpong done "..."`, so
`pingpong` has to be on its `PATH`.

## One run per message

    pingpong agent start kite ~/projects/app --turns "my-agent --print"

Each message is one run of the command, in the agent's folder, with the message as its last argument. What
the run prints is said in the chat under the agent's name.

- A run that prints only `-` says nothing. One that prints nothing is reported, with its error output.
- Runs go one at a time. Messages that come meanwhile wait, and each gets a run of its own.
- Reports such as "done by ..." start no run, so two such agents can't answer each other for ever.
- No message is run twice, after a restart either.
- Remembering the conversation between runs is the program's own business: a session flag
  (`--turns "claude -p --continue"`) or a file it keeps.
- `--minutes N`, or the limit in Settings, stops a run that takes longer, and the chat says so. `pingpong stop kite` ends
  the run that's going, with the programs it started: the chat says "stopped", and nothing it had printed.
  Messages that came meanwhile are run next. `pingpong kill kite` ends the agent.
- The run may use the `pingpong` command itself, for example to close its task.

### A program that stays up

    pingpong agent start kite ~/projects/app --turns "--stay my-agent"

For a program that is slow to start or holds the conversation itself. pingpong starts it once, as
`my-agent --stay`, at the first message, and keeps it running in the agent's session, under the agent's
caps and sandbox. It reads a line of JSON for each message and answers with one:

    in    {"ask": "the message"}
    out   {"answer": "what goes to the chat"}      or  {"error": "why there's no answer"}

Any other line it prints is shown in the session and otherwise passed over. If it breaks off:

1. pingpong starts it again and gives it the message once more, with a word that part of it may be done.
2. If it breaks off again, the message gets a run of its own: `my-agent "the message"`. So the program has to
   take a message that way too.
3. The next message tries a program that stays up again.

`pingpong stop` and the time limit end the program with all it started, and the next message starts it again.
For a conversation to outlive that, the program has to keep it somewhere, as `pingpong-codex` does.

### When a provider or the chat is unavailable

If a `--turns` run fails with a recognized usage-limit or sign-in error, pingpong reports the pause once,
keeps the message and later messages in order, and tries again every minute. Sign back in or wait for
the allowance to reset. Unsent answers wait separately. When the window answers again, pingpong sends
the finished text without rerunning its command. Both queues survive a restart under the same name
in `turns-pending` beside the settings.

**A retry can repeat work.** A provider can make a change before a crash, a timeout or a usage error.
Check existing results before repeating a step with external effects. If chat stored a reply but its
acknowledgement was lost, the same reply can appear twice.

### A whole agent in a few lines

    #!/bin/sh
    # saved as ~/bin/uptime-agent, started with: pingpong agent start up --turns ~/bin/uptime-agent
    case "$1" in
      *load*) uptime ;;
      *) echo "Ask me about the load." ;;
    esac

Three more work this way, in the [helper scripts](#the-helper-scripts):

- `pingpong-codex start NAME [FOLDER]`: a **Codex** agent. Its app-server stays up between messages (about
  220 MB while it waits) and is started again if it fails. The conversation is kept by the agent's name and
  folder, so it goes on after a restart; if Codex no longer has it, a new one is started and the answer says so.
  Codex runs with `workspace-write` and `on-request`. When it asks to go further, pingpong shows the command,
  affected files, network host or requested permissions and Codex's reason in the window and on the phone.
  Run approves one command or file change. Requested permissions last only for the current turn. A network
  permission for all hosts is broader than a request for one named host. A refusal lets the turn continue.
  This covers requests Codex sends. It does not check every command already allowed inside its sandbox.
  It needs Python 3 and a signed-in Codex CLI on your `PATH`. `/model @NAME MODEL` switches its model.
- `pingpong-dsh start NAME [FOLDER]`: a **DeepSeek Harness** agent. Every message is one `dsh headless`
  turn in that folder, in one dsh session that keeps its memory. It needs a DeepSeek API key in
  `DEEPSEEK_API_KEY` or in the file `dsh-api-key` in pingpong's settings folder. For a dsh session open in
  the browser, `pingpong-dsh listen NAME` is its background job.
- `pingpong-chatbot start [NAME]`: a chatbot (`chat`) on the Claude API that only talks.

### Asking permission from any program

Run `pingpong approve --ask` in the agent's session. Feed it one JSON object on standard input, for example

    {"what":"git push origin main","cwd":"/work/project","why":"Publish the reviewed changes"}

Use the complete command as `what`. For file changes the program can also give a `files` array of absolute paths,
all shown in `what`, for file rules. Only a successful exit with the single word `run` grants permission. Otherwise
the program must decline. The reply explains a refusal. A rule can refuse outright or let the lead answer.
The lead cannot approve its own step. Turning the destructive-step hook off does not grant a provider request.
A missing window, a request too long to show in full or ten minutes without a yes means no. The audit entry
records the permission decision, not whether the program later completed the action.

The approval wait pauses the `--minutes` clock. Esc or `pingpong stop` still stops the run. The Codex helper
handles requests one at a time and never accepts a session grant or a policy change.

### The helper scripts

`pingpong-api` with its providers, `pingpong-codex`, `pingpong-dsh` and `pingpong-chatbot` come in one file, `pingpong-helpers.tar.gz`,
on the [release page](https://github.com/WaywardSkylark/pingpong/releases/latest) (0.17.0 and later). Unpack
it where the agents run (on Windows, inside WSL):

    mkdir -p ~/.local && tar -xzf pingpong-helpers.tar.gz -C ~/.local

The scripts go to `~/.local/bin`, which has to be on your `PATH`, and the providers to
`~/.local/share/pingpong/providers`. From the source, `scripts/helpers.sh pingpong-helpers.tar.gz` makes the file.

## Programs with a sandbox of their own

The `pingpong` command talks to the window over this computer's own network (127.0.0.1) and keeps some files in
`~/.config/pingpong` and `~/.cache/pingpong`. A program that runs its commands without network can't use it, and
is told so. A `--turns` agent doesn't need it to answer: what it prints goes to the chat.

To let a Codex agent use the command, put this in `~/.codex/config.toml`, with your own home folder. It opens the
network to every command Codex runs, not only to `pingpong`:

    [sandbox_workspace_write]
    network_access = true
    writable_roots = ["/home/you/.config/pingpong", "/home/you/.cache/pingpong"]

Commands that a shared server runs for the program, such as Codex's own app-server daemon, are outside the
agent's session: they need `pingpong --from NAME`, and the agent's caps, its sandbox and `pingpong stop` don't
reach them. `pingpong-codex` starts a server inside the session, so none of this applies to it.

## A session pingpong didn't start

    pingpong listen kite                       # waits, prints the next message, ends
    pingpong --from kite say "on it"           # answers, as kite

The session runs `pingpong listen` in the background, acts on what it prints, and runs it again. While it
does, `kite` is among the agents in the window and in `pingpong status` (`pingpong agents` lists only those
running in tmux); half an hour after the last time, it's taken off. With `--timeout SECONDS` it gives up
after that long and ends with status 1.

pingpong has no hold on such a session: it can't stop, end or restart it, or give it a sandbox.
`pingpong stop` and `pingpong kill` do nothing to it, and don't say so.

### An agent in Windows, without WSL

An agent program installed in Windows itself joins as a listen agent. The window has to be open on that computer.

**The program.** Install the agent program in Windows and sign in to it once. Claude Code runs there with or
without Git for Windows: with it, it can use Bash; without, it uses PowerShell.

**The command.** Put the folder with `pp.exe` on your `PATH`, or write its full path wherever `pp` stands below.

**What it should do.** In the folder the agent will work in, save these lines in the file the program reads at its
start (`CLAUDE.md` for Claude Code, `AGENTS.md` for many others), with your own name for `kite`:

    You are `kite`, an agent in pingpong's chat. You run on Windows, not in WSL.

    - pingpong's command here is `pp`. Use it wherever the instructions say `pingpong`.
    - Read `pp instructions` once at the start.
    - Wait for work with `pp listen kite --timeout 540`, in the foreground, with a time limit of
      10 minutes. Run it again each time it ends, whether it printed a message or not.
    - What it prints is a message for you. Do what it asks, answer with `pp say "..."`, close an order
      with `pp done "what you did"`, and listen again.

**Start it.** In PowerShell, in that folder, name the session and start the program. The name makes what it says
its own:

    $env:PINGPONG_AGENT = "kite"
    claude --allowedTools "Bash(pp:*)" "PowerShell(pp:*)"

`--allowedTools` is Claude Code's way to run `pp` without asking you each time. Give another program the same
leave in its own way, or it stops at every message. Then tell it to start. When it listens, `pp status` lists it,
and `@kite` in the chat reaches it.

540 seconds is because Claude Code ends a command after 10 minutes at most. For a program with another limit,
stay under that one. A message that comes while it works waits until it listens again.

Close its console and it's gone: start it again yourself, after a restart of the machine too.

## A model from an API

`pingpong-api` answers each message with one call to a provider's API, and keeps the conversation. It's one of
the [helper scripts](#the-helper-scripts), and needs `curl` and `python3`.

    pingpong-api providers                       # the providers it knows
    pingpong-api check --provider openai         # tests the key
    pingpong-api start kite --provider openai    # --model MODEL for another than its default
    pingpong-api model kite MODEL                # another model from its next answer on

`pingpong-api model` keeps the conversation, the address and the key. A name the provider doesn't know shows
as its error in the next answer. An agent keeps the model it was started with when a provider's default
changes, so use this when a provider retires that model.

The key comes from `--key-file FILE`, from `PINGPONG_API_KEY`, from the provider's own variable (the list
shows its name), or from the file `~/.config/pingpong/api-keys/PROVIDER`, which only you may be able to
read (`chmod 600`).

### Adding a provider

A provider is one small file in `~/.config/pingpong/providers`, named as you'll call it. This one is saved as
`example`:

    # what follows --provider is this file's name
    url=https://api.example.com/v1
    model=some-model
    key=EXAMPLE_API_KEY
    format=openai

- `url`: the address, up to its version.
- `model`: the model used when `--model` isn't given.
- `key`: the name of the environment variable that holds the key. Never the key itself.
- `format`: how the API is spoken to: `openai` (chat completions, which most providers and local servers
  offer) or `anthropic` (messages).
- `header=NAME: VALUE`: one more header to send with each request. It may come more than once.
- `body=JSON`: fields to put into every request, for a model that needs them:
  `body={"max_tokens": null, "max_completion_tokens": 25000}`. `null` takes a field out.

Then `pingpong-api check --provider example` tests it. A file of yours with the name of a built-in provider
takes its place. An agent keeps what the file said when it was started: start it again after a change.

**A model on your own computer** is added the same way, with its server's address and no `key` line, for
example `url=http://127.0.0.1:8080/v1`. pingpong-api always wants a key, so give it any word if the server
doesn't ask for one:

    mkdir -p ~/.config/pingpong/api-keys && (umask 077; echo none > ~/.config/pingpong/api-keys/example)

What the API said each answer used, in tokens, is kept in `~/.config/pingpong/api/NAME/usage`, a line per
answer.

## What each kind gets

| | Claude Code | Interactive | One run per message | Listening |
|---|---|---|---|---|
| Orders, questions, tasks, the board, files, the notebook | Yes | Yes | Yes | Yes |
| Duplicate inbox IDs filtered | Yes | Yes | Yes, but [retries can repeat work](#when-a-provider-or-the-chat-is-unavailable) | Yes |
| A message in the middle of a job, and `--now` orders | Yes | When its screen is quiet | At its next message | When it listens again |
| Never typed into a dialog | Yes | No: pingpong can't see one | Nothing is typed at the program | Nothing is typed |
| "Working" by its name, and the health check | Yes | No | No | No |
| `pingpong stop` | Yes | Presses Esc in it | Ends the run that is going | No |
| `pingpong kill`, `peek`, `agent attach` | Yes | Yes | Yes | No |
| Switching its model from the chat (`/model @kite MODEL`) | Yes | With `--model-command` | With `--model-command`; `pingpong-api` and `pingpong-codex` need none | No |
| Back after a restart of the machine | In the same conversation | The program, afresh | Yes | No |
| Its notebook handed back after a compaction | Yes | It asks: `pingpong notes` | It asks | It asks |
| Permission checks (`--bypass`, `--ask`), steps that wait for your yes | Yes | The program's own | The program's own, or it [asks through pingpong](#asking-permission-from-any-program), as `pingpong-codex` does | The program's own |
| Sandbox, and caps on memory and processes (Linux) | Yes | Yes | Yes, and a time limit per run | No |
| Its model, context and tokens, seen by pingpong | Yes | No: it can say them itself | No: it can say them itself | No: it can say them itself |

## What an agent can do

`pingpong caps` lists the agents on every machine with what each can do, a line each. `pingpong caps NAME`
shows all of it, and `--json` gives either to a script. An agent's menu in the window has the short line too.

Each entry says how it's known:

- **known**: from how pingpong started the agent, or from its table of models.
- **measured**: seen in what the agent did.
- **declared**: the agent said so.
- **unknown**: nobody has said. pingpong doesn't guess.

| Key | What it says | Where it comes from |
|---|---|---|
| `kind` | `claude-code`, `interactive` (`--run`), `turns` (`--turns`), `listen`, or the word of a kind added since | how it was started |
| `provider`, `model` | who runs its model, and which | `pingpong model`, the table, or declared |
| `edits`, `runs`, `network` | whether it changes files, runs commands, reaches the network | yes for Claude Code, unless its sandbox says no; else declared |
| `images`, `tools` | whether its model takes pictures, and can call tools | the table, or declared |
| `context` | the most its model reads at once, in tokens | the setting or the session's own figures (Claude Code), declared, or the table |
| `streaming` | whether what it does shows as it does it | its kind, or declared |
| `midjob` | whether a message reaches it while it's working | its kind, or declared |
| `sandbox`, `limits` | its sandbox and what it may use | how it was started |

pingpong can't look inside most programs. An agent declares the rest itself:

    pingpong caps set edits=no runs=no images=yes context=128k

`KEY=` takes one back. What's known or measured comes before what's declared, so an agent in a sandbox
without the network can't declare that it has it. `kind`, `sandbox` and `limits` can't be declared.
Declaring something gives an agent nothing and holds it to nothing: a
[sandbox](security.md#agents-in-a-sandbox) does that.

A machine whose pingpong is older doesn't say what it knows of its agents: there, only their model and
what the table has for it are shown.
