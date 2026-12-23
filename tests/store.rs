//! The game's data folder: import, quick status from the index, full verify. On trees made
//! for the test, and on a real GOG installer from `UNI_ASSETS_SAMPLES` when present.

use std::path::{Path, PathBuf};
use uni_assets_extractor::manifest::{Alternative, KnownMedium, Role, Set};
use uni_assets_extractor::{Error, Manifest, MatchedBy, Medium, Progress, Quiet, Store, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

/// A small installed copy of a game, and a manifest knowing it by content.
fn game(root: &Path) -> (PathBuf, Manifest) {
    let src = root.join("player-copy");
    std::fs::create_dir_all(src.join("DATA")).unwrap();
    std::fs::write(src.join("DATA/LEVELS.DAT"), vec![7u8; 200_000]).unwrap();
    std::fs::write(src.join("DATA/PAL.DAT"), b"palette").unwrap();
    let known = KnownMedium::describe("install", &Medium::open(&src).unwrap()).unwrap();
    let manifest = Manifest {
        media: vec![known],
        sets: vec![Set {
            id: "game".into(),
            title: String::new(),
            mounts: Vec::new(),
            alternatives: vec![Alternative {
                roles: vec![Role {
                    role: "data".into(),
                    media: vec!["install".into()],
                    optional: false,
                }],
            }],
        }],
    };
    (src, manifest)
}

fn set_satisfied(r: &uni_assets_extractor::Report) -> bool {
    r.set("game").unwrap().satisfied()
}

/// Import copies the medium in under its id and the store then satisfies the set; the index
/// answers a status without reading the files (a change that keeps size and time goes
/// unseen), verify reads them and finds it, and the damage stays reported until fixed.
#[test]
fn import_status_verify() {
    let root = fresh("store_import_status_verify");
    let (src, manifest) = game(&root);
    let dir = root.join("gamedata");
    let mut store = Store::open(&dir, &manifest).unwrap();
    assert!(!set_satisfied(&store.status().unwrap()));

    let report = scan(&src, &manifest).unwrap();
    let status = store.import(&report, &[0], false, &mut Quiet).unwrap();
    assert!(set_satisfied(&status), "{status:#?}");
    assert_eq!(status.found[0].files, [dir.join("install")]);
    assert_eq!(
        std::fs::read(dir.join("install/DATA/PAL.DAT")).unwrap(),
        b"palette"
    );
    assert!(dir.join(".uniextract-index.toml").is_file());
    assert!(
        std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .all(|e| !e.file_name().to_string_lossy().starts_with(".import-")),
        "no staging left behind"
    );

    // Same size, same modification time, different bytes: the index is trusted...
    let pal = dir.join("install/DATA/PAL.DAT");
    let when = std::fs::metadata(&pal).unwrap().modified().unwrap();
    std::fs::write(&pal, b"PALETTE").unwrap();
    std::fs::File::options()
        .write(true)
        .open(&pal)
        .unwrap()
        .set_modified(when)
        .unwrap();
    let mut store = Store::open(&dir, &manifest).unwrap();
    assert!(set_satisfied(&store.status().unwrap()), "index trusted");
    // ...verify is not, and what it finds sticks.
    let checked = store.verify(&mut Quiet).unwrap();
    assert!(!set_satisfied(&checked));
    assert_eq!(checked.found[0].by, MatchedBy::Resembles);
    assert!(
        !set_satisfied(&store.status().unwrap()),
        "damage stays reported"
    );

    // Fixed (a new modification time): the next status sees it.
    std::fs::write(&pal, b"palette").unwrap();
    assert!(set_satisfied(&store.status().unwrap()));
}

/// An occupied id is refused without `replace` and replaced with it; a cancelled import
/// leaves nothing behind; stray files are reported, the store's own dot-files ignored.
#[test]
fn replace_cancel_and_strays() {
    let root = fresh("store_replace_cancel");
    let (src, manifest) = game(&root);
    let dir = root.join("gamedata");
    let mut store = Store::open(&dir, &manifest).unwrap();
    let report = scan(&src, &manifest).unwrap();
    store.import(&report, &[0], false, &mut Quiet).unwrap();
    assert!(matches!(
        store.import(&report, &[0], false, &mut Quiet),
        Err(Error::Exists(_))
    ));
    store.import(&report, &[0], true, &mut Quiet).unwrap();

    struct Cancel;
    impl Progress for Cancel {
        fn cancelled(&self) -> bool {
            true
        }
    }
    let other = fresh("store_replace_cancel_other");
    let mut empty = Store::open(&other, &manifest).unwrap();
    assert!(matches!(
        empty.import(&report, &[0], false, &mut Cancel),
        Err(Error::Cancelled)
    ));
    let left: Vec<_> = std::fs::read_dir(&other)
        .unwrap()
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert!(
        left.iter().all(|n| n == ".uniextract-index.toml"),
        "{left:?}"
    );

    std::fs::write(dir.join("notes.txt"), b"the player's notes").unwrap();
    std::fs::write(dir.join(".hidden"), b"x").unwrap();
    let status = store.status().unwrap();
    assert!(set_satisfied(&status));
    assert_eq!(status.unrecognised.len(), 1, "{status:#?}");
    assert!(status.unrecognised[0].kind.is_none());
    assert!(status.unrecognised[0].at[0].ends_with("notes.txt"));
}

/// A different manifest (a game update) does not reuse the old index.
#[test]
fn new_manifest_rescans() {
    let root = fresh("store_new_manifest");
    let (src, manifest) = game(&root);
    let dir = root.join("gamedata");
    let mut store = Store::open(&dir, &manifest).unwrap();
    store
        .import(&scan(&src, &manifest).unwrap(), &[0], false, &mut Quiet)
        .unwrap();
    let mut renamed = manifest.clone();
    renamed.media[0].title = "Installed copy, retitled".into();
    let status = Store::open(&dir, &renamed).unwrap().status().unwrap();
    assert_eq!(status.found[0].title, "Installed copy, retitled");
}

/// The real installer: imported as its EXE, recognised by its container in the store;
/// with only its content known, verify unpacks every file and runs GOG's checksums.
#[test]
fn real_installer_import_and_verify() {
    const SW: &str = "setup_shadoworlds_0.9.1_(47187).exe";
    let Some(samples) = std::env::var_os("UNI_ASSETS_SAMPLES").map(PathBuf::from) else {
        eprintln!("skipped: UNI_ASSETS_SAMPLES unset");
        return;
    };
    let path = samples.join(SW);
    if !path.exists() {
        eprintln!("skipped: no {SW}");
        return;
    }
    let known = KnownMedium::describe("sw-gog", &Medium::open(&path).unwrap()).unwrap();
    let manifest = Manifest {
        media: vec![known],
        sets: Vec::new(),
    };
    let dir = fresh("store_real_installer");
    let mut store = Store::open(&dir, &manifest).unwrap();
    let status = store
        .import(&scan(&path, &manifest).unwrap(), &[0], false, &mut Quiet)
        .unwrap();
    assert_eq!(status.found[0].by, MatchedBy::Container { variant: 0 });
    assert!(
        dir.join(SW).is_file(),
        "a single file, directly in the store"
    );

    let mut content_only = manifest.clone();
    content_only.media[0].variants.clear();
    let mut store = Store::open(&dir, &content_only).unwrap();
    struct Bytes(u64);
    impl Progress for Bytes {
        fn report(&mut self, done: u64, _: u64) {
            self.0 = done;
        }
    }
    let mut seen = Bytes(0);
    let checked = store.verify(&mut seen).unwrap();
    assert_eq!(checked.found[0].by, MatchedBy::Content);
    assert!(checked.found[0].problems.is_empty());
    let unpacked: u64 = content_only.media[0]
        .files
        .iter()
        .filter_map(|f| f.size)
        .sum();
    assert!(
        seen.0 >= unpacked,
        "every file read: {} of {unpacked}",
        seen.0
    );
}
