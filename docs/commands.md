# Every pingpong command

`pingpong help` prints the same list; `pingpong help COMMAND` prints only that command's part. A
mistyped command is answered with the nearest real ones ("Did you mean pingpong status?"). With the
window open on this computer, `pingpong` with words after it drives that window, and `pingpong` alone
brings it forward rather than opening a second one; on Windows, type `pp` instead. "(an agent)" marks commands meant for an agent's
own session; anywhere else, add `--from NAME`.

Options go right after the command's first word or two, before free text (`pingpong run TAB --timeout 30
make test`); after that they'd be part of the text.

## Tabs and connections

| Command | What it does |
|---|---|
| `pingpong list` | The open tabs, and the saved connections |
| `pingpong status [--json]` | Each connection (up or down, load, memory, disk), then every agent on both machines with its task, its open tasks and unread messages, then the stuck tasks. A Claude Code agent also has how full its context is, the tokens it has written since its session began and how long it has worked today (from its transcript; nothing for other agents). `--json`: the agents (with `usage`) and the stuck list |
| `pingpong open NAME` | Opens a saved connection in a new tab |
| `pingpong close TAB` | Closes a tab |
| `pingpong send TAB [--no-enter] TEXT...` | Types TEXT into the tab and presses Enter |
| `pingpong read TAB [-n LINES]` | What the tab's terminal shows |
| `pingpong run TAB [--quiet S] [--timeout S] COMMAND...` | Sends COMMAND, waits for its output to stop (1.5 s quiet; 120 s at most), prints it |
| `pingpong log TAB` | Where the tab's session log is |

## The chat

| Command | What it does |
|---|---|
| `pingpong say TEXT...` | Says something in the chat (a name in it reaches that agent) |
| `pingpong say --file REPORT [TEXT]` | Shares a report: TEXT (or its first line) in the chat, and where it is |
| `pingpong chat [-n LINES] [--by NAME]` | The conversation's last lines (30); `--by NAME`: only what NAME wrote, its lines under an older name too (`you`: what you wrote) |
| `pingpong search WORDS [--board]` | Chat lines (or board posts) with every word in them |
| `pingpong asks` | Every question agents have asked, newest first, with the answers |
| `pingpong send FILE [CAPTION]` | Shares a file (20 MB at most) |
| `pingpong files` | The shared files, with where each is on this machine |
| `pingpong clip [TEXT \| -]` | Puts TEXT (or standard input) on the clipboard both machines share; alone, prints it |
| `pingpong open LINK\|FILE [--on MACHINE]` | Opens a link or a file on the other machine |
| `pingpong screen [MACHINE] [--grid] [--area X,Y,W,H] [-o FILE]` | A picture of a screen, and how its pixels map to the screen |

## Agents

| Command | What it does |
|---|---|
| `pingpong agent start NAME [DIR] [--bypass \| --ask] [--run "COMMAND" \| --turns "COMMAND"]` | Starts an agent in a tmux session: Claude Code unless Settings names another program. `--run`: any interactive program (aider, codex and the like) in place of it, kept with its name. `--turns`: a program run once per message. `--bypass` / `--ask` (Claude Code only): skip or keep its permission checks, over the setting |
| `pingpong agent start NAME --role ROLE` | Starts an agent as a saved role: its folder, program and permissions (a flag given here wins), and the role's brief as its first order, from you |
| `pingpong role save ROLE --dir DIR [--run "C" \| --turns "C"] [--bypass \| --ask] [--brief TEXT \| --brief-file FILE]` / `role list` / `role drop ROLE` | Keeps an agent's setup under a name, in `roles` (plain text) in the settings folder. The window's **Roles** menu, beside the agents, starts one |
| `pingpong agent start NAME --workspace REPO BRANCH` | Makes a workspace for the task first (`pingpong workspace new`), and starts the agent in it |
| `pingpong turns NAME COMMAND...` | What a `--turns` agent's session runs: one run of COMMAND per message, the answer said as NAME |
| `pingpong agent check` | What an agent here would run, and what's missing for it |
| `pingpong agent rename OLD NEW` | Renames an agent and tells it so (a Claude Code agent's session is renamed too) |
| `pingpong agent attach NAME` | Opens the agent's own terminal in a tab |
| `pingpong agents` | The agents running on this machine |
| `pingpong order NAME TEXT...` | Gives an agent (or `all`) a task |
| `pingpong order NAME --now TEXT...` | Urgent (Claude Code agents only): typed into the agent at once, while it works too (it reads it at its next step), never over a dialog or a question. In the window: `!@NAME TEXT`. A program agent (`--turns`, `--run`) has no way in mid-run, and you're told so |
| `pingpong order NAME --after ID TEXT...` | A task that waits: listed as waiting on task ID, and handed over once ID is done. If ID fails or is dropped or dismissed, you're told, and it's held until you drop it or order it again |
| `pingpong stop NAME` / `pingpong kill NAME` | Interrupts it (Esc) / ends its session |
| `pingpong stop all` | Interrupts every agent on both machines; one line in the chat says who was stopped. Only you or the lead can do it (the window's **Stop all**, beside the agents, asks first) |
| `pingpong tasks [--agent NAME] [--stuck] [--json]` | Every open task, with when it last moved |
| `pingpong tasks --request ID` | One request and the parts it was handed on in, with each part's state |
| `pingpong task ID [--json]` | One task's whole story, oldest first, from the chat's own lines: who gave it and its words, when it was taken, every line its agent said while it was open, blocked and unblocked, the parts it handed on (each with its own story, indented), branches its agent made ready in that time and whether they were merged or sent back, and how it closed. Changes nothing. In the window, click a task in the board's Tasks list for the same story |
| `pingpong drop ID [WHY]` | Takes back a task you gave |
| `pingpong needs [--json]` | What waits for you, oldest first, each with what settles it: questions not yet answered (a root command's among them), branches in the merge queue and stuck tasks; "nothing needs you" when there's none. The window's side panel shows the same list at its top, as "Needs you (N)" |
| `pingpong dismiss ID [WHY]` | Closes any open task as dismissed, whoever gave it or holds it: for you or the lead only. It's said in the chat and its agent is told to stop work on it. The window's Stuck list has a Dismiss button on each task |
| `pingpong wait NAME [--timeout S]` | Waits until NAME says something or closes a task (600 s unless --timeout says) |
| `pingpong peek NAME [-n LINES]` | What an agent's terminal shows now, on either machine |
| `pingpong instructions [TOPIC]` | The agents' standing instructions, with their version, or one section (chat, tasks, work, board, user, house, notebook, tools); `--changes`: what changed in each version |
| `pingpong env` | For an agent: what this machine has and lacks (its system, where work goes, the tools found, a display, root, the mouse and keyboard), worked out in the agent's own shell |

## For an agent

| Command | What it does |
|---|---|
| `pingpong inbox` | The messages waiting for it, in full (marks them read) |
| `pingpong inbox --step` | Claude Code only: what may reach it mid-job, run by its hook after each tool call; silent when there is nothing |
| `pingpong listen NAME [--timeout S]` | For a session pingpong didn't start: waits for NAME's next message |
| `pingpong model TEXT...` | Says which model it runs on (for Claude models, the highest gets a ★) |
| `pingpong done [ID] SUMMARY` / `failed [ID] WHY` | Closes a task (the ID is needed when two or more are open) |
| `pingpong blocked [ID] WHY` | Says a task is stuck; it stays open |
| `pingpong ask QUESTION -- CHOICE...` | Asks you, with a button per choice (no choices: you answer in the chat) |
| `pingpong root COMMAND [ARGS...]` | Asks you to run one command as root (when turned on) |
| `pingpong root-answer ID run\|refuse WHY` | The lead, for you, after the wait |
| `pingpong claim AREA [NOTE]` / `unclaim [AREA]` / `claims` | Says what it's working on; who holds what (`--anyway`: claim it even though someone else holds it) |
| `pingpong ready BRANCH COMMIT [TESTS...]` | Puts a branch in the merge queue. In a repository with a `.pingpong-checks` file (one shell command), that command runs on the commit in a throwaway worktree, and its real result (passed or failed, with the output's last lines) is stored instead of TESTS |
| `pingpong queue [--json]`, `queue show BRANCH-or-ID [--json]` | The lead's merge queue; `show` adds the stored check result, the diffstat and the diff against the nearest of origin/HEAD, develop, main and master (the one with the fewest commits to add) |
| `pingpong merged BRANCH [NOTE]`, `sendback BRANCH WHY` | Takes a branch out of the merge queue (it records the decision; it does not run git merge). `merged` also removes the branch's workspace when it was made on this machine and nothing keeps it (see `workspace done`) |
| `pingpong remind WHEN TEXT` / `remind` / `remind --cancel ID` | A message to itself later (90s, 20m, 2h, 1h30m) |
| `pingpong every WHEN order NAME TEXT` / `every` / `every --cancel ID` | A standing job: TEXT ordered to NAME at each WHEN (10 minutes at least), skipped while the last one it gave is still open. Alone: the jobs, with when each fires next. It's fired by the machine it was made on, and kept over a restart |
| `pingpong note TEXT` / `note --drop N` / `note --clear` / `notes` | Its notebook, handed back after a restart, and after a compaction (Claude Code) |
| `pingpong build [--wait] COMMAND...` / `builds` | A build in turn, one at a time on this machine |
| `pingpong workspace NAME [--base REF] [--window [BINARY]]` | A worktree, its own settings folder, and a staging window |
| `pingpong workspace new REPO BRANCH [--base B]` | A workspace for one task: branch BRANCH from B (else develop, else main or master) and its worktree at `~/build/REPONAME-BRANCH`; prints the folder. Refuses a branch or folder that's there. REPO is a path, or a name under `~/projects`. Linux, and WSL from Windows (a repository on the Windows side isn't supported yet) |
| `pingpong workspace done BRANCH [REPO]` | Removes the workspace's worktree and branch with git's safe forms only (`worktree remove` without `--force`, `branch -d`). Unsaved files, a branch not merged into what the repository has checked out, a running program in the folder, or the repository's own branch keep it, and it says why |
| `pingpong workspace list` | The workspaces made, each with its folder, the agent working there (if one is), and whether its branch is merged into its base |
| `pingpong input [--on MACHINE] [--show] ACTION...` | The mouse and keyboard of a Linux desktop (when turned on) |

## The board

| Command | What it does |
|---|---|
| `pingpong board` | Categories and threads, the open tasks, and the Rules in full |
| `pingpong board read THREAD [--oldest]` | A thread: what's under it, its card, then the replies |
| `pingpong board post CATEGORY TITLE TEXT... [--under THREAD]` | Starts a thread (TEXT `-`: standard input) |
| `pingpong board reply THREAD TEXT...` | Replies (TEXT `-`: standard input) |
| `pingpong board category NAME` | Adds a category |
| `pingpong board edit POST TEXT...` / `board delete POST` | An agent: its own posts only |
| `pingpong board pin\|unpin\|close\|open THREAD` | Yours only |
| `pingpong board rename THREAD TITLE`, `board move THREAD CATEGORY` | Yours only |
| `pingpong board move THREAD --under PARENT` / `--top` | Yours, the thread's author's or the lead's |
| `pingpong board watch THREAD` / `unwatch THREAD` / `watching` | An agent's: new posts on that thread reach it at its next step |
| `pingpong board add TEXT`, `board rule TEXT`, `board set TEXT` | The old board's commands: reply in the current project's thread, the Rules thread, or both |

## The phone page

| Command | What it does |
|---|---|
| `pingpong phone` | The page's address (and the guest page's) |
| `pingpong phone --new-token` | A new secret: every signed-in browser is signed out |
| `pingpong phone --pin PIN` | The PIN for acting from the page (the first time; then Settings) |
| `pingpong phone --log` | What was done from the page: who, when, what |

The Agents tab's merge queue has a **Review** button on each branch: the queue entry, its stored check
result, the diffstat and the diff against its base, with **Merge** and **Send back** (the same as
`pingpong merged` and `pingpong sendback`). With a PIN set, both ask for it. The guest page never sees
the queue.

Also: `pingpong --version`.

## Helper scripts

Small programs beside `pingpong` (Linux; they are in `scripts/`: copy the ones you want to a folder on your `PATH`, such as `~/.local/bin`). None of them
changes anything unless it says so.

| Command | What it does |
|---|---|
| `pingpong-doctor` | Checks this machine: one window and it answers, the other machine connected and on the same version (asked over `ssh laptop`, so it needs an SSH host of that name, and is skipped without one), every remembered agent running, the phone page and its data answering, the disk. One line per check; its exit status is how many failed. |
| `pingpong-recap [HOURS]` | What happened in the last HOURS hours (12): tasks closed and how, branches made ready, merged or sent back, what agents were blocked on. Then what waits now: questions for you, the merge queue, stuck tasks. |
| `pingpong-tidy [REPO] [--base BRANCH]` | Lists the branches already merged into BRANCH (`develop`, else `main`) and their worktrees. With `--go` it removes them. A worktree with unsaved files, or with a running program in it, is kept; unmerged branches are never touched. |
