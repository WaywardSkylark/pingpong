// SPDX-License-Identifier: GPL-2.0-or-later
// no console window behind the app on Windows
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

/// A window program has no console on Windows: borrow the one it was started from, so the
/// `pingpong` commands can print there. (Output sent to a pipe or a file works without this.)
#[cfg(windows)]
fn attach_console() {
    unsafe extern "system" {
        fn AttachConsole(process: u32) -> i32;
    }
    // u32::MAX: the parent's console
    unsafe {
        AttachConsole(u32::MAX);
    }
}

/// The window's icon: a bat and a ball (assets/icon.rgba is 64 by 64, made by assets/icon.py).
fn icon() -> egui::IconData {
    egui::IconData { rgba: include_bytes!("../assets/icon.rgba").to_vec(), width: 64, height: 64 }
}

fn main() -> eframe::Result {
    // words after the name: a command for the window that's already open (see control.rs)
    let args: Vec<String> = std::env::args().skip(1).collect();
    if !args.is_empty() {
        #[cfg(windows)]
        attach_console();
        std::process::exit(pingpong::control::client(&args));
    }
    // a window is open here already: that one comes forward, rather than a second that isn't your
    // chat (a bare `pingpong` typed to see what it does); one that doesn't answer gets a new window
    if pingpong::chat::window_open_here() && pingpong::control::call("show", "", b"").is_ok() {
        println!("pingpong is open already: its window was brought forward. pingpong help lists the commands, pingpong help COMMAND tells about one.");
        std::process::exit(0);
    }
    // the window comes back the size it was left (and filling the screen, if it did)
    let kept = pingpong::config::Config::load().settings;
    let staging = pingpong::config::staging();
    let size = if kept.window[0] >= 640.0 && kept.window[1] >= 360.0 { kept.window } else { [1180.0, 720.0] };
    let options = eframe::NativeOptions {
        // (a staging run's window can't be mistaken for the real one: its own title and taskbar entry)
        viewport: egui::ViewportBuilder::default()
            .with_title(if staging { "pingpong STAGING (a test window: not your real chat)" } else { "pingpong" })
            .with_app_id(if staging { "pingpong-staging" } else { "pingpong" })
            .with_icon(icon()).with_inner_size(size).with_maximized(kept.maximised).with_min_inner_size([640.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native("pingpong", options, Box::new(|cc| Ok(Box::new(pingpong::app::App::new(cc)))))
}
