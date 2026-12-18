// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong input`: an agent's mouse and keyboard on a (Linux) machine, to go with `pingpong screen`.
//!
//! Off unless that machine's Settings turn it on, and refused while someone is using the machine: its
//! desktop's idle time (Cinnamon's or GNOME's idle monitor, or xprintidle on X11) must be a minute or
//! more, unless the last input was this command's own. Everything is done by one shell script, run
//! here or, over a tab, on the other machine: ydotool on Wayland, xdotool on X11.

/// A mouse button.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// One thing to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// The pointer to X,Y (the screen's pixels, as `pingpong screen` gives them).
    Move(i32, i32),
    /// A click, where the pointer is or at X,Y first; twice for a double click.
    Click(Option<(i32, i32)>, Button, bool),
    /// Text typed as it is.
    Type(String),
    /// One key or combination: ctrl+s, enter, alt+f4.
    Key(Vec<String>),
    /// The wheel: positive goes down the page, negative up.
    Scroll(i32),
}

/// How long the machine must have been left alone (no input but ours) before anything is done.
pub const IDLE_SECONDS: u64 = 60;

/// How long pingpong's own window ignores clicks and keys after pingpong input last acted on its
/// machine: so an agent can't press the window's own buttons (an answer, Run, a setting). The stamp
/// is renewed before and after every action, and typing is kept short enough to fit.
pub const LOCK_SECONDS: u64 = 30;
pub const TYPE_CHARS: usize = 500;

/// The programs that mean a password or permission dialog may be on the screen: nothing is done
/// while one runs (sudo too: its askpass, or sudoplz's zenity, can be asking).
pub const DIALOG_PROGRAMS: [&str; 9] = ["pkexec", "sudo", "sudoplz", "zenity", "ssh-askpass", "ksshaskpass", "lxqt-sudo", "gksudo", "polkit-agent-helper-1"];

/// The stamp pingpong input leaves on this machine (in XDG_RUNTIME_DIR, as the script has it).
pub fn stamp_path() -> Option<std::path::PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").map(std::path::PathBuf::from)?;
    Some(dir.join("pingpong-input-stamp"))
}

/// Whether pingpong input has acted here within LOCK_SECONDS (on Linux; elsewhere it never does).
pub fn acting_now() -> bool {
    if !cfg!(target_os = "linux") {
        return false;
    }
    let age = stamp_path().and_then(|p| std::fs::metadata(p).ok()).and_then(|m| m.modified().ok()).and_then(|t| t.elapsed().ok());
    locked(age)
}

pub fn locked(age: Option<std::time::Duration>) -> bool {
    age.is_some_and(|a| a.as_secs() < LOCK_SECONDS)
}

/// Takes out what a person does with the window (presses, keys, text, pastes), keeping the rest
/// (the pointer's position, scrolling, focus...). Returns whether anything was taken.
pub fn drop_input(events: &mut Vec<egui::Event>) -> bool {
    let before = events.len();
    events.retain(|e| !matches!(e, egui::Event::PointerButton { .. } | egui::Event::Key { .. } | egui::Event::Text(_) | egui::Event::Paste(_) | egui::Event::Copy | egui::Event::Cut | egui::Event::Touch { .. } | egui::Event::Ime(_)));
    events.len() != before
}

pub const USAGE: &str = "pingpong input [--on MACHINE] ACTION...: move X,Y | click [X,Y] [right|middle|double] | key COMBO (ctrl+s, enter, alt+tab...) | scroll N (down; -N up) | type TEXT... (the rest of the line). Positions are the screen's pixels, as pingpong screen gives them.";

/// The keys a combination can name, with their Linux key codes (for ydotool) and X keysyms (for xdotool).
const KEYS: &[(&str, u16, &str)] = &[
    ("ctrl", 29, "ctrl"), ("shift", 42, "shift"), ("alt", 56, "alt"), ("super", 125, "super"),
    ("enter", 28, "Return"), ("return", 28, "Return"), ("tab", 15, "Tab"), ("esc", 1, "Escape"), ("escape", 1, "Escape"),
    ("backspace", 14, "BackSpace"), ("delete", 111, "Delete"), ("insert", 110, "Insert"), ("space", 57, "space"),
    ("up", 103, "Up"), ("down", 108, "Down"), ("left", 105, "Left"), ("right", 106, "Right"),
    ("home", 102, "Home"), ("end", 107, "End"), ("pageup", 104, "Prior"), ("pagedown", 109, "Next"),
    ("f1", 59, "F1"), ("f2", 60, "F2"), ("f3", 61, "F3"), ("f4", 62, "F4"), ("f5", 63, "F5"), ("f6", 64, "F6"),
    ("f7", 65, "F7"), ("f8", 66, "F8"), ("f9", 67, "F9"), ("f10", 68, "F10"), ("f11", 87, "F11"), ("f12", 88, "F12"),
    ("minus", 12, "minus"), ("equal", 13, "equal"), ("comma", 51, "comma"), ("period", 52, "period"), ("slash", 53, "slash"),
    ("1", 2, "1"), ("2", 3, "2"), ("3", 4, "3"), ("4", 5, "4"), ("5", 6, "5"), ("6", 7, "6"), ("7", 8, "7"), ("8", 9, "8"), ("9", 10, "9"), ("0", 11, "0"),
    ("q", 16, "q"), ("w", 17, "w"), ("e", 18, "e"), ("r", 19, "r"), ("t", 20, "t"), ("y", 21, "y"), ("u", 22, "u"), ("i", 23, "i"), ("o", 24, "o"), ("p", 25, "p"),
    ("a", 30, "a"), ("s", 31, "s"), ("d", 32, "d"), ("f", 33, "f"), ("g", 34, "g"), ("h", 35, "h"), ("j", 36, "j"), ("k", 37, "k"), ("l", 38, "l"),
    ("z", 44, "z"), ("x", 45, "x"), ("c", 46, "c"), ("v", 47, "v"), ("b", 48, "b"), ("n", 49, "n"), ("m", 50, "m"),
];

fn key(name: &str) -> Option<&'static (&'static str, u16, &'static str)> {
    let name = name.to_lowercase();
    let name = match name.as_str() {
        "control" => "ctrl",
        "win" | "meta" | "cmd" => "super",
        "del" => "delete",
        "pgup" => "pageup",
        "pgdn" => "pagedown",
        other => other,
    };
    KEYS.iter().find(|k| k.0 == name)
}

fn point(word: &str) -> Option<(i32, i32)> {
    let (x, y) = word.split_once(',')?;
    let (x, y) = (x.trim().parse::<i32>().ok()?, y.trim().parse::<i32>().ok()?);
    (x >= 0 && y >= 0 && x < 20_000 && y < 20_000).then_some((x, y))
}

/// The actions in `words` (what follows `pingpong input`).
pub fn parse(words: &[String]) -> Result<Vec<Action>, String> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let word = words[i].to_lowercase();
        i += 1;
        match word.as_str() {
            "move" => {
                let at = words.get(i).and_then(|w| point(w)).ok_or("move wants X,Y (the screen's pixels)")?;
                i += 1;
                out.push(Action::Move(at.0, at.1));
            }
            "click" | "rightclick" | "doubleclick" => {
                let at = words.get(i).and_then(|w| point(w));
                if at.is_some() {
                    i += 1;
                }
                let (mut button, mut double) = (if word == "rightclick" { Button::Right } else { Button::Left }, word == "doubleclick");
                while let Some(w) = words.get(i).map(|w| w.to_lowercase()) {
                    match w.as_str() {
                        "right" => button = Button::Right,
                        "middle" => button = Button::Middle,
                        "left" => button = Button::Left,
                        "double" => double = true,
                        _ => break,
                    }
                    i += 1;
                }
                out.push(Action::Click(at, button, double));
            }
            "key" | "keys" | "press" => {
                let combo = words.get(i).ok_or("key wants a key or a combination, like ctrl+s or enter")?;
                i += 1;
                let parts: Vec<String> = combo.split('+').map(|k| k.trim().to_string()).collect();
                if let Some(bad) = parts.iter().find(|k| key(k).is_none()) {
                    return Err(format!("no key called \"{bad}\": keys are letters, digits, f1 to f12, ctrl, shift, alt, super, enter, tab, esc, backspace, delete, space, the arrows (up down left right), home, end, pageup, pagedown, and a few marks (minus comma period slash)"));
                }
                out.push(Action::Key(parts));
            }
            "scroll" => {
                let n = words.get(i).and_then(|w| w.parse::<i32>().ok()).filter(|n| *n != 0 && n.abs() <= 50).ok_or("scroll wants a number of steps: positive goes down, negative up (50 at most)")?;
                i += 1;
                out.push(Action::Scroll(n));
            }
            "type" => {
                let text = words[i..].join(" ");
                if text.is_empty() {
                    return Err("type wants the text after it".into());
                }
                if text.chars().count() > TYPE_CHARS {
                    return Err(format!("type takes {TYPE_CHARS} characters at a time at most"));
                }
                out.push(Action::Type(text));
                i = words.len();
            }
            _ => return Err(format!("\"{}\" isn't something pingpong input does. {USAGE}", words[i - 1])),
        }
    }
    if out.is_empty() {
        return Err(USAGE.into());
    }
    if out.len() > 20 {
        return Err("20 actions at most in one go: take a picture of the screen between them".into());
    }
    Ok(out)
}

/// The actions in a few words, for the chat's record.
pub fn summary(actions: &[Action]) -> String {
    actions
        .iter()
        .map(|a| match a {
            Action::Move(x, y) => format!("move {x},{y}"),
            Action::Click(at, b, double) => format!("{}{}click{}", if *double { "double " } else { "" }, match b { Button::Left => "", Button::Right => "right ", Button::Middle => "middle " }, at.map(|(x, y)| format!(" {x},{y}")).unwrap_or_default()),
            Action::Type(t) => format!("type {} characters", t.chars().count()),
            Action::Key(k) => format!("key {}", k.join("+")),
            Action::Scroll(n) => format!("scroll {n}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A word safe in a POSIX shell, whatever it holds.
fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The script that does `actions` on the machine it runs on, saying "PP-INPUT" and what it did, or
/// "PP-NOINPUT" and why nothing was done. `setting_file`: on another machine, its pingpong's settings,
/// which must turn input on there (here, the window has looked already).
pub fn script(actions: &[Action], setting_file: Option<&str>) -> String {
    let mut s = String::from("set -u\nexport XDG_RUNTIME_DIR=\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"\nexport DBUS_SESSION_BUS_ADDRESS=\"${DBUS_SESSION_BUS_ADDRESS:-unix:path=$XDG_RUNTIME_DIR/bus}\"\nno() { echo \"PP-NOINPUT $*\"; exit 0; }\n");
    if let Some(file) = setting_file {
        s += &format!("grep -q '^input_control = true' {file} 2>/dev/null || no \"the mouse and keyboard are off on this machine: its pingpong's Settings > This machine turns them on, there (they're off unless the person turns them on)\"\n");
    }
    // who's at it: the desktop's idle time in milliseconds (an input of ours restarts it too: our last
    // one is kept as the stamp's time, so a pause that began with ours is no one's)
    s += &format!(
        r#"idle=""
for m in "org.cinnamon.Muffin.IdleMonitor /org/cinnamon/Muffin/IdleMonitor/Core" "org.gnome.Mutter.IdleMonitor /org/gnome/Mutter/IdleMonitor/Core"; do
  set -- $m
  out=$(gdbus call --session --dest "$1" --object-path "$2" --method "$1.GetIdletime" 2>/dev/null) || continue
  idle=$(echo "$out" | sed -n 's/.*uint64 \([0-9][0-9]*\).*/\1/p'); [ -n "$idle" ] && break
done
if [ -z "$idle" ] && [ -n "${{DISPLAY:-}}" ] && command -v xprintidle >/dev/null 2>&1; then idle=$(xprintidle 2>/dev/null); fi
[ -n "$idle" ] || no "pingpong can't tell whether someone is using this machine (no Cinnamon or GNOME idle monitor answered, and on X11 xprintidle isn't installed), so it does nothing"
stamp="$XDG_RUNTIME_DIR/pingpong-input-stamp"
s=$((idle / 1000))
if [ "$s" -lt {IDLE_SECONDS} ]; then
  ours=no
  if [ -f "$stamp" ]; then age=$(( $(date +%s) - $(stat -c %Y "$stamp") )); [ $((s + 1)) -ge "$age" ] && ours=yes; fi
  [ "$ours" = yes ] || no "someone is using this machine (its last input was $s s ago, and not pingpong's), so nothing was done: it waits until the machine has been left alone for {IDLE_SECONDS} s"
fi
"#
    );
    // no password or permission dialog that could be on the screen
    s += &format!("for p in {}; do pgrep -x \"$p\" >/dev/null 2>&1 && no \"$p is running, so a password or permission dialog may be on the screen: pingpong input does nothing while one could be (try again when it's gone)\"; done\n", DIALOG_PROGRAMS.join(" "));
    // the way in: xdotool on X11, ydotool (with its daemon) on Wayland, on the desktop's own display
    s += r#"tool=""
if [ -n "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ] && command -v xdotool >/dev/null 2>&1; then tool=x
else
  for w in ${WAYLAND_DISPLAY:-} $(ls -t "$XDG_RUNTIME_DIR" 2>/dev/null | grep -E '^wayland-[0-9]+$'); do export WAYLAND_DISPLAY="$w"; break; done
  if command -v ydotool >/dev/null 2>&1 && ydotool mousemove -x 0 -y 0 >/dev/null 2>&1; then tool=y
  elif [ -n "${DISPLAY:-}" ] && command -v xdotool >/dev/null 2>&1; then tool=x; fi
fi
[ -n "$tool" ] || no "there's no way to move the mouse here: on Wayland, ydotool with its daemon running (sudo pacman -S ydotool, or sudo apt install ydotool; then systemctl --user enable --now ydotool), on X11 xdotool"
# ydotool moves are relative (and an absolute one lands wrong where the pointer accelerates): to the
# top left corner, then in steps small enough to move one for one
to() {
  if [ "$tool" = x ]; then xdotool mousemove "$1" "$2"; return; fi
  ydotool mousemove -x -20000 -y -20000 >/dev/null
  n=$1; while [ "$n" -gt 0 ]; do d=$((n < 5 ? n : 5)); ydotool mousemove -x "$d" -y 0 >/dev/null; n=$((n - d)); done
  n=$2; while [ "$n" -gt 0 ]; do d=$((n < 5 ? n : 5)); ydotool mousemove -x 0 -y "$d" >/dev/null; n=$((n - d)); done
}
# never on pingpong's own window or a password dialog: on X11 the window focused and the one under the
# pointer are looked at before each step (Wayland doesn't say: there pingpong's window shuts itself
# while the stamp is fresh, and the dialogs' programs were looked for above)
guard() {
  touch "$stamp"
  [ "$tool" = x ] || return 0
  for w in "$(xdotool getwindowfocus getwindowname 2>/dev/null)" "$(xdotool getmouselocation --shell 2>/dev/null | sed -n 's/^WINDOW=//p' | xargs -r xdotool getwindowname 2>/dev/null)"; do
    case "$w" in *pingpong*|*Authenticat*|*uthenticat*|*olkit*|*sudo*|*assword*) no "the window there is \"$w\": pingpong input never acts on pingpong's own window or on a password dialog";; esac
  done
}
"#;
    for a in actions {
        s += &match a {
            Action::Move(x, y) => format!("guard; to {x} {y}\n"),
            Action::Click(at, button, double) => {
                let (x_button, y_code) = match button {
                    Button::Left => (1, "0xC0"),
                    Button::Right => (3, "0xC1"),
                    Button::Middle => (2, "0xC2"),
                };
                let times = if *double { 2 } else { 1 };
                let go = at.map(|(x, y)| format!("to {x} {y}; ")).unwrap_or_default();
                let go = format!("guard; {go}guard; ");
                format!("{go}if [ \"$tool\" = x ]; then xdotool click --repeat {times} {x_button}; else ydotool click{} {y_code}{}; fi\n", if *double { " -r 2" } else { "" }, "")
            }
            Action::Type(text) => format!("guard; if [ \"$tool\" = x ]; then xdotool type --delay 12 -- {q}; else ydotool type -- {q} >/dev/null; fi\n", q = sh_quote(text)),
            Action::Key(parts) => {
                let ks: Vec<_> = parts.iter().filter_map(|k| key(k)).collect();
                let x = ks.iter().map(|k| k.2).collect::<Vec<_>>().join("+");
                let downs = ks.iter().map(|k| format!("{}:1", k.1));
                let ups = ks.iter().rev().map(|k| format!("{}:0", k.1));
                let y = downs.chain(ups).collect::<Vec<_>>().join(" ");
                format!("guard; if [ \"$tool\" = x ]; then xdotool key {x}; else ydotool key {y} >/dev/null; fi\n")
            }
            Action::Scroll(n) => format!("guard; if [ \"$tool\" = x ]; then xdotool click --repeat {} {}; else ydotool mousemove --wheel -x 0 -y {} >/dev/null; fi\n", n.abs(), if *n > 0 { 5 } else { 4 }, -n),
        };
    }
    s += &format!("touch \"$stamp\"\necho \"PP-INPUT done with $([ \"$tool\" = x ] && echo xdotool || echo ydotool): {}\"\n", summary(actions).replace('"', "'"));
    s
}

/// The command for a tab's exec: the script, by way of base64 (so the login shell there only sees a pipe).
pub fn remote_command(actions: &[Action]) -> String {
    let script = script(actions, Some("\"${XDG_CONFIG_HOME:-$HOME/.config}/pingpong/hosts.toml\""));
    format!("echo {} | base64 -d | sh", crate::ssh::base64(script.as_bytes()))
}

/// The script's answer: Ok with what was done, or Err with why not.
pub fn answer(out: &str) -> Result<String, String> {
    if let Some(i) = out.find("PP-INPUT ") {
        return Ok(format!("{}\n", out[i + 9..].lines().next().unwrap_or("").trim()));
    }
    if let Some(i) = out.find("PP-NOINPUT ") {
        return Err(out[i + 11..].lines().next().unwrap_or("").trim().to_string());
    }
    Err(format!("the mouse and keyboard there didn't answer: {}", out.trim().lines().last().unwrap_or("nothing came back")))
}

/// Runs the script here (on Linux).
pub fn local(actions: &[Action]) -> Result<String, String> {
    let out = std::process::Command::new("sh").args(["-c", &script(actions, None)]).stdin(std::process::Stdio::null()).output().map_err(|e| format!("sh can't be started ({e})"))?;
    answer(&format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(s: &str) -> Vec<String> {
        s.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn the_window_takes_no_clicks_or_keys_while_input_acts() {
        use std::time::Duration;
        assert!(locked(Some(Duration::from_secs(3))) && !locked(Some(Duration::from_secs(LOCK_SECONDS))) && !locked(None));
        let mut events = vec![
            egui::Event::PointerMoved(egui::pos2(1.0, 1.0)),
            egui::Event::PointerButton { pos: egui::pos2(1.0, 1.0), button: egui::PointerButton::Primary, pressed: true, modifiers: Default::default() },
            egui::Event::Key { key: egui::Key::Enter, physical_key: None, pressed: true, repeat: false, modifiers: Default::default() },
            egui::Event::Text("y".into()),
            egui::Event::WindowFocused(true),
        ];
        assert!(drop_input(&mut events));
        assert_eq!(events.len(), 2, "the pointer's position and the focus stay: {events:?}");
        assert!(!drop_input(&mut events));
        assert!(parse(&["type".to_string(), "x".repeat(TYPE_CHARS + 1)]).is_err());
    }

    #[test]
    fn actions_are_read_from_the_words() {
        assert_eq!(
            parse(&words("click 400,300 move 10,20 click right key ctrl+s scroll -3 doubleclick 5,6 type hello  there")).unwrap(),
            vec![
                Action::Click(Some((400, 300)), Button::Left, false),
                Action::Move(10, 20),
                Action::Click(None, Button::Right, false),
                Action::Key(vec!["ctrl".into(), "s".into()]),
                Action::Scroll(-3),
                Action::Click(Some((5, 6)), Button::Left, true),
                Action::Type("hello  there".into()),
            ]
        );
        for bad in ["", "move", "move 1", "move -1,2", "key ctrl+banana", "scroll 0", "scroll x", "type", "wave 1,2"] {
            assert!(parse(&words(bad).into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>()).is_err(), "{bad}");
        }
        assert_eq!(summary(&parse(&words("click 1,2 right key alt+f4 type ab")).unwrap()), "right click 1,2, key alt+f4, type 2 characters");
    }

    /// The script, run with stand-ins for gdbus (saying how long the desktop has been idle), ydotool
    /// and xdotool (writing down what they're asked): no screen is touched.
    #[cfg(unix)]
    #[test]
    fn the_script_waits_for_an_idle_machine_and_drives_the_tool() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("pp-input-{}", std::process::id()));
        let (bin, run) = (dir.join("bin"), dir.join("run"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&run).unwrap();
        let tool = |name: &str, body: &str| {
            std::fs::write(bin.join(name), format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(bin.join(name), std::fs::Permissions::from_mode(0o755)).unwrap();
        };
        tool("gdbus", &format!("cat {}", dir.join("idle").display()));
        tool("ydotool", &format!("echo \"ydotool $*\" >> {}", dir.join("log").display()));
        // (xdotool says the window's name is what the "window" file holds; pgrep finds what "running" lists)
        tool("xdotool", &format!("case \"$1\" in getwindowfocus|getwindowname) cat {w} 2>/dev/null;; getmouselocation) echo WINDOW=5;; *) echo \"xdotool $*\" >> {log};; esac", w = dir.join("window").display(), log = dir.join("log").display()));
        tool("pgrep", &format!("grep -qx \"$2\" {} 2>/dev/null", dir.join("running").display()));
        let go = |actions: &str, idle_ms: u64, x11: bool, setting: Option<&str>| {
            std::fs::write(dir.join("idle"), format!("(uint64 {idle_ms},)\n")).unwrap();
            let _ = std::fs::remove_file(dir.join("log"));
            let file = setting.map(|text| {
                std::fs::write(dir.join("hosts.toml"), text).unwrap();
                dir.join("hosts.toml").display().to_string()
            });
            let mut c = std::process::Command::new("sh");
            c.args(["-c", &script(&parse(&words(actions)).unwrap(), file.as_deref())]);
            c.env("PATH", format!("{}:/usr/bin:/bin", bin.display())).env("XDG_RUNTIME_DIR", &run).env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY");
            if x11 {
                c.env("DISPLAY", ":77");
            }
            let out = c.output().unwrap();
            (answer(&String::from_utf8_lossy(&out.stdout)), std::fs::read_to_string(dir.join("log")).unwrap_or_default())
        };
        // someone at it: nothing is done
        let (said, log) = go("click 10,10", 3_000, false, None);
        assert!(said.unwrap_err().contains("someone is using this machine") && log.is_empty());
        // left alone: ydotool, from the corner, one for one; the key down and up again
        let (said, log) = go("click 12,6 key ctrl+s", 120_000, false, None);
        assert!(said.unwrap().contains("ydotool"), "{log}");
        let moves: Vec<&str> = log.lines().filter(|l| l.starts_with("ydotool mousemove") && !l.contains("-x 0 -y 0")).collect();
        assert_eq!(moves, ["ydotool mousemove -x -20000 -y -20000", "ydotool mousemove -x 5 -y 0", "ydotool mousemove -x 5 -y 0", "ydotool mousemove -x 2 -y 0", "ydotool mousemove -x 0 -y 5", "ydotool mousemove -x 0 -y 1"]);
        assert!(log.contains("ydotool click 0xC0") && log.contains("ydotool key 29:1 31:1 31:0 29:0"), "{log}");
        // straight after our own input the machine isn't idle, but the input was ours: it goes on
        let (said, _) = go("scroll 2", 500, false, None);
        assert!(said.is_ok());
        // X11: xdotool, and what's typed is passed as it is
        let (said, log) = go("type it's $HOME", 120_000, true, None);
        assert!(said.unwrap().contains("xdotool") && log.contains("xdotool type --delay 12 -- it's $HOME"), "{log}");
        // another machine's setting decides there
        let (said, log) = go("click", 120_000, false, Some("[settings]\ninput_control = false\n"));
        assert!(said.unwrap_err().contains("off on this machine") && log.is_empty());
        assert!(go("click", 120_000, false, Some("[settings]\ninput_control = true\n")).0.is_ok());
        // a password dialog's program running: nothing is done
        std::fs::write(dir.join("running"), "zenity\n").unwrap();
        let (said, log) = go("click 1,1", 120_000, false, None);
        assert!(said.unwrap_err().contains("zenity is running") && log.is_empty());
        std::fs::write(dir.join("running"), "").unwrap();
        // on X11, never pingpong's own window or an authentication dialog, focused or under the pointer
        for name in ["pingpong", "pingpong STAGING (a test window: not your real chat)", "Authentication Required", "sudo password"] {
            std::fs::write(dir.join("window"), format!("{name}\n")).unwrap();
            let (said, log) = go("click 3,3", 120_000, true, None);
            assert!(said.unwrap_err().contains("never acts on pingpong's own window"), "{name}");
            assert!(!log.contains("click"), "{name}: {log}");
        }
        std::fs::write(dir.join("window"), "Terminal\n").unwrap();
        assert!(go("click 3,3", 120_000, true, None).0.is_ok());
        // no idle monitor: no input
        std::fs::write(bin.join("gdbus"), "#!/bin/sh\nexit 1\n").unwrap();
        let (said, log) = go("click", 0, false, None);
        assert!(said.unwrap_err().contains("can't tell whether someone is using") && log.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
