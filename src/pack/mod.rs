//! Packed files: the general-purpose packers games of the era ran their files through, so a
//! game reads a packed file out of its media and gets the real bytes.
//!
//! A packer is here because one of the games this crate serves needs it, and because it is
//! not specific to one game (docs/design.md). Today: RNC ProPack (methods 1 and 2), Pack-Ice
//! (the old `Ice!` and `ICE!` 2.4), ByteKiller.
//!
//! RNC and Pack-Ice carry a magic and are told by it ([`detect`]); ByteKiller has none, only
//! a length header and an XOR checksum, so it is unpacked only when asked ([`unpack_as`]),
//! and the checksum tells a wrong guess.

mod bytekiller;
mod ice;
mod rnc;

use crate::{Error, Result};

/// A packer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Packer {
    /// Rob Northen's ProPack (`RNC` magic), with both CRC-16s checked.
    Rnc,
    /// Pack-Ice (`Ice!` or `ICE!` magic).
    PackIce,
    /// ByteKiller (no magic; XOR checksum checked).
    ByteKiller,
}

impl Packer {
    pub const fn label(self) -> &'static str {
        match self {
            Packer::Rnc => "RNC ProPack",
            Packer::PackIce => "Pack-Ice",
            Packer::ByteKiller => "ByteKiller",
        }
    }
}

impl std::str::FromStr for Packer {
    type Err = Error;
    fn from_str(s: &str) -> Result<Packer> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "rnc" | "propack" => Packer::Rnc,
            "ice" | "pack-ice" | "packice" => Packer::PackIce,
            "bytekiller" | "byte-killer" => Packer::ByteKiller,
            _ => {
                return Err(Error::Unsupported(format!(
                    "no packer called {s:?} (rnc, ice, bytekiller)"
                )));
            }
        })
    }
}

/// The packer whose magic `data` starts with (ByteKiller has none: see [`unpack_as`]).
pub fn detect(data: &[u8]) -> Option<Packer> {
    if rnc::is_rnc(data) {
        Some(Packer::Rnc)
    } else if ice::is_ice(data) {
        Some(Packer::PackIce)
    } else {
        None
    }
}

/// Unpack `data` if it starts with a packer's magic: `Ok(None)` when it does not (the data
/// is not packed, or packed by one without a magic).
pub fn unpack(data: &[u8]) -> Result<Option<(Packer, Vec<u8>)>> {
    match detect(data) {
        Some(p) => Ok(Some((p, unpack_as(p, data)?))),
        None => Ok(None),
    }
}

/// Unpack `data` as packed by `packer`; every checksum the format carries is checked.
pub fn unpack_as(packer: Packer, data: &[u8]) -> Result<Vec<u8>> {
    let damaged = |e: String| Error::Damaged(format!("{} data: {e}", packer.label()));
    match packer {
        Packer::Rnc => rnc::decompress(data).map_err(|e| damaged(e.to_string())),
        Packer::PackIce => ice::decode(data).map_err(|e| damaged(e.to_string())),
        Packer::ByteKiller => bytekiller::decode(data).map_err(|e| damaged(e.to_string())),
    }
}

/// Whether `data` has a self-consistent ByteKiller header (a guess: [`unpack_as`] confirms
/// by the checksum).
pub fn looks_like_bytekiller(data: &[u8]) -> bool {
    bytekiller::looks_packed(data)
}

/// How the ported decoders report a broken stream.
#[derive(Debug)]
pub(crate) enum PackError {
    BadMagic { expected: &'static str },
    Truncated(&'static str),
    Corrupt(&'static str),
    Checksum(u32),
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::BadMagic { expected } => write!(f, "not packed (no {expected} magic)"),
            PackError::Truncated(s) => write!(f, "truncated ({s})"),
            PackError::Corrupt(s) => write!(f, "damaged ({s})"),
            PackError::Checksum(r) => write!(f, "fails its checksum (residue {r:#010x})"),
        }
    }
}

type PackResult<T> = std::result::Result<T, PackError>;

fn be32(d: &[u8], off: usize) -> PackResult<u32> {
    d.get(off..off + 4)
        .map(|b| u32::from_be_bytes(b.try_into().unwrap()))
        .ok_or(PackError::Truncated("u32 read past end"))
}
