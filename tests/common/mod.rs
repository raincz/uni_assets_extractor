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
