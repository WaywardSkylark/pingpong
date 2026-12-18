#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-2.0-or-later
"""A stand-in for Claude Code in a tmux pane, for the smoke test: it draws what pingpong reads from
Claude Code's screen (the prompt between two rules, the dim suggestion of the last line, the busy line
with "esc to interrupt", a dialog), so the paths pingpong takes for Claude Code run end to end.

    exec -a claude python3 scripts/claude-standin.py TYPED_FILE

(started as "claude", so tmux names the pane's program as Claude Code's). Each line entered is
appended to TYPED_FILE, marked with what the stand-in was doing when it came:
    LINE            at the ready prompt (where pingpong should type)
    BUSY: LINE      while it was working (pingpong should have waited)
    DIALOG: LINE    while a dialog was up (pingpong should have waited)
    INBOX: LINE     a message read with $STANDIN_INBOX (a shell command: pingpong inbox, as this
                    agent), run when pingpong's "run pingpong inbox" note comes
Lines it acts on, as a test types them (anywhere in the line):
    standin: busy N     works for N seconds (Esc stops it, as pingpong stop does)
    standin: dialog     puts up a "Do you want to proceed?" dialog until Enter or Esc
"""
import os, re, select, subprocess, sys, termios, time, tty

typed_file = sys.argv[1]
RULE = "─" * 60
state = "ready"          # ready | busy | dialog
busy_until = 0.0
busy_from = 0.0
buf = ""
last = ""                # the dim suggestion: the last line entered
said = []                # what the stand-in answered, shown above the prompt


def log(line):
    with open(typed_file, "a") as f:
        f.write(line + "\n")


def draw():
    rows = os.get_terminal_size().lines
    out = said[-(rows - 8):] + [""]
    if state == "dialog":
        out += [RULE, " Do you want to proceed?", "", " ❯ 1. Yes", "   2. No", "", " Enter to confirm · Esc to cancel"]
    else:
        if state == "busy":
            out.append(f"✻ Working… ({int(time.time() - busy_from)}s · ↓ 1.2k tokens)")
            out.append("")
        prompt = buf if buf or state == "busy" else (f"\x1b[2m{last}\x1b[0m" if last else "")
        out += [f"\x1b[38;5;244m{RULE}\x1b[39m", f"❯ {prompt}", f"\x1b[38;5;244m{RULE}\x1b[39m",
                # (Claude Code says "esc to interrupt" here, under the box, while it works)
                "  ⏵⏵ bypass permissions on (shift+tab to cycle)" + (" · esc to interrupt" if state == "busy" else "")]
    sys.stdout.write("\x1b[H\x1b[2J" + "\r\n".join(out))
    sys.stdout.flush()


def enter():
    global buf, last, state, busy_from, busy_until
    line, buf = buf.strip(), ""
    if not line:
        return
    if state == "busy":
        log("BUSY: " + line)
        return
    log(line)
    last = line
    said.append("● got: " + line)
    act(line)
    # (pingpong's note that messages wait: run the inbox command, as Claude Code would, and act on
    # each message it gives)
    if "run pingpong inbox" in line and os.environ.get("STANDIN_INBOX"):
        # (a moment first, as Claude Code takes: pingpong notes that it has told the agent only once
        # the note is typed and checked, and a read before that leaves the note counted, so the next
        # message waits a minute; reported to onix, 1 Dec)
        draw()
        time.sleep(2)
        got = subprocess.run(["sh", "-c", os.environ["STANDIN_INBOX"]], capture_output=True, text=True, timeout=30).stdout
        for m in got.splitlines():
            if m.startswith("[chat"):
                log("INBOX: " + m)
                said.append("● read: " + m)
                act(m)


def act(line):
    global state, busy_from, busy_until
    if state != "ready":
        return
    # (anywhere in the line: pingpong types a message with who it's from before it)
    busy = re.search(r"standin: busy (\d+)", line)
    if busy:
        state, busy_from, busy_until = "busy", time.time(), time.time() + int(busy.group(1))
    elif "standin: dialog" in line:
        state = "dialog"


def key(k):
    global buf, state
    if state == "dialog":
        # (anything typed at a dialog is a mistake pingpong made: written down, and the dialog stays
        # until Enter or Esc, as Claude Code's does)
        if k in ("\r", "\n", "\x1b"):
            if buf.strip():
                log("DIALOG: " + buf.strip())
            buf, state = "", "ready"
            said.append("● dialog answered" if k != "\x1b" else "● dialog cancelled")
        elif k.isprintable():
            buf += k
        return
    if k in ("\r", "\n"):
        enter()
    elif k == "\x1b":
        if state == "busy":
            state = "ready"
            said.append("⎿ Interrupted by user")
    elif k in ("\x7f", "\x08"):
        buf = buf[:-1]
    elif k.isprintable():
        buf += k


def main():
    global state
    fd = sys.stdin.fileno()
    old = termios.tcgetattr(fd)
    tty.setraw(fd)
    try:
        draw()
        while True:
            r, _, _ = select.select([fd], [], [], 1.0)
            if state == "busy" and time.time() >= busy_until:
                state = "ready"
                said.append("● done")
            if r:
                data = os.read(fd, 4096).decode("utf-8", "replace")
                if not data:
                    return
                i = 0
                while i < len(data):
                    # an escape sequence (an arrow key) is skipped whole; a lone ESC is Esc
                    if data[i] == "\x1b" and i + 1 < len(data) and data[i + 1] in "[O":
                        i += 2
                        while i < len(data) and not ("@" <= data[i] <= "~"):
                            i += 1
                        i += 1
                        continue
                    if data[i] == "\x03":
                        return
                    key(data[i])
                    i += 1
            draw()
    finally:
        termios.tcsetattr(fd, termios.TCSADRAIN, old)


main()
