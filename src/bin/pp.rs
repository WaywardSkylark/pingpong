// SPDX-License-Identifier: GPL-2.0-or-later
//! `pp`: the `pingpong` command as a console program. On Linux `pingpong send ...` itself works in a
//! terminal; on Windows pingpong is a window program, which a console doesn't wait for or show the
//! output of, so this one is for typing there: `pp run desktop "ls"`.
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let args = if args.is_empty() { vec!["help".to_string()] } else { args };
    std::process::exit(pingpong::control::client(&args));
}
