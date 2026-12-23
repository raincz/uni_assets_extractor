//! Floppy disk images with 512-byte sectors: Atari ST (`.st`, and `.msa`, the Magic Shadow
//! Archiver's compressed form) and PC (`.img`/`.ima`). Games reach this through
//! [`crate::Medium`].
//!
//! **FAT.** A disk whose boot sector holds a plausible BIOS parameter block is read as a FAT12
//! (or FAT16) file system: its files are the medium's entries. Atari ST disks use the same
//! layout as PC disks.
//!
//! **Anything else** (a game's own loader and file table) opens with no entries; the geometry
//! is guessed from the size, and [`crate::Medium::disk_image`] hands the game the raw image.
//!
//! **MSA:** a header (`0E 0F`, sectors per track, sides − 1, first and last track, all
//! big-endian words), then per track and side a length word and the track: stored as is when
//! the length is a whole track, else run-length coded (`E5`, byte, count word; `E5` itself is
//! coded so).

use crate::medium::Blob;
use crate::{Entry, Error, Progress, Result};
use std::io::Write;

const SECTOR: usize = 512;

/// Whether `head` is the start of an MSA archive.
pub(crate) fn is_msa(head: &[u8]) -> bool {
    head.len() >= 10
        && head[..2] == [0x0E, 0x0F]
        && (9..=11).contains(&u16::from_be_bytes([head[2], head[3]]))
        && u16::from_be_bytes([head[4], head[5]]) <= 1
        && u16::from_be_bytes([head[6], head[7]]) <= u16::from_be_bytes([head[8], head[9]])
        && u16::from_be_bytes([head[8], head[9]]) < 86
}

/// The geometry (tracks, sides, sectors per track) of a common floppy of `size` bytes.
fn geometry(size: u64) -> Option<(u64, u64, u64)> {
    const PC: [(u64, u64, u64); 6] = [
        (40, 1, 8),
        (40, 1, 9),
        (40, 2, 9),
        (80, 2, 15),
        (80, 2, 18),
        (80, 2, 36),
    ];
    if let Some(&g) = PC
        .iter()
        .find(|(t, s, n)| t * s * n * SECTOR as u64 == size)
    {
        return Some(g);
    }
    // Atari ST: 80 to 84 tracks, one or two sides, 9 to 11 sectors.
    for spt in [9, 10, 11] {
        for sides in [2, 1] {
            for tracks in 80..=84 {
                if tracks * sides * spt * SECTOR as u64 == size {
                    return Some((tracks, sides, spt));
                }
            }
        }
    }
    None
}

/// A boot sector's BIOS parameter block, when it is plausible for a disk of `size` bytes.
fn bpb(boot: &[u8], size: u64) -> Option<Bpb> {
    let w = |o: usize| u16::from_le_bytes([boot[o], boot[o + 1]]) as u64;
    if boot.len() < 32 {
        return None;
    }
    let b = Bpb {
        bps: w(11),
        spc: u64::from(boot[13]),
        reserved: w(14),
        fats: u64::from(boot[16]),
        root_entries: w(17),
        total: w(19),
        per_fat: w(22),
        spt: w(24),
        sides: w(26),
    };
    let ok = b.bps == 512
        && b.spc.is_power_of_two()
        && b.spc <= 64
        && b.reserved >= 1
        && (1..=2).contains(&b.fats)
        && b.root_entries > 0
        && b.root_entries.is_multiple_of(16)
        && b.total > 0
        && b.total * b.bps <= size + 2 * 11 * 512 // some dumps are a track short
        && (1..=12).contains(&b.per_fat)
        && b.data_start() < b.total;
    ok.then_some(b)
}

pub(crate) fn has_fat(head: &[u8], size: u64) -> bool {
    bpb(head, size).is_some()
}

/// Whether `head` and `size` look like a floppy image: an MSA archive, a FAT boot sector, or
/// a common floppy size.
pub(crate) fn looks_like_floppy(head: &[u8], size: u64) -> bool {
    is_msa(head)
        || (size.is_multiple_of(SECTOR as u64) && (has_fat(head, size) || geometry(size).is_some()))
}

#[derive(Debug, Clone, Copy)]
struct Bpb {
    bps: u64,
    spc: u64,
    reserved: u64,
    fats: u64,
    root_entries: u64,
    total: u64,
    per_fat: u64,
    spt: u64,
    sides: u64,
}

impl Bpb {
    fn root_start(&self) -> u64 {
        self.reserved + self.fats * self.per_fat
    }
    fn data_start(&self) -> u64 {
        self.root_start() + (self.root_entries * 32).div_ceil(self.bps)
    }
    fn clusters(&self) -> u64 {
        (self.total.saturating_sub(self.data_start())) / self.spc
    }
}

pub(crate) struct Floppy {
    data: Blob,
    fat: Option<Bpb>,
    entries: Vec<Entry>,
    /// Each entry's first cluster.
    starts: Vec<u32>,
    details: Vec<(&'static str, String)>,
}

impl Floppy {
    /// A floppy from its bytes: an `.st`/`.img` image as is, an MSA archive unpacked first.
    pub fn open(data: Blob) -> Result<Floppy> {
        let mut details = Vec::new();
        let data = if is_msa(&data) {
            details.push(("archive", "MSA (Magic Shadow Archiver), unpacked".into()));
            Blob::new(unmsa(&data)?)
        } else {
            data
        };
        let size = data.len() as u64;
        let fat = bpb(&data, size);
        let platform = match data.first() {
            Some(0x60) => "Atari ST (68000 branch in the boot sector)",
            Some(0xEB | 0xE9) if data.get(510..512) == Some(&[0x55, 0xAA]) => "PC",
            _ if geometry(size).is_some_and(|g| g.2 >= 10) => "Atari ST (by its size)",
            _ => "unknown",
        };
        details.push(("platform", platform.into()));
        match (&fat, geometry(size)) {
            (Some(b), _) => details.push((
                "geometry",
                format!("{} sides, {} sectors a track", b.sides, b.spt),
            )),
            (None, Some((t, s, n))) => details.push((
                "geometry",
                format!("{t} tracks, {s} sides, {n} sectors a track (by its size)"),
            )),
            (None, None) => {}
        }
        let mut f = Floppy {
            data,
            fat,
            entries: Vec::new(),
            starts: Vec::new(),
            details,
        };
        match f.fat {
            Some(b) => {
                let kind = if b.clusters() < 4085 {
                    "FAT12"
                } else {
                    "FAT16"
                };
                f.details.push(("file system", kind.into()));
                let root: Vec<u8> = f
                    .sectors(b.root_start(), (b.root_entries * 32).div_ceil(b.bps))?
                    .to_vec();
                let mut files = Vec::new();
                f.walk(&root, "", 0, &mut files)?;
                files.sort();
                for (path, size, start) in files {
                    f.entries.push(Entry {
                        path,
                        size,
                        md5: None,
                    });
                    f.starts.push(start);
                }
            }
            None => f
                .details
                .push(("file system", "none FAT reads: a game's own format".into())),
        }
        Ok(f)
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

    fn sectors(&self, first: u64, count: u64) -> Result<&[u8]> {
        let at = (first * SECTOR as u64) as usize;
        self.data
            .get(at..at + (count * SECTOR as u64) as usize)
            .ok_or_else(|| damaged("a directory lies past the end"))
    }

    /// The FAT entry for cluster `c`.
    fn next(&self, b: &Bpb, c: u32) -> Result<u32> {
        let fat = (b.reserved * b.bps) as usize;
        let v = if b.clusters() < 4085 {
            let at = fat + c as usize * 3 / 2;
            let pair = self
                .data
                .get(at..at + 2)
                .ok_or_else(|| damaged("its FAT is cut short"))?;
            let w = u16::from_le_bytes([pair[0], pair[1]]) as u32;
            let v = if c & 1 == 0 { w & 0xFFF } else { w >> 4 };
            if v >= 0xFF8 { u32::MAX } else { v }
        } else {
            let at = fat + c as usize * 2;
            let pair = self
                .data
                .get(at..at + 2)
                .ok_or_else(|| damaged("its FAT is cut short"))?;
            let v = u16::from_le_bytes([pair[0], pair[1]]) as u32;
            if v >= 0xFFF8 { u32::MAX } else { v }
        };
        Ok(v)
    }

    /// The clusters of a chain starting at `start`, at most `limit` of them.
    fn chain(&self, b: &Bpb, start: u32, limit: u64) -> Result<Vec<u32>> {
        let mut out = Vec::new();
        let mut c = start;
        while c >= 2 && c != u32::MAX && (out.len() as u64) < limit {
            if u64::from(c) >= b.clusters() + 2 {
                return Err(damaged("a file's cluster chain leaves the disk"));
            }
            out.push(c);
            c = self.next(b, c)?;
        }
        Ok(out)
    }

    fn cluster(&self, b: &Bpb, c: u32) -> Result<&[u8]> {
        self.sectors(b.data_start() + (u64::from(c) - 2) * b.spc, b.spc)
    }

    fn walk(
        &self,
        dir: &[u8],
        prefix: &str,
        depth: usize,
        out: &mut Vec<(String, u64, u32)>,
    ) -> Result<()> {
        let b = self.fat.expect("a FAT disk");
        if depth > 16 {
            return Err(damaged("its directory tree is too deep"));
        }
        for e in dir.as_chunks::<32>().0 {
            match e[0] {
                0 => break,
                0xE5 | b'.' => continue,
                _ => {}
            }
            let attr = e[11];
            if attr & 0x08 != 0 {
                continue; // volume label, or a long-name part
            }
            let part =
                |r: std::ops::Range<usize>| String::from_utf8_lossy(&e[r]).trim_end().to_owned();
            let (base, ext) = (part(0..8), part(8..11));
            let name = if ext.is_empty() {
                base
            } else {
                format!("{base}.{ext}")
            };
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            };
            let start = u32::from(u16::from_le_bytes([e[26], e[27]]));
            if attr & 0x10 != 0 {
                let mut sub = Vec::new();
                for c in self.chain(&b, start, 4096)? {
                    sub.extend_from_slice(self.cluster(&b, c)?);
                }
                self.walk(&sub, &path, depth + 1, out)?;
            } else if let Some(p) = crate::safe_rel(&path) {
                out.push((
                    p,
                    u64::from(u32::from_le_bytes(e[28..32].try_into().unwrap())),
                    start,
                ));
            }
        }
        Ok(())
    }

    pub fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let b = self.fat.expect("entries come from a FAT disk");
        let size = self.entries[i].size;
        let per = b.spc * b.bps;
        let mut left = size;
        for c in self.chain(&b, self.starts[i], size.div_ceil(per))? {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            let data = self.cluster(&b, c)?;
            let take = left.min(per) as usize;
            w.write_all(&data[..take])?;
            left -= take as u64;
            *done += take as u64;
            progress.report(*done, total);
        }
        if left != 0 {
            let path = &self.entries[i].path;
            return Err(damaged(&format!(
                "{path} is shorter than its directory entry says"
            )));
        }
        Ok(())
    }
}

fn damaged(what: &str) -> Error {
    Error::Damaged(format!("the floppy disk image is damaged: {what}"))
}

/// An MSA archive's tracks, unpacked into a plain image (tracks before the first stored one
/// are left empty).
fn unmsa(msa: &[u8]) -> Result<Vec<u8>> {
    let w = |o: usize| -> Result<usize> {
        msa.get(o..o + 2)
            .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
            .ok_or_else(|| damaged("the MSA archive is cut short"))
    };
    let (spt, sides, first, last) = (w(2)?, w(4)? + 1, w(6)?, w(8)?);
    let track = spt * SECTOR;
    let mut out = vec![0u8; (last + 1) * sides * track];
    let mut at = 10;
    for t in first..=last {
        for s in 0..sides {
            let len = w(at)?;
            at += 2;
            let src = msa
                .get(at..at + len)
                .ok_or_else(|| damaged("the MSA archive is cut short"))?;
            at += len;
            let dst = &mut out[(t * sides + s) * track..][..track];
            if len == track {
                dst.copy_from_slice(src);
                continue;
            }
            let (mut i, mut o) = (0, 0);
            while i < src.len() {
                let (byte, run) = if src[i] == 0xE5 {
                    let run = src
                        .get(i + 2..i + 4)
                        .map(|b| u16::from_be_bytes([b[0], b[1]]) as usize)
                        .ok_or_else(|| damaged("an MSA run is cut short"))?;
                    let byte = src[i + 1];
                    i += 4;
                    (byte, run)
                } else {
                    i += 1;
                    (src[i - 1], 1)
                };
                let end = o + run;
                if end > track {
                    return Err(damaged("an MSA track unpacks past its end"));
                }
                dst[o..end].fill(byte);
                o = end;
            }
            if o != track {
                return Err(damaged("an MSA track unpacks short"));
            }
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msa_round_trip() {
        // One side, nine sectors, track 0: a run of 0x41, a literal, an escaped E5.
        let track = 9 * 512;
        let mut packed = vec![0xE5, 0x41, 0x11, 0xFE, 0x42, 0xE5, 0xE5, 0x00, 0x01];
        packed.truncate(9);
        let mut msa = vec![0x0E, 0x0F, 0, 9, 0, 0, 0, 0, 0, 0];
        msa.extend_from_slice(&(packed.len() as u16).to_be_bytes());
        msa.extend_from_slice(&packed);
        assert!(is_msa(&msa));
        let img = unmsa(&msa).unwrap();
        assert_eq!(img.len(), track);
        assert!(img[..0x11FE].iter().all(|&b| b == 0x41));
        assert_eq!(img[0x11FE], 0x42);
        assert_eq!(img[0x11FF], 0xE5);
    }

    #[test]
    fn sizes_and_geometry() {
        assert_eq!(geometry(819_200), Some((80, 2, 10)));
        assert_eq!(geometry(839_680), Some((82, 2, 10)));
        assert_eq!(geometry(737_280), Some((80, 2, 9)));
        assert_eq!(geometry(1_474_560), Some((80, 2, 18)));
        assert_eq!(geometry(1_000_000), None);
    }
}
