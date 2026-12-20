//! Putting text on the user's clipboard.
//!
//! Two routes, and the order between them is the whole of this file. The
//! operating system's own clipboard program is tried first, because it either
//! works or says it did not: `clip.exe` on Windows, `wl-copy`, `xclip` or
//! `xsel` elsewhere. When none of them is on the machine, or it fails, the
//! text goes out as OSC 52 instead, which hands it to the terminal to copy.
//!
//! OSC 52 used to be the only route, on the theory that it costs no
//! dependency and works over ssh. It does cost nothing, and it works on a
//! terminal that answers it — but a terminal that does not answer it takes
//! the sequence and says nothing, so thoth reported "copied" and the
//! clipboard was empty. VS Code's integrated terminal is that terminal, and
//! it is where most of this runs.
//!
//! `ctrl+t` is still there for the other job: it hands the mouse back so a
//! drag selects text the way the terminal always does.

use std::io::Write;

/// Terminals stop reading an OSC payload somewhere, and where is not
/// something they agree on. Half a megabyte of base64 is past every limit
/// worth trying, so the copy is cut and the caller says so rather than
/// sending something the terminal will silently drop on the floor.
pub const MAX_COPY_CHARS: usize = 200_000;

/// Where a copy actually went, so the user is told the truth about it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    /// The system clipboard, through its own program.
    System,
    /// The terminal, through OSC 52. Not every terminal answers.
    Terminal,
}

/// True when the whole of `text` went. False when it was cut to fit.
///
/// `Err` means neither route could be tried, and is the only case where the
/// caller may say "could not copy" and mean it.
pub fn copy(text: &str) -> std::io::Result<(bool, How)> {
    let whole = text.chars().count() <= MAX_COPY_CHARS;
    let text: String = text.chars().take(MAX_COPY_CHARS).collect();
    if system(&text).is_ok() {
        return Ok((whole, How::System));
    }
    // the terminal route: `c` is the selection every terminal understands as
    // the clipboard
    let mut out = std::io::stdout();
    write!(out, "\u{1b}]52;c;{}\u{7}", base64(text.as_bytes()))?;
    out.flush()?;
    Ok((whole, How::Terminal))
}

/// The first program on this machine that copies from stdin, run with the
/// text on its stdin.
fn system(text: &str) -> std::io::Result<()> {
    let mut last = std::io::Error::from(std::io::ErrorKind::NotFound);
    for program in programs() {
        let spawned = std::process::Command::new(program)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        let mut child = match spawned {
            Ok(c) => c,
            Err(e) => {
                last = e;
                continue;
            }
        };
        // a program that exited before reading everything is a failed copy,
        // not a successful one: xclip with no X display does exactly this
        let wrote = match child.stdin.take() {
            Some(mut stdin) => stdin.write_all(text.as_bytes()),
            None => Ok(()),
        };
        let done = child.wait()?;
        if wrote.is_ok() && done.success() {
            return Ok(());
        }
        last = std::io::Error::other(format!("{program} exited with {done}"));
    }
    Err(last)
}

/// In preference order. `clip` is on every Windows since Vista; the X11 and
/// Wayland ones are whatever the distribution installs, and usually nothing.
fn programs() -> &'static [&'static str] {
    if cfg!(windows) {
        &["clip"]
    } else if cfg!(target_os = "macos") {
        &["pbcopy"]
    } else {
        &["wl-copy", "xclip", "xsel"]
    }
}

fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i)) as usize & 0x3f] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The vectors from RFC 4648, which is the whole of what has to be right
    /// here: a terminal handed a mis-padded payload copies nothing at all.
    #[test]
    fn encodes_like_the_rfc_says() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        // and the bytes past ascii, which is most of what this user copies
        assert_eq!(base64("กิน".as_bytes()), "4LiB4Li04LiZ");
        assert_eq!(base64(&[0xff, 0xff, 0xff]), "////");
    }

    #[test]
    fn every_platform_has_a_program_to_try_first() {
        assert!(!programs().is_empty());
        if cfg!(windows) {
            assert_eq!(programs(), ["clip"]);
        }
    }

    /// The route that needs no terminal answering is the one that reports
    /// failure, so a copy that cannot be delivered says so instead of
    /// claiming it worked.
    #[test]
    fn the_system_clipboard_is_tried_before_the_terminal() {
        if !cfg!(windows) {
            return;
        }
        let (whole, how) = copy("thoth copy test").expect("clip.exe is on every windows");
        assert!(whole);
        assert_eq!(how, How::System);
    }
}
