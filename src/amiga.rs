//! Amiga disk images (ADF): plain sector dumps of a double-density (901,120 bytes) or
//! high-density (1,802,240 bytes) disk. Games reach this through [`crate::Medium`].
//!
//! **AmigaDOS.** A disk whose bootblock starts `DOS` and whose root block (the middle block)
//! holds together is read as an AmigaDOS file system, OFS or FFS by the bootblock's flag
//! byte: its files are the medium's entries. Every header block's checksum is checked when
//! the tree is read, every OFS data block's when a file is.
//!
//! **Anything else** (a game's own loader and file table, as many games had) opens with no
//! entries; [`crate::Medium::disk_image`] hands the game the raw image for its own format.

use crate::medium::Blob;
use crate::{Entry, Error, Progress, Result};
use std::io::Write;

const BLOCK: usize = 512;
pub(crate) const DD: u64 = 901_120;
pub(crate) const HD: u64 = 1_802_240;
/// Hash table entries in a 512-byte header block.
const HASH: usize = BLOCK / 4 - 56;

const T_HEADER: u32 = 2;
const T_DATA: u32 = 8;
const T_LIST: u32 = 16;
const ST_ROOT: i32 = 1;
const ST_USERDIR: i32 = 2;
const ST_FILE: i32 = -3;

pub(crate) struct Adf {
    data: Blob,
    ffs: bool,
    entries: Vec<Entry>,
    /// Each entry's file header block.
    headers: Vec<u32>,
    details: Vec<(&'static str, String)>,
}

fn be32(b: &[u8], off: usize) -> u32 {
    u32::from_be_bytes(b[off..off + 4].try_into().unwrap())
}

impl Adf {
    pub fn open(data: Blob) -> Result<Adf> {
        let len = data.len() as u64;
        if len != DD && len != HD {
            return Err(Error::Unsupported(format!(
                "not an Amiga disk image: {len} bytes, where a disk is {DD} or {HD}"
            )));
        }
        let mut adf = Adf {
            ffs: false,
            entries: Vec::new(),
            headers: Vec::new(),
            details: vec![(
                "density",
                if len == DD {
                    "double (880 KiB)"
                } else {
                    "high (1,760 KiB)"
                }
                .into(),
            )],
            data,
        };
        let boot = &adf.data[..4];
        let root = (len as usize / BLOCK / 2) as u32;
        if &boot[..3] == b"DOS" && boot[3] < 8 && adf.is_header(root, ST_ROOT) {
            adf.ffs = boot[3] & 1 != 0;
            adf.details.push((
                "file system",
                format!("AmigaDOS {}", if adf.ffs { "FFS" } else { "OFS" }),
            ));
            let name = adf.name(root).trim().to_owned();
            if !name.is_empty() {
                adf.details.push(("volume", name));
            }
            let mut files = Vec::new();
            adf.walk(root, "", 0, &mut files)?;
            files.sort();
            for (path, size, header) in files {
                adf.entries.push(Entry {
                    path,
                    size,
                    md5: None,
                });
                adf.headers.push(header);
            }
        } else {
            let tag = String::from_utf8_lossy(&boot[..4])
                .chars()
                .map(|c| if c.is_ascii_graphic() { c } else { '.' })
                .collect::<String>();
            adf.details.push((
                "file system",
                format!("none AmigaDOS reads (bootblock {tag:?}): a game's own format"),
            ));
        }
        Ok(adf)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn image(&self) -> &[u8] {
        &self.data
    }

    pub fn blob(&self) -> &Blob {
        &self.data
    }

    pub fn details(&self) -> Vec<(&'static str, String)> {
        self.details.clone()
    }

    fn block(&self, n: u32) -> Option<&[u8]> {
        let at = n as usize * BLOCK;
        self.data.get(at..at + BLOCK)
    }

    /// Whether block `n` is a header block of this secondary type with a good checksum.
    fn is_header(&self, n: u32, sec: i32) -> bool {
        self.block(n).is_some_and(|b| {
            be32(b, 0) == T_HEADER && be32(b, BLOCK - 4) as i32 == sec && checksum_ok(b)
        })
    }

    fn name(&self, n: u32) -> String {
        let b = self.block(n).unwrap_or(&[0; BLOCK]);
        let len = (b[BLOCK - 80] as usize).min(30);
        b[BLOCK - 79..BLOCK - 79 + len]
            .iter()
            .map(|&c| char::from(c)) // ISO 8859-1
            .collect()
    }

    fn walk(
        &self,
        dir: u32,
        prefix: &str,
        depth: usize,
        out: &mut Vec<(String, u64, u32)>,
    ) -> Result<()> {
        if depth > 32 {
            return Err(damaged("its directory tree is too deep"));
        }
        let b = self
            .block(dir)
            .ok_or_else(|| damaged("a directory lies past the end"))?;
        let mut seen = 0usize;
        for slot in 0..HASH {
            let mut n = be32(b, 24 + 4 * slot);
            while n != 0 {
                seen += 1;
                if seen > 10_000 {
                    return Err(damaged("a directory's hash chain loops"));
                }
                let h = self
                    .block(n)
                    .filter(|h| be32(h, 0) == T_HEADER)
                    .ok_or_else(|| damaged("a directory names a block that is no header"))?;
                if !checksum_ok(h) {
                    return Err(damaged(&format!("the header block {n} fails its checksum")));
                }
                let name = self.name(n);
                let path = if prefix.is_empty() {
                    name
                } else {
                    format!("{prefix}/{name}")
                };
                match be32(h, BLOCK - 4) as i32 {
                    ST_USERDIR => self.walk(n, &path, depth + 1, out)?,
                    ST_FILE => {
                        if let Some(p) = crate::safe_rel(&path) {
                            out.push((p, u64::from(be32(h, BLOCK - 188)), n));
                        }
                    }
                    _ => {} // links: not followed
                }
                n = be32(h, BLOCK - 16);
            }
        }
        Ok(())
    }

    /// The data blocks of the file whose header is `header`, in order: from the header's
    /// block table and its extension blocks (the table runs backwards from its end).
    fn data_blocks(&self, header: u32, size: u64) -> Result<Vec<u32>> {
        let per = if self.ffs { BLOCK } else { BLOCK - 24 } as u64;
        let want = size.div_ceil(per) as usize;
        let mut out = Vec::with_capacity(want);
        let mut table = header;
        let mut hops = 0;
        while out.len() < want {
            let b = self
                .block(table)
                .ok_or_else(|| damaged("a file's block list lies past the end"))?;
            if table != header && (be32(b, 0) != T_LIST || !checksum_ok(b)) {
                return Err(damaged("a file's extension block is damaged"));
            }
            let count = (be32(b, 8) as usize).min(HASH);
            for k in 0..count {
                if out.len() == want {
                    break;
                }
                out.push(be32(b, 24 + 4 * (HASH - 1 - k)));
            }
            table = be32(b, BLOCK - 8);
            hops += 1;
            if out.len() < want && (table == 0 || hops > 4000) {
                return Err(damaged("a file's block list ends early"));
            }
        }
        Ok(out)
    }

    pub fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let size = self.entries[i].size;
        let path = &self.entries[i].path;
        let mut left = size;
        for n in self.data_blocks(self.headers[i], size)? {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            let b = self
                .block(n)
                .ok_or_else(|| damaged(&format!("{path} lies past the end")))?;
            let bytes = if self.ffs {
                &b[..(left as usize).min(BLOCK)]
            } else {
                if be32(b, 0) != T_DATA || !checksum_ok(b) {
                    return Err(damaged(&format!(
                        "a data block of {path} fails its checksum"
                    )));
                }
                let len = (be32(b, 12) as usize).min(BLOCK - 24).min(left as usize);
                &b[24..24 + len]
            };
            w.write_all(bytes)?;
            left -= bytes.len() as u64;
            *done += bytes.len() as u64;
            progress.report(*done, total);
        }
        if left != 0 {
            return Err(damaged(&format!("{path} is shorter than its header says")));
        }
        Ok(())
    }
}

fn damaged(what: &str) -> Error {
    Error::Damaged(format!("the Amiga disk is damaged: {what}"))
}

/// A block's longwords, the checksum's own included, sum to zero.
fn checksum_ok(b: &[u8]) -> bool {
    b.as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |s, c| s.wrapping_add(u32::from_be_bytes(*c)))
        == 0
}
