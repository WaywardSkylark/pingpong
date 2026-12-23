#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# scripts/smoke.sh: try a pingpong build in a STAGING window before it's merged or installed.
#
#   scripts/smoke.sh [BINARY]        (default: target/debug/pingpong; cargo build it first)
#   LIBGL_ALWAYS_SOFTWARE=1 xvfb-run -a -s "-screen 0 1600x900x24" sh scripts/smoke.sh target/debug/pingpong
#                                    (Linux with no desktop, as in WSL: a virtual display; the two
#                                    screen-picture checks are skipped there)
#   scripts/smoke.sh target/x86_64-pc-windows-gnullvm/debug/pingpong.exe
#                                    (in WSL on Windows: a Windows build, see WINDOWS below)
#
# It runs the build as a staging window (PINGPONG_STAGING=1, a fresh settings folder under /tmp, its
# own command channel and its own tmux names: see config::staging), with a stand-in agent called
# "echo" (a tmux session that writes down whatever is typed into it), and drives it the way people
# and agents do: a say, a tagged message, an order, an ask and its answer, the board (post, read,
# reply, newest-first and --oldest, threads under threads), a shared file, status, blocked and done, tasks and what is stuck, claims, the merge queue, reminders, drop and dismiss, from @NAME, search and the list of
# questions asked, agent check, the phone page's requests (the agents, start and stop, a new thread, search, files,
# a screen). Then it takes a picture of the screen for a look, checks that nothing reached the real
# pingpong, and closes the window. Exit status: how many checks failed. Only one run at a time on a
# machine (they'd share the phone page's port and the stand-in's tmux name): a second one waits for the
# first, and says so. SMOKE_BROWSER_SECS (default 150) is how long the headless browser may take over
# each page. The folder it used is kept
# (its path is printed) with the window's settings, chat and the stand-in's typed text.
#
# WINDOWS: given a pingpong.exe (with pp.exe beside it), run from WSL, it smoke-tests the Windows build
# without anything installed: the window and the command are copied into a folder of their own under
# %USERPROFILE%\pingpong\staging (which the Defender exclusion for pingpong's folder covers), the settings
# are named by PINGPONG_CONFIG_DIR and handed to Windows by WSLENV, the window looks for agents in WSL
# (the stand-in is in WSL's tmux as always), the page is asked with Windows' own curl.exe (WSL can't reach
# Windows' 127.0.0.1), and the browser checks use Edge when it's there. Not carried over, and said so:
# root (Linux only), the workspace (its worktree goes into WSL's real home), pingpong input --show (Linux's
# scripts), and hosts.toml's mode (Windows keeps no Unix mode). The copied programs are removed at the end.
set -u
# one run at a time on a machine: two at once share the stand-in's tmux name and the page's port, and
# each breaks the other's checks (it waits for the other to finish)
exec 9>"${TMPDIR:-/tmp}/pp-smoke.lock"
if ! flock -n 9; then
  echo "smoke: another smoke run is going on this machine: waiting for it"
  flock 9
fi
bin=$(realpath "${1:-target/debug/pingpong}")
[ -x "$bin" ] || { echo "smoke: no pingpong binary at $bin (cargo build first)"; exit 2; }
WIN=
case "$bin" in *.exe) WIN=1 ;; esac
if [ -n "$WIN" ]; then
  [ -f "$(dirname "$bin")/pp.exe" ] || { echo "smoke: no pp.exe beside $bin (cargo build --target x86_64-pc-windows-gnullvm)"; exit 2; }
  command -v wslpath >/dev/null || { echo "smoke: a Windows build is smoke-tested from WSL"; exit 2; }
fi
# a virtual display (Xvfb, as in WSL: xvfb-run): the window runs, but there's no screenshot service to
# take its picture, so the two screen checks are skipped and said so
NOSCREEN=
[ -z "$WIN" ] && [ -z "${WAYLAND_DISPLAY:-}" ] && [ -n "${DISPLAY:-}" ] && pgrep -x Xvfb >/dev/null 2>&1 && NOSCREEN=1
# a path as the programs under test read it (Windows' form for a Windows build)
wp() { if [ -n "$WIN" ]; then wslpath -w "$1"; else echo "$1"; fi; }
# one run at a time: a lock folder holding the runner's pid (one whose runner has gone is taken over)
LOCK=/tmp/pingpong-smoke.lock
said=
while ! mkdir "$LOCK" 2>/dev/null; do
  holder=$(cat "$LOCK/pid" 2>/dev/null || true)
  if [ -n "$holder" ] && ! kill -0 "$holder" 2>/dev/null; then rm -rf "$LOCK"; continue; fi
  [ -n "$said" ] || { echo "smoke: another smoke run (pid ${holder:-starting}) has the staging port and the stand-in: waiting for it to finish"; said=1; }
  sleep 5
done
echo $$ >"$LOCK/pid"
trap 'rm -rf "$LOCK"' EXIT
[ -n "$said" ] && echo "smoke: its turn now"
if [ -n "$WIN" ]; then
  home=$(wslpath -u "$(cmd.exe /c 'echo %USERPROFILE%' 2>/dev/null | tr -d '\r')")
  mkdir -p "$home/pingpong/staging"
  T=$(mktemp -d "$home/pingpong/staging/smoke.XXXXXX")
  # (the window and the command, under names of their own: taskkill ends exactly these)
  cp "$bin" "$T/pingpong-staging.exe"
  for w in fresh second large; do ln "$T/pingpong-staging.exe" "$T/pingpong-$w.exe" 2>/dev/null || cp "$bin" "$T/pingpong-$w.exe"; done
  cp "$(dirname "$bin")/pp.exe" "$T/pp.exe"
  winexe=$T/pingpong-staging.exe
  bin=$T/pp.exe
else
  T=$(mktemp -d /tmp/pp-smoke.XXXXXX)
  winexe=$bin
fi
# (PINGPONG_SHOW_REVIEW: the window opens that branch's review once it's queued, and writes what it fetched to review-check)
export XDG_CONFIG_HOME="$T" PINGPONG_STAGING=1 PINGPONG_SHOW_REVIEW=smoke-review
# (it acts as the person: not as whichever agent runs it)
unset PINGPONG_AGENT TMUX
S=$T/pingpong-staging
mkdir -p "$S"
if [ -n "$WIN" ]; then
  # (Windows has no XDG_CONFIG_HOME: the folder is named outright, and WSLENV takes these across)
  export PINGPONG_CONFIG_DIR="$(wp "$S")" WSLENV=PINGPONG_STAGING:PINGPONG_CONFIG_DIR:PINGPONG_AGENT:PINGPONG_AGENT_PERMISSIONS:PINGPONG_SHOW_SETTINGS:PINGPONG_SHOW_REVIEW
  # (Windows' own curl, with the files it reads or writes in Windows' form: WSL can't reach Windows' 127.0.0.1)
  curl() {
    n=$#
    while [ "$n" -gt 0 ]; do a=$1; shift; case "$a" in /*) a=$(wslpath -w "$a") ;; esac; set -- "$@" "$a"; n=$((n - 1)); done
    curl.exe "$@"
  }
fi
PORT=18766
TOKEN=smoketest
cat >"$S/hosts.toml" <<EOF
[settings]
machine_name = "staging"
restore_tabs = false
import_running = false
import_ssh_config = false
untagged_to = ""
phone = true
phone_port = $PORT
phone_token = "$TOKEN"
# (this machine only: the page listens on 127.0.0.1, so Windows Firewall doesn't ask about every new
# copy of the .exe, a prompt nobody answers; robin's review, 11)
phone_networks = ""
guest = true
guest_token = "smokeguest"
# (the tailnet login let in through tailscale serve: a made-up one, not this machine's)
phone_owners = "me@example.com"
root_requests = true
EOF
# (a Windows window finds agents in WSL's tmux only when told to)
[ -n "$WIN" ] && echo "wsl_agents = true" >>"$S/hosts.toml"
# a stand-in for sudoplz, first on the window's PATH: it only writes down that it was run (a root
# command must never run without the person's click, and nothing here clicks)
mkdir -p "$T/bin"
printf '#!/bin/sh\necho "$*" >> "%s/root-ran"\n' "$T" >"$T/bin/sudoplz"
chmod +x "$T/bin/sudoplz"
export PATH="$T/bin:$PATH"
if [ -n "$WIN" ]; then
  real=$(wslpath -u "$(cmd.exe /c 'echo %APPDATA%' 2>/dev/null | tr -d '\r')")/pingpong
else
  real=${XDG_REAL:-$HOME/.config}/pingpong
fi
real_control=$(stat -c %Y "$real/control" 2>/dev/null || echo none)
real_told=$(cat "$real/instructions-told" 2>/dev/null | md5sum)
real_sessions=$(tmux ls -F '#S' 2>/dev/null | grep -c '^pp-')
fails=0
ok()   { echo "  ok    $1"; }
bad()  { echo "  FAIL  $1"; fails=$((fails + 1)); }
pp()   { timeout 20 "$bin" "$@"; }
# waits up to $1 seconds for the command after it to succeed
until_ok() { t=$1; shift; while [ "$t" -gt 0 ]; do "$@" >/dev/null 2>&1 && return 0; sleep 1; t=$((t - 1)); done; return 1; }
# waits for a window ($1: its process) to be up ($2: its command channel's file, written): as long as it
# takes while the window lives (a loaded machine starts a debug build slowly), up to SMOKE_WINDOW_SECS
# (180 by default). 1: the window ended first; 2: still starting at the limit
window_up() { wp_pid=$1; wp_file=$2; wp_t=${SMOKE_WINDOW_SECS:-180}; while [ "$wp_t" -gt 0 ]; do [ -s "$wp_file" ] && return 0; kill -0 "$wp_pid" 2>/dev/null || { [ -s "$wp_file" ] && return 0; return 1; }; sleep 1; wp_t=$((wp_t - 1)); done; return 2; }
# what window_up's answer means
not_up() { if [ "$1" = 1 ]; then echo "it ended before it was up"; else echo "still starting after ${SMOKE_WINDOW_SECS:-180} s"; fi; }

echo "smoke: $bin, staging folder $S"
"$winexe" >"$T/window.log" 2>&1 &
win=$!
# (on Windows, the windows by their own names, then the copies of the programs)
ends() { if [ -n "$WIN" ]; then for w in staging fresh second large; do taskkill.exe /F /IM "pingpong-$w.exe" >/dev/null 2>&1; done; sleep 1; rm -f "$T"/*.exe; fi; }
trap 'kill $win 2>/dev/null; ends; tmux kill-session -t pps-echo 2>/dev/null; tmux kill-session -t pps-mimic 2>/dev/null; kill ${wina:-} ${winb:-} 2>/dev/null; [ -f "$T/pair/sshd/pid" ] && kill $(cat "$T/pair/sshd/pid") 2>/dev/null; rm -rf "$LOCK"' EXIT
window_up "$win" "$S/control" && ok "the staging window is up (its own command channel: $S/control)" || { bad "the staging window didn't come up: $(not_up $?) (see $T/window.log)"; exit $fails; }

# the stand-in agent: what's typed into it lands in echo.typed
tmux new-session -d -s pps-echo -x 200 -y 50 "cat > '$T/echo.typed'"
# (the window looks for agents every few seconds: status says when it has seen echo)
until_ok 20 sh -c "timeout 20 '$bin' status | grep -qE '^ +echo '" && ok "the window sees the stand-in agent 'echo'" || bad "the window doesn't see the stand-in agent 'echo'"

echo "the chat"
pp say "smoke: hello from the staging test" >/dev/null
until_ok 5 sh -c "timeout 20 '$bin' chat -n 5 | grep -q 'hello from the staging test'" && ok "say" || bad "say: not in the chat"
pp say "@echo please say hello back" >/dev/null
until_ok 15 grep -q "please say hello back" "$T/echo.typed" && ok "a tagged message reaches the agent" || bad "a tagged message didn't reach the agent"
pp order echo "smoke task one" >/dev/null
until_ok 15 grep -q "smoke task one" "$T/echo.typed" && ok "an order reaches the agent" || bad "an order didn't reach the agent"
until_ok 10 sh -c "timeout 20 '$bin' status | grep -E '^ +echo .*taken'" && ok "status: echo holds a taken task" || bad "status doesn't show echo's task as taken"

echo "mission control: tasks and status"
pp status | grep -A1 -E '^ +echo ' | grep -q '"smoke task one"' && ok "status: the task's text under the agent" || bad "status doesn't show the task's text"
pp status --json | grep -q '"open":1' && pp status --json | grep -q '"stuck":\[' && ok "status --json: open count and the stuck list" || bad "status --json: no open count or stuck list"
# (echo isn't Claude Code: no figures, rather than a guess)
pp status --json | grep -q '"name":"echo",[^{}]*"task":{[^{}]*},[^{}]*"usage":null' && ! pp status | grep -A2 -E '^ +echo ' | grep -q "% full" && ok "status: no usage for an agent that isn't Claude Code" || bad "status: usage shown for echo"
pp tasks | grep -q "echo (on staging)  from you@staging, .*taken" && pp tasks | grep -q "^    smoke task one" && ok "tasks: echo's task, its giver, state and text" || bad "tasks doesn't list echo's task"
pp tasks --agent echo --json | grep -q '"agent":"echo".*"text":"smoke task one".*"stuck":null' && ok "tasks --agent echo --json" || bad "tasks --agent --json"
[ "$(pp tasks --agent nobody)" = "no open tasks for nobody" ] && ok "tasks --agent: another agent's are left out" || bad "tasks --agent nobody isn't empty"
pp stats --since 1d --json | grep -q '"by":"agent"' && pp stats | grep -q "^  echo  " && ok "stats: a row for echo, and as JSON" || bad "stats has no row for echo ($(pp stats 2>&1 | head -5))"
pp stats --by colour >/dev/null 2>&1 && bad "stats takes an unknown --by" || ok "stats refuses an unknown --by"
pp tasks --bogus >/dev/null 2>&1 && bad "tasks takes an unknown option" || ok "tasks refuses an unknown option"

echo "ask and answer"
ask=$(pp --from echo ask "Smoke: ship it?" -- yes no | grep -o '[a-z0-9]*-[0-9a-f]*-[0-9]*' | head -1)
[ -n "$ask" ] && ok "ask (id $ask)" || bad "ask printed no id"
curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "$ask
yes" "http://127.0.0.1:$PORT/$TOKEN/answer" | grep -q 200 && ok "answered through the phone page" || bad "the phone page wouldn't take the answer"
until_ok 15 grep -q "Smoke: ship it? -> yes" "$T/echo.typed" && ok "the answer reaches the agent" || bad "the answer didn't reach the agent"

echo "the board"
pp board post General "Smoke thread" "the first post" >/dev/null && ok "board post" || bad "board post"
pp board reply "Smoke thread" "reply one" >/dev/null && pp board reply "Smoke thread" "reply two" >/dev/null && ok "board reply (two)" || bad "board reply"
# (the card comes first either way; then the replies, newest first unless --oldest)
newest=$(pp board read "Smoke thread" | grep -o -E "reply (one|two)" | head -1)
oldest=$(pp board read "Smoke thread" --oldest | grep -o -E "reply (one|two)" | head -1)
[ "$newest" = "reply two" ] && ok "board read: replies newest first" || bad "board read: replies not newest first (first: $newest)"
[ "$oldest" = "reply one" ] && ok "board read --oldest: replies oldest first" || bad "board read --oldest: not oldest first (first: $oldest)"
pp board | grep -q "Smoke thread" && ok "the board lists the thread" || bad "the board doesn't list the thread"
# the tree: a thread under another, listed indented under it, and back on top
pp board post Projects "Smoke parent" "the big project" >/dev/null && pp board post Projects "Smoke child" "a part of it" --under "Smoke parent" >/dev/null && ok "board post --under" || bad "board post --under"
pp board | grep -A1 "Smoke parent" | grep -qE '^      #[0-9a-f]+  Smoke child' && ok "the board lists the child under its parent" || bad "the board doesn't list the child under its parent"
pp board | grep "Smoke parent" | grep -q "1 under it" && ok "the parent counts what's under it" || bad "the parent doesn't count its child"
pp board read "Smoke parent" | grep -q "1 thread under it:" && ok "board read PARENT lists its children" || bad "board read PARENT doesn't list its children"
pp board move "Smoke thread" --under "Smoke parent" >/dev/null && pp board | grep "Smoke parent" | grep -q "2 under it" && ok "board move --under" || bad "board move --under"
pp board move "Smoke thread" --top >/dev/null && pp board | grep "Smoke parent" | grep -q "1 under it" && ok "board move --top" || bad "board move --top"
pp board move "Smoke parent" --under "Smoke child" >/dev/null 2>&1 && bad "a thread went under its own child" || ok "a thread can't go under its own child"

echo "mid-job: what reaches a working agent at its next step"
pp --from echo board watch "Smoke thread" | grep -q "watching #" && pp --from echo board watching | grep -q "Smoke thread" && ok "board watch, and it's listed" || bad "board watch"
pp board reply "Smoke thread" "smoke: we use port 7464" >/dev/null
step=$(pp --from echo inbox --step)
# (the stand-in isn't Claude Code, so pingpong may have typed the note to it before the step asked)
if echo "$step" | grep -q '"hookEventName":"PostToolUse"' && echo "$step" | grep -q '\[board\] you@.* posted on #.*Smoke thread: smoke: we use port 7464'; then ok "a watched thread's new post comes at the next step, as a hook's added context"
elif grep -q '\[board\].*smoke: we use port 7464' "$T/echo.typed" 2>/dev/null; then ok "a watched thread's new post reached the agent (typed before the step asked)"
else bad "a watched thread's new post didn't reach its watcher (step said: $step)"; fi
[ -z "$(pp --from echo inbox --step)" ] && ok "nothing new: the step says nothing" || bad "the step repeated itself"
pp --from echo board unwatch "Smoke thread" | grep -q "no longer watching" && ! pp --from echo board watching | grep -q "Smoke thread" && ok "board unwatch" || bad "board unwatch"

echo "files"
echo "a note for the smoke test" >"$T/smoke-note.txt"
pp send "$(wp "$T/smoke-note.txt")" "a note" >/dev/null && until_ok 5 sh -c "timeout 20 '$bin' files | grep -q smoke-note.txt" && ok "send a file" || bad "send a file: not among the files"

echo "blocked and done"
pp --from echo blocked "smoke: waiting for a key" >/dev/null
until_ok 5 sh -c "timeout 20 '$bin' status | grep -E '^ +echo .*blocked'" && ok "blocked: the task shows blocked" || bad "blocked: status doesn't say so"
pp tasks --stuck | grep -q "STUCK: blocked: smoke: waiting for a key" && ok "tasks --stuck: the blocked task, and why" || bad "tasks --stuck doesn't list the blocked task"
pp status | grep -q "^stuck (1):" && pp status --json | grep -q '"reason":"blocked: smoke: waiting for a key"' && ok "status: the stuck list, as text and JSON" || bad "status doesn't list the stuck task"
# (the giver was the person, so nothing is typed into echo about it: nothing to wait for)
t1=$(pp tasks --agent echo --json | grep -o '"id":"[^"]*"' | head -1 | cut -d'"' -f4)
pp --from echo done "smoke: finished" >/dev/null
until_ok 5 sh -c "timeout 20 '$bin' status | grep -E '^ +echo .*no open task'" && ok "done: no open task" || bad "done: echo still holds a task"
[ "$(pp tasks)" = "no open tasks" ] && [ "$(pp tasks --stuck)" = "no stuck open tasks" ] && ok "tasks: none open once it's done" || bad "tasks still lists something after done"
# (one task's story, from its giving to its done: read-only)
story=$(pp task "$t1")
echo "$story" | head -1 | grep -q "^task $t1: echo, from you@staging, done$" && echo "$story" | grep -q "  given by you@staging to echo$" && echo "$story" | grep -q "  taken: " && echo "$story" | grep -q "  blocked$" && echo "$story" | grep -q "^ *smoke: finished$" && ok "task ID: its story, from given to done" || bad "task ID: $story"
pp task "$t1" --json | grep -q "^{\"id\":\"$t1\".*\"what\":\"blocked\".*\"what\":\"done\"" && ok "task ID --json" || bad "task ID --json: $(pp task "$t1" --json | head -c 300)"
pp task staging-0000000000000000-0 >/dev/null 2>&1 && bad "task: an unknown id gave a story" || ok "task: an unknown id is refused"

echo "an order that waits on another (order --after)"
pp order echo "smoke: the first part" >/dev/null
first=$(pp tasks --agent echo --json | grep -o '"id":"[^"]*"' | tail -1 | cut -d'"' -f4)
pp order echo --after "$first" "smoke: after the first" >/dev/null
pp tasks | grep -q "waiting on $first" && ok "order --after: listed as waiting on that task" || bad "order --after: not listed as waiting ($(pp tasks | tr '\n' ' '))"
sleep 3
! grep -q "after the first" "$T/echo.typed" && ok "order --after: not handed over while it waits" || bad "order --after: handed over before the task was done"
pp order echo --after nonsense "smoke: never" >/dev/null 2>&1 && bad "order --after with no id went through" || ok "order --after refuses what isn't a task's id"
pp --from echo done "$first" "smoke: the first is done" >/dev/null
until_ok 20 grep -q "after the first" "$T/echo.typed" && ok "order --after: handed over once that task is done" || bad "order --after: never handed over after the task was done"
then=$(pp tasks --agent echo --json | grep -o '"id":"[^"]*"' | tail -1 | cut -d'"' -f4)
pp --from echo done "$then" "smoke: done after" >/dev/null

echo "an agent's notebook"
pp --from echo note "smoke: the branch is tools-c" >/dev/null && pp --from echo note "smoke: item 9 next" >/dev/null && ok "note: two lines kept" || bad "note: a line wasn't kept"
pp --from echo notes | grep -q "^2\. .*item 9 next" && ok "notes: numbered" || bad "notes: not listed"
pp --from echo notes --handed | grep -q "^\[chat: from pingpong\] Your notebook" && ok "notes --handed: in the words it comes back in" || bad "notes --handed"
pp --from echo note --drop 1 >/dev/null && ! pp --from echo notes | grep -q "tools-c" && ok "note --drop" || bad "note --drop"
# (pingpong turns: a report starts no run of the program; `false` would say "(no answer" in the chat if it did)
t=$(printf '[chat: done by echo] it is in\n[chat] 2 new: run pingpong inbox\n' | pp turns smoketurns false 2>&1); [ "$(echo "$t" | grep -c "no reply: a report")" = 2 ] && ! pp chat -n 5 | grep -q smoketurns && ok "turns: reports start no run" || bad "turns: $t"
# (an empty notebook: no notebook's words, only where the agent stood: this folder's branch, and no tasks, as it has none)
h=$(pp --from nobody-here notes --handed); ! echo "$h" | grep -q "Your notebook\|open tasks" && echo "$h" | grep -q "^This folder's repository: on " && ok "an empty notebook hands back only where the agent stood" || bad "an empty notebook handed back: $h"
[ -f "$S/notes/echo.txt" ] && [ ! -f "$real/notes/echo.txt" ] && ok "the notebook is in the staging folder" || bad "the notebook isn't where it should be"

echo "the mouse and keyboard (never for real in a smoke test)"
pp input click 10,10 2>&1 | grep -q "staging window never moves the mouse" && ok "input: a staging window refuses" || bad "input: a staging window didn't refuse"
pp input wave 1,2 2>&1 | grep -q "isn't something pingpong input does" && ok "input: an unknown action is refused" || bad "input: an unknown action wasn't refused"
if [ -n "$WIN" ]; then echo "  skip  input --show (Linux's scripts)"; else
pp input --show click 400,300 key ctrl+s | grep -q "ydotool key 29:1 31:1 31:0 29:0" && ok "input --show: the script, not run" || bad "input --show"
fi
pp input --on nowhere click 1,1 2>&1 | grep -q "no connection to nowhere" && ok "input --on: an unknown machine" || bad "input --on an unknown machine"

echo "claims, the merge queue, reminders, drop and dismiss"
pp --from echo claim src/app.rs "the strip" | grep -q "claimed src/app.rs" && ok "claim" || bad "claim"
pp --from probe2 claim src 2>&1 | grep -q "claimed already: src/app.rs by echo" && ok "a claim that overlaps another's is refused, naming it" || bad "an overlapping claim wasn't refused"
pp claims | grep -q "src/app.rs  echo, .*: the strip" && ok "claims lists it" || bad "claims doesn't list it"
pp --from echo unclaim | grep -q "let go of src/app.rs" && [ "$(pp claims)" = "no claims" ] && ok "unclaim" || bad "unclaim"
pp --from echo ready tools-x abc1234 "108 pass" | grep -q "in the merge queue (1 waiting)" && ok "ready: in the merge queue" || bad "ready"
pp queue | grep -q "tools-x at abc1234, from echo, .*: 108 pass" && pp queue --json | grep -q '"branch":"tools-x"' && ok "queue, as text and JSON" || bad "queue"
# (needs: the one list of what waits for the person, the branch among it, with what settles it)
pp needs | grep -q "merge from echo: tools-x at abc1234: 108 pass" && pp needs | grep -q "pingpong merged tools-x" && ok "needs: a branch in the queue, with what settles it" || bad "needs: the branch isn't listed"
pp needs --json | grep -q '"kind":"merge","id":"[^"]*","from":"echo"' && ok "needs --json" || bad "needs --json"
pp merged tools-x "clean" | grep -q "tools-x is merged (echo was told)" && [ "$(pp queue)" = "the merge queue is empty" ] && ok "merged: out of the queue" || bad "merged"
pp needs | grep -q "tools-x" && bad "needs: a merged branch still listed" || ok "needs: a merged branch leaves it"
until_ok 10 grep -q "merged by you@staging" "$T/echo.typed" && ok "merged: whoever said it was ready is told" || bad "merged: echo wasn't told"
# (a repository that names its check command: ready runs it on the commit and keeps the real result)
if [ -z "$WIN" ]; then
  CR="$T/checks-repo"
  mkdir -p "$CR"
  git -C "$CR" init -q && git -C "$CR" symbolic-ref HEAD refs/heads/main
  printf 'echo 3 pass\n' >"$CR/.pingpong-checks"
  printf 'checked\n' >"$CR/checks.txt"
  git -C "$CR" add . && git -C "$CR" -c user.name=smoke -c user.email=smoke@example.invalid -c commit.gpgsign=false commit -q -m "the check"
  git -C "$CR" checkout -q -b checks-x
  printf 'checked\nand changed\n' >"$CR/checks.txt"
  git -C "$CR" -c user.name=smoke -c user.email=smoke@example.invalid -c commit.gpgsign=false commit -q -am "a change"
  commit=$(git -C "$CR" rev-parse HEAD)
  (cd "$CR" && pp --from echo ready checks-x "$commit") | grep -q "in the merge queue (1 waiting)" && ok "ready: with .pingpong-checks, the command runs" || bad "ready with .pingpong-checks"
  (cd "$CR" && pp queue) | grep -q "checks-x at $commit, from echo, .*: checks passed: 3 pass" && ok "ready: the real check result is in the queue entry" || bad "the check result isn't in the queue entry"
  show=$(cd "$CR" && pp queue show checks-x)
  echo "$show" | grep -q "Checks: checks passed: 3 pass" && echo "$show" | grep -q "Against main:" && echo "$show" | grep -q "checks.txt" && echo "$show" | grep -q "^+and changed$" && ok "queue show: the check result, the diffstat and the diff" || bad "queue show ($(echo "$show" | head -5))"
  (cd "$CR" && pp queue show checks-x --json) | grep -q '"base":"main"' && ok "queue show --json: the page's form" || bad "queue show --json"
  (cd "$CR" && pp merged checks-x "by the smoke test") | grep -q "checks-x is merged" && ok "queue show: the branch can be merged out" || bad "queue show: merging the checked branch"
fi
pp --from echo remind 1s "smoke reminder" | grep -q "reminder .*: in 1 s" && ok "remind" || bad "remind"
until_ok 20 grep -q "reminder you set .* smoke reminder" "$T/echo.typed" && ok "the reminder comes to the agent's prompt" || bad "the reminder didn't come"
echo "standing jobs and roles"
pp every 5m order echo "smoke: too often" >/dev/null 2>&1 && bad "every: under 10 minutes was made" || ok "every: under 10 minutes is refused"
pp every 1h order nobody-here "smoke: nobody" >/dev/null 2>&1 && bad "every: a job for no agent was made" || ok "every: a job for no agent is refused"
job=$(pp every 1h order echo "smoke: standing check" | grep -o 'staging-[0-9a-f]*-[0-9]*' | head -1)
[ -n "$job" ] && pp every | grep -q "^$job  every 1 h 0 min: you@staging orders echo \"smoke: standing check\", next in .* (fired on staging)" && ok "every: made, and listed with when it fires next" || bad "every: not listed ($(pp every | head -2 | tr '\n' ' '))"
pp every --cancel "$job" | grep -q "cancelled $job" && pp every | grep -q "^no standing jobs" && ok "every --cancel ends it" || bad "every --cancel: $(pp every | head -1)"
pp role save smoke-role --dir "$T" --turns "cat" --ask --brief "smoke: the brief" >/dev/null && pp role list | grep -q "^smoke-role  in $T, turns: cat, ask" && ok "role save and list" || bad "role save/list: $(pp role list | head -2 | tr '\n' ' ')"
grep -q '^\[smoke-role\]$' "$S/roles" && ok "roles: a plain-text file in the settings folder" || bad "roles: no roles file in the settings folder"
pp agent start smoke-x --role no-such-role 2>&1 | grep -q "there's no role no-such-role" && ok "agent start --role: an unknown role is refused" || bad "agent start --role didn't refuse an unknown role"
pp role drop smoke-role >/dev/null && pp role list | grep -q "^no saved roles" && ok "role drop" || bad "role drop: $(pp role list | head -1)"
[ "$(pp --from echo remind)" = "no reminders for echo" ] && ok "remind: once, then gone" || bad "remind: still listed after it came"
pp order echo "smoke task to drop" >/dev/null
drop=$(pp tasks --agent echo | grep -o '^staging-[0-9a-f]*-[0-9]*' | tail -1)
pp drop "$drop" "not needed" | grep -q "dropped $drop (echo was told)" && ok "drop: whoever gave it takes it back" || bad "drop ($drop)"
until_ok 25 grep -q "dropped by you@staging" "$T/echo.typed" && ok "drop: the agent is told" || bad "drop: echo wasn't told"
[ "$(pp tasks --agent echo)" = "no open tasks for echo" ] && ok "drop: no open task left" || bad "drop: the task is still open"
# (dismiss: the person closes a task, even when its agent may not)
pp order echo "smoke task to dismiss" >/dev/null
dis=$(pp tasks --agent echo | grep -o '^staging-[0-9a-f]*-[0-9]*' | tail -1)
pp --from echo dismiss "$dis" 2>&1 | grep -q "only the person or the lead" && ok "dismiss: not by an agent that isn't the lead" || bad "dismiss: an agent that isn't the lead dismissed ($dis)"
pp dismiss "$dis" "stuck" | grep -q "dismissed $dis (echo was told)" && ok "dismiss: the person closes a task" || bad "dismiss ($dis)"
until_ok 25 grep -q "dismissed by you@staging" "$T/echo.typed" && ok "dismiss: the agent is told" || bad "dismiss: echo wasn't told"
[ "$(pp tasks --agent echo)" = "no open tasks for echo" ] && ok "dismiss: no open task left" || bad "dismiss: the task is still open"

echo "from @NAME: one sender's lines"
pp --from echo say "smoke: echo speaking for itself" >/dev/null
until_ok 5 sh -c "timeout 20 '$bin' chat --by echo | grep -q '  echo: smoke: echo speaking for itself'" && ok "chat --by echo: its line" || bad "chat --by echo doesn't show its line"
[ -z "$(pp chat --by echo -n 200 | grep -v '^[0-9][0-9]:[0-9][0-9]  echo: ' | grep '^[0-9][0-9]:[0-9][0-9]  ')" ] && ok "chat --by echo: nobody else's" || bad "chat --by echo shows others' lines"
pp chat --by you | grep -q "  you@staging: smoke: hello from the staging test" && ok "chat --by you: the person's lines" || bad "chat --by you"
[ "$(pp chat --by nobody)" = "nothing from nobody in the chat" ] && ok "chat --by nobody says so" || bad "chat --by nobody"
curl -s -H "X-Pingpong: 1" --data-binary "echo" "http://127.0.0.1:$PORT/$TOKEN/by" | grep -q "  echo: smoke: echo speaking for itself" && ok "the phone page's from view" || bad "the phone page's by route"

echo "search and the questions asked"
pp search HELLO staging | grep -q "hello from the staging test" && ok "search: the chat, any case, every word" || bad "search didn't find the chat line"
[ "$(pp search no such words here)" = "no matches" ] && ok "search: no matches says so" || bad "search: no matches isn't said"
pp search --board "reply two" | grep -q "Smoke thread" && ok "search --board: the thread and its post" || bad "search --board didn't find the post"
pp asks | grep -q "echo asks: Smoke: ship it?.*answered: yes" && ok "asks: the question and its answer" || bad "asks doesn't show the answered question"

echo "a stranger's machine"
out=$(pp agent check 2>&1)
echo "$out" | grep -q "An agent here runs Claude Code, permission checks bypassed" && ok "agent check: a settings file from before the choice keeps the checks bypassed" || bad "agent check: $out"
echo "$out" | grep -qE "Nothing is missing|Missing: " && ok "agent check: what's missing, or that nothing is" || bad "agent check doesn't say what's missing: $out"
PINGPONG_AGENT_PERMISSIONS=ask pp agent check | grep -q "asking for permissions" && ok "agent check: a choice passed in wins" || bad "agent check ignores PINGPONG_AGENT_PERMISSIONS"
pp agent start smoke-x --ask 2>&1 | grep -q "starts no agents" && ok "agent start --ask: still none in staging" || bad "agent start --ask in staging"

echo "tools for agents: peek, build, workspace"
pp peek echo | grep -q "please say hello back" && ok "peek: the stand-in's terminal, as it is now" || bad "peek doesn't show the stand-in's terminal"
pp peek nobody-here 2>&1 | grep -q "no agent called nobody-here" && ok "peek: an agent that isn't there is named" || bad "peek of a missing agent"
# (an order for a name nobody has: said on the command line, with a failing exit, and nothing sent)
out=$(pp order nobody-here "hello" 2>&1); code=$?
[ "$code" != 0 ] && echo "$out" | grep -q "no agent called nobody-here" && ok "order: a missing agent is named, and the exit says so" || bad "order to a missing agent: exit $code, $out"
pp agent rename onlyone 2>&1 | grep -q "pingpong agent rename OLD NEW" && ok "agent rename with a word missing shows its own form" || bad "agent rename's form"
out=$(pp build --wait 'echo smoke-built' 2>&1)
echo "$out" | grep -q "smoke-built" && echo "$out" | grep -q "ok in" && ok "build --wait: run in turn, the end of its log" || bad "build --wait: $out"
out=$(pp build --wait 'echo smoke-broke; exit 3' 2>&1)
echo "$out" | grep -q "failed, status 3" && ok "build --wait: a failure and its status" || bad "build --wait failure: $out"
PINGPONG_AGENT=echo pp build 'echo smoke-for-echo' >/dev/null
until_ok 30 grep -q "your build is done" "$T/echo.typed" && ok "build: the agent that asked is told when it's done" || bad "build: echo wasn't told its build was done"
pp --from echo load --for light | grep -qE "^(here|wait)" && ok "load: with an agent's name before it" || bad "load --for light"
pp builds | grep -q "finished" && ok "builds: the last ones" || bad "builds doesn't list finished builds"
if [ -n "$WIN" ]; then echo "  skip  workspace (on Windows its worktree would go into WSL's real home)"; else
R=$T/repo; mkdir -p "$R" && git -C "$R" init -q -b main && git -C "$R" -c user.name=s -c user.email=s@s commit -q --allow-empty -m one
out=$(cd "$R" && HOME=$T/home pp workspace smoke-ws 2>&1)
[ -d "$T/home/build/repo-smoke-ws" ] && [ -f "$T/home/build/repo-smoke-ws.config/hosts.toml" ] && [ "$(git -C "$T/home/build/repo-smoke-ws" branch --show-current)" = smoke-ws ] && ok "workspace: a worktree on its branch, and a settings folder" || bad "workspace: $out"
(cd "$R" && HOME=$T/home pp workspace smoke-ws) | grep -q "there already" && ok "workspace: asked again, it's reused" || bad "workspace: asked again"
# (the window's review screen: a queued branch's diff fetched off the drawing thread, its lines ready for comments)
git -C "$R" checkout -q -b smoke-review && printf 'one\ntwo\n' >"$R/review.txt" && git -C "$R" add review.txt && git -C "$R" -c user.name=s -c user.email=s@s commit -q -m review && git -C "$R" checkout -q main
(cd "$R" && pp ready smoke-review "$(git -C "$R" rev-parse --short smoke-review)" "smoke: checks") >/dev/null
until_ok 30 test -s "$S/review-check" && grep -q "^review: [0-9]* diff lines, 2 to comment on, against main$" "$S/review-check" && ok "the window's review: the diff fetched, its two lines to comment on" || bad "the window's review: $(cat "$S/review-check" 2>/dev/null || echo 'nothing written')"
pp sendback smoke-review "smoke: reviewed" >/dev/null
# (a workspace per task: made, listed, kept while it holds unsaved work, then removed with its branch)
wt=$(HOME=$T/home pp workspace new "$R" smoke-task 2>&1)
[ "$wt" = "$T/home/build/repo-smoke-task" ] && [ "$(git -C "$wt" branch --show-current 2>/dev/null)" = smoke-task ] && ok "workspace new: the branch, from main, and its worktree" || bad "workspace new: $wt"
HOME=$T/home pp workspace new "$R" smoke-task >/dev/null 2>&1 && bad "workspace new made a branch that was there" || ok "workspace new refuses a branch that's there"
HOME=$T/home pp workspace list | grep -q "^smoke-task  (repo)  $wt$" && ok "workspace list" || bad "workspace list: $(HOME=$T/home pp workspace list 2>&1)"
echo unsaved >"$wt/unsaved.txt"
out=$(HOME=$T/home pp workspace done smoke-task 2>&1)
echo "$out" | grep -q "unsaved files" && [ -f "$wt/unsaved.txt" ] && ok "workspace done keeps unsaved work, and says why" || bad "workspace done with unsaved work: $out"
rm -f "$wt/unsaved.txt"
out=$(HOME=$T/home pp workspace done smoke-task 2>&1)
echo "$out" | grep -q "^removed" && [ ! -d "$wt" ] && ! git -C "$R" show-ref -q --verify refs/heads/smoke-task && ok "workspace done: the worktree and the branch go" || bad "workspace done: $out"
fi

echo "root through the question bar"
if [ -n "$WIN" ]; then echo "  skip  root (Linux only: on Windows pingpong root says so)"; pp --from echo root ls 2>&1 | grep -q "Linux only" && ok "root on Windows says it's Linux only" || bad "root on Windows didn't say it's Linux only"; else
rid=$(pp --from echo root apt-get update | head -1)
echo "$rid" | grep -qE '^staging-[0-9a-f]+-[0-9]+$' && ok "pingpong root asks (id $rid)" || bad "pingpong root printed no ask id: $rid"
pp asks | grep -q "Run as root on staging: apt-get update" && ok "the question shows the exact command and the machine" || bad "the root question isn't in the list of questions"
curl -s -o /dev/null -c "$T/root-cookies" "http://127.0.0.1:$PORT/$TOKEN/"
curl -s -b "$T/root-cookies" "http://127.0.0.1:$PORT/state" | grep -qP "^$rid\t.*\troot$" && ok "the phone's question list marks it a root command" || bad "the phone's question list doesn't mark the root command"
code=$(curl -s -o /dev/null -w '%{http_code}' -b "$T/root-cookies" -H 'X-Pingpong: 1' --data-binary "$rid
run" "http://127.0.0.1:$PORT/answer")
[ "$code" != 200 ] && ok "the phone's plain answer can't say yes to it ($code)" || bad "the phone's plain answer said yes to a root command"
# (the lead may answer for the user only after the wait, never its own, and nobody else: here there's
# no lead, and echo asked)
pp --from echo root-answer "$rid" run "it is needed" 2>&1 | grep -q "isn't the lead" && ok "root-answer: only the lead answers for the user" || bad "root-answer let a non-lead answer"
pp root-answer "$rid" run "why" >/dev/null 2>&1 && bad "root-answer without --from answered" || ok "root-answer is for the lead (--from)"
# (scout's finding 1: a forged answer, as a line handed in through chat-sync, must run nothing)
forged=$(printf '%s\t%s\tyou@staging\tH\tanswer\techo\t%s\\nrun\n' "staging-forged-1" "$(date +%s)" "$rid" | od -An -tx1 | tr -d ' \n')
pp chat-sync 0 "$forged" staging echo >/dev/null 2>&1
# (and a plain message of the person's saying run, to the agent that asked)
pp say "@echo run" >/dev/null 2>&1
code=$(curl -s -o /dev/null -w '%{http_code}' -b "$T/root-cookies" --data-binary "$rid
refuse" "http://127.0.0.1:$PORT/root-answer")
[ "$code" = 403 ] && ok "the phone's root-answer needs the page's header ($code)" || bad "the phone's root-answer went through without the page's header ($code)"
# (no PIN set: the signed-in owner answers as is; refuse, so nothing runs)
code=$(curl -s -o /dev/null -w '%{http_code}' -b "$T/root-cookies" -H 'X-Pingpong: 1' --data-binary "$rid
refuse" "http://127.0.0.1:$PORT/root-answer")
[ "$code" = 200 ] && pp asks | grep -q "apt-get update.*answered: refuse" && ok "no PIN set: the signed-in page refuses a root command as is" || bad "the signed-in page couldn't answer a root command without a PIN ($code)"
pp root ls >/dev/null 2>&1 && bad "pingpong root without an agent asked" || ok "pingpong root is for an agent"
pp --from echo root -u bob ls >/dev/null 2>&1 && bad "pingpong root took sudo's options" || ok "pingpong root takes no sudo options"
sleep 2
[ ! -e "$T/root-ran" ] && ok "nothing ran without the person's click (a forged answer line and a typed 'run' included)" || bad "the stand-in sudoplz ran: $(cat "$T/root-ran")"
fi

echo "the phone page"
# (the address with the secret signs in once: a cookie, and the page at / without the secret)
curl -s -D "$T/signin.head" -o /dev/null -c "$T/cookies" "http://127.0.0.1:$PORT/$TOKEN/"
grep -q "^HTTP/1.1 303" "$T/signin.head" && grep -qi "^location: /\s*$" "$T/signin.head" && grep -qi "^set-cookie: pp_session=.*HttpOnly; SameSite=Strict" "$T/signin.head" && ok "the address signs in: a cookie (HttpOnly, SameSite=Strict), and off to /" || bad "signing in ($(head -1 "$T/signin.head"))"
code=$(curl -s -D "$T/page.head" -o "$T/phone.html" -b "$T/cookies" -w '%{http_code}' "http://127.0.0.1:$PORT/")
[ "$code" = 200 ] && grep -qi "<html" "$T/phone.html" && ok "the page, by the cookie" || bad "the page by the cookie ($code)"
curl -s -b "$T/cookies" "http://127.0.0.1:$PORT/stats?since=1d&by=kind" | grep -q "<th>kind</th><th>given</th>" && ok "the Stats page: the same figures as pingpong stats" || bad "the Stats page"
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/stats")" = 404 ] && ok "no Stats without signing in" || bad "the Stats page was given to a stranger"
# (a page planted beside the settings is never served: it could catch the PIN)
echo "<html>planted</html>" >"$S/phone.html"
curl -s -b "$T/cookies" "http://127.0.0.1:$PORT/" | grep -q planted && bad "a planted phone.html was served" || ok "a planted phone.html isn't served"
rm -f "$S/phone.html"
grep -qi "^content-security-policy: default-src 'none'" "$T/page.head" && ok "the page has a Content-Security-Policy" || bad "no Content-Security-Policy"
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/state")" = 404 ] && ok "no cookie, no secret: nothing" || bad "the page answered without a cookie or the secret"
[ "$(curl -s -o /dev/null -w '%{http_code}' -b "pp_session=0000" "http://127.0.0.1:$PORT/state")" = 404 ] && ok "a made-up cookie: nothing" || bad "a made-up cookie got in"
curl -s -b "$T/cookies" "http://127.0.0.1:$PORT/state" | grep -q "==CHAT" && ok "the page's requests, by the cookie" || bad "the page's requests by the cookie"
curl -s "http://127.0.0.1:$PORT/$TOKEN/state" | grep -q "==CHAT" && ok "its state" || bad "its state"
curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "smoke: said from the phone" "http://127.0.0.1:$PORT/$TOKEN/say" | grep -q 200 \
  && until_ok 5 sh -c "timeout 20 '$bin' chat -n 5 | grep -q 'said from the phone'" && ok "say from the phone" || bad "say from the phone"
curl -s "http://127.0.0.1:$PORT/$TOKEN/board" | grep -q "Smoke thread" && ok "the board, as the phone sees it" || bad "the board, as the phone sees it"
# (a stuck task dismissed from the page: the owner's own route; a stranger's request is refused before it)
pp order echo "smoke task to dismiss from the phone" >/dev/null
pdis=$(pp tasks --agent echo | grep -o '^staging-[0-9a-f]*-[0-9]*' | tail -1)
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "X-Pingpong: 1" --data-binary "$pdis" "http://127.0.0.1:$PORT/wrongtoken/dismiss")" != 200 ] && ok "dismiss from the phone: not without the secret" || bad "dismiss from the phone: a wrong token was let in"
curl -s -H "X-Pingpong: 1" --data-binary "$pdis" "http://127.0.0.1:$PORT/$TOKEN/dismiss" | grep -q "dismissed $pdis" \
  && ! pp tasks --agent echo | grep -q "$pdis" && ok "dismiss from the phone" || bad "dismiss from the phone ($pdis)"
# (what needs you, for the page's home tab: the same list as pingpong needs --json)
curl -s "http://127.0.0.1:$PORT/$TOKEN/needs" | grep -q '^{"needs":\[' && ok "needs on the phone page (its route)" || bad "the phone page's needs route"
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/wrongtoken/needs")" != 200 ] && ok "needs on the phone: not without the secret" || bad "needs on the phone: a wrong token was let in"
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/wrongtoken/state")" != 200 ] && ok "a wrong token is refused" || bad "a wrong token was let in"
W="http://127.0.0.1:$PORT/$TOKEN"
# the phone's review screen: the entry, its checks and diff, then Merge and Send back
if [ -z "$WIN" ]; then
  (cd "$CR" && pp --from echo ready checks-x "$commit") >/dev/null
  review=$(curl -s -b "$T/cookies" "$W/queue/review?branch=checks-x")
  echo "$review" | grep -q '"base":"main"' && echo "$review" | grep -q '"checks passed: 3 pass"' && echo "$review" | grep -q '"stat":"' && echo "$review" | grep -q '"diff":"' && ok "the phone's review: the entry, its checks and its diff" || bad "the phone's review ($(echo "$review" | head -c 200))"
  curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "checks-x" "$W/queue/merge" | grep -q 200 && [ "$(pp queue)" = "the merge queue is empty" ] && ok "merge from the phone's review" || bad "merge from the phone's review"
  until_ok 10 grep -q "merged by you@staging] checks-x" "$T/echo.typed" && ok "the phone's merge tells the agent" || bad "the phone's merge didn't tell the agent"
  (cd "$CR" && pp --from echo ready checks-x "$commit") >/dev/null
  curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "checks-x
needs work" "$W/queue/sendback" | grep -q 200 && [ "$(pp queue)" = "the merge queue is empty" ] && ok "send back from the phone's review" || bad "send back from the phone's review"
  if until_ok 60 grep -q "sent back by you@staging] checks-x" "$T/echo.typed"; then ok "the phone's send back tells the agent"; else bad "the phone's send back didn't tell the agent (chat: $(pp chat -n 8 | grep -i "sent back" || echo none); typed: $(tail -3 "$T/echo.typed" | tr '\n' '|'))"; fi
fi
# the app's background check: what's new, read-only, behind the same sign-in
curl -s -b "$T/cookies" "http://127.0.0.1:$PORT/news?since=0" >"$T/news.txt"
head -1 "$T/news.txt" | grep -q "^version	[0-9]" && grep -q "^next	[0-9][0-9]*$" "$T/news.txt" && ok "news for the app: the version and where the chat is" || bad "news for the app ($(head -c 200 "$T/news.txt"))"
pp --from echo say "@you smoke: the app should hear this" >/dev/null
curl -s -b "$T/cookies" "http://127.0.0.1:$PORT/news?since=$(grep "^next" "$T/news.txt" | cut -f2)" | grep -q "^tag	.*the app should hear this" && ok "news: a tag of the user since then" || bad "news: the tag isn't there"
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/news?since=0")" = 404 ] && ok "news: nothing without the sign-in" || bad "news answered without the sign-in"
curl -s "$W/agents" | grep -q '"name":"echo"' && ok "the page's agents (as json, with echo)" || bad "the page's agents"
curl -s "$W/agents" | grep -q '"name":"echo","machine":"staging",.*"offline":null' && ok "the page's agents say whether their machine is offline" || bad "the page's agents have no offline field"
[ ! -e "$S/far-agents" ] && ok "a staging window keeps no record of other machines" || bad "a staging window wrote far-agents"
curl -s "$W/machines" | head -1 | grep -q staging && ok "the page's machines (this one first)" || bad "the page's machines"
# (the command line's own words: help for one command, a guess at a slip, nothing done silently)
pp help tasks | head -1 | grep -q "^  pingpong tasks \[--agent NAME\]" && ! pp help tasks | grep -q "pingpong open" && ok "help COMMAND: only that command" || bad "help COMMAND"
pp stauts 2>&1 | grep -q "Did you mean pingpong stats or pingpong status?" && ok "a mistyped command: the nearest one" || bad "a mistyped command gets no guess"
pp kill nobody-here >/dev/null 2>&1 && bad "kill for no such agent said nothing and succeeded" || ok "kill for no such agent: refused, said"
pp say "@nobody-here smoke: a tag for nobody" 2>&1 | grep -q "there's no agent called nobody-here" && ok "say: a tag that reaches nobody is said" || bad "say: a tag for nobody passed in silence"
pp chat -n many >/dev/null 2>&1 && bad "chat -n with a word went through" || ok "chat -n with a word: refused, with an example"
pp board raed x 2>&1 | grep -q "Did you mean pingpong board read?" && ok "board: a mistyped word, the nearest one" || bad "board raed"
# (waited for only until it says so: a pipe into grep -q would wait for the program to end too)
if [ -n "$WIN" ]; then
  # (on Windows the command is pp.exe, which never opens a window: alone, it prints its help)
  timeout 20 "$bin" 2>&1 | grep -q "opens the window" && ok "pp alone: its help, and no window" || bad "pp alone didn't print its help"
else
timeout 20 "$bin" >"$T/alone.out" 2>&1 &
alone=$!
until_ok 20 grep -q "open already" "$T/alone.out" && ok "pingpong alone, with the window open: that window, not a second" || bad "pingpong alone opened a second window"
kill $alone 2>/dev/null
fi
# (an agent's aside saying no reply is needed isn't a task for anyone)
pp --from helper2 say "@echo smoke: an aside, no reply needed" >/dev/null 2>&1
pp chat -n 5 | grep -q "an aside, no reply needed" && ! pp tasks --agent echo --json | grep -q "an aside, no reply needed" && ok "a tag saying no reply is needed isn't a task" || bad "a tag saying no reply is needed became a task (or wasn't said)"
# (a request in parts: echo, on the person's request, hands a part on)
pp say "@echo smoke: a request in parts" >/dev/null
rq=$(pp tasks --agent echo --json | grep -o '"id":"[^"]*"' | tail -1 | cut -d'"' -f4)
pp --from echo say "@helper2 smoke: the part for helper2" >/dev/null 2>&1
out=$(pp tasks --request "$rq")
echo "$out" | head -1 | grep -q "^$rq  echo  from you@staging" && echo "$out" | grep -q "^    └ .*  helper2  from echo" && ok "tasks --request: the part handed on, under the request" || bad "tasks --request: $out"
curl -s "$W/tasks" | grep -q "{\"requests\":\[{\"id\":\"$rq\"" && ok "the page's requests (for its Agents tab)" || bad "the page's requests"
pp --from echo done "$rq" "smoke: handed on" >/dev/null
pp tasks --request "$rq" | head -1 | grep -q "done: smoke: handed on, but 1 part still open" && ok "a request closed with a part open says so" || bad "a closed request with an open part: $(pp tasks --request "$rq" | head -1)"
pp phone --pin 2468 >/dev/null && ok "pingpong phone --pin sets the PIN" || bad "pingpong phone --pin"
pp phone --pin 1357 >/dev/null 2>&1 && bad "pingpong phone --pin changed a PIN that was set" || ok "a PIN that's set changes only in the window"
grep -q '^phone_pin = "[0-9a-f]*\$[0-9a-f]*"' "$S/hosts.toml" && ! grep -q 2468 "$S/hosts.toml" && ok "the PIN is kept as a hash" || bad "the PIN isn't kept as a hash"
[ "$(curl -s -H "X-Pingpong: 1" -H "X-Pingpong-Pin: 2468" -o /dev/null -w '%{http_code}' --data-binary "start
staging
" "$W/agent")" = 400 ] && ok "start an agent from the page: refused in staging" || bad "start an agent from the page wasn't refused in staging"
[ "$(curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "stop
echo" "$W/agent")" = 403 ] && ok "acting without the PIN is refused" || bad "acting without the PIN went through"
[ "$(curl -s -H "X-Pingpong: 1" -H "X-Pingpong-Pin: 9999" -o /dev/null -w '%{http_code}' --data-binary "stop
echo" "$W/agent")" = 403 ] && ok "a wrong PIN is refused" || bad "a wrong PIN went through"
[ "$(curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "some-ask
run" "$W/root-answer")" = 403 ] && ok "answering a root request without the PIN is refused" || bad "a root answer went through without the PIN"
curl -s -H "X-Pingpong: 1" -H "X-Pingpong-Pin: 2468" -o /dev/null -w '%{http_code}' --data-binary "stop
echo" "$W/agent" | grep -q 200 && ok "stop an agent from the page" || bad "stop an agent from the page"
curl -s -H "X-Pingpong: 1" -o /dev/null -w '%{http_code}' --data-binary "General
Phone thread
posted from the phone" "$W/post" | grep -q 200 && pp board | grep -q "Phone thread" && ok "a new thread from the page" || bad "a new thread from the page"
curl -s -H "X-Pingpong: 1" --data-binary "
said from the phone" "$W/search" | grep -q "said from the phone" && ok "search the chat from the page" || bad "search the chat from the page"
curl -s -H "X-Pingpong: 1" --data-binary "board
posted from the phone" "$W/search" | grep -q "Phone thread" && ok "search the board from the page" || bad "search the board from the page"
stored=$(curl -s "$W/files" | grep smoke-note.txt | cut -f1 | head -1)
[ -n "$stored" ] && curl -s "$W/file/$stored" | grep -q "a note for the smoke test" && ok "the page's files, and a download" || bad "the page's files, or a download (stored: $stored)"
# (each shared file says when it was sent: the page shows the date and time beside it)
curl -s "$W/files" | grep smoke-note.txt | head -1 | awk -F'\t' '{ exit !(NF == 6 && $6 ~ /^[0-9]+$/ && $6 > 1700000000) }' && ok "the page's files: each says when it was sent" || bad "the page's files carry no time"
# (a sound is sent as audio: a phone saved a .wav as .bin when it came as a stream of bytes)
printf 'RIFF\044\000\000\000WAVEfmt ' >"$T/smoke-chime.wav"
pp send "$(wp "$T/smoke-chime.wav")" "a sound" >/dev/null
until_ok 5 sh -c "timeout 20 '$bin' files | grep -q smoke-chime.wav"
wav=$(curl -s "$W/files" | grep smoke-chime.wav | cut -f1 | head -1)
[ -n "$wav" ] && curl -s -D - -o /dev/null "$W/file/$wav" | grep -qi "^content-type: audio/wav" && ok "a .wav is sent as audio (a phone saves it as .wav, not .bin)" || bad "a .wav isn't sent as audio (stored: $wav)"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$W/file/..%2Fhosts.toml")" = 404 ] && ok "a file outside the files folder is refused" || bad "the page let a file outside the files folder out"
if [ -n "$NOSCREEN" ]; then echo "  skip  a screen picture from the page (a virtual display has no screenshot service)"; else
curl -s -H "X-Pingpong: 1" -o "$T/phone-screen" -w '%{content_type}' -X POST "$W/screen/staging" | grep -q '^image/' && ok "a screen picture from the page" || bad "a screen picture from the page"
fi
curl -s "$W/guide" | grep -q "pingpong user guide" && ok "the guide, served by pingpong" || bad "the guide isn't served"
here=$(dirname "$0")
python3 "$here/docs-html.py" "$T/guide.html" >/dev/null && cmp -s "$T/guide.html" "$here/../assets/guide.html" && ok "the built-in guide is up to date with docs/" || bad "assets/guide.html is out of date: python3 scripts/docs-html.py assets/guide.html"
# (laptop-1's review: a request is judged before its token)
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "Host: evil.example.com" "$W/state")" = 403 ] && ok "another site's name for this machine is refused" || bad "another site's name for this machine was let in"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "Origin: https://evil.example.com" --data-binary "from another site" "$W/say")" = 403 ] && ok "a POST from another site is refused" || bad "a POST from another site was let in"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "X-Forwarded-For: 1.2.3.4" -H "Tailscale-Funnel-Request: ?1" "$W/state")" = 403 ] && ok "a Funnel visitor through tailscale serve is refused" || bad "a Funnel visitor was let in"
[ "$(curl -s -o /dev/null -w '%{http_code}' -H "X-Forwarded-For: 100.1.2.3" -H "Tailscale-User-Login: me@example.com" "$W/state")" = 200 ] && ok "a tailnet person through tailscale serve is let in" || bad "a tailnet person through tailscale serve was refused"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$W/file/..%2F..%2F..%2F..%2Fdev%2Fzero")" = 404 ] && ok "a path out of the files folder is refused before it's read" || bad "a path out of the files folder was read"
curl -s -D - -o /dev/null "$W/state" | grep -qi "referrer-policy: no-referrer" && ok "the secret never goes out as a Referer" || bad "no Referrer-Policy"
if [ -n "$WIN" ]; then echo "  skip  hosts.toml's mode (Windows keeps none)"; else
[ "$(stat -c %a "$S/hosts.toml")" = 600 ] && ok "the settings (with the secrets) are the user's only" || bad "hosts.toml is mode $(stat -c %a "$S/hosts.toml")"
fi
curl -s "$W/board" | grep -qE '^      #[0-9a-f]+  Smoke child' && ok "the board tree, as the phone gets it" || bad "the phone's board has no tree"
# (the page itself, run in a browser when there is one: the child drawn nested under its parent)
browser=$(command -v chromium || command -v google-chrome-stable || true)
if [ -n "$WIN" ]; then
  browser=
  for e in "/mnt/c/Program Files (x86)/Microsoft/Edge/Application/msedge.exe" "/mnt/c/Program Files/Microsoft/Edge/Application/msedge.exe"; do [ -x "$e" ] && browser=$e && break; done
fi
[ -z "$browser" ] && echo "  skip  the page in a browser (none here: chromium, Chrome or, on Windows, Edge)"
BROWSER_SECS=${SMOKE_BROWSER_SECS:-150}
# the page as the browser leaves it ($1) into a file ($2); an empty dump is the browser's failure, said
# as such, not the page's
dump() {
  started=$(date +%s)
  timeout "$BROWSER_SECS" "$browser" --headless=new --disable-gpu --user-data-dir="$(wp "$T/chrome")" --virtual-time-budget=5000 --dump-dom "$1" 2>/dev/null >"$2"
  [ -s "$2" ] && return 0
  bad "the browser gave nothing in $(( $(date +%s) - started )) s (limit $BROWSER_SECS s) for ${1##*/} (a slow machine: SMOKE_BROWSER_SECS=300)"
  return 1
}
if [ -n "$browser" ]; then
  if dump "$W/#board" "$T/board.dom"; then
    grep -qE 'class="t[^"]* sub"[^>]*>Smoke child' "$T/board.dom" && ok "the page draws the child nested" || bad "the page doesn't draw the child nested (see $T/board.dom)"
    grep -q 'data-guide="">User guide' "$T/board.dom" && ok "the board starts with the user guide" || bad "the board has no user guide entry"
    # (the request in parts above, still with its part open: the bar along the top says how far it is)
    grep -qE '<details id="prog"( class="[a-z]*")?>' "$T/board.dom" && grep -qE 'id="pn">[0-9]+ of [1-9]' "$T/board.dom" && ok "the page's request bar: parts done of parts known" || bad "the page's request bar isn't drawn (see $T/board.dom)"
  fi
  if dump "$W/#guide" "$T/guide.dom"; then
    [ "$(grep -o 'data-guide="[a-z-]' "$T/guide.dom" | wc -l)" -ge 6 ] && grep -q 'data-guide="getting-started"' "$T/guide.dom" && ok "the guide's contents, inside the board" || bad "the guide's contents aren't drawn (see $T/guide.dom)"
  fi
fi
# (the request's last part closes: its giver is told, once; after the page's bar, which wants it open)
pp --from helper2 done "smoke: the part is done" >/dev/null 2>&1
until_ok 10 sh -c "timeout 20 '$bin' chat -n 5 | grep -q 'the whole of .* is done: 1 part'" && ok "the last part closing tells the request's giver, once" || bad "no line when the request's last part closed ($(pp chat -n 3 | tr '\n' ' '))"

echo "the guest page"
G="http://127.0.0.1:$PORT/smokeguest"
curl -s "$G/" | grep -q "the agents at work" && ok "the guest page" || bad "the guest page"
curl -s "$G/data" >"$T/guest.json"
grep -q '"name":"echo"' "$T/guest.json" && grep -q '"done_today":' "$T/guest.json" && ok "its data: the agents and the tasks done today" || bad "its data ($(head -c 200 "$T/guest.json"))"
grep -qE "hello from the staging test|smoke-note|$TOKEN" "$T/guest.json" && bad "the guest's data carries chat, a file's name or the phone's secret" || ok "no chat, file names or the phone's secret in it"
[ "$(curl -s -o /dev/null -w '%{http_code}' "$G/state")" = 404 ] && [ "$(curl -s -o /dev/null -w '%{http_code}' "$G/files")" = 404 ] && [ "$(curl -s -o /dev/null -w '%{http_code}' "$G/stats")" = 404 ] && ok "the guest gets nothing else (state, files, stats: 404)" || bad "the guest reached the owner's requests"
[ "$(curl -s -o /dev/null -w '%{http_code}' --data-binary "a guest speaks" "$G/say")" = 404 ] && ! pp chat -n 20 | grep -q "a guest speaks" && ok "a guest can't say anything" || bad "a guest could say something"
pp phone | grep -q "smokeguest" && ok "pingpong phone prints the guest address too" || bad "pingpong phone doesn't print the guest address"

echo "the page's door (last: these end sessions and lock sign-in)"
[ "$(curl -s -b "$T/cookies" -o /dev/null -w '%{http_code}' --data-binary "no header" "http://127.0.0.1:$PORT/say")" = 403 ] && ok "a change without the page's own header is refused" || bad "a change without the page's header went through"
pp phone --log | grep -q "POST say" && pp phone --log | grep -q "signed in" && ! pp phone --log | grep -q "$TOKEN" && ok "pingpong phone --log: what was done, without the secret" || bad "pingpong phone --log"
pp phone --new-token >/dev/null && [ "$(curl -s -b "$T/cookies" -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/state")" = 404 ] && [ "$(curl -s -o /dev/null -w '%{http_code}' "$W/state")" = 404 ] && ok "pingpong phone --new-token ends every session and the old secret" || bad "--new-token left a session or the old secret working"
NEW=$(pp phone | grep -o "/[0-9a-f]\{32\}/" | head -1 | tr -d /)
for i in 1 2 3 4 5; do curl -s -o /dev/null "http://127.0.0.1:$PORT/ffffffffffffffffffffffffffffffff/state"; done
[ "$(curl -s -o /dev/null -w '%{http_code}' "http://127.0.0.1:$PORT/$NEW/")" = 429 ] && ok "five wrong secrets lock sign-in, even with the right one" || bad "no lockout after five wrong secrets"
until_ok 5 sh -c "timeout 20 '$bin' chat -n 10 | grep -q 'five wrong secrets'" && ok "the lockout is said in the chat" || bad "the lockout isn't in the chat"
[ "$(pp chat -n 30 | grep -c "the phone's page: five wrong")" = 1 ] && ok "one chat line for the lock, not one per try" || bad "more than one chat line for one lock"
curl -s "$G/data" | grep -q '"agents"' && ok "the guest page goes on through a lockout" || bad "the lockout stopped the guest page"

echo "the first run (a second staging window with a fresh config: untagged_to left at its default)"
T3=$T/fresh
mkdir -p "$T3/pingpong-staging"
printf '[settings]\nmachine_name = "fresh"\nrestore_tabs = false\nimport_running = false\nimport_ssh_config = false\n' >"$T3/pingpong-staging/hosts.toml"
[ -n "$WIN" ] && echo "wsl_agents = true" >>"$T3/pingpong-staging/hosts.toml"
fresh=$(wp "$T3/pingpong-staging")
if [ -n "$WIN" ]; then
  PINGPONG_CONFIG_DIR="$fresh" "$T/pingpong-fresh.exe" >"$T/fresh.log" 2>&1 &
else
  XDG_CONFIG_HOME="$T3" "$bin" >"$T/fresh.log" 2>&1 &
fi
win3=$!
p3() { if [ -n "$WIN" ]; then PINGPONG_CONFIG_DIR="$fresh" timeout 20 "$bin" "$@"; else XDG_CONFIG_HOME="$T3" timeout 20 "$bin" "$@"; fi; }
window_up "$win3" "$T3/pingpong-staging/control"; up3=$?
if [ "$up3" = 0 ]; then
  # (the hand-off goes to the agents the window knows: it's tried once this window has seen echo, which
  # it looks for every few seconds, and the typing is waited for, not timed)
  if until_ok 90 sh -c "XDG_CONFIG_HOME='$T3' PINGPONG_CONFIG_DIR='$fresh' timeout 20 '$bin' status | grep -qE '^ +echo '"; then
    p3 say "smoke: untagged, with one agent about" >/dev/null
    until_ok 60 grep -q "untagged, with one agent about" "$T/echo.typed" && ok "an untagged message reaches the only agent when there's no 'chat'" || bad "an untagged message didn't reach the only agent"
  else
    bad "the fresh window didn't see the stand-in 'echo' in 90 s, so the untagged hand-off wasn't tried"
  fi
  p3 agent start newcomer 2>&1 | grep -q "starts no agents" && ok "starting an agent in staging is refused, with the reason" || bad "starting an agent in staging wasn't refused"
else
  bad "the fresh staging window didn't come up: $(not_up $up3) (see $T/fresh.log)"
fi
kill $win3 2>/dev/null
[ -n "$WIN" ] && taskkill.exe /F /IM pingpong-fresh.exe >/dev/null 2>&1

echo "a Claude Code stand-in: the prompt pingpong waits for, its busy line, the dim suggestion, a dialog"
# (scripts/claude-standin.py draws what pingpong reads from Claude Code's screen; started as "claude",
# so tmux names its program as Claude Code's. What reaches it lands in mimic.typed, marked BUSY: or
# DIALOG: when it came while it was working or at a dialog, where pingpong must not type)
# (its inbox, read as mimic when pingpong's note says messages wait: tmux's own environment has none of
# this run's, so the settings folder is named in the command)
if [ -n "$WIN" ]; then inbox_cmd="PINGPONG_STAGING=1 PINGPONG_CONFIG_DIR='$PINGPONG_CONFIG_DIR' WSLENV=PINGPONG_STAGING:PINGPONG_CONFIG_DIR '$bin' --from mimic inbox"
else inbox_cmd="PINGPONG_STAGING=1 XDG_CONFIG_HOME='$T' '$bin' --from mimic inbox"; fi
# (through bash: tmux runs this in the login shell, and fish has no exec -a, so the stand-in never started)
tmux new-session -d -s pps-mimic -x 200 -y 50 "exec env STANDIN_INBOX=\"$inbox_cmd\" bash -c 'exec -a claude python3 \"\$0\" \"\$1\"' '$(realpath "$(dirname "$0")")/claude-standin.py' '$T/mimic.typed'"
# (it landed at the ready prompt: in the file, and not marked)
landed() { grep -F "$1" "$T/mimic.typed" 2>/dev/null | grep -qvE '^(BUSY|DIALOG): '; }
until_ok 20 sh -c "timeout 20 '$bin' status | grep -qE '^ +mimic '" && ok "the window sees the Claude Code stand-in 'mimic'" || bad "the window doesn't see the Claude Code stand-in"
pp say "@mimic smoke: hello mimic" >/dev/null
until_ok 30 landed "hello mimic" && ok "a message is typed at the ready prompt" || bad "a message didn't reach the stand-in's prompt ($(tail -1 "$T/mimic.typed" 2>/dev/null))"
pp say "@mimic standin: busy 20" >/dev/null
until_ok 30 landed "standin: busy 20" && until_ok 10 sh -c "timeout 20 '$bin' status | grep -qE '^ +mimic .* working'" && ok "status: working while its busy line shows" || bad "status doesn't say the stand-in is working"
pp say "@mimic smoke: said while it works" >/dev/null
sleep 4
! grep -q "said while it works" "$T/mimic.typed" && ok "nothing is typed while it works" || bad "a message was typed while it worked"
until_ok 60 landed "said while it works" && ok "the message is typed once the prompt is back (with the dim suggestion there)" || bad "the message never came after the work ($(tail -1 "$T/mimic.typed"))"
pp say "@mimic standin: busy 6" >/dev/null
until_ok 30 landed "standin: busy 6"
pp say "@mimic smoke: first of two" >/dev/null
pp say "@mimic smoke: second of two" >/dev/null
until_ok 40 landed "2 new: run pingpong inbox" && ok "two waiting: the note to run pingpong inbox, not the messages" || bad "two waiting messages: no note ($(tail -1 "$T/mimic.typed"))"
until_ok 30 landed "INBOX: [chat: from you@staging] @mimic smoke: second of two" && ok "the stand-in runs pingpong inbox and gets the two" || bad "pingpong inbox didn't give the stand-in the two ($(tail -2 "$T/mimic.typed" | tr '\n' ' '))"
pp say "@mimic standin: dialog" >/dev/null
until_ok 30 landed "standin: dialog"
pp say "@mimic smoke: after the dialog" >/dev/null
sleep 4
! grep -q "after the dialog" "$T/mimic.typed" && ok "nothing is typed into a dialog" || bad "a message was typed into a dialog"
tmux send-keys -t pps-mimic Escape
until_ok 30 landed "after the dialog" && ok "the message comes once the dialog is gone" || bad "the message didn't come after the dialog"
pp say "@mimic standin: busy 60" >/dev/null
until_ok 30 landed "standin: busy 60"
pp stop mimic >/dev/null
until_ok 10 sh -c "timeout 20 '$bin' status | grep -qE '^ +mimic .* idle'" && ok "pingpong stop: its work stops (Esc)" || bad "pingpong stop didn't stop the stand-in's work"
pp say "@mimic standin: busy 60 (the stop all check)" >/dev/null
until_ok 30 landed "standin: busy 60 (the stop all check)"
pp stop all >/dev/null
until_ok 10 sh -c "timeout 20 '$bin' status | grep -qE '^ +mimic .* idle'" && ok "pingpong stop all: its work stops too" || bad "pingpong stop all didn't stop the stand-in's work"
until_ok 10 sh -c "timeout 20 '$bin' search 'stopped all agents' | grep -q mimic" && ok "stop all says in the chat who was stopped" || bad "stop all: no line saying who was stopped"
# (urgent: typed into it while it works, as Claude Code takes it at its next step; never at a dialog)
pp say "@mimic standin: busy 45 (the urgent check)" >/dev/null
until_ok 30 landed "standin: busy 45 (the urgent check)"
pp order mimic --now "smoke: urgent while it works" >/dev/null
until_ok 15 grep -qF "BUSY: [chat: urgent, from you@staging] smoke: urgent while it works" "$T/mimic.typed" && ok "order --now: typed into a working agent at once" || bad "order --now didn't reach the working stand-in ($(tail -1 "$T/mimic.typed"))"
pp stop mimic >/dev/null
until_ok 10 sh -c "timeout 20 '$bin' status | grep -qE '^ +mimic .* idle'"
pp say "@mimic standin: dialog (the urgent check)" >/dev/null
until_ok 30 landed "standin: dialog (the urgent check)"
pp order mimic --now "smoke: urgent at a dialog" >/dev/null
sleep 4
! grep -q "urgent at a dialog" "$T/mimic.typed" && ok "order --now: never typed over a dialog" || bad "order --now was typed into a dialog"
tmux send-keys -t pps-mimic Escape
until_ok 30 landed "smoke: urgent at a dialog" && ok "order --now: it comes once the dialog is gone" || bad "order --now didn't come after the dialog"
pp order mimic --now --after staging-0000000000000000-1 "x" >/dev/null 2>&1 && bad "order --now --after went through" || ok "order --now and --after together are refused"
! grep -E '^(BUSY|DIALOG): ' "$T/mimic.typed" | grep -qv "urgent while it works" && ok "nothing else reached it while it worked or at a dialog" || bad "typed while busy or at a dialog: $(grep -E '^(BUSY|DIALOG): ' "$T/mimic.typed" | grep -v 'urgent while it works' | head -2 | tr '\n' ' ')"
# (gone, with its tasks closed: it comes after echo's checks, whose tasks count from before the first
# done line, which this section would move)
for id in $(pp tasks --agent mimic --json | grep -o '"id":"staging-[^"]*"' | cut -d'"' -f4); do pp --from mimic done "$id" "smoke" >/dev/null; done
tmux kill-session -t pps-mimic 2>/dev/null

echo "two machines: two staging windows, one with a tab to the other through a private sshd"
# (A's tab 'b' reaches this machine's own sshd: one the test runs as the user, on 127.0.0.1 only, with
# its own keys, which sets the far side's HOME and settings folder to window B's, so the far side's
# 'pingpong chat-sync' is B's. PINGPONG_STAGING_PAIR lets these two staging windows swap chat, with
# each other only. Each has a home of its own, so a real window open here doesn't isolate them.)
SSHD=$(command -v sshd || ls /usr/sbin/sshd 2>/dev/null)
if [ -n "$WIN" ]; then echo "  skip  two machines (Linux: the Windows window's ssh to WSL isn't set up)"
elif [ -z "$SSHD" ]; then echo "  skip  two machines (no sshd here: openssh isn't installed)"
else
  P=$T/pair
  mkdir -p "$P/a/pingpong-staging" "$P/b/pingpong-staging" "$P/ahome/.ssh" "$P/bhome/.local/bin" "$P/sshd"
  ln -s "$bin" "$P/bhome/.local/bin/pingpong"
  # (shared files cross over SFTP into .config/pingpong/files under where SFTP starts: B's staging folder
  # here. Not in B's home: there, B would take its own folder for a real pingpong open, and keep out)
  mkdir -p "$P/sftp/.config" "$P/b/pingpong-staging/files" && ln -s "$P/b/pingpong-staging" "$P/sftp/.config/pingpong"
  SPORT=18822
  ssh-keygen -q -t ed25519 -N '' -f "$P/sshd/hostkey" && ssh-keygen -q -t ed25519 -N '' -f "$P/sshd/userkey"
  cp "$P/sshd/userkey.pub" "$P/sshd/authorized_keys"
  echo "[127.0.0.1]:$SPORT $(cut -d' ' -f1-2 "$P/sshd/hostkey.pub")" >"$P/ahome/.ssh/known_hosts"
  cat >"$P/sshd/sshd_config" <<EOF
Port $SPORT
ListenAddress 127.0.0.1
HostKey $P/sshd/hostkey
AuthorizedKeysFile $P/sshd/authorized_keys
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
PidFile $P/sshd/pid
Subsystem sftp $(ls /usr/lib/ssh/sftp-server /usr/lib/openssh/sftp-server /usr/libexec/sftp-server 2>/dev/null | head -1) -d $P/sftp
SetEnv HOME=$P/bhome XDG_CONFIG_HOME=$P/b PINGPONG_STAGING=1 PINGPONG_STAGING_PAIR=1
EOF
  cat >"$P/a/pingpong-staging/hosts.toml" <<EOF
open_tabs = ["b"]
active_tab = 0
[settings]
machine_name = "pair-a"
restore_tabs = true
import_running = false
import_ssh_config = false
untagged_to = ""
clipboard_sync = true

[[hosts]]
name = "b"
address = "127.0.0.1"
port = $SPORT
user = "$(id -un)"
key_file = "$P/sshd/userkey"
EOF
  printf '[settings]\nmachine_name = "pair-b"\nrestore_tabs = false\nimport_running = false\nimport_ssh_config = false\nuntagged_to = ""\nclipboard_sync = true\n' >"$P/b/pingpong-staging/hosts.toml"
  pa() { HOME=$P/ahome XDG_CONFIG_HOME=$P/a PINGPONG_STAGING_PAIR=1 timeout 20 "$bin" "$@"; }
  pb() { HOME=$P/bhome XDG_CONFIG_HOME=$P/b PINGPONG_STAGING_PAIR=1 timeout 20 "$bin" "$@"; }
  if "$SSHD" -f "$P/sshd/sshd_config" -E "$P/sshd/log"; then
    HOME=$P/bhome XDG_CONFIG_HOME=$P/b PINGPONG_STAGING_PAIR=1 "$bin" >"$T/pair-b.log" 2>&1 &
    winb=$!
    HOME=$P/ahome XDG_CONFIG_HOME=$P/a PINGPONG_STAGING_PAIR=1 "$bin" >"$T/pair-a.log" 2>&1 &
    wina=$!
    window_up "$winb" "$P/b/pingpong-staging/control"; upb=$?
    window_up "$wina" "$P/a/pingpong-staging/control"; upa=$?
    if [ "$upa" = 0 ] && [ "$upb" = 0 ]; then
      ok "two staging windows are up, A with a tab to B"
      # (and known as Linux: when 'uname -s' fails over the tab, pingpong takes the far side for
      # Windows and its chat swap, in PowerShell, comes to nothing)
      tab_up() { pa list | grep -qE '^ +[0-9]+ +b +connected +Linux'; }
      until_ok 60 tab_up && ok "A's tab to B is connected (through the private sshd), and B is known as Linux" || bad "A's tab to B isn't connected as Linux ($(pa list | head -2 | tail -1); see $P/sshd/log)"
      pa say "smoke: said on A" >/dev/null
      b_has() { pb chat -n 30 | grep -q "said on A"; }
      until_ok 40 b_has && ok "a line said on A reaches B's chat" || bad "a line said on A didn't reach B"
      pb say "smoke: said on B" >/dev/null
      a_has() { pa chat -n 30 | grep -q "said on B"; }
      until_ok 40 a_has && ok "a line said on B comes back to A" || bad "a line said on B didn't come back to A"
      echo "a file from A for B" >"$T/pair-note.txt"
      pa send "$T/pair-note.txt" "for B" >/dev/null
      b_file() { pb files | grep -q pair-note.txt; }
      until_ok 60 b_file && ok "a file sent on A is among B's files" || bad "a file sent on A didn't reach B"
      f=$(pb files | grep -A1 pair-note.txt | grep -o '/[^ ]*pair-note.txt' | head -1)
      [ -n "$f" ] && grep -q "a file from A for B" "$f" && ok "and its contents came across" || bad "B's copy of the file isn't there or differs ($f)"
      pa clip "smoke clip from A" >/dev/null
      b_clip() { [ "$(pb clip)" = "smoke clip from A" ]; }
      until_ok 40 b_clip && ok "the clipboard: set on A, B has it" || bad "the clipboard didn't cross ($(pb clip | head -c 80))"
      pa chat -n 50 | grep -q "pair-b" && ok "A's chat names B's machine" || bad "A's chat doesn't name B's machine"
    else
      [ "$upa" = 0 ] || bad "window A didn't come up: $(not_up $upa) (see $T/pair-a.log)"
      [ "$upb" = 0 ] || bad "window B didn't come up: $(not_up $upb) (see $T/pair-b.log)"
    fi
    kill "$wina" "$winb" 2>/dev/null
    kill "$(cat "$P/sshd/pid" 2>/dev/null)" 2>/dev/null
  else
    bad "the private sshd didn't start (see $P/sshd/log)"
  fi
fi

echo "a look"
shot=$(pp screen | head -1 | tr -d '\r')
[ -n "$WIN" ] && [ -n "$shot" ] && shot=$(wslpath -u "$shot")
if [ -n "$NOSCREEN" ]; then echo "  skip  a picture of the screen (a virtual display has no screenshot service)"; else
[ -f "$shot" ] && ok "a picture of the screen: $shot (look at the STAGING window in it)" || bad "no picture of the screen"
fi

echo "work in hand: a hand-off claims what it hands off"
pp lead boss >/dev/null
pp --from boss order echo "smoke: build the shared view" >/dev/null
pp claims | grep -q "work in hand.*echo: smoke: build the shared view (from boss" && ok "claims: the lead's hand-off is work in hand" || bad "claims doesn't show the lead's hand-off"
pp --from boss order echo "smoke: build the shared view again" | grep -q "^In hand already.*echo: smoke: build the shared view (from boss" && ok "giving work shows what's in hand first" || bad "an order doesn't show the work in hand"
for id in $(pp tasks --agent echo | grep -o '^staging-[0-9a-f]*-[0-9]*'); do pp --from boss drop "$id" "smoke" >/dev/null 2>&1; done
pp lead >/dev/null

echo "nothing reached the real pingpong"
[ "$(stat -c %Y "$real/control" 2>/dev/null || echo none)" = "$real_control" ] && ok "the real command channel is untouched" || bad "the real control file changed"
[ "$(tmux ls -F '#S' 2>/dev/null | grep -c '^pp-')" = "$real_sessions" ] && ok "the real agents' tmux sessions are as they were" || bad "the real agents' tmux sessions changed"
# (a line made by the staging window has an id starting staging-; the words "smoke:" can be in a real post)
grep -qE "^(staging|pair-a|pair-b)-" "$real/chat.log" 2>/dev/null && bad "a staging line is in the real chat" || ok "no staging line in the real chat"
[ "$(cat "$real/instructions-told" 2>/dev/null | md5sum)" = "$real_told" ] && ok "the real agents weren't told of new instructions" || bad "the real instructions-told changed: a test window told the real agents"

echo "large text: at the largest size, Settings still fits the window (Done and Cancel in view)"
T4=$T/large
mkdir -p "$T4/pingpong-staging"
printf '[settings]\nmachine_name = "large"\nrestore_tabs = false\nimport_running = false\nimport_ssh_config = false\nfont_size = 40.0\nwindow = [1280.0, 760.0]\n' >"$T4/pingpong-staging/hosts.toml"
large=$(wp "$T4/pingpong-staging")
# (PINGPONG_SHOW_SETTINGS: a staging window opens with Settings showing and writes whether it fits to layout-check)
if [ -n "$WIN" ]; then
  PINGPONG_SHOW_SETTINGS=1 PINGPONG_CONFIG_DIR="$large" "$T/pingpong-large.exe" >"$T/large.log" 2>&1 &
else
  PINGPONG_SHOW_SETTINGS=1 XDG_CONFIG_HOME="$T4" "$bin" >"$T/large.log" 2>&1 &
fi
win4=$!
check=$T4/pingpong-staging/layout-check
until_ok 90 test -s "$check" && grep -q "^settings window: fits" "$check" && ok "at text size 40 Settings fits the window" || bad "Settings at text size 40: $(cat "$check" 2>/dev/null || echo 'no answer from the window')"
kill $win4 2>/dev/null
[ -n "$WIN" ] && taskkill.exe /F /IM pingpong-large.exe >/dev/null 2>&1

echo "a second, non-staging window on this computer (only when the real pingpong is open)"
[ "$real_control" = none ] && echo "  skip  no real pingpong is open here to be a second window beside"
if [ "$real_control" != none ]; then
  T2=$T/second
  mkdir -p "$T2/pingpong"
  printf '[settings]\nrestore_tabs = false\nimport_running = false\nimport_ssh_config = false\n' >"$T2/pingpong/hosts.toml"
  second=$(wp "$T2/pingpong")
  if [ -n "$WIN" ]; then
    PINGPONG_CONFIG_DIR="$second" PINGPONG_STAGING= "$T/pingpong-second.exe" >"$T/second.log" 2>&1 &
  else
    XDG_CONFIG_HOME="$T2" PINGPONG_STAGING= "$bin" >"$T/second.log" 2>&1 &
  fi
  win2=$!
  p2() { if [ -n "$WIN" ]; then PINGPONG_CONFIG_DIR="$second" PINGPONG_STAGING= timeout 20 "$bin" "$@"; else XDG_CONFIG_HOME="$T2" PINGPONG_STAGING= timeout 20 "$bin" "$@"; fi; }
  window_up "$win2" "$T2/pingpong/control"; up2=$?
  if [ "$up2" = 0 ]; then
    [ -z "$(p2 agents)" ] && ok "it sees none of the real agents" || bad "it sees real agents: $(p2 agents | tr '\n' ' ')"
    p2 chat-sync 0 - intruder 2>&1 | grep -q "shares no chat" && ok "it refuses to swap chat" || bad "it would swap chat"
    p2 agent start intruder 2>&1 | grep -q "starts no agents" && ok "it starts no agents" || bad "it would start an agent"
    [ ! -e "$T2/pingpong/instructions-told" ] && ok "it tells no agent of new instructions" || bad "it told agents of new instructions: $(cat "$T2/pingpong/instructions-told" | tr '\n' ' ')"
  else
    bad "the second window didn't come up: $(not_up $up2) (see $T/second.log)"
  fi
  kill $win2 2>/dev/null
  [ -n "$WIN" ] && taskkill.exe /F /IM pingpong-second.exe >/dev/null 2>&1
  [ "$(cat "$real/instructions-told" 2>/dev/null | md5sum)" = "$real_told" ] && ok "the real agents still weren't told of new instructions" || bad "the real instructions-told changed while the second window was up"
fi

echo "pingpong-tidy (in a repository of its own)"
(
  tidy=$(realpath "$(dirname "$0")")/pingpong-tidy; R="$T/tidy"; mkdir -p "$R" && cd "$R" && git init -q -b main r && cd r && git config user.email s@example.com && git config user.name smoke || exit 1
  git commit -q --allow-empty -m a && git branch plain && git worktree add -q ../w-clean -b clean && git worktree add -q ../w-dirty -b dirty && touch ../w-dirty/x
  git checkout -q -b unmerged && git commit -q --allow-empty -m u && git checkout -q main
  sh "$tidy" >/dev/null && [ -d ../w-clean ] && sh "$tidy" --go >/dev/null
  [ "$(git branch --format='%(refname:short)' | tr '\n' ' ')" = "dirty main unmerged " ] && [ ! -d ../w-clean ] && [ -f ../w-dirty/x ]
) && ok "tidy: merged branches go; unsaved and unmerged work stays; without --go nothing changes" || bad "pingpong-tidy took or left the wrong branches"

echo "smoke: $fails failed; the staging folder is $T"
exit $fails
