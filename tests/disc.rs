//! Disc images: a tiny disc made for the test (ISO 9660, raw Mode 1 sectors with EDCs, a
//! multi-file cue sheet with an audio track), and the real discs in `UNI_ASSETS_SAMPLES` when
//! present (a CloneCD dump, a cooked ISO, GOG's raw image with its `.ins` cue sheet, and the
//! same image inside the GOG installer).

use std::path::PathBuf;
use uni_assets_extractor::manifest::KnownMedium;
use uni_assets_extractor::{Error, Kind, Manifest, Medium, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

mod common;
use common::{HELLO, cooked_iso, made_disc};

/// Opened by its cue sheet or its data image, the disc is the same: both images and the
/// sheet as its files, the data track's files, the audio track without its pregap.
#[test]
fn made_disc_reads_through_any_part() {
    let dir = fresh("disc_made");
    made_disc(&dir);
    let by_cue = Medium::open(&dir.join("Game.cue")).unwrap();
    let by_bin = Medium::open(&dir.join("Game (Track 1).bin")).unwrap();
    assert_eq!(by_cue.kind(), Kind::DiscImage);
    let mut files = by_cue.files().to_vec();
    files.sort();
    assert_eq!(
        files,
        [
            dir.join("Game (Track 1).bin"),
            dir.join("Game (Track 2).bin"),
            dir.join("Game.cue")
        ]
    );
    assert_eq!(by_bin.files().len(), 3);
    assert_eq!(by_cue.read("hello.txt").unwrap(), HELLO);
    let tracks = by_cue.tracks();
    assert_eq!(tracks.len(), 2);
    assert!(!tracks[0].audio && tracks[1].audio);
    assert_eq!(tracks[1].sectors, 10);
    let pcm = by_bin.read_track(2).unwrap();
    let audio = std::fs::read(dir.join("Game (Track 2).bin")).unwrap();
    assert_eq!(pcm, audio[150 * 2352..]);

    // A folder holding it: one disc found, not one per part.
    let report = scan(
        &dir,
        &Manifest {
            media: vec![KnownMedium::describe("game", &by_cue).unwrap()],
            sets: Vec::new(),
        },
    )
    .unwrap();
    assert_eq!(report.found.len(), 1, "{report:#?}");
    assert_eq!(
        report.found[0].by,
        uni_assets_extractor::MatchedBy::Container { variant: 0 }
    );
}

/// A changed byte in a raw sector fails its EDC; the same bytes cooked (no EDC) read; a cue
/// sheet whose image is missing is reported, by the medium and by a scan.
#[test]
fn damage_and_missing_parts() {
    let dir = fresh("disc_damage");
    made_disc(&dir);
    let bin = dir.join("Game (Track 1).bin");
    let mut bytes = std::fs::read(&bin).unwrap();
    bytes[19 * 2352 + 16 + 3] ^= 0x20;
    std::fs::write(&bin, &bytes).unwrap();
    let m = Medium::open(&bin).unwrap();
    assert!(matches!(m.read("HELLO.TXT"), Err(Error::Damaged(_))));
    drop(m); // a disc keeps its image files open; Windows will not delete an open file

    let iso = dir.join("cooked.iso");
    std::fs::write(&iso, cooked_iso()).unwrap();
    assert_eq!(
        Medium::open(&iso).unwrap().read("HELLO.TXT").unwrap(),
        HELLO
    );

    std::fs::remove_file(dir.join("Game (Track 2).bin")).unwrap();
    assert!(matches!(
        Medium::open(&dir.join("Game.cue")),
        Err(Error::Incomplete(_))
    ));
    std::fs::remove_file(&bin).unwrap();
    std::fs::remove_file(&iso).unwrap();
    let report = scan(&dir, &Manifest::default()).unwrap();
    assert!(
        report
            .unrecognised
            .iter()
            .any(|u| u.at.last().unwrap() == "Game.cue" && u.problems[0].contains("not beside it")),
        "{report:#?}"
    );
}

fn sample(rel: &str) -> Option<PathBuf> {
    let p = PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?).join(rel);
    if p.exists() {
        Some(p)
    } else {
        eprintln!("skipped: no {rel}");
        None
    }
}

/// The same disc three ways (a CloneCD dump opened by its `.ccd`, a cooked ISO, GOG's raw
/// image opened by its `.ins` cue sheet) holds the same files with the same bytes, every
/// raw sector's EDC checked; the two with audio list the same tracks, and their audio
/// matches.
#[test]
fn real_discs_agree() {
    let (Some(ccd), Some(iso), Some(gog)) = (
        sample("netherworlds-cd/Magic Carpet 2.ccd"),
        sample("Magic Carpet II.iso"),
        sample("mc2-gog-install/game.ins"),
    ) else {
        return;
    };
    let discs: Vec<Medium> = [&ccd, &iso, &gog]
        .iter()
        .map(|p| Medium::open(p).unwrap_or_else(|e| panic!("{}: {e}", p.display())))
        .collect();
    let clonecd = &discs[0];
    assert_eq!(
        clonecd.files().len(),
        4,
        "img, cue, ccd and sub: {:?}",
        clonecd.files()
    );
    for m in &discs[1..] {
        assert_eq!(m.entries(), clonecd.entries(), "{}", m.name());
    }
    for e in clonecd.entries() {
        let want = clonecd.read(&e.path).unwrap();
        for m in &discs[1..] {
            assert!(m.read(&e.path).unwrap() == want, "{}: {}", m.name(), e.path);
        }
    }
    let (a, b) = (clonecd.tracks(), discs[2].tracks());
    assert_eq!(a.len(), 28);
    assert_eq!(a.len(), b.len());
    assert!(
        discs[1].tracks().len() == 1,
        "a cooked ISO: its data track only"
    );
    // A late track, well clear of the differently stored pregaps, sounds the same.
    assert_eq!(a[20].sectors, b[20].sectors);
    assert!(clonecd.read_track(21).unwrap() == discs[2].read_track(21).unwrap());
}

/// GOG's raw disc image inside the installer opens as a disc of its own, finding its `.ins`
/// cue sheet inside the installer too: the same files and tracks as the installed copy.
#[test]
fn real_disc_nested_in_the_installer() {
    let (Some(exe), Some(installed)) = (
        sample("setup_magic_carpet_2_1.0_(28044).exe"),
        sample("mc2-gog-install/game.gog"),
    ) else {
        return;
    };
    let inst = Medium::open(&exe).unwrap();
    let nested = inst.open_nested("game.gog").unwrap();
    let direct = Medium::open(&installed).unwrap();
    assert_eq!(nested.kind(), Kind::DiscImage);
    assert!(nested.files().is_empty(), "held in memory");
    assert_eq!(nested.entries(), direct.entries());
    assert_eq!(nested.tracks(), direct.tracks());
    let by_sheet = inst.open_nested("GAME.INS").unwrap();
    assert_eq!(by_sheet.tracks().len(), 28);
}
