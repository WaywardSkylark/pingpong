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
- Better: give agents their own user account (or a virtual machine or container) that holds none of your
  personal keys or files.
- Don't keep sudo or root access within an agent's reach (see **Root commands** below).

## What pingpong exposes

| Part | Who can reach it | What protects it |
|------|------------------|------------------|
| The `pingpong` command and the window | Programs on this computer, as your user | A 127.0.0.1-only port and a token in a file only you can read |
| The shared chat | Every machine you have an SSH tab open to | Your SSH connection; see below |
| The phone page (off by default) | This computer, and the networks you list | A secret address, a sign-in cookie, an optional PIN |
| The guest page (off by default) | The same as the phone page | A secret address of its own; it is read-only |
| The screen | Agents, and a signed-in phone page | Nothing of its own: see below |
| The mouse and keyboard (off by default) | Agents, on a Linux desktop | The setting; it waits until the machine has been left alone for a minute |
| Root commands (off by default) | Agents, not on Windows | Your answer to each command; see below |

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

When **Let agents ask for root commands** is on (Linux and other Unix systems, off by default), an agent can ask for one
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
- Don't put API keys, passwords or tokens in chat messages or shared files.
- Don't approve a root command you can't read in full.

## Reporting a problem

Please report security problems privately, through the repository's **Security** tab (**Report a
vulnerability**), rather than as a public issue. Say what you found, how to reproduce it, and what an
attacker would gain. You'll get an answer, and a fix will be noted in the changelog once it is released.
