// SPDX-License-Identifier: GPL-2.0-or-later
//! `pingpong screen`: a picture of a machine's screen for an agent, kept with the chat's shared files,
//! with what's needed to turn a pixel in it into a position on the screen. This machine's screen is
//! taken here (PowerShell on Windows, the desktop portal on Linux, screencapture on a Mac); the other
//! machine's comes through the tab connected to it: a Windows one's from its Screen helper, a Linux
//! one's from its desktop's screenshot service, run over the tab (see app.rs).
use image::{Rgba, RgbaImage};
use std::path::Path;

/// A picture of a screen: its file's bytes, and the part of the screen it shows when that's known:
/// its size in pixels and its top left corner (several monitors make one screen, which can start
/// left of 0; with --area, the area's corner).
#[derive(Debug)]
pub struct Shot {
    pub bytes: Vec<u8>,
    pub ext: &'static str,
    pub screen: Option<(u32, u32, i32, i32)>,
    /// How it was taken, when that says something about its pixels.
    pub note: String,
}

/// What the helper (or this file's Windows script) says after a shot: "shot 1920x1080", and
/// " at -1920,0" when the screen's corner is known.
pub fn read_shot_result(text: &str) -> Option<(u32, u32, i32, i32)> {
    // (through the helper the line is "PP-OK shot ...")
    let rest = text.lines().find_map(|l| l.find("shot ").map(|i| l[i + 5..].trim()))?;
    let (size, at) = rest.split_once(" at ").map(|(s, a)| (s, Some(a))).unwrap_or((rest, None));
    let (w, h) = size.trim().split_once('x')?;
    let (l, t) = match at {
        Some(a) => {
            let (l, t) = a.trim().split_once(',')?;
            (l.trim().parse().ok()?, t.trim().parse().ok()?)
        }
        None => (0, 0),
    };
    Some((w.trim().parse().ok()?, h.trim().parse().ok()?, l, t))
}

/// This machine's screen, now.
pub fn local(area: Option<Area>) -> Result<Shot, String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let file = std::env::temp_dir().join("pingpong-shot.png");
        let script = format!(
            "Add-Type -AssemblyName System.Windows.Forms, System.Drawing; \
             Add-Type -Namespace W -Name U -MemberDefinition '[DllImport(\"user32.dll\")] public static extern bool SetProcessDPIAware();'; \
             [W.U]::SetProcessDPIAware() | Out-Null; \
             $b = [System.Windows.Forms.SystemInformation]::VirtualScreen; \
             $bmp = New-Object System.Drawing.Bitmap $b.Width, $b.Height; \
             $g = [System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Left, $b.Top, 0, 0, $bmp.Size); \
             $bmp.Save('{}', [System.Drawing.Imaging.ImageFormat]::Png); $g.Dispose(); $bmp.Dispose(); \
             \"shot $($b.Width)x$($b.Height) at $($b.Left),$($b.Top)\"",
            file.display()
        );
        let out = std::process::Command::new("powershell").args(["-NoProfile", "-Command", &script]).creation_flags(0x0800_0000).output().map_err(|e| format!("PowerShell can't be started ({e})"))?;
        let text = String::from_utf8_lossy(&out.stdout).to_string();
        let bytes = std::fs::read(&file).map_err(|_| format!("no picture came: {}", String::from_utf8_lossy(&out.stderr).trim()))?;
        let _ = std::fs::remove_file(&file);
        let shot = Shot { bytes, ext: "png", screen: read_shot_result(&text), note: String::new() };
        match area {
            Some(a) => crop(&shot, a),
            None => Ok(shot),
        }
    }
    #[cfg(target_os = "macos")]
    {
        let file = std::env::temp_dir().join("pingpong-shot.png");
        let out = std::process::Command::new("screencapture").args(["-x"]).arg(&file).output().map_err(|e| format!("screencapture can't be started ({e})"))?;
        let bytes = std::fs::read(&file).map_err(|_| format!("no picture came: {}", String::from_utf8_lossy(&out.stderr).trim()))?;
        let _ = std::fs::remove_file(&file);
        let shot = Shot { bytes, ext: "png", screen: None, note: "the picture is the screen at its own pixels; on a Retina screen, a point is two of them".into() };
        match area {
            Some(a) => crop(&shot, a),
            None => Ok(shot),
        }
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        linux(area)
    }
}

/// A part of the screen: x, y (its top left corner, in the screen's pixels), width, height.
pub type Area = (i32, i32, u32, u32);

/// "X,Y,W,H" (spaces allowed), as `--area` takes it.
pub fn read_area(text: &str) -> Option<Area> {
    let v: Vec<&str> = text.split(',').map(str::trim).collect();
    let [x, y, w, h] = v.as_slice() else { return None };
    let (w, h): (u32, u32) = (w.parse().ok()?, h.parse().ok()?);
    (w > 0 && h > 0).then_some((x.parse().ok()?, y.parse().ok()?, w, h))
}

/// The desktops' own screenshot services, asked in this order (each writes straight to the file it's given).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Service {
    /// Cinnamon: Screenshot(include_cursor, filename, copy_to_clipboard),
    /// ScreenshotArea(x, y, width, height, include_cursor, filename, copy_to_clipboard).
    Cinnamon,
    /// GNOME Shell: Screenshot(include_cursor, flash, filename), ScreenshotArea(x, y, width, height,
    /// flash, filename). (Newer GNOME lets only its own tools call it: then the portal is next.)
    Gnome,
}

pub const SERVICES: [Service; 2] = [Service::Cinnamon, Service::Gnome];

/// `gdbus` and its arguments for asking a service for a picture into `path` (an absolute path).
/// Each argument is GVariant text: the file name goes in quotes, so gdbus reads it as a string.
pub fn gdbus_args(service: Service, path: &str, area: Option<Area>) -> Vec<String> {
    let (dest, object, iface) = match service {
        Service::Cinnamon => ("org.cinnamon.Screenshot", "/org/cinnamon/Screenshot", "org.cinnamon.Screenshot"),
        Service::Gnome => ("org.gnome.Shell.Screenshot", "/org/gnome/Shell/Screenshot", "org.gnome.Shell.Screenshot"),
    };
    let mut args: Vec<String> = ["call", "--session", "--dest", dest, "--object-path", object, "--method"].iter().map(|a| a.to_string()).collect();
    args.push(format!("{iface}.{}", if area.is_some() { "ScreenshotArea" } else { "Screenshot" }));
    if let Some((x, y, w, h)) = area {
        args.extend([x.to_string(), y.to_string(), w.to_string(), h.to_string()]);
    }
    let file = format!("'{}'", path.replace('\\', "\\\\").replace('\'', "\\'"));
    match service {
        // include_cursor, filename, copy_to_clipboard (the same after an area's four numbers)
        Service::Cinnamon => args.extend(["false".to_string(), file, "false".to_string()]),
        // (include_cursor,) flash, filename
        Service::Gnome if area.is_some() => args.extend(["false".to_string(), file]),
        Service::Gnome => args.extend(["false".to_string(), "false".to_string(), file]),
    }
    args
}

/// A service's answer: "(true, '/tmp/x.png')" when it took the picture.
pub fn took(answer: &str) -> bool {
    answer.trim_start().starts_with("(true,")
}

/// The screenshot programs tried after the desktop's own service, before the portal: grim (sway,
/// Hyprland and the other wlroots desktops, which take an area too) and spectacle (KDE: the whole
/// screen, cut down afterwards). Each with its arguments for a picture into `path`, and whether
/// it took only the area.
pub fn tools(path: &str, area: Option<Area>) -> Vec<(&'static str, Vec<String>, bool)> {
    let mut grim = Vec::new();
    if let Some((x, y, w, h)) = area {
        grim.extend(["-g".to_string(), format!("{x},{y} {w}x{h}")]);
    }
    grim.push(path.to_string());
    let spectacle = ["-b", "-n", "-f", "-o", path].iter().map(|a| a.to_string()).collect();
    vec![("grim", grim, area.is_some()), ("spectacle", spectacle, false)]
}

/// What to install for pictures of the screen, on the desktop XDG_CURRENT_DESKTOP names.
pub fn shot_help(desktop: &str) -> String {
    let d = desktop.to_lowercase();
    if d.contains("kde") {
        "install spectacle (KDE's screenshot tool)".into()
    } else if ["sway", "hyprland", "wlroots", "river", "wayfire", "niri", "labwc"].iter().any(|w| d.contains(w)) {
        "install grim".into()
    } else {
        "install grim (sway, Hyprland and other wlroots desktops), spectacle (KDE), or python3-gi (python3-gobject on Fedora) for the desktop portal".into()
    }
}

/// A word safe in a POSIX shell, whatever it holds.
fn sh_quote(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The script run on another (Linux) machine over a tab: its screen into `path` through its
/// desktop's service, saying "PP-SHOT" when it's there, or "PP-NOSHOT" and why.
pub fn remote_linux_script(path: &str, area: Option<Area>) -> String {
    let mut out = String::from("export DBUS_SESSION_BUS_ADDRESS=\"${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/$(id -u)/bus}\"\n");
    for service in SERVICES {
        let args: Vec<String> = gdbus_args(service, path, area).iter().map(|a| sh_quote(a)).collect();
        out += &format!("out=$(gdbus {} 2>&1)\ncase \"$out\" in \"(true,\"*) echo PP-SHOT; exit 0;; esac\n", args.join(" "));
    }
    // then grim or spectacle, on the desktop's Wayland display (an ssh session has none of its own;
    // a compositor that has gone can leave its socket behind, so each is tried, newest first)
    out += "export XDG_RUNTIME_DIR=\"${XDG_RUNTIME_DIR:-/run/user/$(id -u)}\"\n";
    out += "for w in ${WAYLAND_DISPLAY:-} $(ls -t \"$XDG_RUNTIME_DIR\" 2>/dev/null | grep -E '^wayland-[0-9]+$'); do export WAYLAND_DISPLAY=\"$w\"\n";
    for (tool, args, whole_area) in tools(path, area) {
        // (spectacle takes the whole screen only: with an area asked for, it's not tried here)
        if area.is_some() && !whole_area {
            continue;
        }
        let args: Vec<String> = args.iter().map(|a| sh_quote(a)).collect();
        out += &format!("if command -v {tool} >/dev/null 2>&1 && {tool} {} >/dev/null 2>&1 && [ -s {} ]; then echo PP-SHOT; exit 0; fi\n", args.join(" "), sh_quote(path));
    }
    out += "done\n";
    out += &format!("case \"${{XDG_CURRENT_DESKTOP:-}}\" in *KDE*) help={};; *sway*|*Hyprland*|*wlroots*) help={};; *) help={};; esac\n", sh_quote(&shot_help("kde")), sh_quote(&shot_help("sway")), sh_quote(&shot_help("")));
    out += "echo \"PP-NOSHOT no Cinnamon or GNOME screenshot service answered, and no screenshot program worked ($out): $help\"\n";
    out
}

/// The command for a tab's exec: the script, by way of base64 (so the login shell there, sh or fish
/// or anything, only sees a pipe).
pub fn remote_linux_command(path: &str, area: Option<Area>) -> String {
    format!("echo {} | base64 -d | sh", crate::ssh::base64(remote_linux_script(path, area).as_bytes()))
}

/// A file name for one picture, in a folder of temporary files.
pub fn temp_name(nanos: u128) -> String {
    format!("pingpong-shot-{nanos:x}.png")
}

#[cfg(all(not(windows), not(target_os = "macos")))]
fn linux(area: Option<Area>) -> Result<Shot, String> {
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let file = std::env::temp_dir().join(temp_name(nanos));
    let path = file.display().to_string();
    let mut tried = Vec::new();
    for service in SERVICES {
        match std::process::Command::new("gdbus").args(gdbus_args(service, &path, area)).stdin(std::process::Stdio::null()).output() {
            Ok(out) if took(&String::from_utf8_lossy(&out.stdout)) => {
                let bytes = std::fs::read(&file).map_err(|e| format!("{path}: {e}"))?;
                let _ = std::fs::remove_file(&file);
                let screen = area.map(|(x, y, w, h)| (w, h, x, y));
                return Ok(Shot { bytes, ext: "png", screen, note: String::new() });
            }
            Ok(out) => tried.push(format!("{service:?}: {}", String::from_utf8_lossy(&out.stderr).trim().lines().next().unwrap_or("no"))),
            Err(e) => return Err(format!("gdbus can't be started ({e})")),
        }
    }
    let _ = std::fs::remove_file(&file);
    // then a screenshot program, when there's one
    for (tool, args, area_only) in tools(&path, area) {
        let Ok(out) = std::process::Command::new(tool).args(&args).stdin(std::process::Stdio::null()).output() else { continue };
        let bytes = std::fs::read(&file).unwrap_or_default();
        let _ = std::fs::remove_file(&file);
        if out.status.success() && !bytes.is_empty() {
            let shot = Shot { bytes, ext: "png", screen: if area_only { area.map(|(x, y, w, h)| (w, h, x, y)) } else { None }, note: String::new() };
            return match area {
                Some(a) if !area_only => crop(&shot, a),
                _ => Ok(shot),
            };
        }
        tried.push(format!("{tool}: {}", String::from_utf8_lossy(&out.stderr).trim().lines().next().unwrap_or("no picture")));
    }
    // the last resort: the desktop portal. It answers on the bus a while after it's asked, and drops
    // the request if the one asking has gone: so a small Python stays to hear the answer
    let out = std::process::Command::new("python3").args(["-c", include_str!("../assets/portal.py")]).stdin(std::process::Stdio::null()).output().map_err(|e| format!("python3 can't be started ({e})"))?;
    let found = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if !out.status.success() || found.is_empty() {
        let why = String::from_utf8_lossy(&out.stderr).trim().lines().last().unwrap_or("").to_string();
        let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
        return Err(format!("this machine's screen can't be taken: no Cinnamon or GNOME screenshot service answered and no screenshot program worked ({}), and the desktop portal didn't either ({why}). To fix it: {}", tried.join("; "), shot_help(&desktop)));
    }
    let bytes = std::fs::read(&found).map_err(|e| format!("{found}: {e}"))?;
    // (the portal saved it with the user's pictures; it's ours, and now kept with the chat's files)
    let _ = std::fs::remove_file(&found);
    let shot = Shot { bytes, ext: "png", screen: None, note: "the desktop portal gives the screen at its own pixels; with display scaling on, a position in the desktop's own units is the pixel divided by the scale".into() };
    match area {
        Some(a) => crop(&shot, a),
        None => Ok(shot),
    }
}

/// The part of a whole-screen picture that an area covers (in the screen's pixels: the picture's
/// corner is the screen's).
pub fn crop(shot: &Shot, (x, y, w, h): Area) -> Result<Shot, String> {
    let img = image::load_from_memory(&shot.bytes).map_err(|e| format!("the picture couldn't be read: {e}"))?;
    let (sw, sh, l, t) = shot.screen.unwrap_or((img.width(), img.height(), 0, 0));
    if (sw, sh) != (img.width(), img.height()) {
        return Err("the picture isn't the screen pixel for pixel, so an area can't be cut from it".into());
    }
    let (cx, cy) = (x as i64 - l as i64, y as i64 - t as i64);
    if cx < 0 || cy < 0 || cx + w as i64 > sw as i64 || cy + h as i64 > sh as i64 {
        return Err(format!("the area {w}x{h} at ({x}, {y}) isn't all on the screen ({sw}x{sh} at ({l}, {t}))"));
    }
    let part = img.crop_imm(cx as u32, cy as u32, w, h);
    let mut out = std::io::Cursor::new(Vec::new());
    part.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    Ok(Shot { bytes: out.into_inner(), ext: "png", screen: Some((w, h, x, y)), note: shot.note.clone() })
}

/// Digits and a comma, 3 by 5, for the grid's numbers (a row a byte, the low three bits, left first).
fn glyph(c: char) -> Option<[u8; 5]> {
    Some(match c {
        '0' => [0b111, 0b101, 0b101, 0b101, 0b111],
        '1' => [0b010, 0b110, 0b010, 0b010, 0b111],
        '2' => [0b111, 0b001, 0b111, 0b100, 0b111],
        '3' => [0b111, 0b001, 0b111, 0b001, 0b111],
        '4' => [0b101, 0b101, 0b111, 0b001, 0b001],
        '5' => [0b111, 0b100, 0b111, 0b001, 0b111],
        '6' => [0b111, 0b100, 0b111, 0b101, 0b111],
        '7' => [0b111, 0b001, 0b010, 0b010, 0b010],
        '8' => [0b111, 0b101, 0b111, 0b101, 0b111],
        '9' => [0b111, 0b101, 0b111, 0b001, 0b111],
        ',' => [0b000, 0b000, 0b000, 0b010, 0b100],
        '-' => [0b000, 0b000, 0b111, 0b000, 0b000],
        _ => return None,
    })
}

const SCALE: u32 = 2;

fn put(img: &mut RgbaImage, x: i64, y: i64, c: Rgba<u8>) {
    if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
        img.put_pixel(x as u32, y as u32, c);
    }
}

/// Writes `text` with its top left at (x, y), on a dark box so it reads on anything.
fn label(img: &mut RgbaImage, x: i64, y: i64, text: &str) {
    let (w, h) = (text.chars().count() as i64 * 4 * SCALE as i64 + SCALE as i64, 7 * SCALE as i64);
    for dy in 0..h {
        for dx in 0..w {
            put(img, x + dx, y + dy, Rgba([0, 0, 0, 255]));
        }
    }
    for (i, c) in text.chars().enumerate() {
        let Some(rows) = glyph(c) else { continue };
        for (r, bits) in rows.iter().enumerate() {
            for col in 0..3 {
                if bits & (0b100 >> col) != 0 {
                    for sy in 0..SCALE as i64 {
                        for sx in 0..SCALE as i64 {
                            put(img, x + SCALE as i64 + (i as i64 * 4 + col) * SCALE as i64 + sx, y + SCALE as i64 + r as i64 * SCALE as i64 + sy, Rgba([255, 255, 0, 255]));
                        }
                    }
                }
            }
        }
    }
}

/// A grid over the picture: a line every 100 pixels (a pale one beside a dark one, so it shows on
/// anything), and where the lines every 200 cross, the position written there ("400,200").
pub fn draw_grid(img: &mut RgbaImage) {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (light, dark) = (Rgba([255, 255, 255, 255]), Rgba([0, 0, 0, 255]));
    for x in (100..w).step_by(100) {
        for y in 0..h {
            put(img, x, y, light);
            put(img, x + 1, y, dark);
        }
    }
    for y in (100..h).step_by(100) {
        for x in 0..w {
            put(img, x, y, light);
            put(img, x, y + 1, dark);
        }
    }
    for y in (0..h).step_by(200) {
        for x in (0..w).step_by(200) {
            label(img, x + 3, y + 3, &format!("{x},{y}"));
        }
    }
}

/// What `pingpong screen` prints: where the picture is, its size, and how a pixel in it maps to the screen.
pub fn describe(path: &str, picture: (u32, u32), screen: Option<(u32, u32, i32, i32)>, grid: bool, note: &str) -> String {
    let (pw, ph) = picture;
    let mut out = format!("{path}\npicture: {pw}x{ph} pixels\n");
    match screen {
        Some((sw, sh, l, t)) => {
            out += &format!("shows: {sw}x{sh} pixels of the screen, from ({l}, {t})\n");
            let (sx, sy) = (sw as f64 / pw.max(1) as f64, sh as f64 / ph.max(1) as f64);
            let off = |v: i32| if v == 0 { String::new() } else if v > 0 { format!(" + {v}") } else { format!(" - {}", -v) };
            if (sx - 1.0).abs() < 0.001 && (sy - 1.0).abs() < 0.001 {
                out += &format!("a pixel (x, y) in the picture is ({}, {}) on the screen\n", format!("x{}", off(l)), format!("y{}", off(t)));
            } else {
                out += &format!("scale {sx:.3} x {sy:.3}: a pixel (x, y) in the picture is (x * {sx:.3}{}, y * {sy:.3}{}) on the screen\n", off(l), off(t));
            }
        }
        None => out += "screen: the picture is the whole screen, pixel for pixel\n",
    }
    if !note.is_empty() {
        out += &format!("({note})\n");
    }
    if grid {
        out += "grid: a line every 100 pixels; the numbers are the picture's x,y where lines every 200 cross\n";
    }
    out
}

/// Keeps a shot with the chat's files (`dir`), with a grid drawn when asked. Returns the stored name,
/// the picture's size, and the screen it shows.
pub fn keep(dir: &Path, shot: &Shot, grid: bool, machine: &str) -> Result<(String, (u32, u32)), String> {
    let img = image::load_from_memory(&shot.bytes).map_err(|e| format!("the picture couldn't be read: {e}"))?;
    let size = (img.width(), img.height());
    let name = format!("screen-{machine}.{}", if grid { "png" } else { shot.ext });
    let bytes = if grid {
        let mut rgba = img.to_rgba8();
        draw_grid(&mut rgba);
        let mut out = std::io::Cursor::new(Vec::new());
        rgba.write_to(&mut out, image::ImageFormat::Png).map_err(|e| e.to_string())?;
        out.into_inner()
    } else {
        shot.bytes.clone()
    };
    let (stored, _) = crate::chat::store_bytes(dir, &name, &bytes)?;
    Ok((stored, size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_answer_says_where_the_screen_is() {
        assert_eq!(read_shot_result("shot 1920x1080"), Some((1920, 1080, 0, 0)));
        assert_eq!(read_shot_result("shot 3840x1080 at -1920,0\r\n"), Some((3840, 1080, -1920, 0)));
        assert_eq!(read_shot_result("PP-OK shot 1536x864 at 0,0"), Some((1536, 864, 0, 0)));
        assert_eq!(read_shot_result("PP-OK shot 1536x864\r\n"), Some((1536, 864, 0, 0)));
        assert_eq!(read_shot_result("error: no screen"), None);
    }

    #[test]
    fn a_pixel_maps_to_the_screen() {
        let d = describe("/tmp/x.png", (1920, 1080), Some((1920, 1080, 0, 0)), false, "");
        assert!(d.contains("picture: 1920x1080 pixels") && d.contains("a pixel (x, y) in the picture is (x, y) on the screen"));
        let d = describe("p", (1920, 1080), Some((3840, 2160, -3840, 0)), true, "");
        assert!(d.contains("scale 2.000 x 2.000: a pixel (x, y) in the picture is (x * 2.000 - 3840, y * 2.000) on the screen"), "{d}");
        assert!(d.contains("grid: a line every 100 pixels"));
        let d = describe("p", (800, 600), Some((800, 600, 100, -50)), false, "");
        assert!(d.contains("(x + 100, y - 50)"), "{d}");
        assert!(describe("p", (10, 10), None, false, "at its own pixels").contains("(at its own pixels)"));
    }

    #[test]
    fn the_services_are_asked_in_their_own_words() {
        let words = |v: Vec<String>| v.join(" ");
        assert_eq!(
            words(gdbus_args(Service::Cinnamon, "/tmp/pingpong-shot-1.png", None)),
            "call --session --dest org.cinnamon.Screenshot --object-path /org/cinnamon/Screenshot --method org.cinnamon.Screenshot.Screenshot false '/tmp/pingpong-shot-1.png' false"
        );
        assert_eq!(
            words(gdbus_args(Service::Cinnamon, "/tmp/a.png", Some((-1920, 40, 800, 600)))),
            "call --session --dest org.cinnamon.Screenshot --object-path /org/cinnamon/Screenshot --method org.cinnamon.Screenshot.ScreenshotArea -1920 40 800 600 false '/tmp/a.png' false"
        );
        assert_eq!(
            words(gdbus_args(Service::Gnome, "/tmp/a.png", None)),
            "call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot --method org.gnome.Shell.Screenshot.Screenshot false false '/tmp/a.png'"
        );
        assert_eq!(
            words(gdbus_args(Service::Gnome, "/tmp/a.png", Some((0, 0, 10, 20)))),
            "call --session --dest org.gnome.Shell.Screenshot --object-path /org/gnome/Shell/Screenshot --method org.gnome.Shell.Screenshot.ScreenshotArea 0 0 10 20 false '/tmp/a.png'"
        );
        // a quote in a path can't end the string early
        assert!(gdbus_args(Service::Cinnamon, "/tmp/it's.png", None).contains(&r"'/tmp/it\'s.png'".to_string()));
        assert!(took("(true, '/tmp/a.png')\n") && !took("Error: GDBus.Error:org.freedesktop.DBus.Error.ServiceUnknown") && !took("(false, '')"));
        assert_eq!(read_area("10,20,300,200"), Some((10, 20, 300, 200)));
        assert_eq!(read_area(" -1920, 0, 50 ,60 "), Some((-1920, 0, 50, 60)));
        for bad in ["", "1,2,3", "1,2,3,4,5", "1,2,0,4", "a,b,c,d", "1,2,-3,4"] {
            assert_eq!(read_area(bad), None, "{bad}");
        }
        assert_eq!(temp_name(255), "pingpong-shot-ff.png");
    }

    #[test]
    fn the_other_machines_script_tries_each_service_then_says_why() {
        let script = remote_linux_script("/tmp/pingpong-shot-ff.png", Some((5, 6, 7, 8)));
        assert!(script.starts_with("export DBUS_SESSION_BUS_ADDRESS=\"${DBUS_SESSION_BUS_ADDRESS:-unix:path=/run/user/$(id -u)/bus}\"\n"));
        let cinnamon = script.find(r"'org.cinnamon.Screenshot.ScreenshotArea' '5' '6' '7' '8' 'false' ''\''/tmp/pingpong-shot-ff.png'\''' 'false'").unwrap();
        let gnome = script.find("'org.gnome.Shell.Screenshot.ScreenshotArea'").unwrap();
        assert!(cinnamon < gnome && script.matches("echo PP-SHOT; exit 0").count() == 3 && script.contains("grim '-g' '5,6 7x8'") && script.trim_end().ends_with(": $help\""));
        let command = remote_linux_command("/tmp/x.png", None);
        assert!(command.starts_with("echo ") && command.ends_with(" | base64 -d | sh"));
        assert!(!command[5..command.len() - 17].contains(|c: char| c.is_whitespace() || c == '\'' || c == '$'));
    }

    #[test]
    fn an_area_is_cut_from_a_whole_screen() {
        let mut png = std::io::Cursor::new(Vec::new());
        let mut img = RgbaImage::from_pixel(400, 300, Rgba([0, 0, 0, 255]));
        img.put_pixel(150, 120, Rgba([255, 0, 0, 255]));
        img.write_to(&mut png, image::ImageFormat::Png).unwrap();
        // a screen that starts at (-100, 0): screen (50, 120) is the picture's (150, 120)
        let shot = Shot { bytes: png.into_inner(), ext: "png", screen: Some((400, 300, -100, 0)), note: String::new() };
        let part = crop(&shot, (40, 100, 20, 30)).unwrap();
        assert_eq!(part.screen, Some((20, 30, 40, 100)));
        let back = image::load_from_memory(&part.bytes).unwrap().to_rgba8();
        assert_eq!((back.width(), back.height()), (20, 30));
        assert_eq!(back.get_pixel(10, 20), &Rgba([255, 0, 0, 255]));
        assert!(crop(&shot, (250, 0, 100, 10)).unwrap_err().contains("isn't all on the screen"));
        assert!(crop(&shot, (-200, 0, 10, 10)).is_err());
        let d = describe("p", (20, 30), part.screen, false, "");
        assert!(d.contains("shows: 20x30 pixels of the screen, from (40, 100)") && d.contains("(x + 40, y + 100)"), "{d}");
    }

    /// Takes this machine's screen for real (a desktop session is needed): cargo test -- --ignored
    #[test]
    #[ignore]
    fn this_screen_for_real() {
        let whole = local(None).unwrap();
        let img = image::load_from_memory(&whole.bytes).unwrap();
        println!("whole: {}x{} {:?} {}", img.width(), img.height(), whole.screen, whole.note);
        let part = local(Some((10, 20, 300, 200))).unwrap();
        let img = image::load_from_memory(&part.bytes).unwrap();
        println!("area: {}x{} {:?}", img.width(), img.height(), part.screen);
        assert_eq!((img.width(), img.height(), part.screen), (300, 200, Some((300, 200, 10, 20))));
    }

    #[test]
    fn the_grid_has_its_lines_and_numbers() {
        let mut img = RgbaImage::from_pixel(450, 250, Rgba([40, 80, 120, 255]));
        draw_grid(&mut img);
        let blue = Rgba([40, 80, 120, 255]);
        // lines every 100, pale then dark
        assert_eq!(img.get_pixel(100, 150), &Rgba([255, 255, 255, 255]));
        assert_eq!(img.get_pixel(101, 150), &Rgba([0, 0, 0, 255]));
        assert_eq!(img.get_pixel(150, 100), &Rgba([255, 255, 255, 255]));
        assert_eq!(img.get_pixel(150, 150), &blue);
        // a number where the lines every 200 cross: yellow on a dark box
        let lit = |x0: u32, y0: u32| (x0..x0 + 60).flat_map(|x| (y0..y0 + 14).map(move |y| (x, y))).filter(|&(x, y)| x < img.width() && y < img.height() && img.get_pixel(x, y) == &Rgba([255, 255, 0, 255])).count();
        assert!(lit(203, 203) > 20 && lit(3, 3) > 10 && lit(403, 203) > 20);
        assert_eq!(lit(303, 103), 0);
        // a small picture comes to no harm
        let mut tiny = RgbaImage::new(5, 5);
        draw_grid(&mut tiny);
        assert_eq!(glyph('7').map(|g| g[0]), Some(0b111));
        assert!(glyph('x').is_none());
    }

    #[test]
    fn a_shot_is_kept_with_the_chats_files() {
        let dir = std::env::temp_dir().join(format!("pingpong-test-shot-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut png = std::io::Cursor::new(Vec::new());
        RgbaImage::from_pixel(300, 200, Rgba([1, 2, 3, 255])).write_to(&mut png, image::ImageFormat::Png).unwrap();
        let shot = Shot { bytes: png.into_inner(), ext: "png", screen: None, note: String::new() };
        let (plain, size) = keep(&dir, &shot, false, "desk").unwrap();
        assert_eq!(size, (300, 200));
        assert!(plain.ends_with("-screen-desk.png"));
        assert_eq!(std::fs::read(dir.join(&plain)).unwrap(), shot.bytes);
        let (gridded, _) = keep(&dir, &shot, true, "desk").unwrap();
        let back = image::load_from_memory(&std::fs::read(dir.join(&gridded)).unwrap()).unwrap().to_rgba8();
        assert_eq!(back.get_pixel(100, 150), &Rgba([255, 255, 255, 255]));
        assert!(keep(&dir, &Shot { bytes: b"not a picture".to_vec(), ext: "png", screen: None, note: String::new() }, false, "desk").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn grim_and_spectacle_come_after_the_services() {
        let t = tools("/tmp/a.png", Some((10, 20, 300, 200)));
        assert_eq!((t[0].0, t[0].1.join(" "), t[0].2), ("grim", "-g 10,20 300x200 /tmp/a.png".to_string(), true));
        assert_eq!((t[1].0, t[1].1.join(" "), t[1].2), ("spectacle", "-b -n -f -o /tmp/a.png".to_string(), false));
        assert_eq!(tools("/tmp/a.png", None)[0].1, vec!["/tmp/a.png"]);
        assert_eq!(shot_help("KDE"), "install spectacle (KDE's screenshot tool)");
        assert_eq!(shot_help("sway"), "install grim");
        assert!(shot_help("X-Cinnamon").contains("python3-gi"));
        let whole = remote_linux_script("/tmp/a.png", None);
        assert!(whole.contains("command -v grim") && whole.contains("command -v spectacle") && whole.contains("PP-NOSHOT"));
        #[cfg(unix)]
        for script in [&whole, &remote_linux_script("/tmp/a b'c.png", Some((1, 2, 3, 4)))] {
            let checked = std::process::Command::new("sh").args(["-n", "-c", script]).output().unwrap();
            assert!(checked.status.success(), "{}", String::from_utf8_lossy(&checked.stderr));
        }
        // (with an area, spectacle, which takes the whole screen only, isn't tried)
        assert!(!remote_linux_script("/tmp/a.png", Some((0, 0, 5, 5))).contains("spectacle -b"));
    }
}
