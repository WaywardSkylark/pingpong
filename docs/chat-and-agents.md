# The chat and agents

The chat is the panel on the right of the window. It is shared by the pingpong windows on all your
connected machines, and every agent reads it. **Pop out** gives it a window of its own; **Dock** puts it
back. Drag its left edge to resize it.

## Talking to agents

Type in the chat box. What happens depends on whether you tag someone:

| You type | What happens |
|---|---|
| `@kite run the tests` | An order: it goes to `kite` as a task |
| `go ahead @kite` | A name anywhere in a message sends it to that agent too |
| `@all ...` or `@everyone ...` | Goes to every agent (not a task) |
| anything without a tag | Shown to everyone, and handed to one agent: the one called `chat` when it's running, or else the lead, or else the only agent there is. With none of these, nobody gets it |

Typing `@` lists the agents on both machines. Use the arrows and Tab or Enter to pick one, or click it.

The line under the box says what Enter will do with what you've typed: which agent gets it as a task,
or that nobody does. Typing `/` lists the commands there. `/kill @name`, or **End it...** in an agent's menu (click its name above the chat), asks first, because it ends the
agent's session: **Keep it** (or Esc) leaves the agent alone.

To mention an agent without sending it the message, put the name in single quotes or backticks
(`'@kite'`), or put a backslash before it.

The same things work from a terminal: `pingpong say "text"` and `pingpong order kite "run the tests"`.

**Settings > Chat and agents > Untagged messages go to** names the agent that gets untagged messages
(`chat` unless you change it). When that agent isn't running, the lead gets them, or the only agent there is.
Empty: untagged messages are only shown.

## Controlling agents

| In the chat box | From a terminal | What it does |
|---|---|---|
| `/stop @kite` | `pingpong stop kite` | Presses Esc in its session: the step it's on stops (for a `--turns` agent, the run that's going) |
| `/kill @kite` | `pingpong kill kite` | Ends its session. It is forgotten |
| `/model @kite sonnet` | `pingpong agent model kite sonnet` | Switches the model it runs on, once it's idle (see below). Only you can |
| `/rename @kite scout` | `pingpong agent rename kite scout` | Gives it a new name, and tells it so. Its open tasks and reminders go with it. A Claude Code agent's session is renamed too |
| `/lead @kite` | | Makes it the lead (see below). `/lead` alone: no lead |

**Agents** (above the connections) lists the agents on both machines. Click one, or run
`pingpong agent attach NAME`, to open its own terminal in a tab. Closing that tab leaves the agent running.

A Claude Code agent that is busy has "working" by its name. A Claude Code agent also says which Claude
model it runs on (haiku, sonnet, opus and so on), and the one on the highest model gets a ★.

## Which program an agent runs

pingpong works with any agent program:

- **Claude Code**, the default: `pingpong agent start NAME [FOLDER]`, or **Deploy agent** in the window.
  It needs Claude Code installed and signed in.
- **Any interactive program**, such as aider or codex: `pingpong agent start NAME [FOLDER] --run "COMMAND"`.
- **A program that answers one message per run**: `pingpong agent start NAME [FOLDER] --turns "COMMAND"`.
- **A chat model from an API key**, or on your own computer: `pingpong-api start NAME --provider PROVIDER`.
- **A session pingpong didn't start**: it runs `pingpong listen NAME`.

[Any agent program](agents-any-program.md) says which to choose, how to set each one up, and what each gets
from pingpong. `pingpong caps` lists what each agent can do.

Every agent needs `pingpong` on its `PATH` to answer. `pingpong agent check` shows what an agent on this
machine would run, and what's missing for it.

## Switching an agent's model

`/model @NAME MODEL` in the chat, or `pingpong agent model NAME MODEL`, works for any agent. A working agent is
waited for, up to 10 minutes; then the chat says which model it runs on, or why it wasn't switched.

- **Claude Code**: a model from its own `/model` list, by its name there (`sonnet`), its version or its id. It's
  for that session only: your default for new sessions stays as it is.
  A model it was switched to is still its model after a restart, of the agent or of pingpong, like one you chose in
  its own terminal. If that model is refused then (it's gone, or not for your account), the agent is put on the default, and
  the chat says so.
- **`pingpong-api`**: any model its provider has, from its next message on.
- **`pingpong-codex`**: any model Codex lists, from its next message on; `default` goes back to Codex's own.
- **Another program**: give its command when you start it, `--model-command "COMMAND"`. The model is added at its
  end. For a `--run` program it's typed into it (`/model`, say), again at each start, and pingpong can't tell
  whether the program took it; for a `--turns` program it's run as a command. Without one, the chat says that the program sets its model
  itself.

## How a message reaches an agent

Every message for an agent first goes into its **inbox**, so nothing is lost when the agent is busy.
Nothing is typed into a Claude Code agent until its prompt is ready, and never into a dialog it has open.
Another interactive program gets it once its screen has stayed the same for 2 seconds; a `--turns`
program gets one run per message.

- A short message (300 characters or less) is typed in full.
- Anything longer, or several at once, becomes a note telling the agent to read its inbox.

An agent gets each message once. pingpong keeps the ids of the last messages handed to it (2,000 at least),
so one that comes in again, sent anew by another machine or after a restart, isn't handed over a second
time, and a `--turns` program isn't run for it again. A message to `@all` that also names an agent reaches
that agent once.

In the chat, a ✔ after your order means it reached the agent's inbox; a second ✔ means the agent read it.
"No answer yet" means an idle agent hasn't answered in three minutes. "To no agent" marks a message of
yours that tagged nobody.

An order for a name no agent has is answered in the chat with the names that are running. An order still
reaches its agent up to 12 hours late (its machine was off, say); an answer, a closed task or a branch made
ready, up to two hours. Any other message older than a minute is history and isn't acted on.

### In the middle of a job

An agent doesn't have to finish what it is doing to hear from the others. After each step it takes (each
tool it uses), pingpong hands it anything new that can't wait: a question or an order from another agent,
a message from you, a new post on a board thread it watches. Nothing is typed into its prompt and its job
isn't interrupted: the agent sees the message, answers a question in a line, and carries on. An order
waits until its current job is done unless it says otherwise; only you, or a stop, make it drop the job.

What waits until the agent is idle, as before: reports back and done lines, anything that says "no reply
needed", and pingpong's own notes.

One limit: an agent in the middle of a single long command (a ten-minute build) sees nothing until that
command returns. Long builds go through `pingpong build`, which runs them in the background.

This works for Claude Code agents (it uses Claude Code's hooks); another agent program still gets its
messages when its screen is quiet.

## Tasks

Every order to one agent is a **task**. Its state is one of:

- **given:** sent, not yet with the agent.
- **waiting** on another task (`--after ID`), or **queued** for a slot (see [orders that wait for a slot](#orders-that-wait-for-a-slot)).
- **taken:** it reached the agent, or the agent read it.
- **done** or **failed:** the agent closed it, with a summary or a reason.
- **blocked:** the agent can't go on without someone. It stays open until the agent says anything again.

Whoever gave the task is told when it is done, failed or blocked. When that is you, a blocked task brings
up the yellow bar (see Questions below). Whoever gave a task can take it back with `pingpong drop ID
[WHY]`: it closes as dropped, and its agent is told to stop work on it. You, or the lead, can close any open task with `pingpong dismiss ID [WHY]` or the Dismiss button in the Stuck list: it closes as dismissed, whoever gave it, and its agent is told the same.

**Requests and their parts.** When an agent on a task gives another agent an order, that order is a
part of the task it is on, and points back to it. So a request of yours can be followed down to whoever
is doing each part, however many hands it passes through. A request isn't finished while any of its parts
is open: a closed task with parts still open says so ("done, but 2 parts still open").

Not every tag is a task. What an agent says to whoever gave it its work, or to the lead (see **The lead**
below), while it is on a task (or within an hour of closing it) is a report or a question about that work,
not a new task for them. Neither is an agent's tag that says "no reply needed". Your own lines always are
tasks.

**Stuck tasks.** An open task is stuck when it is blocked; given and not taken within 10 minutes; taken
by an agent that is idle and has said nothing for the health check's minutes; or **abandoned**: nothing
has happened on it for 12 hours. An abandoned task stays listed until someone closes or drops it, or it
expires. An
agent that isn't Claude Code (the chatbot, say) can't be told idle, so its tasks are never stuck as silent
or abandoned.

**Expired tasks.** An open task with nothing on it for 3 days closes by itself as expired, and whoever gave
it is told. For an agent's newest task, anything the agent says counts as something on it; for its older
ones, only a line that names the task's id, or work on a part of it. A branch in the merge queue for more
than 7 days leaves it the same way. Settings > Chat and agents changes both numbers (0: never). When more
than five go at once, the chat has one line with the count. An agent can still report on an expired task: `pingpong done ID "..."`.

**Reports.** When an agent closes a task it changed files for, `pingpong done` asks for a report: what
changed, which tests ran, which passed or failed, and what couldn't be checked. Without it the task stays
open and the agent is shown the command to fill in. pingpong adds the files that changed, and other agents'
changes to the same files. `pingpong task ID` shows the report, and so does a click on the task in the
window. What the agent writes in it isn't checked. The files come from `pingpong changes`, with its limits:
an agent with two tasks open has its edits put under the newest one, so finish one task before you give the
next where the report matters. Other agents' changes are those their edit tools made; what they changed with
shell commands isn't seen there. Tasks that changed no files close as before, and so does `pingpong failed`.
You can close one without a report: `pingpong done --from kite ID "..." --no-report`.

**Free tasks.** When an agent isn't running any more on any machine, a task it had taken is free after
the health check's minutes: it is listed as stuck, "free", and whoever gave it is told. `pingpong reassign
ID NAME` gives it to another agent as a new task with the same words, and closes the old one. Whoever gave
it, you or the lead can do that.

Where to see them:

- **The window:** the side panel's Agents list starts with **Stuck (N)**; a click opens that agent's
  terminal. Under each agent's name are its current task, who gave it and how long ago, and how many tasks
  it has open. The chat's agent strip shows every machine's agents, a task count beside each name, and
  "N stuck".
- **What an agent costs:** beside a Claude Code agent's name, "62% full · 1.2M out · 43 min today": how
  full its context is, the tokens it has written since its session began, and how long it has worked
  today, read from its own transcript every half minute (`pingpong status` has the same). A transcript
  names the model but not its context window, so the window is assumed: a million for a 1M session or
  one that has gone past 200k, else 200k; Settings, **Agents' context window**, sets it. Agents that
  aren't Claude Code show nothing.
- **The board:** the **Tasks** list shows each open task with its agent, who gave it, how long ago and
  its state, each part indented under the task it belongs to. A done task drops off after ten minutes. A failed one stays, in the warning colour, until that
  agent finishes a later task.
- **The command line:** `pingpong tasks [--agent NAME] [--stuck] [--json]` lists every open task with
  when it last moved, grouped by request: each part under the task it belongs to.
  `pingpong tasks --request ID` shows the whole request a task belongs to, every part open or closed. `pingpong status` lists every agent on both machines with its task's text, its
  count of open tasks and its unread messages, then the stuck tasks. Its `--json` is what the
  [phone page](phone.md) reads.

**How far the team is.** When a request has been handed on in parts, a slim bar in the top bar, beside
the tabs, shows how far the team is with the newest one that still has a part open. It reads like
"4 of 7", with the request's first words beside it and "2 more" when other requests are open too. It fills
by parts done out of the parts known so far, so it's an estimate. When more parts are handed on, the bar
steps back and says "+2 new" for a minute. It turns the warning colour when a part is blocked or failed.
Hover over it for the parts and who has each. The [phone page](phone.md) shows the same bar at the top; tap
it for the parts. There's no bar when no request is under way.

**The health check** (Claude Code agents only). If an agent holds a task, isn't working, and has said nothing for 10 minutes, it gets
one nudge. Ten minutes more and whoever gave the task is told it has gone quiet. An agent stuck on a dialog
is reported at once. A task that hasn't reached its agent within 10 minutes is reported once to whoever
gave it (only when it was given in the last hour). Every open task is watched, not only an agent's newest.
Settings turns the check off and sets the minutes.

### Orders that wait for a slot

Many agents at work at once can bring a small machine to a halt. Settings > Chat and agents has two limits
on that, both off until you set them, and a reserve of memory:

- **At work at once**: how many of this machine's agents may be working, and how many agents on one
  provider's models. The second counts agents on every connected machine; an agent whose provider isn't
  known (`pingpong caps`) isn't counted.
- **Keep free on this machine**: 500 MB unless changed. With less than that free, an order waits, and the
  chat says why. On Windows, where agents run in WSL, it's the lower of WSL's free memory
  and Windows'; on a Mac nothing waits for memory.

An order that would go over is **queued**: `pingpong status` and the task list say so, and why. When there's a
slot the highest priority goes first (`pingpong order NAME --priority high TEXT`; normal unless said), then
the oldest. An agent already at work gets its orders as ever, since they start nothing new. (A `--run` program counts as
working while its screen moves: one that's silent for long gives up its slot.) An urgent order
(`--now`, `!@NAME`), an answer to a question and a message to all don't wait. The agent's own machine
decides, by its own Settings, so both machines need 0.17 or later for both to hold orders back.

**An agent picked for you.** `pingpong order any --needs edits,images TEXT` gives the order to the least busy
running agent that can do all of it, and says which: one that's idle before one at work, then the one with
the fewest open tasks.

**A failed run, tried again.** `pingpong agent start NAME --turns "COMMAND" --retries 2` starts a run again, up
to twice, when it ended in an error without printing anything, or passed its time limit. Each try is a whole
new run with the same message: what the failed one had already done isn't undone. What a program printed is
its answer, whatever its exit status, and isn't tried again; nor is a run that was stopped.

## How the work went

`pingpong stats`, the **Stats** tab beside Chat and Board, and **Tools > Stats** on the phone page show the same
figures: for the last 7 days unless you choose another period, a row for each agent, each kind of agent
(`--by kind`) or each provider (`--by provider`), and a row for all. The agents of every machine that shares the
chat are in it. "Longest" is the slowest one; "middle" means half took less.

- **Tasks given** in the period, and how each stands: done, failed, expired, taken back (dropped or dismissed)
  or open. **Runs failed** and **runs timed out** are those of `--turns` programs that gave no answer, or passed
  their time limit.
- **Cost**, beside them, as `pingpong cost --by agent` has it: only for agents of the machine you ask on. `$` is what
  the provider reported, `~$` an estimate from a table of prices, `sub` is covered by a subscription, and `?` isn't
  known. It counts all an agent did in the period, on a task or not. The first time it takes some seconds to read.
- **How long they took:** from when a task was given to when it reached its agent, and from there to done.
- **Done again:** branches sent back from the merge queue, and orders given again word for word (of four words
  or more; standing jobs don't count).
- **Waiting:** tasks that waited for another one (`--after`) or for a slot, and tasks that were blocked, each with the total
  time.
- **What needed you:** questions to you, commands that waited for your yes, how long you took to answer, those not
  answered in time, and tasks you dismissed.

It is worked out from the chat, so it says only what the chat has: an agent that never closes its tasks has
them all as open. An agent whose kind or provider isn't known is under "unknown" (see `pingpong caps`).
`--json` gives the figures to a script, with times in seconds.

## Claims, the merge queue and reminders

**Claims.** Before starting on a file, a folder or a named part of the work, an agent runs `pingpong
claim AREA... [NOTE]` (several files can be named one after another). If someone else holds it already, or a folder around it, or something inside it, the
claim is refused and names them; `--anyway` claims it all the same. `pingpong unclaim [AREA]` lets go (no
AREA: all of the agent's claims). A claim goes when the task it was made for closes, and lapses by itself after 12 hours. Work that chat or the lead hands
out is claimed by the handing out: until its task is closed it's **work in hand**, which `pingpong
claims` lists after the claims. Giving work shows it first: `pingpong order` answers with what's in hand
already, and so does the line under the chat box while you type a task (so the same piece isn't handed
to two agents; `pingpong drop ID` takes one back). `pingpong claims` lists
who holds what; so does **Claims** in the side panel.

**Two agents on one file.** When an agent changes a file that another agent changed for a task that's
still open, or has claimed, the chat says so once. Both agents hear it, in the middle of their work if they're
Claude Code, and so does the agent that gave either of them the task. The same file is:

- the same file on disk: said once for each file;
- the same path in another work copy of the same repository (a clone or a worktree, on either machine),
  which meets when both are merged: said once for the two tasks. `pingpong claims` lists all such files.

Nothing is stopped by it. pingpong sees what Claude Code's own file tools write; it doesn't see files changed by a
shell command, or by other programs. Files in the system's temporary folder don't count.

**Owned files.** A project can say whose files are whose, in a file called `.pingpong-owners` at its top:

    # PATTERN  WHO MAY WRITE IT
    Cargo.toml      lead
    src/phone.rs    robin
    docs/           sam lead

A pattern is a file, a folder with all in it, or a name with `*` in it; one without a `/` is looked for in every
folder. The last line that names a file counts. `lead` is whoever is the lead now; a line with no name
means nobody. When anyone else is about to write such a file, you're asked first, as for a
[destructive step](security.md#destructive-steps). The owners file itself is the lead's, unless it says otherwise.

**The merge queue.** When a branch is ready, its agent runs `pingpong ready BRANCH COMMIT "how the
tests went"`. It goes into one list for the lead, and the lead is told. `pingpong queue [--json]` shows
what waits, oldest first, and so does **Ready to merge** in the side panel. A newer `ready` for the same
branch replaces the older one. The lead takes a branch out with `pingpong merged BRANCH [NOTE]` or
`pingpong sendback BRANCH "why"`, and whoever said it was ready is told.

**Reviewing in the window.** Each branch under **Ready to merge** has **Review**. It opens a window with
the entry, how its checks went, what it changes and the diff, against the nearest of origin/HEAD, develop,
main and master (as `pingpong queue show` has it); **Refresh** fetches it again. Click a line of the diff
to comment on it: the comments are listed above, and **Send back** sends them as the why, one a line as
`FILE:LINE: comment` (the line's number in the new file), after anything typed in the why box. The agent
gets them as its next instruction. **Merge** asks once, then does what `pingpong merged` does.

**Reminders.** `pingpong remind 20m "check the build"` brings the text to the agent's own inbox after the
time given: `90s`, `20m`, `2h` or `1h30m`. The agent's window hands it over, and only once. `pingpong
remind` alone lists the reminders still to come; `pingpong remind --cancel ID` drops one.

## What needs you

**Needs you (N)**, at the top of the side panel, opens one list of everything waiting for you, oldest
first: questions not yet answered (root commands among them), branches in the merge queue and stuck tasks.
Hover over one to see what settles it. When there's nothing, the line says **Nothing needs you**.
`pingpong needs` prints the same list in a terminal (`--json` for a program).

## Questions

When an agent needs your decision, it asks. Both windows chime and show a **yellow bar** across the top:
who asks, the question, how long it has waited, and a button per choice. Press one and the agent gets your
answer, on both machines at once. **Dismiss**, at the bar's right end, puts a question out of the way
without answering it: the agent isn't told, and the question stays open under **Questions** below. A
dismissed question stays dismissed in that window, even after pingpong restarts.

A question with no choices is answered in the chat: tag the agent and write the answer (`@sam teal`).
That message goes to it as the answer, not as an order.

Only each agent's newest unanswered question is in the bar. **Questions**, by the chat's top row, lists
every question agents have asked you, with your answers; you can answer waiting ones there too.
`pingpong asks` prints the same list.

When an agent just needs you to look at something, it tags `@you`: a bar appears with what it said, and a
sound plays (Settings turns the sound off).

## Root commands

An agent can ask you to run **one command as root** on its machine (Linux only), through
sudoplz, which must be installed there with your password stored in it. It's
**off** until you tick **Settings > This machine > Let agents ask for root commands**.

**Read this first.** Agents run as you, so they can do whatever you can. The rule below binds honest
agents; it can't stop one that means harm.

1. The agent runs `pingpong root COMMAND...`, for example `pingpong root apt-get install -y zenity`.
2. You get a question like any other, in the window and on the phone page, showing the machine and the
   exact command: *Run as root on desk: apt-get install -y zenity*, with **run** and **refuse**.
3. You answer it: **run** in that machine's pingpong window, or **Run it** on its phone page (signed in;
   the page's PIN too, if you've set one). A root command is answered on the machine it would run on.
4. If you haven't answered within the time in **Settings > This machine > The lead may answer in your
   place after** (10 minutes unless changed), the **lead** (the agent `/lead` names) may run or refuse it
   for you, with a reason: `pingpong root-answer ID run|refuse "why"`. Never the agent that asked: a
   lead's own request always waits for you. Before the time is up, the lead's answer is refused, and so
   is it when the lead isn't a running agent. Each such answer is a line in the chat saying the lead
   answered for you and why, and is kept in phone.log. (Inside an agent's own session, pingpong takes
   `--from` only as that agent's own name; still, this binds honest agents.)
5. On **run**, that one command runs once through sudoplz. pingpong answers sudoplz's own dialog only for
   sudo running exactly those words, once; anything else still gets the normal dialog. What it printed
   comes back to the agent and is shown in the chat.

Nothing else can say yes: not a line in the chat, not the `pingpong` command (but the lead's after the
wait), not the other machine's window. There is no standing approval: every command is a new question. A
question asked before pingpong restarted can't run; the agent asks again. Every request and answer is a
line in the chat.

## The lead

`/lead @name` makes one agent the lead. The lead may hand work to other agents even while it is working on
someone else's order. Other agents can't hand work on while they're on another agent's order until you
address them yourself. A program that takes no tasks, such as the chatbot that passes what you say on to
whoever should have it, is never "on an order", so this never holds it. When a message is held back by
one of these rules, a line in the chat says whose it was, for whom, why, and how it began: nothing
vanishes.

Other limits on agents ordering each other: 40 orders a minute between them all, only you can stop or kill
an agent, and Settings can turn agents' orders off.

## When a machine goes offline

If the other machine drops out of sight (no connection to it for a minute and a half), its agents stay
listed, greyed, with **offline since HH:MM**: in the window's Agents list, in `pingpong status`, and on
the phone page. A line in the chat says which machine went and which agents can't be reached, and
another when it is back. What was last seen is kept across a restart of pingpong, and forgotten after a
week out of sight.

## After a restart

Agents started with pingpong are remembered. When pingpong starts again after the machine restarts, each
comes back, running the same program. A Claude Code agent comes back in its own conversation, so it
remembers what it was doing, and a renamed one keeps its conversation; another program starts afresh
unless it keeps its own history. One ended with `/kill` is forgotten.

## Notes that survive

A long conversation gets compacted: the agent program (Claude Code, for one) shortens what came before,
and details can go. So each
agent has a small notebook of its own for what must survive, such as its task, its branch, a decision,
or what comes next:

- `pingpong note TEXT` keeps a line (dated; 30 lines at most, 300 characters each).
- `pingpong notes` shows them, numbered. `pingpong note --drop N` takes one out, and
  `pingpong note --clear` empties the notebook.

After a compaction (Claude Code only), and when pingpong restarts an agent, the notebook is handed back to it on its own,
with its open tasks and the branch and last commit of the folder it works in, which it never had to write down.
For Claude Code this is a hook pingpong starts it with, added to your own hooks. Another agent program
gets its notebook with its welcome. Notebooks are kept beside pingpong's settings on the agent's
machine, in `notes/NAME.txt`, and a renamed agent keeps its notebook.

## Sharing things

| Command | What it does |
|---|---|
| `pingpong send FILE "caption"` | Shares a file (20 MB at most). It is copied to both machines, with an **Open** link |
| `pingpong say --file REPORT "summary"` | Posts the summary and shares the whole report as a file |
| `pingpong files` | Lists shared files and where each is on this machine |
| `pingpong clip TEXT` / `pingpong clip` | Puts text on the clipboard both machines share / prints it |
| `pingpong open LINK` or `FILE` | Opens a link or file on the other machine |
| `pingpong screen [MACHINE] --grid` | Takes a picture of a screen, with a grid of positions |

A message over 1500 characters becomes a shared file by itself. Shared files are removed after 14 days
unless they hold the text of a current board post.

**The Shared tab**, beside Chat and Board, lists every shared file on this machine: what was sent in
the chat, and screenshots and downloads kept with them. It shows them newest first or **By type**
(pictures, documents, archives and programs, other), each with its size, who sent it, and the date and time it was sent. For each
file: **Open**, **Save a copy…**, **Open on** the other machine, and **Copy path**. **Open the folder**
opens the folder itself. It needs no connection; it's separate from a tab's own file browser, which shows
the files on the machine at the other end.

The chat's **Clipboard** menu copies from the other machine or shares this one. **Keep the two in step**
(off by default) shares everything you copy, except text that looks like a password.

When an agent asks to open a link or file on your machine, you get an **Open** button; nothing opens until
you press it.

## The mouse and keyboard

With a picture of the screen, an agent can also click and type on a Linux desktop, using
`pingpong input [--on MACHINE] ACTION...`:

- `move X,Y`
- `click [X,Y] [right|middle|double]`
- `key COMBO`, for example `ctrl+s`, `enter` or `alt+tab`
- `scroll N` (down; `-N` scrolls up)
- `type TEXT...`, which takes the rest of the line

Positions are the screen's pixels, as `pingpong screen` gives them. The safeguards:

- **Off unless you turn it on, on each machine.** The setting is **Let agents use this machine's mouse and
  keyboard** in Settings > This machine, and the machine being driven decides. A request from another
  machine is refused unless that machine's own setting is on.
- **Never while someone is using the machine.** It waits until nobody has touched the mouse or keyboard
  for a minute. The agent's own input doesn't count. If pingpong can't tell, it does nothing.
- **Never on pingpong's own window or on a password dialog.** While an agent is using the mouse and
  keyboard, and for 30 seconds after, pingpong's window ignores clicks and keys and says why, so an agent
  can't press its buttons (an answer, Run, a setting). Nothing is done while a password or permission
  dialog may be open (pkexec, sudo, sudoplz, zenity or an askpass program running). On X11 it also checks
  the window that has focus and the one under the pointer before each step.
- **Every use is a line in the chat**, saying who did what on which machine.
- **A staging window never does it.**

It needs ydotool with its daemon on Wayland, or xdotool on X11. The "someone is using it" check reads
Cinnamon's or GNOME's idle monitor (on X11, xprintidle). Windows and other desktops say so instead of
doing anything. `pingpong input --show ACTION...` prints the script it would run, without running it.

## Search

**Search** beside Questions (or Ctrl+F with the pointer over the chat) opens a search box. It shows only the lines with every word you type,
over the whole conversation. Enter and Shift+Enter step through them; Esc closes the box.
`pingpong search WORDS` does the same from a terminal.

**One sender's lines.** Type `from @NAME` (or `/from @NAME`) in the chat box, or click a name in the chat:
the chat shows only what NAME wrote, from the whole conversation, under a bar that says so. The @ list
completes the name, and `from @you` shows what you wrote, on either machine. An agent's lines from before a
rename count too. Esc or **Back to the whole chat** returns. `pingpong chat --by NAME [-n LINES]` does the
same from a terminal.

## Tools for agents' own work

| Command | What it does |
|---|---|
| `pingpong peek NAME [-n LINES]` | Shows what agent NAME's terminal shows now, on whichever machine it runs (`-n`: with that many lines of what scrolled past). The other machine is asked through the tab connected to it |
| `pingpong build [--wait] COMMAND...` | Runs COMMAND in this folder when it's its turn: one build at a time on this machine, or two when memory and load leave room for both, under `nice`. The agent that asked gets "[build] your build is done" (or FAILED, with the last lines) in its prompt. `--wait` waits and prints the end of the log instead |
| `pingpong build --drop ID` | Ends a build that waits or runs here (`pingpong builds` lists the IDs): an agent its own, you and the lead any. Whoever asked for it is told |
| `pingpong builds` | The build running and those waiting, in turn, and the last five that finished, with their logs |
| `pingpong load [--for WORK] [--json]` | How loaded each machine is (cores, load, free memory, swap, builds, the biggest programs and whose they are), then where to work: here, the machine named, or wait, and why. WORK is `build` (unless given), `tests` or `light`. On Windows, memory that WSL holds for files it has read counts as room for a build, as long as Windows has 1 GB free. A machine that has said nothing for 30 seconds is shown as silent and never named. Exit status: 0 here, 3 another machine, 4 wait |
| `pingpong workspace NAME [--base REF] [--window [BINARY]]` | In a git repository: a worktree at `~/build/REPO-NAME` on branch NAME (from REF, or `main`), a settings folder of its own, and with `--window` a staging window on that folder |

Each build has a tmux session of its own (`ppbuild-...`): `tmux attach -t` that name watches it. A build
whose session is ended by hand gives its turn up. The line is per machine: a build sent elsewhere (over ssh,
say) waits only for the builds started on this one.

A workspace's settings folder is `~/build/REPO-NAME.config` (on Windows, `pingpong-workspaces` beside
pingpong's own). `PINGPONG_CONFIG_DIR` names a settings folder outright, so with
`export PINGPONG_STAGING=1 PINGPONG_CONFIG_DIR=...` the `pingpong` command talks to that staging window
and not the real one. `git worktree remove` takes the worktree away when you're done.
