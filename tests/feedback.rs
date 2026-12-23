//! What the first port's verification asked for: a kind on each known medium, stored names,
//! both hashes recorded, and drafts that merge a container met twice.

mod common;

use common::{cooked_iso, made_disc};
use std::path::PathBuf;
use uni_assets_extractor::manifest::{self, DraftOptions, KnownMedium, StoreAs};
use uni_assets_extractor::{Error, Kind, Manifest, MatchedBy, Medium, Quiet, Store, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A known medium of one kind is never matched by a medium of another, however alike their
/// contents: a folder holding the disc is not "the installer that holds the disc".
#[test]
fn kind_decides_first() {
    let dir = fresh("feedback_kind");
    made_disc(&dir);
    let disc = Medium::open(&dir.join("Game.cue")).unwrap();
    let holds = |id: &str, kind| KnownMedium {
        id: id.into(),
        title: id.into(),
        kind: Some(kind),
        holds: vec!["disc".into()],
        ..Default::default()
    };
    let manifest = Manifest {
        media: vec![
            KnownMedium::describe("disc", &disc).unwrap(),
            holds("installer", Kind::GogInstaller),
            holds("folder", Kind::Folder),
        ],
        sets: Vec::new(),
    };
    manifest.validate().unwrap();
    assert_eq!(manifest.media[0].kind, Some(Kind::DiscImage));
    let r = scan(&dir, &manifest).unwrap();
    let ids: Vec<&str> = r.found.iter().map(|f| f.id.as_str()).collect();
    assert_eq!(ids, ["disc", "folder"], "{r:#?}");
}

/// Descriptions record MD5 and SHA-256 both; a quick check trusts the MD5 a medium records,
/// a thorough one reads the bytes and checks every hash.
#[test]
fn both_hashes() {
    let dir = fresh("feedback_hashes");
    std::fs::write(dir.join("A.DAT"), b"a").unwrap();
    let km = KnownMedium::describe("x", &Medium::open(&dir).unwrap()).unwrap();
    assert!(km.files[0].md5.is_some() && km.files[0].sha256.is_some());

    const SW: &str = "setup_shadoworlds_0.9.1_(47187).exe";
    let Some(samples) = std::env::var_os("UNI_ASSETS_SAMPLES").map(PathBuf::from) else {
        return;
    };
    let path = samples.join(SW);
    if !path.exists() {
        return;
    }
    let mut known = KnownMedium::describe("sw", &Medium::open(&path).unwrap()).unwrap();
    known.variants.clear();
    let f = known
        .files
        .iter_mut()
        .find(|f| f.path.as_deref() == Some("CD/SHADOW.img"))
        .unwrap();
    f.sha256 = Some("0".repeat(64)); // the record's MD5 still matches
    let manifest = Manifest {
        media: vec![known],
        sets: Vec::new(),
    };
    let store_dir = fresh("feedback_hashes_store");
    std::fs::copy(&path, store_dir.join(SW)).unwrap();
    let mut store = Store::open(&store_dir, &manifest).unwrap();
    assert_eq!(
        store.status().unwrap().found[0].by,
        MatchedBy::Content,
        "quick: the record"
    );
    let checked = store.verify(&mut Quiet).unwrap();
    assert_eq!(
        checked.found[0].by,
        MatchedBy::Resembles,
        "thorough: the bytes"
    );
}

/// An import puts a medium in the folder the manifest names, and a single-file medium under
/// the file name it names; a name for a medium of several files is refused; names are
/// checked.
#[test]
fn stored_names() {
    let root = fresh("feedback_names");
    let iso = root.join("Some Dump (Europe).iso");
    std::fs::write(&iso, cooked_iso()).unwrap();
    let mut km = KnownMedium::describe("disc", &Medium::open(&iso).unwrap()).unwrap();
    km.store = StoreAs {
        folder: Some("The Game".into()),
        file: Some("GAME.ISO".into()),
    };
    let manifest = Manifest {
        media: vec![km],
        sets: Vec::new(),
    };
    manifest.validate().unwrap();
    let mut store = Store::open(&root.join("gamedata"), &manifest).unwrap();
    let status = store
        .import(&scan(&iso, &manifest).unwrap(), &[0], false, &mut Quiet)
        .unwrap();
    assert!(root.join("gamedata/The Game/GAME.ISO").is_file());
    assert_eq!(status.found[0].id, "disc");

    // A single file with no folder named is stored directly in the store: under its own
    // name by default, under the manifest's when it names one; `replace` swaps the file.
    for (file, want) in [
        (None, "Some Dump (Europe).iso"),
        (Some("GAME.ISO"), "GAME.ISO"),
    ] {
        let mut flat = manifest.clone();
        flat.media[0].store = StoreAs {
            folder: None,
            file: file.map(Into::into),
        };
        flat.validate().unwrap();
        let dir = root.join(format!("flat-{want}"));
        let mut store = Store::open(&dir, &flat).unwrap();
        let report = scan(&iso, &flat).unwrap();
        assert_eq!(
            Store::destination(&dir, &flat, &report.found[0]).unwrap(),
            dir.join(want)
        );
        let status = store.import(&report, &[0], false, &mut Quiet).unwrap();
        assert!(dir.join(want).is_file(), "{want}");
        assert_eq!(status.found[0].files, [dir.join(want)]);
        assert!(matches!(
            store.import(&report, &[0], false, &mut Quiet),
            Err(Error::Exists(_))
        ));
        store.import(&report, &[0], true, &mut Quiet).unwrap();
        let left: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n != ".uniextract-index.toml")
            .collect();
        assert_eq!(left, [want], "nothing else left behind");
    }

    let multi = root.join("multi");
    std::fs::create_dir(&multi).unwrap();
    made_disc(&multi);
    let mut km =
        KnownMedium::describe("multi", &Medium::open(&multi.join("Game.cue")).unwrap()).unwrap();
    km.store.file = Some("GAME.BIN".into());
    let bad = Manifest {
        media: vec![km.clone()],
        sets: Vec::new(),
    };
    assert!(
        matches!(bad.validate(), Err(Error::Manifest(_))),
        "a variant of three files"
    );
    km.variants.clear();
    let unchecked = Manifest {
        media: vec![km],
        sets: Vec::new(),
    };
    let mut store = Store::open(&root.join("gamedata2"), &unchecked).unwrap();
    let report = scan(&multi.join("Game.cue"), &unchecked).unwrap();
    assert!(matches!(
        store.import(&report, &[0], false, &mut Quiet),
        Err(Error::Manifest(_))
    ));

    let named = |folder: &str| {
        let mut m = manifest.clone();
        m.media[0].store.folder = Some(folder.into());
        m.validate()
    };
    assert!(named("a/b").is_err() && named(".hidden").is_err() && named("..").is_err());
    let mut twice = manifest.clone();
    let mut other = twice.media[0].clone();
    other.id = "other".into();
    twice.media.push(other);
    assert!(
        matches!(twice.validate(), Err(Error::Manifest(_))),
        "one folder for two media"
    );
    let mut clash = manifest.clone();
    clash.media[0].store = StoreAs {
        folder: None,
        file: Some("other".into()),
    };
    let mut other = clash.media[0].clone();
    other.id = "other".into();
    other.store = StoreAs::default();
    clash.media.push(other);
    assert!(
        matches!(clash.validate(), Err(Error::Manifest(_))),
        "a file name that is another medium's folder"
    );
}

/// A draft meeting one container twice describes it once, both parents holding it; a
/// differing companion file makes it a second variant, not a second medium.
#[test]
fn draft_merges_a_container_met_twice() {
    let root = fresh("feedback_draft");
    let (a, b) = (root.join("a"), root.join("b"));
    for d in [&a, &b] {
        std::fs::create_dir(d).unwrap();
        made_disc(d);
    }
    let cue = std::fs::read_to_string(b.join("Game.cue")).unwrap();
    std::fs::write(b.join("Game.cue"), format!("REM ripped again\r\n{cue}")).unwrap();
    let d = manifest::draft(&[&a, &b], &DraftOptions::default()).unwrap();
    let ids: Vec<&str> = d.manifest.media.iter().map(|m| m.id.as_str()).collect();
    assert_eq!(ids, ["a", "game-track-1", "b"]);
    assert_eq!(d.manifest.media[0].holds, ["game-track-1"]);
    assert_eq!(d.manifest.media[2].holds, ["game-track-1"]);
    assert_eq!(d.manifest.media[1].variants.len(), 2);
    d.manifest.validate().unwrap();
}

/// The real case: the GOG installer and the folder it installed. One disc image between
/// them, the installer and the folder kept apart, and the folder never taken for the
/// installer.
#[test]
fn real_installer_and_install_folder() {
    let Some(samples) = std::env::var_os("UNI_ASSETS_SAMPLES").map(PathBuf::from) else {
        return;
    };
    let (exe, folder) = (
        samples.join("setup_magic_carpet_2_1.0_(28044).exe"),
        samples.join("mc2-gog-install"),
    );
    if !exe.exists() || !folder.exists() {
        eprintln!("skipped: no MC2 installer or install folder");
        return;
    }
    let opts = DraftOptions {
        describe: manifest::DescribeOptions {
            files: vec!["*.gog".into(), "*.ins".into(), "GAME/**".into()],
            ..Default::default()
        },
        ..Default::default()
    };
    let d = manifest::draft(&[&exe, &folder], &opts).unwrap();
    let m = &d.manifest;
    let kinds: Vec<(&str, Option<Kind>)> =
        m.media.iter().map(|k| (k.id.as_str(), k.kind)).collect();
    assert_eq!(
        kinds,
        [
            ("setup-magic-carpet-2-1-0-28044", Some(Kind::GogInstaller)),
            ("game", Some(Kind::DiscImage)),
            ("mc2-gog-install", Some(Kind::Folder)),
        ]
    );
    assert_eq!(m.media[1].variants.len(), 1, "the same image and cue sheet");
    let r = scan(&folder, m).unwrap();
    let ids: Vec<&str> = r.found.iter().map(|f| f.id.as_str()).collect();
    assert!(!ids.contains(&"setup-magic-carpet-2-1-0-28044"), "{ids:?}");
    assert!(
        ids.contains(&"mc2-gog-install") && ids.contains(&"game"),
        "{ids:?}"
    );
}
