//! Exploring media with no manifest: forced kinds, the nested walk, details and container
//! hashes, and a draft manifest that reads at once.

mod common;

use common::{HELLO, cooked_iso, made_disc};
use std::path::PathBuf;
use uni_assets_extractor::manifest::{self, DescribeOptions, DraftOptions, KnownMedium};
use uni_assets_extractor::{Error, Kind, Medium, View, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A cooked image with trailing junk is refused by detection and opens when forced; a
/// forced kind that does not fit says why; kinds parse by their short names.
#[test]
fn forced_kinds() {
    let dir = fresh("explore_forced");
    let mut odd = cooked_iso();
    odd.extend_from_slice(b"trailing junk");
    let path = dir.join("odd.iso");
    std::fs::write(&path, &odd).unwrap();
    assert!(matches!(Medium::open(&path), Err(Error::Unsupported(_))));
    let m = Medium::open_as(&path, Kind::DiscImage).unwrap();
    assert_eq!(m.read("HELLO.TXT").unwrap(), HELLO);

    assert!(matches!(
        Medium::open_as(&path, Kind::InnoInstaller),
        Err(Error::Unsupported(_))
    ));
    assert!(Medium::open_as(&path, Kind::Folder).is_err());
    assert!(Medium::open_as(&dir, Kind::DiscImage).is_err());
    assert_eq!("disc".parse::<Kind>().unwrap(), Kind::DiscImage);
    assert_eq!("installer".parse::<Kind>().unwrap(), Kind::InnoInstaller);
    assert!("fish".parse::<Kind>().is_err());

    let folder = Medium::open(&dir).unwrap();
    let nested = folder.open_nested_as("odd.iso", Kind::DiscImage).unwrap();
    assert_eq!(nested.kind(), Kind::DiscImage);
}

/// The nested walk yields a disc once (not once per part), skips an executable that is no
/// installer, and yields a cue sheet whose image is missing with its error. A disc tells
/// its layout and is made of its image files and sheet.
#[test]
fn nested_walk_details_and_hashes() {
    let dir = fresh("explore_nested");
    let disc = dir.join("disc");
    std::fs::create_dir(&disc).unwrap();
    made_disc(&disc);
    std::fs::write(dir.join("GAME.EXE"), b"MZ a dos program").unwrap();
    std::fs::write(
        dir.join("lost.cue"),
        "FILE \"lost.bin\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n",
    )
    .unwrap();
    let folder = Medium::open(&dir).unwrap();
    let nested: Vec<(String, Result<Medium, Error>)> = folder.nested().collect();
    assert_eq!(
        nested.len(),
        2,
        "{:?}",
        nested.iter().map(|n| &n.0).collect::<Vec<_>>()
    );
    assert_eq!(nested[0].0, "disc/Game (Track 1).bin");
    let m = nested[0].1.as_ref().unwrap();
    assert_eq!(nested[1].0, "lost.cue");
    assert!(matches!(nested[1].1, Err(Error::Incomplete(_))));

    let details = m.details();
    assert!(
        details.contains(&("layout", "cue sheet Game.cue".into())),
        "{details:?}"
    );
    assert!(
        details
            .iter()
            .any(|(k, v)| *k == "data track" && v.starts_with("raw Mode 1"))
    );
    let pieces = m
        .container_hashes(&mut uni_assets_extractor::Quiet)
        .unwrap();
    let names: Vec<&str> = pieces.iter().map(|p| p.0.as_str()).collect();
    assert_eq!(
        names,
        ["Game (Track 1).bin", "Game (Track 2).bin", "Game.cue"]
    );
    assert!(
        Medium::open(&dir)
            .unwrap()
            .container_hashes(&mut uni_assets_extractor::Quiet)
            .unwrap()
            .is_empty()
    );
}

/// A description can be narrowed to some files, or to the container only.
#[test]
fn describe_options() {
    let dir = fresh("explore_describe");
    std::fs::create_dir_all(dir.join("DATA/SUB")).unwrap();
    for p in ["DATA/A.DAT", "DATA/SUB/B.DAT", "README.TXT"] {
        std::fs::write(dir.join(p), p).unwrap();
    }
    let m = Medium::open(&dir).unwrap();
    let only = |files: &[&str]| {
        let opts = DescribeOptions {
            files: files.iter().map(|f| f.to_string()).collect(),
            container_only: false,
        };
        let km = KnownMedium::describe_with("x", &m, &opts).unwrap();
        km.files
            .into_iter()
            .map(|f| f.path.unwrap())
            .collect::<Vec<_>>()
    };
    assert_eq!(only(&["data/*"]), ["DATA/A.DAT"]);
    assert_eq!(only(&["DATA/**"]), ["DATA/A.DAT", "DATA/SUB/B.DAT"]);
    assert_eq!(
        only(&["**/b.dat", "*.txt"]),
        ["DATA/SUB/B.DAT", "README.TXT"]
    );

    let disc = fresh("explore_describe_disc");
    made_disc(&disc);
    let d = Medium::open(&disc.join("Game.cue")).unwrap();
    let opts = DescribeOptions {
        container_only: true,
        ..Default::default()
    };
    let km = KnownMedium::describe_with("d", &d, &opts).unwrap();
    assert!(km.files.is_empty());
    assert_eq!(km.variants[0].files.len(), 3);
    // A folder has no container: it keeps its files.
    assert_eq!(
        KnownMedium::describe_with("f", &m, &opts)
            .unwrap()
            .files
            .len(),
        3
    );
}

/// A draft of two copies: each described with what is nested in it (`holds` filled), one
/// set with an alternative per copy; it validates, a scan satisfies it, a view reads through
/// it; markers are paths only that medium has.
#[test]
fn draft_reads_at_once() {
    let root = fresh("explore_draft");
    let a = root.join("copy-a");
    std::fs::create_dir(&a).unwrap();
    made_disc(&a);
    let b = root.join("copy-b.iso");
    std::fs::write(&b, cooked_iso()).unwrap();
    let opts = DraftOptions {
        markers: 2,
        ..Default::default()
    };
    let d = manifest::draft(&[&a, &b], &opts).unwrap();
    assert!(d.notes.is_empty(), "{:?}", d.notes);
    let m = &d.manifest;
    m.validate().unwrap();
    let ids: Vec<&str> = m.media.iter().map(|k| k.id.as_str()).collect();
    assert_eq!(ids, ["copy-a", "game-track-1", "copy-b"]);
    assert_eq!(m.media[0].holds, ["game-track-1"]);
    assert_eq!(m.sets[0].alternatives.len(), 2);
    assert!(m.media[2].markers.is_empty(), "HELLO.TXT is on both discs");
    assert!(m.media[0].markers.iter().all(|p| p.contains("Game")));

    let report = scan(&a, m).unwrap();
    assert!(report.set("game").unwrap().satisfied(), "{report:#?}");
    let view = View::open(m, &report, "game").unwrap();
    assert!(view.exists("Game.cue"));
    let disc = view.medium("copy-a").unwrap();
    assert_eq!(disc.kind(), Kind::Folder);

    let text = m.to_toml();
    assert_eq!(
        uni_assets_extractor::Manifest::from_toml(&text).unwrap(),
        *m
    );
}
