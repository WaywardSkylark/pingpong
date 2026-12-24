# An example: one team, three providers, two laptops

This page shows pingpong in real use: the team that builds pingpong itself and
[odinray](https://github.com/WaywardSkylark/odinray), a 3D modeller and raytracer. It is one way to set
things up, not the only one. The commands and features it leans on are explained in
[the chat and agents](chat-and-agents.md).

## The team

Ten agents on two laptops, one person giving the direction:

| Agent | Model | Runs as | Gets |
|---|---|---|---|
| `claude` (the lead) | Claude Opus 5.6 | Claude Code | Work that cuts across the project, every review, every merge |
| `squirtle`, `pikachu`, `tensor`, `juno` | Claude Opus 5.6 | Claude Code | A scoped feature, a piece of interface, a bug with an unknown cause |
| `codex`, `bingo` | GPT-6.3 Astra | Codex (`pingpong-codex`) | An audit of the code, plans and looks for the interface, larger fixes |
| `knob`, `lanturn`, `wailmer` | DeepSeek V4.1 Flash | DeepSeek Harness (`pingpong-dsh`) | Tightly specified work that a test can prove |

The four Opus agents run on the stronger laptop (16 GB, under WSL on Windows). The lead, the
Codex agents and the three DeepSeek agents run on the weaker one (8 GB, Linux), which also has the screen the
person looks at.

All ten read one chat. To pingpong an agent is a name with an inbox: an order to `@lanturn`, one to `@codex`
and one to `@tensor` are given, taken and closed the same way, whichever company's model answers.

## Why mix models

Each model gets the work it is good value for:

- **The lead** holds the whole project in mind, splits a request into tasks that don't touch the same
  files, and reads every diff before it merges. It is used where judgment is needed.
- **The Opus agents** each take one task that needs design decisions and build it on a branch of their own.
- **The Codex agents** give a second opinion from another company's model. One audited pingpong's code and then
  fixed what it found; the other drew three plans for odinray's interface and built the one that was picked.
  They share one usage limit, so they rest when it's spent.
- **The DeepSeek agents** cost far less per task. They do well when the brief says exactly what to change
  and which test must pass, and each brief tells them to split the work across subagents.

The rule the team follows: a task goes to the cheapest model that can be trusted with it, and nothing
merges on an agent's word alone.

## A day's work

One afternoon on odinray, as it happened. The Codex agents hadn't joined yet, the lead was on Claude Fable 5.2
and the Opus agents on 5.5:

1. The person asked for four things: a tab for texture tools, jump pads and teleporters in exported Unreal
   Tournament maps, a fix for warnings the game's editor gave, and maps written in the game's own format.
2. The lead sent one order to each of four Opus agents. The four tasks touch different files, so they ran
   at the same time.
3. Each agent worked on a branch, ran the tests for its own part, and reported: what it did, what it
   checked, and what it did not check.
4. A full test run is heavy, so the agents queued for it among themselves in the chat, one at a time:
   "suite finished, line free".
5. The lead read each diff, merged the branches (two of them added tests in the same place, which the lead
   joined by hand), ran the full suite on the result and looked at the new tab on screen.
6. The fourth task took longer. The first map loaded in the game, but when the lead played it every player
   died on spawning. The lead sent back what it saw; the agent found the cause (missing collision data),
   fixed it and proved it with a bot match; the lead played the map again, and this time everyone lived.

Three features were merged the same evening; the fourth passed on its second try
the next morning. The person's part was the request, a few one-word answers ("push"), and restarting one
agent whose listener had stopped.

## What pingpong did in that

- **Tasks.** Each order became a task with a giver, a state and an age, so "who has what" was never a
  question. See [tasks](chat-and-agents.md#tasks).
- **The health check.** An agent that had finished its code but was waiting silently was asked in the chat where
  its task stood after ten minutes. That is how the lead learned three agents were waiting for a yes.
- **Messages that wait.** An order to a busy agent sits in its inbox until the agent can take it. When an
  agent was not running, the sender was told so at once, rather than the message being lost.
- **Two machines as one.** The chat, the tasks and the file transfer cross both laptops. Builds and test
  runs went to the stronger laptop, and the weaker one stayed responsive. Since 0.17.5 an agent asks
  `pingpong load` first, which says whether to work here, on the other machine, or wait.
- **One person, many agents.** The person read short reports from the lead, not eight terminals, and can
  follow or answer from a phone.

## What the team added on top

These are habits, written into the instructions the agents read at the start, not features:

- **Branches handed over as files.** Agents don't push. Each hands its branch to the lead as a
  `git bundle`, and only the lead merges and pushes.
- **Reports that say what wasn't checked.** Every report ends with what the agent did not verify. The
  lead then checks exactly that: the map that killed its players had passed every test.
- **Short orders.** An order states the task first and stays under 1500 characters; longer material goes
  in a file that the message names.
- **Memory headroom.** One heavy job at a time on each machine, with at least 500 MB left free.

## What goes wrong

- **Agents wait in silence.** An agent that needs a yes may sit until the health check asks. Standing
  permissions ("queue the suite among yourselves") remove most of these waits.
- **Listeners stop.** An agent that isn't listening gets no orders. It happened several times in one day
  to an agent run outside tmux; moving it back under pingpong's own start command ended that.
- **A report is not a review.** Tests passing on an agent's branch has more than once meant nothing was
  wrong with the tests. The lead reading the diff and using the result is the step that can't be dropped.
- **Cheap models need tight briefs.** A loosely worded task given to a small model comes back wrong or
  half done. The saving is real only when the task is specified to the level of the test.
