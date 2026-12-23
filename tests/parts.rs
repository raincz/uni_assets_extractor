//! Hash checks over parts of a medium: a range of a file, a disc track (whole or a range),
//! a range of a raw disk image. Bytes outside a range may differ; bytes inside may not.

mod common;

use common::made_disc;
use std::path::PathBuf;
use uni_assets_extractor::manifest::{FileCheck, KnownMedium};
use uni_assets_extractor::{Error, Kind, Manifest, MatchedBy, Medium, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A known medium of `kind` checked by `check` only (and `markers`, so a failed check still
/// shows as a resemblance with its problem); its hash taken from `m`.
fn by(kind: Kind, m: &Medium, mut check: FileCheck, markers: &[&str]) -> Manifest {
    check.sha256 = Some(part_sha(m, &check));
    Manifest {
        media: vec![KnownMedium {
            id: "x".into(),
            title: "x".into(),
            kind: Some(kind),
            files: vec![check],
            markers: markers.iter().map(|p| p.to_string()).collect(),
            ..Default::default()
        }],
        sets: Vec::new(),
    }
}

/// SHA-256 of a part, computed here from the bytes the medium hands out.
fn part_sha(m: &Medium, c: &FileCheck) -> String {
    use sha2::{Digest, Sha256};
    let whole = if let Some(n) = c.track {
        m.read_track(n).unwrap()
    } else if c.image {
        m.disk_image().unwrap().to_vec()
    } else {
        m.read(c.path.as_deref().unwrap()).unwrap()
    };
    let bytes = match c.range {
        Some([off, len]) => &whole[off as usize..(off + len) as usize],
        None => &whole[..],
    };
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn found(dir: &std::path::Path, m: &Manifest) -> Option<(MatchedBy, Vec<String>)> {
    scan(dir, m)
        .unwrap()
        .found
        .into_iter()
        .find(|f| f.id == "x")
        .map(|f| (f.by, f.problems))
}

#[test]
fn file_range() {
    let dir = fresh("parts_file");
    std::fs::write(dir.join("SLOT.PAK"), b"live bytes|unused slack").unwrap();
    let m = Medium::open(&dir).unwrap();
    let manifest = by(
        Kind::Folder,
        &m,
        FileCheck {
            path: Some("slot.pak".into()),
            range: Some([0, 10]),
            ..Default::default()
        },
        &["SLOT.PAK"],
    );
    manifest.validate().unwrap();
    assert_eq!(found(&dir, &manifest).unwrap().0, MatchedBy::Content);
    std::fs::write(dir.join("SLOT.PAK"), b"live bytes|other slack!").unwrap();
    assert_eq!(
        found(&dir, &manifest).unwrap().0,
        MatchedBy::Content,
        "outside the range"
    );
    std::fs::write(dir.join("SLOT.PAK"), b"LIVE bytes|other slack!").unwrap();
    let (by, problems) = found(&dir, &manifest).unwrap();
    assert_eq!(by, MatchedBy::Resembles);
    assert_eq!(
        problems,
        ["bytes 0..10 of slot.pak differs from the known copy"]
    );
    std::fs::write(dir.join("SLOT.PAK"), b"live").unwrap();
    let (_, problems) = found(&dir, &manifest).unwrap();
    assert!(
        problems[0].contains("shorter than the range"),
        "{problems:?}"
    );
}

#[test]
fn track_whole_and_range() {
    let dir = fresh("parts_track");
    made_disc(&dir);
    let cue = dir.join("Game.cue");
    let m = Medium::open(&cue).unwrap();
    let described = KnownMedium::describe("d", &m).unwrap();
    assert!(
        described.files.iter().any(|f| f.track == Some(2)),
        "audio tracks described"
    );
    assert!(
        described.files.iter().all(|f| f.track != Some(1)),
        "not the data track"
    );

    let manifest = by(
        Kind::DiscImage,
        &m,
        FileCheck {
            track: Some(2),
            range: Some([0, 5 * 2352]),
            ..Default::default()
        },
        &["HELLO.TXT"],
    );
    manifest.validate().unwrap();
    assert_eq!(found(&cue, &manifest).unwrap().0, MatchedBy::Content);
    // The audio file stores a 150-sector pregap before the track.
    let audio = dir.join("Game (Track 2).bin");
    let mut bytes = std::fs::read(&audio).unwrap();
    bytes[(150 + 7) * 2352] ^= 0xFF;
    std::fs::write(&audio, &bytes).unwrap();
    assert_eq!(
        found(&cue, &manifest).unwrap().0,
        MatchedBy::Content,
        "outside the range"
    );
    bytes[(150 + 2) * 2352] ^= 0xFF;
    std::fs::write(&audio, &bytes).unwrap();
    assert_eq!(found(&cue, &manifest).unwrap().0, MatchedBy::Resembles);
}

#[test]
fn image_range() {
    let dir = fresh("parts_image");
    let mut img = vec![0u8; 901_120];
    img[..4].copy_from_slice(b"DOS2");
    img[600] = 1;
    let path = dir.join("data.adf");
    std::fs::write(&path, &img).unwrap();
    let m = Medium::open(&path).unwrap();
    let described = KnownMedium::describe("d", &m).unwrap();
    assert!(
        described.files.iter().any(|f| f.image),
        "the raw image of a disk with no file system"
    );
    let manifest = by(
        Kind::AmigaDisk,
        &m,
        FileCheck {
            image: true,
            range: Some([512, 512]),
            ..Default::default()
        },
        &[],
    );
    assert_eq!(found(&path, &manifest).unwrap().0, MatchedBy::Content);
    img[5000] = 9;
    std::fs::write(&path, &img).unwrap();
    assert_eq!(
        found(&path, &manifest).unwrap().0,
        MatchedBy::Content,
        "outside the range"
    );
    img[700] = 9;
    std::fs::write(&path, &img).unwrap();
    assert!(
        found(&path, &manifest).is_none(),
        "no file system, no markers: not found at all"
    );
}

#[test]
fn checks_are_validated() {
    let check = |f: FileCheck| {
        Manifest {
            media: vec![KnownMedium {
                id: "x".into(),
                title: "x".into(),
                files: vec![FileCheck {
                    sha256: Some("0".repeat(64)),
                    ..f
                }],
                ..Default::default()
            }],
            sets: Vec::new(),
        }
        .validate()
    };
    let bad = |r: Result<(), Error>| matches!(r, Err(Error::Manifest(_)));
    assert!(bad(check(FileCheck {
        path: Some("A".into()),
        track: Some(1),
        ..Default::default()
    })));
    assert!(bad(check(FileCheck {
        track: Some(1),
        image: true,
        ..Default::default()
    })));
    assert!(bad(check(FileCheck {
        track: Some(1),
        range: Some([0, 0]),
        ..Default::default()
    })));
    assert!(bad(check(FileCheck::default())), "no path, no size");
    assert!(
        check(FileCheck {
            track: Some(2),
            range: Some([0, 2352]),
            ..Default::default()
        })
        .is_ok()
    );
    let mut m = Manifest::from_toml(
        "[[medium]]\nid = \"x\"\ntitle = \"x\"\n[[medium.variant]]\nfiles = [{ size = 1, sha256 = \"0000000000000000000000000000000000000000000000000000000000000000\", range = [0, 1] }]\n",
    );
    assert!(matches!(m, Err(Error::Manifest(_))), "a range in a variant");
    m = Manifest::from_toml(
        "[[medium]]\nid = \"x\"\ntitle = \"x\"\nfiles = [{ track = 3, range = [0, 150528], md5 = \"00000000000000000000000000000000\" }]\n",
    );
    assert!(m.is_ok());
}

/// The real disc, two dumps: a check over the first 64 sectors of audio track 3 taken from
/// GOG's image recognises the CloneCD dump too, and most whole audio tracks agree.
#[test]
fn real_track_ranges_across_dumps() {
    let Some(samples) = std::env::var_os("UNI_ASSETS_SAMPLES").map(PathBuf::from) else {
        return;
    };
    let (gog, ccd) = (
        samples.join("mc2-gog-install/game.ins"),
        samples.join("netherworlds-cd/Magic Carpet 2.ccd"),
    );
    if !gog.exists() || !ccd.exists() {
        eprintln!("skipped: no MC2 disc dumps");
        return;
    }
    let g = Medium::open(&gog).unwrap();
    let manifest = by(
        Kind::DiscImage,
        &g,
        FileCheck {
            track: Some(3),
            range: Some([0, 64 * 2352]),
            ..Default::default()
        },
        &[],
    );
    assert_eq!(found(&ccd, &manifest).unwrap().0, MatchedBy::Content);

    let a = KnownMedium::describe("a", &g).unwrap();
    let b = KnownMedium::describe("b", &Medium::open(&ccd).unwrap()).unwrap();
    let tracks = |k: &KnownMedium| -> Vec<(u32, Option<String>)> {
        k.files
            .iter()
            .filter_map(|f| f.track.map(|t| (t, f.sha256.clone())))
            .collect()
    };
    let (ta, tb) = (tracks(&a), tracks(&b));
    assert_eq!(ta.len(), 27);
    let same = ta.iter().filter(|t| tb.contains(t)).count();
    assert!(same >= 20, "{same} of 27 audio tracks agree");
}
