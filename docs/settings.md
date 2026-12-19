# Settings

Every setting, where it is and what it starts as. They're kept in `hosts.toml`: `~/.config/pingpong/` on
Linux, `%APPDATA%\pingpong\` on Windows. The name in `code` is the one in that file.

**Default look** (at the bottom of the Settings window) puts back only the text size, the fonts and the colours.
Everything else stays as it is. The Settings window scrolls when it's taller than the screen, with Done and Cancel
always in view.

## At the top: the look

| In the window | In hosts.toml | Starts as | What it does |
|---|---|---|---|
| **Text size** | `font_size` | 14 | The terminal's text; the rest of the window grows and shrinks with it. It changes when you press Done; "Aa" beside the slider shows the size first. Ctrl+= and Ctrl+- step it and Ctrl+0 puts it back, at any time, without opening Settings |
| **Window font** | `ui_font` | empty (the look's own) | The lettering of everything but the terminal: the chat, the panels, the bars and the buttons. **Bold** uses a bold sans-serif from this machine (easier to read from across a room); **A file...** takes a .ttf or .otf of your own |
| **Font file** | `font_file` | empty (the built-in font) | A font of your own. It should be monospace |
| **Colours** | `theme` | Technozen | Technozen, Aqua Aero and Graphite dress the whole window; Pingpong dark, Gruvbox dark, Dracula, Nord and Light change the terminal only; Custom sets every colour |
| (Custom's colours) | `custom` | Technozen's | The colours of the Custom theme |

## Connections

| In the window | In hosts.toml | Starts as | What it does |
|---|---|---|---|
| **Reconnect the tabs that were open last time** | `restore_tabs` | on | On start, the tabs you had open connect again |
| **Add ssh connections running on this computer** | `import_running` | on | `ssh` (and PuTTY) sessions you started yourself join the list |
| **Add hosts from ~/.ssh/config** | `import_ssh_config` | on | Hosts from your ssh config join the list, once each |
| **Connect again when a connection drops** | `auto_reconnect` | on | A dropped tab connects again by itself |
| **Say when a long command finishes out of sight** | `notify_done` | on | Marks the tab and asks for attention |
| **Keep a log of each session** | `log_sessions` | off | Each tab's output kept as a text file |

## Chat and agents

| In the window | In hosts.toml | Starts as | What it does |
|---|---|---|---|
| **This machine's name in the chat** | `machine_name` | empty (the computer's own name) | How this machine is called in the chat (`you@NAME`) |
| **Untagged messages go to** | `untagged_to` | `chat` | The agent that gets what you say without a tag; else the only agent, if just one runs |
| **Play a sound when an agent needs you** | `attention_sound` | on | The sound with the yellow bar |
| **Watch agents that go quiet on a task, after** | `health_watch`, `health_minutes` | on, 10 min | Claude Code agents only. The health check: a nudge, then whoever gave the task is told |
| **Agents' context window** | `context_limit` | 0 (worked out) | Claude Code agents only. What an agent's fullness (in `pingpong status` and under **Agents**) is measured against, in tokens. 0: a million for a 1M session or one past 200k, else 200k |
| **Agents' permission checks** | `agent_permissions` | not chosen yet (asked at the first agent) | Claude Code agents only: its permission checks bypassed, or asked each time. A settings file without this line means bypassed |
| **Agents run** | `agent_command` | empty (Claude Code) | The command of another interactive program (aider, codex and the like) for new agents. For one agent: `pingpong agent start NAME --run "COMMAND"`, or `--turns "COMMAND"` for a program run once per message |
| **Let agents give each other orders in the chat** | `agent_orders` | on | Off: only you reach an agent |

## This machine

| In the window | In hosts.toml | Starts as | What it does |
|---|---|---|---|
| **Let the pingpong command drive this window** | `control` | on | The `pingpong` command; turned on, it takes effect at the next start |
| **Let agents use this machine's mouse and keyboard** | `input_control` | **off** | `pingpong input` on a Linux desktop (see [the mouse and keyboard](chat-and-agents.md#the-mouse-and-keyboard)) |
| **Let agents ask for root commands (pingpong root)** | `root_requests` | **off** | Linux only (see [root commands](chat-and-agents.md#root-commands)) |
| **The lead may answer in your place after** | `root_lead_minutes` | 10 min | Shown while root commands are on |
| **Serve a page for your phone** | `phone` | **off** | The phone page; takes effect at the next start (see [your phone](phone.md)) |
| **Networks it answers** | `phone_networks` | empty | Besides this machine; empty: this machine only. Tailscale's range is `100.64.0.0/10` |
| **Tailnet logins it lets in** | `phone_owners` | empty (this machine's own Tailscale login) | Who gets in through `tailscale serve` |
| **PIN for acting** | `phone_pin` | none | Kept as a hash; also `pingpong phone --pin PIN` the first time |
| (file only) | `phone_port` | 7464 | The phone page's port |
| **Serve a guest page** | `guest` | **off** | The read-only guest page |
| **Look for agents in WSL** (Windows) | `wsl_agents` | off | Turned on by starting an agent from the window |
| **Keep this machine's clipboard and the other's in step** | `clipboard_sync` | off | Also the chat's Clipboard menu ("Keep the two in step") |
| **Scrollback** | `scrollback` | 5000 lines | For tabs opened after a change |
| (file only) | `local_ssh_port` | 22 | The port an agent's terminal on this machine is reached on |

## Kept by the window itself

`chat_open`, `chat_height`, `chat_width`, `window`, `maximised` (how you left the window),
`board_newest_first` (the board's **Newest first / Oldest first**), `chat_tab` (the chat panel's tab you
were on), `shared_by_type` (the Shared tab's **By type**), `phone_token` and `guest_token` (the
pages' secrets: `pingpong phone --new-token` makes a new one).
