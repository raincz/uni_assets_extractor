//! A tiny disc made for the tests: ISO 9660, raw Mode 1 sectors with EDCs, a multi-file cue
//! sheet with an audio track and a stored pregap.
#![allow(dead_code)]

use std::path::Path;

pub const HELLO: &[u8] = b"hello from the data track";

/// A cooked ISO 9660 image: one file, HELLO.TXT, in sector 19.
pub fn cooked_iso() -> Vec<u8> {
    let mut img = vec![0u8; 20 * 2048];
    let record = |lba: u32, size: u32, dir: bool, name: &[u8]| {
        let len = 33 + name.len() + (name.len() + 1) % 2;
        let mut r = vec![0u8; len];
        r[0] = len as u8;
        r[2..6].copy_from_slice(&lba.to_le_bytes());
        r[6..10].copy_from_slice(&lba.to_be_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[14..18].copy_from_slice(&size.to_be_bytes());
        r[25] = if dir { 2 } else { 0 };
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    };
    let pvd = 16 * 2048;
    img[pvd] = 1;
    img[pvd + 1..pvd + 6].copy_from_slice(b"CD001");
    img[pvd + 6] = 1;
    let root = record(18, 2048, true, &[0]);
    img[pvd + 156..pvd + 156 + root.len()].copy_from_slice(&root);
    let mut dir = Vec::new();
    dir.extend(record(18, 2048, true, &[0]));
    dir.extend(record(18, 2048, true, &[1]));
    dir.extend(record(19, HELLO.len() as u32, false, b"HELLO.TXT;1"));
    img[18 * 2048..18 * 2048 + dir.len()].copy_from_slice(&dir);
    img[19 * 2048..19 * 2048 + HELLO.len()].copy_from_slice(HELLO);
    img
}

pub fn edc(data: &[u8]) -> u32 {
    let mut table = [0u32; 256];
    for (i, v) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xD801_8001
            } else {
                c >> 1
            };
        }
        *v = c;
    }
    data.iter().fold(0, |c, &b| {
        (c >> 8) ^ table[((c ^ u32::from(b)) & 0xFF) as usize]
    })
}

/// The cooked image as raw Mode 1 sectors: sync, header, data, EDC (ECC left zero).
pub fn raw(cooked: &[u8]) -> Vec<u8> {
    let bcd = |v: u32| (((v / 10) << 4) | (v % 10)) as u8;
    let mut out = Vec::new();
    for (lba, data) in cooked.chunks(2048).enumerate() {
        let mut s = vec![0u8; 2352];
        s[..12].copy_from_slice(&[0, 255, 255, 255, 255, 255, 255, 255, 255, 255, 255, 0]);
        let a = lba as u32 + 150;
        s[12] = bcd(a / 75 / 60);
        s[13] = bcd(a / 75 % 60);
        s[14] = bcd(a % 75);
        s[15] = 1;
        s[16..2064].copy_from_slice(data);
        let e = edc(&s[..2064]);
        s[2064..2068].copy_from_slice(&e.to_le_bytes());
        out.extend(s);
    }
    out
}

/// A raw data image, an audio file with a stored two-second pregap, and the cue sheet.
pub fn made_disc(dir: &Path) {
    std::fs::write(dir.join("Game (Track 1).bin"), raw(&cooked_iso())).unwrap();
    let audio: Vec<u8> = (0..160 * 2352).map(|i| (i % 251) as u8).collect();
    std::fs::write(dir.join("Game (Track 2).bin"), audio).unwrap();
    std::fs::write(
        dir.join("Game.cue"),
        "REM a comment\r\nFILE \"Game (Track 1).bin\" BINARY\r\n  TRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n\
         FILE \"Game (Track 2).bin\" BINARY\r\n  TRACK 02 AUDIO\r\n    INDEX 00 00:00:00\r\n    INDEX 01 00:02:00\r\n",
    )
    .unwrap();
}

// ---- Amiga disks ----

fn put32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_be_bytes());
}

/// Set a block's checksum (at 20) so its longwords sum to zero.
fn amiga_sum(b: &mut [u8]) {
    put32(b, 20, 0);
    let s = b
        .as_chunks::<4>()
        .0
        .iter()
        .fold(0u32, |s, c| s.wrapping_add(u32::from_be_bytes(*c)));
    put32(b, 20, s.wrapping_neg());
}

fn amiga_name(b: &mut [u8], name: &str) {
    b[432] = name.len() as u8;
    b[433..433 + name.len()].copy_from_slice(name.as_bytes());
}

/// A double-density AmigaDOS disk (FFS or OFS) holding `files` (`DIR/NAME` makes one folder
/// level), every checksum right.
pub fn adf(ffs: bool, files: &[(&str, &[u8])]) -> Vec<u8> {
    const B: usize = 512;
    let mut img = vec![0u8; 1760 * B];
    img[..4].copy_from_slice(if ffs { b"DOS\x01" } else { b"DOS\x00" });
    let mut next = 882u32;
    let mut alloc = || {
        next += 1;
        next - 1
    };
    let root = 880u32;
    // Header blocks are built in memory and written at the end.
    // (block, bytes, a header or list block to checksum at the end)
    let mut blocks: Vec<(u32, Vec<u8>, bool)> = Vec::new();
    let header = |key: u32, sec: i32, name: &str, parent: u32| {
        let mut b = vec![0u8; B];
        put32(&mut b, 0, 2);
        put32(&mut b, 4, key);
        put32(&mut b, B - 4, sec as u32);
        put32(&mut b, B - 12, parent);
        amiga_name(&mut b, name);
        b
    };
    let mut root_b = header(root, 1, "TESTDISK", 0);
    put32(&mut root_b, 4, 0);
    put32(&mut root_b, 12, 72);
    let mut dirs: Vec<(String, u32, Vec<u8>)> = Vec::new();
    let mut slot_of: std::collections::HashMap<u32, usize> = Default::default();
    let mut link = |table: &mut Vec<u8>, owner: u32, key: u32| {
        let slot = slot_of.entry(owner).or_insert(0);
        put32(table, 24 + 4 * *slot, key);
        *slot += 1;
    };
    for (path, data) in files {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let parent = if dir.is_empty() {
            root
        } else if let Some(d) = dirs.iter().find(|d| d.0 == dir) {
            d.1
        } else {
            let key = alloc();
            let b = header(key, 2, dir, root);
            link(&mut root_b, root, key);
            dirs.push((dir.to_owned(), key, b));
            key
        };
        let key = alloc();
        let mut fh = header(key, -3, name, parent);
        put32(&mut fh, B - 188, data.len() as u32);
        let per = if ffs { B } else { B - 24 };
        let chunks: Vec<&[u8]> = data.chunks(per).collect();
        let keys: Vec<u32> = chunks.iter().map(|_| alloc()).collect();
        for (seq, (c, &k)) in chunks.iter().zip(&keys).enumerate() {
            let mut d = vec![0u8; B];
            if ffs {
                d[..c.len()].copy_from_slice(c);
            } else {
                put32(&mut d, 0, 8);
                put32(&mut d, 4, key);
                put32(&mut d, 8, seq as u32 + 1);
                put32(&mut d, 12, c.len() as u32);
                put32(&mut d, 16, keys.get(seq + 1).copied().unwrap_or(0));
                d[24..24 + c.len()].copy_from_slice(c);
                amiga_sum(&mut d);
            }
            blocks.push((k, d, false));
        }
        // The header's table, then extension blocks, 72 keys each, from the end backwards.
        let mut tables: Vec<Vec<u8>> = Vec::new();
        for (t, group) in keys.chunks(72).enumerate() {
            let mut b = if t == 0 {
                std::mem::take(&mut fh)
            } else {
                let mut e = vec![0u8; B];
                put32(&mut e, 0, 16);
                put32(&mut e, B - 4, (-3i32) as u32);
                put32(&mut e, B - 12, key);
                e
            };
            put32(&mut b, 8, group.len() as u32);
            for (i, &k) in group.iter().enumerate() {
                put32(&mut b, 24 + 4 * (71 - i), k);
            }
            tables.push(b);
        }
        if tables.is_empty() {
            tables.push(fh);
        }
        put32(&mut tables[0], 16, keys.first().copied().unwrap_or(0));
        let ext_keys: Vec<u32> = (1..tables.len()).map(|_| alloc()).collect();
        for (t, b) in tables.iter_mut().enumerate() {
            put32(b, B - 8, ext_keys.get(t).copied().unwrap_or(0));
            if t > 0 {
                put32(b, 4, ext_keys[t - 1]);
            }
        }
        for (t, b) in tables.into_iter().enumerate() {
            blocks.push((if t == 0 { key } else { ext_keys[t - 1] }, b, true));
        }
        if parent == root {
            link(&mut root_b, root, key);
        } else {
            let d = dirs.iter_mut().find(|d| d.1 == parent).unwrap();
            link(&mut d.2, parent, key);
        }
    }
    put32(&mut root_b, B - 200, u32::MAX);
    blocks.push((root, root_b, true));
    blocks.extend(dirs.into_iter().map(|d| (d.1, d.2, true)));
    for (k, mut b, header) in blocks {
        if header {
            amiga_sum(&mut b);
        }
        img[k as usize * B..(k as usize + 1) * B].copy_from_slice(&b);
    }
    img
}

// ---- FAT floppies ----

/// A 720 KiB FAT12 floppy (an Atari ST boot sector) holding `files` (`DIR/NAME` makes one
/// folder level; names 8.3).
pub fn fat12(files: &[(&str, &[u8])]) -> Vec<u8> {
    const S: usize = 512;
    let mut img = vec![0u8; 1440 * S];
    img[0] = 0x60;
    let w = |img: &mut Vec<u8>, o: usize, v: u16| img[o..o + 2].copy_from_slice(&v.to_le_bytes());
    w(&mut img, 11, 512);
    img[13] = 2;
    w(&mut img, 14, 1);
    img[16] = 2;
    w(&mut img, 17, 112);
    w(&mut img, 19, 1440);
    img[21] = 0xF9;
    w(&mut img, 22, 3);
    w(&mut img, 24, 9);
    w(&mut img, 26, 2);
    let (fat, root, data) = (S, 7 * S, 14 * S);
    let cluster = 2 * S;
    let mut next = 2u16;
    let fat_set = |img: &mut Vec<u8>, c: u16, v: u16| {
        for f in 0..2 {
            let at = fat + f * 3 * S + c as usize * 3 / 2;
            let cur = u16::from_le_bytes([img[at], img[at + 1]]);
            let new = if c & 1 == 0 {
                (cur & 0xF000) | v
            } else {
                (cur & 0x000F) | (v << 4)
            };
            img[at..at + 2].copy_from_slice(&new.to_le_bytes());
        }
    };
    let entry = |name: &str, attr: u8, start: u16, size: u32| {
        let mut e = [b' '; 32];
        let (base, ext) = name.split_once('.').unwrap_or((name, ""));
        e[..base.len()].copy_from_slice(base.as_bytes());
        e[8..8 + ext.len()].copy_from_slice(ext.as_bytes());
        e[11] = attr;
        e[12..26].fill(0);
        e[26..28].copy_from_slice(&start.to_le_bytes());
        e[28..32].copy_from_slice(&size.to_le_bytes());
        e
    };
    let mut root_n = 0;
    let mut subdir: Option<(String, u16, usize)> = None;
    for (path, bytes) in files {
        let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
        let n = bytes.len().div_ceil(cluster).max(1) as u16;
        let start = next;
        for k in 0..n {
            let c = start + k;
            fat_set(&mut img, c, if k + 1 == n { 0xFFF } else { c + 1 });
            let at = data + (c as usize - 2) * cluster;
            let part = &bytes[(k as usize * cluster).min(bytes.len())
                ..((k as usize + 1) * cluster).min(bytes.len())];
            img[at..at + part.len()].copy_from_slice(part);
        }
        next += n;
        let e = entry(name, 0x20, start, bytes.len() as u32);
        if dir.is_empty() {
            img[root + 32 * root_n..root + 32 * (root_n + 1)].copy_from_slice(&e);
            root_n += 1;
        } else {
            if subdir.is_none() {
                let c = next;
                next += 1;
                fat_set(&mut img, c, 0xFFF);
                let d = entry(dir, 0x10, c, 0);
                img[root + 32 * root_n..root + 32 * (root_n + 1)].copy_from_slice(&d);
                root_n += 1;
                subdir = Some((dir.to_owned(), c, 0));
            }
            let (_, c, k) = subdir.as_mut().unwrap();
            let at = data + (*c as usize - 2) * cluster + 32 * *k;
            img[at..at + 32].copy_from_slice(&e);
            *k += 1;
        }
    }
    img
}

// ---- Ogg ----

fn ogg_crc(p: &[u8]) -> u32 {
    let mut crc = 0u32;
    for &b in p {
        crc ^= u32::from(b) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ 0x04C1_1DB7
            } else {
                crc << 1
            };
        }
    }
    crc
}

/// One Ogg page holding `body` (under 255 × 255 bytes), its CRC set.
pub fn ogg_page(granule: i64, sequence: u32, body: &[u8]) -> Vec<u8> {
    let mut segs = vec![255u8; body.len() / 255];
    segs.push((body.len() % 255) as u8);
    let mut p = b"OggS\0\0".to_vec();
    p.extend(granule.to_le_bytes());
    p.extend(7u32.to_le_bytes());
    p.extend(sequence.to_le_bytes());
    p.extend([0; 4]);
    p.push(segs.len() as u8);
    p.extend(&segs);
    p.extend(body);
    let crc = ogg_crc(&p);
    p[22..26].copy_from_slice(&crc.to_le_bytes());
    p
}

/// An Ogg Vorbis file as far as its framing goes (not decodable audio): a stereo 44,100 Hz
/// identification header, then pages up to `samples`.
pub fn ogg_vorbis(samples: i64) -> Vec<u8> {
    let mut id = b"\x01vorbis".to_vec();
    id.extend(0u32.to_le_bytes());
    id.push(2);
    id.extend(44100u32.to_le_bytes());
    id.extend([0; 14]);
    let mut out = ogg_page(0, 0, &id);
    out.extend(ogg_page(samples / 2, 1, &[0x55; 3000]));
    out.extend(ogg_page(samples, 2, &[0xAA; 1200]));
    out
}
