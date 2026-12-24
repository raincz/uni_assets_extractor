//! Disc images: a tiny disc made for the test (ISO 9660, raw Mode 1 sectors with EDCs, a
//! multi-file cue sheet with an audio track), and the real discs in `UNI_ASSETS_SAMPLES` when
//! present (a CloneCD dump, a cooked ISO, GOG's raw image with its `.ins` cue sheet, and the
//! same image inside the GOG installer).

use std::path::PathBuf;
use uni_assets_extractor::manifest::KnownMedium;
use uni_assets_extractor::{Encoding, Error, Kind, Manifest, Medium, Quiet, Store, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

mod common;
use common::{HELLO, cooked_iso, made_disc, ogg_vorbis, raw};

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

/// A cue sheet giving an audio track its own Ogg Vorbis file in a folder (GOG's way, `MP3`
/// as the type): the track is the file as stored, timed from its last page, every page's CRC
/// checked; described, recognised and imported with the folder kept.
#[test]
fn ogg_track_in_a_folder() {
    let dir = fresh("disc_ogg");
    std::fs::write(dir.join("game.gog"), raw(&cooked_iso())).unwrap();
    std::fs::create_dir(dir.join("Music")).unwrap();
    let ogg = ogg_vorbis(441_000); // ten seconds
    std::fs::write(dir.join("Music/Track02.ogg"), &ogg).unwrap();
    std::fs::write(
        dir.join("game.ins"),
        "FILE \"game.gog\" BINARY\r\nTRACK 01 MODE1/2352\r\n    INDEX 01 00:00:00\r\n\
         FILE \"Music\\Track02.OGG\" MP3  \r\n\tTRACK 02 AUDIO\r\n    INDEX 01 00:00:00\r\n",
    )
    .unwrap();

    let m = Medium::open(&dir.join("game.ins")).unwrap();
    let t = m.tracks()[1];
    assert_eq!(
        (t.number, t.audio, t.encoding, t.sectors, t.bytes),
        (2, true, Encoding::Ogg, 750, ogg.len() as u64)
    );
    assert_eq!(m.tracks()[0].encoding, Encoding::Sectors);
    assert_eq!(m.read_track(2).unwrap(), ogg);
    assert_eq!(m.read("HELLO.TXT").unwrap(), HELLO);
    assert!(m.files().contains(&dir.join("Music/Track02.ogg")));
    // The image opens as the same disc.
    assert_eq!(
        Medium::open(&dir.join("game.gog")).unwrap().tracks().len(),
        2
    );

    // Described by its track (the file's bytes), recognised, imported with Music/ kept.
    let known = KnownMedium::describe("cd", &m).unwrap();
    let check = known.files.iter().find(|f| f.track == Some(2)).unwrap();
    assert_eq!(check.size, Some(ogg.len() as u64));
    let manifest = Manifest {
        media: vec![known],
        sets: Vec::new(),
    };
    let report = scan(&dir.join("game.ins"), &manifest).unwrap();
    assert!(
        report.found.iter().any(|f| f.id == "cd" && f.usable()),
        "{report:?}"
    );
    let store_dir = fresh("disc_ogg_store");
    let mut store = Store::open(&store_dir, &manifest).unwrap();
    let status = store.import(&report, &[0], false, &mut Quiet).unwrap();
    assert!(store_dir.join("cd/Music/Track02.ogg").is_file());
    assert!(
        status.found.iter().any(|f| f.id == "cd" && f.usable()),
        "{status:?}"
    );

    // A damaged page is reported, not handed over.
    let mut bad = ogg.clone();
    let n = bad.len() - 10;
    bad[n] ^= 1;
    std::fs::write(dir.join("Music/Track02.ogg"), &bad).unwrap();
    let m = Medium::open(&dir.join("game.ins")).unwrap();
    assert!(matches!(m.read_track(2), Err(Error::Damaged(_))));
}

/// Audio files other than Ogg Vorbis are refused by name; a path the sheet gives that is not
/// there is looked for beside the sheet.
#[test]
fn audio_files_refused_and_found_beside() {
    let dir = fresh("disc_audio_files");
    std::fs::write(dir.join("game.gog"), raw(&cooked_iso())).unwrap();
    std::fs::write(dir.join("t02.wav"), b"RIFF\0\0\0\0WAVEfmt ").unwrap();
    std::fs::write(dir.join("t03.ogg"), ogg_vorbis(44100)).unwrap();
    let sheet = |file: &str| {
        format!(
            "FILE \"game.gog\" BINARY\n TRACK 01 MODE1/2352\n  INDEX 01 00:00:00\n\
             FILE \"{file}\" WAVE\n TRACK 02 AUDIO\n  INDEX 01 00:00:00\n"
        )
    };
    std::fs::write(dir.join("game.cue"), sheet("t02.wav")).unwrap();
    match Medium::open(&dir.join("game.cue")) {
        Err(Error::Unsupported(why)) => assert!(why.contains("Ogg Vorbis"), "{why}"),
        other => panic!("{:?}", other.map(|m| m.tracks().to_vec())),
    }
    std::fs::write(dir.join("game.cue"), sheet("D:\\CD\\T03.OGG")).unwrap();
    let m = Medium::open(&dir.join("game.cue")).unwrap();
    assert_eq!(
        (m.tracks()[1].encoding, m.tracks()[1].sectors),
        (Encoding::Ogg, 75)
    );
}

/// Shadows over Riva's GOG installer: its `game.ins` gives tracks 2–13 as Ogg Vorbis files in
/// `MUSIC/`; each track reads as the installer's file.
#[test]
fn real_ogg_tracks_in_an_installer() {
    const RIVA: &str = "setup_realms_of_arkania_3_-_shadows_over_riva_1.0(a)_(37451).exe";
    let Some(path) = std::env::var_os("UNI_ASSETS_SAMPLES")
        .map(|d| PathBuf::from(d).join(RIVA))
        .filter(|p| p.exists())
    else {
        eprintln!("skipped: no {RIVA} in UNI_ASSETS_SAMPLES");
        return;
    };
    let installer = Medium::open(&path).unwrap();
    let disc = installer.open_nested("game.ins").unwrap();
    let tracks = disc.tracks();
    assert_eq!(tracks.len(), 13);
    assert_eq!(tracks[0].encoding, Encoding::Sectors);
    assert!(
        tracks[1..]
            .iter()
            .all(|t| t.audio && t.encoding == Encoding::Ogg && t.sectors > 75 * 60)
    );
    assert_eq!(
        disc.read_track(2).unwrap(),
        installer.read("MUSIC/Track02.ogg").unwrap()
    );
    assert!(disc.entry("DATA/CHAPT00S.SMK").is_some());
}
