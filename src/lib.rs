//! UniAssetExtractor: the files out of retail game media, with no game knowledge.
//!
//! A game port hands it what the player has (a GOG offline installer, a disc image, a disk
//! image, an installed folder) and gets the files back by their names inside it. What the
//! files *mean* is the game's business; which release a medium is, the game declares in a
//! [`Manifest`] of its known media (docs/manifest.md): [`scan`] checks a candidate against it,
//! the [`Store`] keeps the media as bought and checks them, a [`View`] reads a set's files as
//! one tree.
//!
//! Every medium is a [`Medium`], opened by content with [`Medium::open`]: GOG and other Inno
//! installers straight from the EXE, disc images (cue/bin, CloneCD, ISO; the ISO 9660 files
//! and the tracks), Amiga disks (ADF, AmigaDOS), floppy disks (Atari ST `.st`/`.msa`, PC;
//! FAT), folders, and the media nested in them. Packed files: [`pack`]. Not yet
//! (docs/roadmap.md): external `setup-N.bin` slices.

mod amiga;
mod disc;
mod floppy;
mod folder;
mod gog;
mod hash;
pub mod manifest;
mod medium;
mod ogg;
pub mod pack;
mod scan;
mod store;
mod view;

pub use disc::{Encoding, Track};
pub use hash::Digests;
pub use manifest::Manifest;
pub use medium::{Kind, Medium};
pub use scan::{
    AlternativeStatus, Found, MatchedBy, Report, RoleStatus, SetStatus, Unrecognised, scan,
};
pub use store::Store;
pub use view::{Located, View};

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
    /// A part of the medium is missing (a cue sheet without the image it names): what.
    Incomplete(String),
    /// Already in the game's data (an import without `replace`): what it is.
    Exists(String),
    /// Stopped by the caller (`Progress::cancelled`).
    Cancelled,
    /// Reading or writing failed.
    Io(std::io::Error),
    /// The game's manifest is malformed (a mistake of the game's, not the player's).
    Manifest(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Unsupported(s) | Error::Damaged(s) | Error::Incomplete(s) => f.write_str(s),
            Error::NotFound(p) => write!(f, "no {p} in it"),
            Error::Exists(what) => write!(f, "{what} is already in the game's data"),
            Error::Cancelled => f.write_str("cancelled"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Manifest(s) => write!(f, "manifest: {s}"),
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

/// One file a medium holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Its path inside the medium: forward slashes, made safe ([`safe_rel`]), the medium's
    /// own case. Lookups ignore case.
    pub path: String,
    /// Unpacked size in bytes.
    pub size: u64,
    /// The MD5 the medium itself records for it (lowercase hex), when it records one: GOG
    /// installers do, folders and plain Inno files don't.
    pub md5: Option<String>,
}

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
