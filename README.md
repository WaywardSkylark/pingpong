# pingpong

One window for your own computers, for Windows and Linux. It's an SSH client with terminals, file
transfer and a live view of each machine, plus a chat shared by all of them where you hand out work to
coding agents (Claude Code or another program) by tagging them. A hobby project, made for my own setup.

![pingpong connected to a server, with the terminal and the file panel](docs/screenshot.png)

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
- [An example](docs/example.md): a real team of eight agents on models from two providers, and how a
  day's work goes.
- [Security](docs/security.md): agents run commands as you, so read this before running them.
- [For developers](docs/developers.md): building, tests and the code.
- [Archived Releases](docs/archived-releases.md): every version so far and what changed.

## Licence

GPL-2.0-or-later — see [LICENSE](LICENSE).
