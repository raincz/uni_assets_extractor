//! Packers on real data, when `UNI_ASSETS_SAMPLES` has it: Pack-Ice in a DOS game's files,
//! ByteKiller in an Amiga data disk's files (the disk's own file table read here, by the
//! test), RNC in a CD's files.

use std::path::PathBuf;
use uni_assets_extractor::Medium;
use uni_assets_extractor::pack::{self, Packer};

fn sample(rel: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?).join(rel);
    p.exists().then_some(p).or_else(|| {
        eprintln!("skipped: no {rel}");
        None
    })
}

/// Unpacked data is never the packed data, and packed data names its packer.
#[test]
fn not_packed_is_none() {
    assert_eq!(pack::detect(b"plain bytes, nothing packed here"), None);
    assert!(pack::unpack(b"plain").unwrap().is_none());
    assert!(pack::unpack_as(Packer::ByteKiller, &[0u8; 64]).is_err());
    assert_eq!("rnc".parse::<Packer>().unwrap(), Packer::Rnc);
}

#[test]
fn real_pack_ice() {
    let Some(dir) = sample("shadowlands/dos") else {
        return;
    };
    let m = Medium::open(&dir).unwrap();
    let mut n = 0;
    for e in m.entries() {
        let data = m.read(&e.path).unwrap();
        if pack::detect(&data) == Some(Packer::PackIce) {
            let (p, out) = pack::unpack(&data).unwrap().unwrap();
            assert_eq!(p, Packer::PackIce);
            assert!(out.len() > data.len() / 2, "{}", e.path);
            n += 1;
        }
    }
    assert!(n >= 5, "Pack-Ice files: {n}");
}

#[test]
fn real_bytekiller() {
    let Some(p) = sample("shadowlands/amiga/disk2.adf") else {
        return;
    };
    let disk = Medium::open(&p).unwrap();
    let img = disk.disk_image().unwrap();
    let be = |o: usize| u32::from_be_bytes(img[o..o + 4].try_into().unwrap()) as usize;
    let end = u16::from_be_bytes([img[12], img[13]]) as usize;
    let mut n = 0;
    for off in (0x10..end.saturating_sub(19)).step_by(20) {
        let name = String::from_utf8_lossy(&img[off..off + 12])
            .trim_end_matches([' ', '\0'])
            .to_owned();
        let (block, size) = (be(off + 12) & 0xFF_FFFF, be(off + 16));
        let data = &img[block * 512..block * 512 + size];
        if name.to_ascii_lowercase().ends_with(".pak") && pack::looks_like_bytekiller(data) {
            pack::unpack_as(Packer::ByteKiller, data).unwrap_or_else(|e| panic!("{name}: {e}"));
            n += 1;
        }
    }
    assert!(n >= 10, "ByteKiller files: {n}");
}

#[test]
fn real_rnc() {
    let Some(p) = sample("Magic Carpet II.iso") else {
        return;
    };
    let m = Medium::open(&p).unwrap();
    let mut n = 0;
    for e in m.entries() {
        let data = m.read(&e.path).unwrap();
        if pack::detect(&data) == Some(Packer::Rnc) {
            pack::unpack(&data).unwrap_or_else(|err| panic!("{}: {err}", e.path));
            n += 1;
        }
    }
    assert!(n >= 10, "RNC files: {n}");
}
