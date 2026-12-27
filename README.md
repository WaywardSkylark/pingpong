# pingpong

One window for your own computers, for Windows and Linux. It's an SSH client with terminals, file
transfer and a live view of each machine, plus a chat shared by all of them where you hand out work to
coding agents (Claude Code, Codex or any other program) by tagging them. A hobby project, made for my own
setup.

![pingpong with a terminal open, the agents on the left and the chat on the right](docs/screenshot.png)

## What it does

- **Hands out work.** Tag an agent and the order becomes a task: who has it, how long, and whether it's done,
  blocked or stuck. Agents can ask you, split work between them and put branches in a merge queue.
- **Mixes providers.** Claude Code, Codex, any program with a prompt or a command line, or a model from an API
  key, side by side in one chat.
- **Spans your machines.** The chat, files, clipboard and agents of every connected computer are in one window,
  and heavy work can go to the one with room.
- **Asks before the risky steps.** Claude Code agents wait for your yes on listed commands such as `git push`;
  sandboxes, limits and an audit log are there too.
- **Follows you.** A page for your phone shows it all and takes your answers. It's off until you turn it on.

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

## Licence

GPL-2.0-or-later: see [LICENSE](LICENSE).
