#!/bin/sh
# SPDX-License-Identifier: GPL-2.0-or-later
# scripts/sync-test.sh: two sealed pingpong windows, "a" and "b", on one Linux machine, that swap chat.
#
# a has an SSH tab to b through a private sshd on 127.0.0.1, so the swap is pingpong's own, both ends of
# it. Each side has its own HOME, settings, runtime folder, virtual display and tmux socket, and an empty
# environment: nothing here reaches the real pingpong, its agents or its tmux server.
#
#   scripts/sync-test.sh run [BIN [BIN_B]]     the checks below, on windows of their own; exit status:
#                                              how many failed (BIN: default target/debug/pingpong)
#   scripts/sync-test.sh once [BIN [BIN_B]]    the same for messages to agents: each reaches its agent once,
#                                              though everything is sent again and all is restarted
#   scripts/sync-test.sh expiry [BIN [BIN_B]]  the same for old tasks: they expire, and that's said once
#   scripts/sync-test.sh expiry-off [BIN]      and with the machine they were made on switched off (6 minutes:
#                                              a window leaves another machine's tasks alone for the first 5)
# or step by step:
#   eval "$(scripts/sync-test.sh up [BIN [BIN_B]])"   start both (BIN_B: b runs another version); sets PP_SYNC
#   scripts/sync-test.sh a|b COMMAND...        that side's pingpong command (a say "hello")
#   scripts/sync-test.sh tmux a|b ARGS...      that side's tmux (its own socket)
#   scripts/sync-test.sh cut | restore         the link: its sshd ended, and started again
#   scripts/sync-test.sh lose                  the next swap reaches b, but its answer is lost on the way
#   scripts/sync-test.sh stop|start|restart a|b [BIN]   that side's window (BIN: from now on this version)
#   scripts/sync-test.sh trim a|b N            keep the last N lines of its chat.log (stop it first: a
#                                              window has its lines in memory)
#   scripts/sync-test.sh settle [SECONDS]      wait until both have the same lines (exit status 0), or
#                                              it's plain they won't, or the time is up (60)
#   scripts/sync-test.sh compare               both chat.logs: every line once on each side, each machine's
#                                              lines in the order they were made. What trim took out of a
#                                              side isn't missed there. Exit status 0: all of it holds
#   scripts/sync-test.sh mark; ... resent      how many lines were carried again since the mark (0 is
#                                              right; a swap that failed or lost its answer isn't counted)
#   scripts/sync-test.sh swaps                 the swaps so far: a's cursor, and the lines each way
#   scripts/sync-test.sh agent a|b NAME turns|reader   an agent there, started (again, if it runs): one that
#                                              is a program run for each message, or a stand-in for Claude
#                                              Code, which is typed to and reads its inbox
#   scripts/sync-test.sh got a|b NAME TEXT     how many messages with TEXT reached it (typed in or read)
#   scripts/sync-test.sh old a|b MADE_ON DAYS FROM TO TEXT   an order from DAYS ago (3.5 is fine) in its
#                                              chat.log, as made on side MADE_ON (stop a|b first)
#   scripts/sync-test.sh open a|b              its open tasks
#   scripts/sync-test.sh notes WORD            what pingpong itself said with WORD in it, on either side
#   scripts/sync-test.sh down                  end it all (the folder is kept; its path is printed)
#
# Files in $PP_SYNC: a/ and b/ (home, window.log; settings and chat.log in home/.config/pingpong), swaps.
# Needs Xvfb, sshd, tmux, ss and python3. Several can run at once: ports and displays are picked free.
set -u
self=$(realpath "$0")
SSHD=$(command -v sshd || ls /usr/sbin/sshd 2>/dev/null)
TMUX_BIN=/usr/bin/tmux
[ -x "$TMUX_BIN" ] || TMUX_BIN=$(command -v tmux)

die() { echo "sync-test: $*" >&2; exit 2; }
side() { case "${1:-}" in a|b) ;; *) die "which side: a or b?" ;; esac; }
conf() { echo "$PP_SYNC/$1/home/.config/pingpong"; }
# runs a program as side $1: that side's home, display and tmux, and nothing of this shell's
sealed() {
  s=$1; shift
  env -i HOME="$PP_SYNC/$s/home" PATH="$PP_SYNC/$s/home/.local/bin:/usr/local/bin:/usr/bin:/bin" \
    XDG_RUNTIME_DIR="$PP_SYNC/$s/run" DISPLAY="$(cat "$PP_SYNC/$s/display")" LIBGL_ALWAYS_SOFTWARE=1 \
    LANG=C.UTF-8 TERM=xterm-256color SHELL=/bin/sh "$@"
}
pp() { s=$1; shift; sealed "$s" timeout 20 "$PP_SYNC/$s/bin" "$@"; }
# ends the process whose id is in file $1, if it is still a program called $2
end() {
  p=$(cat "$1" 2>/dev/null) || return 0
  rm -f "$1"
  [ -n "$p" ] && tr '\0' ' ' <"/proc/$p/cmdline" 2>/dev/null | grep -q -- "$2" || return 0
  kill "$p" 2>/dev/null
  i=0; while kill -0 "$p" 2>/dev/null && [ $i -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
  kill -9 "$p" 2>/dev/null
  return 0
}

start() {
  side "$1"
  [ -z "${2:-}" ] || ln -sfn "$(realpath "$2")" "$PP_SYNC/$1/bin"
  [ ! -s "$PP_SYNC/$1/pid" ] || die "$1 is running already"
  rm -f "$(conf "$1")/control"
  # (setsid: it outlives this command; its own name in the process list is the path under $PP_SYNC)
  sealed "$1" setsid "$PP_SYNC/$1/bin" >>"$PP_SYNC/$1/window.log" 2>&1 </dev/null &
  i=0
  until [ -s "$(conf "$1")/control" ] && pp "$1" status >/dev/null 2>&1; do
    i=$((i + 1)); [ $i -lt 300 ] || die "window $1 didn't come up (see $PP_SYNC/$1/window.log)"
    sleep 0.2
  done
  pgrep -f "^$PP_SYNC/$1/bin\$" | head -1 >"$PP_SYNC/$1/pid"
}
stop() { side "$1"; end "$PP_SYNC/$1/pid" "$PP_SYNC/$1/bin"; }

link_up() {
  [ ! -s "$PP_SYNC/sshd/pid" ] || return 0
  "$SSHD" -f "$PP_SYNC/sshd/config" -E "$PP_SYNC/sshd/log" || die "sshd didn't start (see $PP_SYNC/sshd/log)"
}
link_down() {
  end "$PP_SYNC/sshd/pid" sshd
  # (the listener's children hold the open connections: they are named only by their port)
  port=$(cat "$PP_SYNC/sshd/port")
  for p in $(ss -Htnp "sport = :$port" 2>/dev/null | grep -o 'pid=[0-9]*' | cut -d= -f2 | sort -u); do kill "$p" 2>/dev/null; done
  # a knows: its tab isn't connected any more
  i=0; while pp a list 2>/dev/null | grep -qE '^ +[0-9]+ +b +connected'; do i=$((i + 1)); [ $i -lt 50 ] || die "the link didn't drop"; sleep 0.2; done
}

up() {
  [ -n "$SSHD" ] && command -v Xvfb >/dev/null && [ -n "$TMUX_BIN" ] && command -v python3 >/dev/null && command -v ss >/dev/null || die "needs sshd, Xvfb, tmux, ss and python3"
  bin_a=$(realpath "${1:-target/debug/pingpong}"); bin_b=$(realpath "${2:-$bin_a}")
  [ -x "$bin_a" ] && [ -x "$bin_b" ] || die "no pingpong program at $bin_a (cargo build first)"
  PP_SYNC=$(mktemp -d /tmp/pp-sync.XXXXXX); export PP_SYNC
  # (whatever goes wrong while starting, nothing is left running)
  trap '[ $? = 0 ] || down >&2' EXIT
  for s in a b; do
    mkdir -p "$(conf $s)" "$PP_SYNC/$s/home/.local/bin" "$PP_SYNC/$s/home/.ssh" "$PP_SYNC/$s/run"
    chmod 700 "$PP_SYNC/$s/run" "$PP_SYNC/$s/home/.ssh"
    ln -s "$bin_a" "$PP_SYNC/$s/bin"
    # (pingpong takes ~/.local/bin/tmux first: with -S it can't reach any other server)
    printf '#!/bin/sh\nexec %s -S %s "$@"\n' "$TMUX_BIN" "$PP_SYNC/$s/tmux" >"$PP_SYNC/$s/home/.local/bin/tmux"
    chmod +x "$PP_SYNC/$s/home/.local/bin/tmux"
    setsid Xvfb -displayfd 3 -screen 0 1024x640x24 -nolisten tcp 3>"$PP_SYNC/$s/display.n" >/dev/null 2>&1 </dev/null &
    echo $! >"$PP_SYNC/$s/xvfb.pid"
    i=0; until [ -s "$PP_SYNC/$s/display.n" ]; do i=$((i + 1)); [ $i -lt 100 ] || die "Xvfb didn't start"; sleep 0.1; done
    echo ":$(cat "$PP_SYNC/$s/display.n")" >"$PP_SYNC/$s/display"
  done
  ln -sfn "$bin_b" "$PP_SYNC/b/bin"
  ln -s "$PP_SYNC/a/bin" "$PP_SYNC/a/home/.local/bin/pingpong"
  # b's pingpong command: the program itself, but a chat-sync is written down in "swaps" (how it
  # went, its words, b's answer) and its answer dropped when "lose" was asked for
  cat >"$PP_SYNC/b/home/.local/bin/pingpong" <<END
#!/bin/sh
case "\${1:-}" in chat-sync*) ;; *) exec "$PP_SYNC/b/bin" "\$@" ;; esac
out=\$("$PP_SYNC/b/bin" "\$@"); st=\$?
[ \$st = 0 ] && how=ok || how=failed
if [ \$st = 0 ] && rm "$PP_SYNC/lose" 2>/dev/null; then how=lost; st=1; fi
printf '%s\t%s\t%s\n' "\$how" "\$*" "\$out" >>"$PP_SYNC/swaps"
[ \$how = lost ] || printf '%s\n' "\$out"
exit \$st
END
  chmod +x "$PP_SYNC/b/home/.local/bin/pingpong"
  : >"$PP_SYNC/swaps"; echo 0 >"$PP_SYNC/mark"

  K=$PP_SYNC/sshd; mkdir -p "$K"
  python3 -c 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])' >"$K/port"
  ssh-keygen -q -t ed25519 -N '' -f "$K/hostkey" && ssh-keygen -q -t ed25519 -N '' -f "$K/userkey" || die "ssh-keygen failed"
  cp "$K/userkey.pub" "$K/authorized_keys"
  echo "[127.0.0.1]:$(cat "$K/port") $(cut -d' ' -f1-2 "$K/hostkey.pub")" >"$PP_SYNC/a/home/.ssh/known_hosts"
  cat >"$K/config" <<END
Port $(cat "$K/port")
ListenAddress 127.0.0.1
HostKey $K/hostkey
AuthorizedKeysFile $K/authorized_keys
PasswordAuthentication no
KbdInteractiveAuthentication no
UsePAM no
StrictModes no
PidFile $K/pid
Subsystem sftp internal-sftp -d $PP_SYNC/b/home
SetEnv HOME=$PP_SYNC/b/home XDG_RUNTIME_DIR=$PP_SYNC/b/run DISPLAY=$(cat "$PP_SYNC/b/display")
END
  common='restore_tabs = true
import_running = false
import_ssh_config = false
untagged_to = ""
attention_sound = false'
  cat >"$(conf a)/hosts.toml" <<END
open_tabs = ["b"]
active_tab = 0
[settings]
machine_name = "sync-a"
$common

[[hosts]]
name = "b"
address = "127.0.0.1"
port = $(cat "$K/port")
user = "$(id -un)"
key_file = "$K/userkey"
END
  printf '[settings]\nmachine_name = "sync-b"\n%s\n' "$common" >"$(conf b)/hosts.toml"
  link_up
  seed
  if [ -n "$together" ]; then start b & p=$!; start a; wait $p || exit 2; else for s in $sides; do start $s; done; fi
}
# (what a group puts in the logs before the windows start, and which windows it has)
seed() { :; }
sides="b a"
together=

down() {
  stop a; stop b
  [ ! -s "$PP_SYNC/sshd/port" ] || { end "$PP_SYNC/sshd/pid" sshd; }
  for s in a b; do
    # (each session by its name, on this side's own socket; the server ends with the last one)
    [ -S "$PP_SYNC/$s/tmux" ] && "$TMUX_BIN" -S "$PP_SYNC/$s/tmux" ls -F '#S' 2>/dev/null | while read -r n; do "$TMUX_BIN" -S "$PP_SYNC/$s/tmux" kill-session -t "=$n"; done
    end "$PP_SYNC/$s/xvfb.pid" Xvfb
  done
  echo "sync-test: ended; its files are in $PP_SYNC"
}

# what the logs and the swaps say: compare | same | resent | swaps (and trim, which notes what it took)
look() {
  python3 -c "$LOOK" "$PP_SYNC" "$@"
}
LOOK=$(cat <<'END'
import collections, os, sys, time
root, what, *rest = sys.argv[1:]
log = lambda s: f"{root}/{s}/home/.config/pingpong/chat.log"
def ids(path):
    try:
        with open(path, encoding="utf-8", errors="replace") as f:
            return [l.split("\t")[0] for l in f if l.count("\t") >= 6]
    except FileNotFoundError:
        return []
def trimmed(s):
    try: return set(open(f"{root}/{s}/trimmed").read().split())
    except FileNotFoundError: return set()
def carried(word):
    """The ids of the chat lines in a word of hex (any other word: none)."""
    try: text = bytes.fromhex(word).decode("utf-8", "replace")
    except ValueError: return []
    return [l.split("\t")[0] for l in text.split("\n") if l.count("\t") >= 6]
def swaps(source=None):
    for l in source or open(root + "/swaps"):
        how, words, out = l.rstrip("\n").split("\t")
        yield how, words.split()[1], [i for w in words.split() for i in carried(w)], carried(out)
if what == "trim":
    side, keep = rest[0], int(rest[1])
    lines = open(log(side), encoding="utf-8").readlines()
    chat = [i for i, l in enumerate(lines) if l.count("\t") >= 6]
    at = chat[-keep] if 0 < keep <= len(chat) else 0 if keep else len(lines)
    # (a line that isn't a message, just before the first one kept, stays with it)
    while 0 < at < len(lines) and lines[at - 1].count("\t") < 6: at -= 1
    cut = lines[:at]
    with open(f"{root}/{side}/trimmed", "a") as f:
        f.writelines(l.split("\t")[0] + "\n" for l in cut)
    with open(log(side) + ".new", "w", encoding="utf-8") as f:
        f.writelines(lines[len(cut):])
    os.replace(log(side) + ".new", log(side))
    out = sum(l.count("\t") >= 6 for l in cut)
    print(f"{side}: {out} lines taken out, {len(chat) - out} kept")
elif what in ("compare", "same"):
    have = {s: ids(log(s)) for s in "ab"}
    every = set(have["a"]) | set(have["b"])
    bad = 0
    for s in "ab":
        missing = every - set(have[s]) - trimmed(s)
        twice = [i for i, n in collections.Counter(have[s]).items() if n > 1]
        # an id is MACHINE-NANOSECONDS-COUNT: per machine, the time it was made only grows
        last, late = {}, []
        for i in have[s]:
            machine, made, _ = i.rsplit("-", 2)
            if int(made, 16) < last.get(machine, 0): late.append(i)
            else: last[machine] = int(made, 16)
        bad += len(missing) + len(twice) + len(late)
        if what == "same": bad = bad if missing else bad - len(twice) - len(late); continue
        print(f"{s}: {len(have[s])} lines, {len(missing)} missing, {len(twice)} twice, {len(late)} out of order")
        for word, some in ("missing", sorted(missing)), ("twice", twice), ("out of order", late):
            for i in some[:5]: print(f"   {word}: {i}")
    sys.exit(1 if bad else 0)
elif what == "old":
    side, made_on, days, sender, to, text = rest
    at = time.time() - float(days) * 86400
    first = not os.path.exists(log(side))
    with open(log(side), "a", encoding="utf-8") as f:
        # (before the first task ever closed, only an agent's newest order counts as one: so one closes first)
        if first: f.write(f"sync-{made_on}-1-1\t1\t{sender}\tA\tdone\t{sender}\tsync-{made_on}-0-0 closed\n")
        f.write(f"sync-{made_on}-{int(at * 1e9):x}-1\t{int(at)}\t{sender}\tA\torder\t{to}\t{text}\n")
elif what == "orders":
    for l in open(log(rest[0]), encoding="utf-8"):
        if l.count("\t") >= 6 and l.split("\t")[4] == "order": print(l.split("\t")[0])
elif what == "notes":
    said = {}
    for s in "ab":
        try: lines = open(log(s), encoding="utf-8", errors="replace").read().split("\n")
        except FileNotFoundError: continue
        for l in lines:
            f = l.split("\t", 6)
            if len(f) == 7 and f[2] == "pingpong" and f[4] != "got" and rest[0] in f[6]: said[f[0]] = f
    for i, f in said.items(): print(f"{i.rsplit('-', 2)[0]} to {f[5] or 'the chat'}: {f[6]}")
elif what == "resent":
    mark, n, seen = int(open(root + "/mark").read()), 0, {"to b": set(), "to a": set()}
    for k, (how, _, sent, got) in enumerate(swaps()):
        # (a swap that failed, or whose answer was lost, can only be done again)
        for way, some in (("to b", sent), ("to a", got)) if how == "ok" else ():
            n += sum(i in seen[way] for i in some) if k >= mark else 0
            seen[way].update(some)
    print(n)
elif what == "quiet":
    n = 0
    for how, _, sent, got in swaps(sys.stdin): n = n + 1 if how == "ok" and not sent + got else 0
    print(n)
elif what == "swaps":
    for how, cursor, sent, got in swaps():
        print(f"{how:6} a asks from {cursor}; {len(sent):3} lines to b, {len(got):3} to a")
END
)

# waits until both have the same lines; not the same, but the last swaps carried nothing: it won't come
settle() {
  from=$(wc -l <"$PP_SYNC/swaps"); end_at=$(($(date +%s) + ${1:-60}))
  until look same && [ "$(quiet "$from")" -ge 1 ]; do
    [ "$(quiet "$from")" -lt 3 ] && [ "$(date +%s)" -lt "$end_at" ] || return 1
    sleep 0.5
  done
}
# how many of the newest swaps, after the first $1, were answered and carried nothing
quiet() { tail -n +"$(($1 + 1))" "$PP_SYNC/swaps" | look quiet; }
lines() { n=1; while [ $n -le "$2" ]; do pp "$1" say "$3 $n" >/dev/null || return 1; n=$((n + 1)); done; }

agent() {
  side "$1"; s=$1; n=$2; d=$PP_SYNC/$s/home/$n
  mkdir -p "$d"; touch "$PP_SYNC/$s/got.$n"
  sealed "$s" "$TMUX_BIN" -S "$PP_SYNC/$s/tmux" kill-session -t "=pp-$n" 2>/dev/null
  case ${3:-} in
    turns)
      printf '#!/bin/sh\nprintf "%%s\\n" "$1" >>"%s"\necho -\n' "$PP_SYNC/$s/got.$n" >"$d/turn"; chmod +x "$d/turn"
      pp "$s" agent start "$n" "$d" --turns "$d/turn" >/dev/null || die "agent $n didn't start" ;;
    reader)
      # (started as "claude", so it's taken for Claude Code)
      sealed "$s" "$TMUX_BIN" -S "$PP_SYNC/$s/tmux" new-session -d -s "pp-$n" -x 200 -y 50 -c "$d" \
        "exec env STANDIN_INBOX='pingpong --from $n inbox' bash -c 'exec -a claude python3 \"\$0\" \"\$1\"' '$(dirname "$self")/claude-standin.py' '$PP_SYNC/$s/got.$n'" || die "agent $n didn't start" ;;
    *) die "agent a|b NAME turns|reader" ;;
  esac
  i=0; until pp "$s" agents 2>/dev/null | grep -qw "$n"; do i=$((i + 1)); [ $i -lt 60 ] || die "$s doesn't see agent $n"; sleep 0.5; done
}
# an order from a to an agent on b: refused until a has heard from b who runs there
order() { i=0; until why=$(pp a order "$1" "$2" 2>&1); do i=$((i + 1)); [ $i -lt 90 ] || { bad "an order to $1 is refused: $why"; return 1; }; sleep 0.5; done; }
got() { grep -cF -- "$3" "$PP_SYNC/$1/got.$2"; }
got_one() { i=0; until [ "$(got "$1" "$2" "$3")" -ge 1 ]; do i=$((i + 1)); [ $i -lt 90 ] || return 1; sleep 0.5; done; }
# (asked one by one: "pingpong tasks" lists only those of agents that are running)
open_tasks() {
  look orders "$1" | while read -r id; do
    pp "$1" task "$id" --json | python3 -c 'import json, sys
t = json.load(sys.stdin)
if t["state"].split()[0].strip(":,") in ("given", "taken", "waiting", "blocked", "abandoned"): print(t["id"], t["agent"], t["state"], t["text"])'
  done
}

# the checks, in groups of three, each on a pair of its own at the same time (a swap that fails is only
# tried again after half a minute, so one after the other they take three times as long)
group() {
  g=$1; shift
  case $g in
    # (both windows start at once: either may be the one that says it, but only one)
    clean-up) together=1; seed() { for n in 8 7 6 5 4 3 2 1; do look old a a 20.$n boss worker "old $n"; done; look old a a 1 boss worker "still live"; } ;;
    single) seed() { look old a a 3.5 boss worker "old"; look old a a 1 boss worker "still live"; } ;;
    # (a's tasks, and a is off: b leaves them a day longer)
    other-off) sides=b; seed() { look old b a 4.5 boss worker "old"; look old b a 3.5 boss worker "still live"; } ;;
  esac
  up "$@"
  trap down EXIT
  trap 'exit 143' INT TERM
  fails=0
  ok() { echo "  ok    $1"; }
  bad() { echo "  FAIL  $1"; fails=$((fails + 1)); }
  check() {
    settle || true
    if out=$(look compare); then ok "$1: every line once on both sides, in order"; else bad "$1: lines missing, twice or out of order"; echo "$out" | sed 's/^/          /'; fi
    n=$(look resent); [ "$n" = 0 ] && ok "$1: nothing carried again" || bad "$1: $n lines carried again"
    wc -l <"$PP_SYNC/swaps" >"$PP_SYNC/mark"
  }
  case $g in 1|2|3)
    lines a 5 "from a"; lines b 5 "from b"
    check "both add lines" ;;
  esac
  case $g in
    1)
      link_down; lines a 3 "while cut, from a"; lines b 3 "while cut, from b"; link_up
      check "the link cut, both add lines, restored"
      stop a; lines b 2 "while a is closed"; start a
      check "a restarted" ;;
    2)
      touch "$PP_SYNC/lose"; lines a 2 "answer lost, from a"; lines b 2 "answer lost, from b"
      check "a swap's answer lost on the way"
      stop b; start b; lines b 2 "after b restarted"
      check "b restarted" ;;
    3)
      # (cut meanwhile: a swap between the start and the new lines would put a's cursor right by luck)
      link_down; stop b; look trim b 4 | sed 's/^/          /'; start b; lines b 3 "after the trim"; link_up
      check "b restarted with its chat.log trimmed" ;;
    turns|reader)
      # $1 has come to the agent once. (An order given after it all is waited for: they come in turn, so
      # whatever was to come again has come before it.)
      once() {
        order once "after: $1"
        got_one b once "after: $1" && ok "$g, $1: a new order arrives" || bad "$g, $1: a new order doesn't arrive"
        sleep 2
        for m in "job one" "after: $1"; do n=$(got b once "$m"); [ "$n" = 1 ] && ok "$g, $1: \"$m\" came once" || bad "$g, $1: \"$m\" came $n times"; done
      }
      # (b's chat.log emptied: nothing but what it keeps of deliveries tells it what the agent has had)
      again() { link_down; stop b; look trim b 0 >/dev/null; stop a; start b; [ -z "${1:-}" ] || agent b once "$1"; link_up; start a; }
      agent b once "$g"
      order once "job one"; got_one b once "job one" || bad "$g: the order doesn't arrive"
      again; once "windows restarted, all sent again"
      again "$g"; once "agent restarted too"
      pp a say "@all look here, and @once" >/dev/null; order once "the last one"; got_one b once "the last one" && sleep 2
      n=$(got b once "look here"); [ "$n" = 1 ] && ok "$g: a message to @all and to it by name came once" || bad "$g: a message to @all and to it by name came $n times" ;;
    clean-up|single|other-off)
      # (a window looks for what's old a minute after it starts, then every minute)
      if [ $g = other-off ]; then
        sleep 72
        [ -z "$(look notes expired)" ] && ok "$g: a's tasks are left alone at first" || bad "$g: a's tasks expired at once, though a may just be starting"
        sleep 300
      else sleep 72; fi
      [ $g = other-off ] || settle || true
      for s in $sides; do
        left=$(open_tasks $s)
        [ "$(echo "$left" | grep -c .)" = 1 ] && echo "$left" | grep -q "still live" && ok "$g: on $s only the live task is open" || { bad "$g: open on $s, where only \"still live\" should be:"; echo "$left" | sed 's/^/          /'; }
      done
      said=$(look notes expired)
      case $g in clean-up) want='^sync-[ab] to the chat: .*8 open tasks' ;; single) want='^sync-a to boss: ' ;; other-off) want='^sync-b to boss: ' ;; esac
      [ "$(echo "$said" | grep -c .)" = 1 ] && echo "$said" | grep -q "$want" && ok "$g: said once: $said" || { bad "$g: should be said once, as $want:"; echo "$said" | sed 's/^/          /'; } ;;
  esac
  exit $fails
}

# run "GROUPS" [BIN [BIN_B]]
run() {
  groups=$1; shift
  out=$(mktemp -d) || exit 2
  trap 'rm -rf "$out"' EXIT
  pids=
  for g in $groups; do "$self" group "$g" "$@" >"$out/$g" 2>&1 & pids="$pids $!"; done
  trap 'kill $pids 2>/dev/null; wait; cat "$out"/*; exit 143' INT TERM
  failed=0
  for p in $pids; do wait "$p"; failed=$((failed + $?)); done
  for g in $groups; do echo "pair $g"; cat "$out/$g"; done
  echo "sync-test: $failed failed"
  exit $failed
}

cmd=${1:-}; [ $# -gt 0 ] && shift
case "$cmd" in
  run) run "1 2 3" "$@" ;;
  once) run "turns reader" "$@" ;;
  expiry) run "clean-up single" "$@" ;;
  expiry-off) run other-off "$@" ;;
  group) group "$@" ;;
  up) up "$@"; echo "export PP_SYNC=$PP_SYNC" ;;
  a|b|tmux|cut|restore|lose|stop|start|restart|trim|settle|compare|mark|resent|swaps|agent|got|old|open|notes|down)
    [ -d "${PP_SYNC:-}/sshd" ] || die "no pair here: eval \"\$($self up)\" first (it sets PP_SYNC)" ;;
esac
case "$cmd" in
  run|once|expiry|expiry-off|group|up) ;;
  a|b) pp "$cmd" "$@" ;;
  tmux) side "${1:-}"; s=$1; shift; sealed "$s" "$TMUX_BIN" -S "$PP_SYNC/$s/tmux" "$@" ;;
  cut) link_down ;;
  restore) link_up ;;
  lose) touch "$PP_SYNC/lose" ;;
  stop) stop "${1:-}" ;;
  start) start "${1:-}" "${2:-}" ;;
  restart) stop "${1:-}"; start "${1:-}" "${2:-}" ;;
  trim) side "${1:-}"; [ ! -s "$PP_SYNC/$1/pid" ] || die "stop $1 first: its window has the lines in memory"; look trim "$1" "${2:?how many lines to keep}" ;;
  settle) settle "${1:-60}" ;;
  mark) wc -l <"$PP_SYNC/swaps" >"$PP_SYNC/mark" ;;
  compare|resent|swaps) look "$cmd" ;;
  agent) agent "${1:-}" "${2:?its name}" "${3:-}" ;;
  got) side "${1:-}"; got "$1" "${2:?its name}" "${3:?the text}" ;;
  old) side "${1:-}"; [ $# = 6 ] || die "old a|b MADE_ON DAYS FROM TO TEXT"; [ ! -s "$PP_SYNC/$1/pid" ] || die "stop $1 first"; look old "$@" ;;
  open) side "${1:-}"; open_tasks "$1" ;;
  notes) look notes "${1:?a word}" ;;
  down) down ;;
  *) sed -n '3,/^set -u/p' "$self" | sed '$d; s/^# \{0,1\}//'; exit 2 ;;
esac
