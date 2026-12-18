# The SSH client

Underneath the chat, pingpong is a complete SSH client.

## Connections

A saved connection has a name, an address, a port, a user, and optionally a key file. Click one to connect.
Each connection opens in its own tab.

pingpong also picks up what you already have:

- hosts in your `~/.ssh/config` are added to the list, once. Change or delete one in pingpong and it stays
  that way; **Settings > Import now** brings back any you deleted;
- `ssh` sessions already running in your terminals are added, marked **ssh** while they run (on Windows,
  PuTTY and plink sessions started with an address too). pingpong can't take over such a session: clicking
  it opens a connection of its own to the same place;
- the tabs you had open last time reconnect.

Each of these can be turned off in Settings.

**The dot** by each connection: green, connected in a tab; amber, connecting; blue, its machine answers;
red, no answer; grey, not checked. A connected one also shows its load, memory and disk.

**Jump hosts.** A connection can go through another saved connection first (like `ssh -J`), and that one
through another.

**Staying connected.** When a machine restarts or the network drops, the tab connects again by itself and
keeps what was on screen: quickly at first, then every half minute, for about half an hour. **Stop trying**
on the tab ends it.

## Signing in: keys and passwords

pingpong tries, in order: the connection's key file, your SSH agent, the usual keys in `~/.ssh`, then a
password. Key passphrases and passwords are asked for when needed and never saved.

**Host keys** are checked against your `known_hosts`, the same file `ssh` uses. A new host is shown with
its fingerprint for you to confirm. A host whose key has changed is refused.

## The terminal

- Colours (16, 256 and full RGB), full-screen programs like `vim` and `top` with the mouse working in them,
  scrollback, copy and paste.
- **Split** puts two tabs' terminals side by side.
- **Saved commands:** keep commands with a connection and send them with one click.
- **Long commands:** when one finishes in a tab you aren't looking at, the tab is marked and the taskbar
  asks for attention (on Linux, a notification too).
- **Session logs:** each tab's output can be kept as a plain text file. They hold whatever the tab showed,
  so leave them off where that shouldn't be written down.
- **Settings:** text size (the whole window grows with it), a font file of your own (it should be
  monospace), and colour themes.

### Keyboard and mouse

| Key | What it does |
|---|---|
| Ctrl+Shift+C | Copy the selection |
| Ctrl+C | Copy when something is selected; otherwise interrupt, as usual |
| Ctrl+V, Ctrl+Shift+V | Paste |
| Shift+PageUp / PageDown, the wheel | Scroll back through earlier output |
| Right-click | Copy and paste in the terminal; open, download, rename and delete in the file list |
| Shift with the mouse | Select text in a program that has taken the mouse (`vim`, `htop`, `tmux`) |

## Files

The file pane, along the bottom, browses the remote machine (over SFTP):

- upload and download files or whole folders, rename, delete, make folders;
- drop files and folders on the window to upload them into the folder shown;
- **Copy to** in a file's menu sends it to the folder another tab is showing, machine to machine. It comes
  down to this computer first, so the two machines needn't reach each other, but it needs room here.

## Tunnels

Each connection can open:

- local ports (like `ssh -L`),
- ports on the server (like `ssh -R`),
- a SOCKS proxy (like `ssh -D`).

They open with the connection and close with it. They listen on 127.0.0.1 only, so other machines on your
network can't use them. A local port below 1024 needs administrator rights.

## A Windows machine's screen

The **Screen** button shows a picture of a Windows machine's desktop, refreshed every few seconds. It needs
a small helper on that machine, which pingpong offers to set up: two files in `pingpong-helper` in your
user folder there, and a scheduled task, `PingpongHelper`, that runs them only when pingpong asks, while you
are signed in. To remove it, delete the folder and the task.

In the Screen view, **To chat** shares the picture in the chat, and **Pop out** gives the view its own
window.

## Driving the window from a terminal

With the window open, the `pingpong` command drives it (on Windows, type `pp` instead):

| Command | What it does |
|---|---|
| `pingpong list` | The open tabs and saved connections |
| `pingpong open NAME` | Opens a saved connection in a new tab |
| `pingpong send TAB TEXT` | Types TEXT into the tab and presses Enter (`--no-enter`: doesn't) |
| `pingpong read TAB [-n LINES]` | Prints what the tab shows |
| `pingpong run TAB COMMAND` | Sends COMMAND, waits for its output to stop, prints it |
| `pingpong close TAB` | Closes a tab |
| `pingpong log TAB` | Where the tab's session log is |

TAB is the tab's name or its number from `pingpong list`. What's typed appears in the window, so you can
watch a script work. Only programs running as you on this computer can use it.
**Settings > Let the pingpong command drive this window** turns it off.

## Where things are kept

Connections and settings are in `hosts.toml`: `~/.config/pingpong/` on Linux, `%APPDATA%\pingpong\` on
Windows. It holds no passwords. Session logs are in `~/.local/share/pingpong/logs/`
(`%APPDATA%\pingpong\logs\` on Windows).
