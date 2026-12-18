// SPDX-License-Identifier: GPL-2.0-or-later
//! Terminal output as plain text: colour codes taken out, and a line that's drawn over (a shell
//! redrawing what's being typed, a progress bar) kept as it ended up. For the session log and for
//! `pingpong read` / `pingpong run`. It keeps its place between chunks, which can end anywhere.
//!
//! It keeps one line and a cursor on it, as a terminal does, and obeys the codes that move along a
//! line or erase part of it. Moves between lines are ignored: a full-screen program's output (an
//! editor, `top`) comes out as a jumble, as it would in any log.

#[derive(Default)]
pub struct Plain {
    state: State,
    /// The line being written, and where on it the next letter goes.
    line: Vec<char>,
    col: usize,
    /// The numbers of the code being read (ESC [ 12 ; 5 H).
    args: Vec<u8>,
    /// The bytes of a letter that's arrived in part.
    utf: Vec<u8>,
}

#[derive(Default, PartialEq)]
enum State {
    #[default]
    Text,
    Esc,
    /// ESC [ ... until a letter
    Csi,
    /// ESC ] ... until BEL or ESC \
    Osc,
    OscEsc,
    /// ESC ( B and the like: one more byte
    Skip,
}

/// No line is longer than this (a runaway "move right" can't make one).
const WIDEST: usize = 2000;

impl Plain {
    /// Adds the lines `bytes` completes to `out`. The line still being written is `pending`.
    pub fn feed(&mut self, bytes: &[u8], out: &mut String) {
        for &b in bytes {
            match self.state {
                State::Text => match b {
                    0x1b => self.state = State::Esc,
                    b'\r' => self.col = 0,
                    b'\n' => {
                        out.extend(self.line.iter());
                        out.truncate(out.trim_end_matches(' ').len());
                        out.push('\n');
                        self.line.clear();
                        self.col = 0;
                    }
                    0x08 => self.col = self.col.saturating_sub(1),
                    b'\t' | 0x20..=0x7e => self.put(b as char),
                    0x80..=0xff => {
                        // part of a letter: written when the rest has come
                        self.utf.push(b);
                        match std::str::from_utf8(&self.utf) {
                            Ok(s) => {
                                let c = s.chars().next().unwrap_or('\u{fffd}');
                                self.utf.clear();
                                self.put(c);
                            }
                            Err(e) if e.error_len().is_some() || self.utf.len() >= 4 => {
                                self.utf.clear();
                                self.put('\u{fffd}');
                            }
                            Err(_) => {}
                        }
                    }
                    _ => {}
                },
                State::Esc => {
                    self.state = match b {
                        b'[' => {
                            self.args.clear();
                            State::Csi
                        }
                        b']' | b'P' | b'_' | b'^' => State::Osc,
                        b'(' | b')' | b'*' | b'+' | b'#' | b'%' => State::Skip,
                        _ => State::Text,
                    }
                }
                State::Csi => {
                    if (0x40..=0x7e).contains(&b) {
                        self.state = State::Text;
                        self.code(b);
                    } else if self.args.len() < 32 {
                        self.args.push(b);
                    }
                }
                State::Osc => match b {
                    0x07 => self.state = State::Text,
                    0x1b => self.state = State::OscEsc,
                    _ => {}
                },
                State::OscEsc => self.state = if b == b'\\' { State::Text } else { State::Osc },
                State::Skip => self.state = State::Text,
            }
        }
    }

    /// The line being written, so far.
    pub fn pending(&self) -> String {
        self.line.iter().collect::<String>().trim_end_matches(' ').to_string()
    }

    /// Writes a letter at the cursor, over what's there.
    fn put(&mut self, c: char) {
        if self.col >= WIDEST {
            return;
        }
        while self.line.len() < self.col {
            self.line.push(' ');
        }
        if self.col < self.line.len() {
            self.line[self.col] = c;
        } else {
            self.line.push(c);
        }
        self.col += 1;
    }

    /// The nth number of the code just read (from 0), or `default` when it's missing or 0.
    fn arg(&self, n: usize, default: usize) -> usize {
        std::str::from_utf8(&self.args).ok().and_then(|s| s.split(';').nth(n)).and_then(|v| v.parse().ok()).filter(|v| *v > 0).unwrap_or(default)
    }

    /// A code ended in `letter`: the ones that move along the line, or erase some of it.
    fn code(&mut self, letter: u8) {
        if self.args.first().is_some_and(|b| matches!(b, b'?' | b'>' | b'<' | b'=')) {
            return; // a mode setting, not a move
        }
        let end = self.line.len();
        match letter {
            b'H' | b'f' => self.col = self.arg(1, 1) - 1,                   // to (row; column)
            b'G' | b'`' => self.col = self.arg(0, 1) - 1,                   // to column
            b'C' => self.col = (self.col + self.arg(0, 1)).min(WIDEST),     // right n
            b'D' => self.col = self.col.saturating_sub(self.arg(0, 1)),     // left n
            b'K' => match self.args.first() {
                Some(b'1') => self.line.iter_mut().take(self.col + 1).for_each(|c| *c = ' '), // erase to here
                Some(b'2') => self.line.clear(),                                             // the whole line
                _ => self.line.truncate(self.col),                                           // from here on
            },
            b'X' => {
                let (from, to) = (self.col.min(end), (self.col + self.arg(0, 1)).min(end)); // blank n letters
                self.line[from..to].iter_mut().for_each(|c| *c = ' ');
            }
            b'P' => {
                let (from, to) = (self.col.min(end), (self.col + self.arg(0, 1)).min(end)); // take n letters out
                self.line.drain(from..to);
            }
            b'@' => {
                let at = self.col.min(end); // make room for n
                for _ in 0..self.arg(0, 1).min(WIDEST) {
                    self.line.insert(at, ' ');
                }
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// (the finished lines, the line still being written)
    fn plain(chunks: &[&[u8]]) -> (String, String) {
        let (mut p, mut out) = (Plain::default(), String::new());
        for c in chunks {
            p.feed(c, &mut out);
        }
        (out, p.pending())
    }

    #[test]
    fn colours_and_titles_are_taken_out() {
        assert_eq!(plain(&[b"\x1b[1;32muser@host\x1b[0m:~$ ls\r\n\x1b]0;a title\x07file\r\n"]).0, "user@host:~$ ls\nfile\n");
        assert_eq!(plain(&[b"\x1b(Bplain\x1b[?2004h"]), (String::new(), "plain".to_string()));
    }

    #[test]
    fn a_chunk_can_end_anywhere() {
        let e = "caf\u{e9}".as_bytes();
        assert_eq!(plain(&[b"a\x1b[3", b"1mb\x1b", b"[0m", &e[..4], &e[4..], b"\r", b"\nz"]), ("abcaf\u{e9}\n".to_string(), "z".to_string()));
    }

    #[test]
    fn a_line_drawn_over_is_kept_as_it_ended_up() {
        assert_eq!(plain(&[b"10%\r50%\r100%\r\ndone\r\n"]).0, "100%\ndone\n");
        assert_eq!(plain(&[b"abc\x08\x08xy\n"]).0, "axy\n");
        assert_eq!(plain(&[b"a long line\rshort\x1b[K\n"]).0, "short\n");
        // PowerShell redraws what's typed after every key, in whichever way is shortest
        assert_eq!(plain(&[b"PS C:\\> e\x1b[7;9Hec\x1b[7;9Hech\x1b[9Gecho hi\r\nhi\r\n"]).0, "PS C:\\> echo hi\nhi\n");
        assert_eq!(plain(&[b"PS C:\\> ech\x1b[5;1H\x1b[8Cecho \"a\"\x1b[?25h\r\n"]).0, "PS C:\\> echo \"a\"\n");
        assert_eq!(plain(&[b"PS C:\\> ech\r\x1b[8Cecho hi\x1b[m\r\n"]).0, "PS C:\\> echo hi\n");
        assert_eq!(plain(&["caf\u{e9}s".as_bytes(), b"\x1b[2Dee\n"]).0, "cafee\n");
        assert_eq!(plain(&[b"abcdef\x1b[3G\x1b[2P\n", b"abcdef\x1b[3G\x1b[2X\n"]).0, "abef\nab  ef\n");
    }
}
