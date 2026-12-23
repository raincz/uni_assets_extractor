//! Amiga and floppy disks: AmigaDOS (OFS, FFS) and FAT12 disks made for the test, MSA
//! archives, a game's own disk format (no file system the crate reads), and the real Amiga
//! and Atari ST dumps in `UNI_ASSETS_SAMPLES` when present.

mod common;

use common::{adf, fat12};
use std::path::PathBuf;
use uni_assets_extractor::{Error, Kind, Medium};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn big() -> Vec<u8> {
    (0..40_000u32).map(|i| (i * 7 % 251) as u8).collect()
}

/// OFS and FFS disks read back every file, in folders, one long enough to need an extension
/// block; a damaged data block (OFS) or header block is reported.
#[test]
fn amigados_disks() {
    let dir = fresh("disks_amiga");
    let long = big();
    for ffs in [false, true] {
        let files: [(&str, &[u8]); 3] = [
            ("s/startup-sequence", b"game\n"),
            ("Game", &long),
            ("data/levels.dat", b"levels"),
        ];
        let path = dir.join(if ffs { "ffs.adf" } else { "ofs.adf" });
        std::fs::write(&path, adf(ffs, &files)).unwrap();
        let m = Medium::open(&path).unwrap();
        assert_eq!(m.kind(), Kind::AmigaDisk);
        let fs = if ffs { "AmigaDOS FFS" } else { "AmigaDOS OFS" };
        assert!(
            m.details().contains(&("file system", fs.into())),
            "{:?}",
            m.details()
        );
        assert!(m.details().contains(&("volume", "TESTDISK".into())));
        let paths: Vec<&str> = m.entries().iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["Game", "data/levels.dat", "s/startup-sequence"]);
        assert_eq!(m.read("GAME").unwrap(), long);
        assert_eq!(m.read("Data/Levels.dat").unwrap(), b"levels");
        assert_eq!(m.disk_image().unwrap().len(), 901_120);
    }

    let mut img = adf(false, &[("Game", &long)]);
    img[883 * 512 + 100] ^= 1; // the first data block (882 is the file header)
    let path = dir.join("bad-data.adf");
    std::fs::write(&path, &img).unwrap();
    assert!(matches!(
        Medium::open(&path).unwrap().read("Game"),
        Err(Error::Damaged(_))
    ));
    let mut img = adf(false, &[("Game", b"x")]);
    img[882 * 512 + 300] ^= 1; // the file header
    std::fs::write(&path, &img).unwrap();
    assert!(matches!(Medium::open(&path), Err(Error::Damaged(_))));
}

/// A disk in a game's own format: no entries, the raw image for the game.
#[test]
fn own_format_disk() {
    let dir = fresh("disks_own");
    let mut img = vec![0u8; 901_120];
    img[..4].copy_from_slice(b"DOS2");
    img[1000] = 42;
    let path = dir.join("data.adf");
    std::fs::write(&path, &img).unwrap();
    let m = Medium::open(&path).unwrap();
    assert_eq!(m.kind(), Kind::AmigaDisk);
    assert!(m.entries().is_empty());
    assert_eq!(m.disk_image().unwrap()[1000], 42);
    assert!(
        m.details()
            .iter()
            .any(|(k, v)| *k == "file system" && v.contains("own format"))
    );

    let st = dir.join("data.st");
    std::fs::write(&st, vec![0u8; 819_200]).unwrap();
    let m = Medium::open(&st).unwrap();
    assert_eq!(m.kind(), Kind::FloppyDisk);
    assert!(m.details().contains(&(
        "geometry",
        "80 tracks, 2 sides, 10 sectors a track (by its size)".into()
    )));
}

/// An MSA archive: whole tracks stored, empty ones run-length coded.
fn msa(img: &[u8]) -> Vec<u8> {
    let track = 9 * 512;
    let tracks = img.len() / track / 2;
    let mut out = vec![0x0E, 0x0F, 0, 9, 0, 1, 0, 0];
    out.extend_from_slice(&(tracks as u16 - 1).to_be_bytes());
    for t in img.chunks(track) {
        if t.iter().all(|&b| b == 0) {
            out.extend_from_slice(&4u16.to_be_bytes());
            out.extend_from_slice(&[0xE5, 0, 0x12, 0x00]);
        } else {
            out.extend_from_slice(&(track as u16).to_be_bytes());
            out.extend_from_slice(t);
        }
    }
    out
}

/// A FAT12 floppy reads back its files, in a folder, one over several clusters; the same
/// disk as an MSA archive reads the same.
#[test]
fn fat_floppies_and_msa() {
    let dir = fresh("disks_fat");
    let long: Vec<u8> = (0..3000u32).map(|i| (i % 253) as u8).collect();
    let files: [(&str, &[u8]); 3] = [
        ("GAME.PRG", &long),
        ("README.TXT", b"hello"),
        ("DATA/LEVELS.DAT", b"levels"),
    ];
    let img = fat12(&files);
    let st = dir.join("game.st");
    std::fs::write(&st, &img).unwrap();
    let m = Medium::open(&st).unwrap();
    assert_eq!(m.kind(), Kind::FloppyDisk);
    assert!(
        m.details().contains(&("file system", "FAT12".into())),
        "{:?}",
        m.details()
    );
    assert!(
        m.details()
            .iter()
            .any(|(k, v)| *k == "platform" && v.starts_with("Atari ST"))
    );
    let paths: Vec<&str> = m.entries().iter().map(|e| e.path.as_str()).collect();
    assert_eq!(paths, ["DATA/LEVELS.DAT", "GAME.PRG", "README.TXT"]);
    assert_eq!(m.read("game.prg").unwrap(), long);
    assert_eq!(m.read("DATA/LEVELS.DAT").unwrap(), b"levels");

    let packed = dir.join("game.msa");
    std::fs::write(&packed, msa(&img)).unwrap();
    let a = Medium::open(&packed).unwrap();
    assert_eq!(a.kind(), Kind::FloppyDisk);
    assert_eq!(a.entries(), m.entries());
    assert_eq!(a.disk_image().unwrap(), &img[..]);
    assert_eq!(a.files(), std::slice::from_ref(&packed));
}

/// Disks in a folder are found by the nested walk, by content.
#[test]
fn disks_found_in_a_folder() {
    let dir = fresh("disks_folder");
    std::fs::write(dir.join("one.bin"), adf(true, &[("x", b"x")])).unwrap();
    std::fs::write(dir.join("two.bin"), fat12(&[("X.TXT", b"x")])).unwrap();
    std::fs::write(dir.join("notes.txt"), b"not a disk").unwrap();
    let folder = Medium::open(&dir).unwrap();
    let kinds: Vec<(String, Kind)> = folder
        .nested()
        .map(|(p, m)| (p, m.unwrap().kind()))
        .collect();
    assert_eq!(
        kinds,
        [
            ("one.bin".into(), Kind::AmigaDisk),
            ("two.bin".into(), Kind::FloppyDisk)
        ]
    );
}

fn sample(rel: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?).join(rel);
    p.exists().then_some(p).or_else(|| {
        eprintln!("skipped: no {rel}");
        None
    })
}

/// The real Shadowlands disks: the program disk carries an empty AmigaDOS file system (the
/// game loads raw blocks), the data disk and the Atari ST disks the game's own format; all
/// open, all hand over their raw image.
#[test]
fn real_amiga_and_atari_disks() {
    let cases = [
        (
            "shadowlands/amiga/disk1.adf",
            Kind::AmigaDisk,
            "AmigaDOS OFS",
        ),
        ("shadowlands/amiga/disk2.adf", Kind::AmigaDisk, "none"),
        ("shadowlands/atari/disk1.st", Kind::FloppyDisk, "none"),
        ("shadowlands/atari/disk2.st", Kind::FloppyDisk, "none"),
    ];
    for (rel, kind, fs) in cases {
        let Some(p) = sample(rel) else { continue };
        let m = Medium::open(&p).unwrap_or_else(|e| panic!("{rel}: {e}"));
        assert_eq!(m.kind(), kind, "{rel}");
        assert!(
            m.details()
                .iter()
                .any(|(k, v)| *k == "file system" && v.starts_with(fs)),
            "{rel}: {:?}",
            m.details()
        );
        assert!(m.entries().is_empty(), "{rel}");
        assert_eq!(
            m.disk_image().unwrap().len() as u64,
            std::fs::metadata(&p).unwrap().len()
        );
    }
}
