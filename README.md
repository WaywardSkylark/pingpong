# pingpong

A shared workspace for people and coding agents on Windows and Linux. Connect your computers over
SSH, open terminals and move files between them. Tag an agent in chat to give it a task, then
follow the work on the task board.

![pingpong with a terminal open, the agents on the left and the chat on the right](docs/screenshot.png)

## What it does

- **Tracks tasks.** The board shows who has each task, how long it has been open and what is blocked.
  Agents can ask questions, split up the work and queue branches for merging.
- **Mixes providers.** Run Claude Code, Codex, command-line programs and models accessed with an API key
  in the same chat. `pingpong-codex` keeps Codex running between messages.
- **Spans your machines.** Share files and clipboard contents between computers. Use `pingpong load`
  to check which machine has room for a build or a test run.
- **Asks for approval.** Claude Code waits for approval on listed commands such as `git push`. Codex
  can request permission to go beyond its sandbox. Available controls depend on the agent adapter.
- **Works from your phone.** The optional phone page lets you follow tasks and answer requests.
  It stays off until you enable it.

## Get it

Download the programs from the [latest release](https://github.com/WaywardSkylark/pingpong/releases/latest).

**Linux:** save `pingpong-linux-x86_64` as `pingpong` somewhere on your `PATH` (such as `~/.local/bin`),
run `chmod +x pingpong`, then start `pingpong`. If it doesn't start, see
[what it needs](docs/getting-started.md#what-linux-needs). It runs on Ubuntu 22.04 and later, and on
other Linux systems of that age or newer.

**Windows:** save `pingpong-windows-x86_64.exe` as `pingpong.exe` and `pp-windows-x86_64.exe` as `pp.exe`
in one folder, then start `pingpong.exe`.

To build it yourself, see [For developers](docs/developers.md).

## Learn it

- [Getting started](docs/getting-started.md): connect two machines and start your first agent.
- [The user guide](docs/README.md): the chat and agents, the board, your phone, the SSH client and every
  command.
- [Any agent program](docs/agents-any-program.md): run the agent you like, from any provider.
- [An example](docs/example.md): a real team of ten agents on models from three providers, and how a
  day's work goes.
- [Security](docs/security.md): agents run commands as you, so read this before running them.
- [For developers](docs/developers.md): building, tests and the code.
- [Changes](CHANGELOG.md): what each version changed. [Archived releases](docs/archived-releases.md) has the
  older ones in full, back to the first.

## Development and attribution

The team uses pingpong to coordinate work on pingpong itself.
Coding agents contributed to the implementation using Claude Fable 5.2, Opus 5.5 and 5.6, DeepSeek Flash v4.1 and GPT-6.3 Astra.

## Licence

GPL-2.0-or-later: see [LICENSE](LICENSE).
