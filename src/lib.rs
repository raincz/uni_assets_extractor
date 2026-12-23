//! UniAssetExtractor: the files out of retail game media, with no game knowledge.
//!
//! A game port hands it what the player has (a GOG offline installer, a disc image, a disk
//! image, an installed folder) and gets the files back by their install-relative names. What
//! the files *mean* is the game's business; telling which game or release a medium is (by
//! hashes the game supplies) is a small hook, not built in.
//!
//! Done: GOG offline installers (Inno Setup) read straight from the EXE ([`gog`]). Planned
//! (docs/roadmap.md): external `setup-N.bin` slices, plain (non-GOG) Inno installers, disc
//! images (CloneCD, CUE/BIN, ISO 9660, Red Book audio), Amiga ADF and Atari ST disks with
//! their common packers, and one [`Medium`]-style entry point over all of them.

pub mod gog;

use std::fmt;

/// Why reading a medium failed. The text is meant for players: it says what is wrong with
/// their file, not how the reader works.
#[derive(Debug)]
pub enum Error {
    /// Not a medium this version reads (with the reason).
    Unsupported(String),
    /// The medium is damaged or truncated: a checksum, size or structure doesn't match.
    Damaged(String),
    /// No such file in the medium.
    NotFound(String),
    /// Stopped by the caller (`Progress::cancelled`).
    Cancelled,
    /// Reading or writing failed.
    Io(std::io::Error),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported(s) | Error::Damaged(s) => f.write_str(s),
            Error::NotFound(p) => write!(f, "no {p} in it"),
            Error::Cancelled => f.write_str("cancelled"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Byte progress of a long read, and the caller's way to stop it. `report` is called after
/// every buffer with the bytes done so far and the total expected; `cancelled` is polled
/// between buffers.
pub trait Progress {
    fn report(&mut self, _done: u64, _total: u64) {}
    fn cancelled(&self) -> bool {
        false
    }
}

/// No progress, never cancelled.
pub struct Quiet;

impl Progress for Quiet {}

/// An install-relative path made safe: forward slashes, no root, no drive, no `.`/`..`; None
/// when it could leave the destination folder.
pub fn safe_rel(path: &str) -> Option<String> {
    let rel = path.replace('\\', "/");
    let rel = rel.trim_start_matches('/').to_owned();
    let ok = !rel.is_empty()
        && !rel.contains(':')
        && rel
            .split('/')
            .all(|c| !c.is_empty() && c != "." && c != "..");
    ok.then_some(rel)
}

/// Lowercase hex of `bytes`.
pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::safe_rel;

    #[test]
    fn unsafe_paths_are_refused() {
        assert_eq!(safe_rel("app\\GAME.EXE").as_deref(), Some("app/GAME.EXE"));
        assert_eq!(safe_rel("/x/y").as_deref(), Some("x/y"));
        for bad in ["", "..", "a/../b", "c:\\x", "a//b", "./a"] {
            assert_eq!(safe_rel(bad), None, "{bad:?}");
        }
    }
}
