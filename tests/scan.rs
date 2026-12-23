//! Scanning candidates against a manifest: on trees made for the test, and on the real GOG
//! installers in `UNI_ASSETS_SAMPLES` when present.

use std::path::PathBuf;
use uni_assets_extractor::manifest::{Alternative, KnownMedium, Role, Set, Verdict};
use uni_assets_extractor::{Error, Kind, Manifest, MatchedBy, Medium, scan};

fn tree(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("DATA")).unwrap();
    std::fs::write(root.join("GAME.EXE"), b"MZ a dos program, no installer").unwrap();
    std::fs::write(root.join("DATA/LEVELS.DAT"), vec![7u8; 100_000]).unwrap();
    std::fs::write(root.join("DATA/PAL.DAT"), b"palette").unwrap();
    root
}

fn set(id: &str, roles: &[(&str, &[&str])]) -> Set {
    Set {
        id: id.into(),
        title: String::new(),
        mounts: Vec::new(),
        alternatives: vec![Alternative {
            roles: roles
                .iter()
                .map(|(role, media)| Role {
                    role: (*role).into(),
                    media: media.iter().map(|m| (*m).into()).collect(),
                    optional: false,
                })
                .collect(),
        }],
    }
}

/// A folder is recognised by its content and fills its role; a changed file makes it only
/// resemble the known copy, with the difference named, and the set unsatisfied.
#[test]
fn folder_by_content_then_damaged() {
    let root = tree("scan_folder_by_content");
    let known = KnownMedium::describe("install", &Medium::open(&root).unwrap()).unwrap();
    assert!(known.variants.is_empty(), "a folder has no container");
    let manifest = Manifest {
        media: vec![known],
        sets: vec![set("game", &[("data", &["install"])])],
    };
    manifest.validate().unwrap();

    let r = scan(&root, &manifest).unwrap();
    assert_eq!(r.found.len(), 1, "{r:#?}");
    assert_eq!(r.found[0].by, MatchedBy::Content);
    assert_eq!(r.found[0].files, std::slice::from_ref(&root));
    assert!(r.sets[0].satisfied());
    assert!(
        r.unrecognised.is_empty(),
        "a DOS EXE is not a medium: {r:#?}"
    );

    std::fs::write(root.join("DATA/PAL.DAT"), b"PALETTE").unwrap();
    let r = scan(&root, &manifest).unwrap();
    assert_eq!(r.found[0].by, MatchedBy::Resembles);
    assert_eq!(
        r.found[0].problems,
        ["DATA/PAL.DAT differs from the known copy"]
    );
    assert!(!r.sets[0].satisfied());
}

/// Markers alone say "looks like it"; a known-unusable copy never fills a role; a file
/// without a path is found anywhere by size and hash.
#[test]
fn markers_verdicts_and_pathless_files() {
    let root = tree("scan_markers_verdicts");
    let described = KnownMedium::describe("x", &Medium::open(&root).unwrap()).unwrap();
    let mut levels = described
        .files
        .iter()
        .find(|f| f.path.as_deref() == Some("DATA/LEVELS.DAT"))
        .unwrap()
        .clone();
    levels.path = None;
    let manifest = Manifest {
        media: vec![
            KnownMedium {
                id: "played".into(),
                title: "a played copy".into(),
                verdict: Verdict::Unusable("holds a played game's state".into()),
                files: vec![levels],
                ..Default::default()
            },
            KnownMedium {
                id: "other".into(),
                title: "another release".into(),
                markers: vec!["data/pal.dat".into(), "game.exe".into()],
                ..Default::default()
            },
        ],
        sets: vec![set("game", &[("data", &["played", "other"])])],
    };
    manifest.validate().unwrap();
    let r = scan(&root, &manifest).unwrap();
    let played = r.found.iter().find(|f| f.id == "played").unwrap();
    assert_eq!(played.by, MatchedBy::Content);
    assert!(!played.usable());
    assert!(
        r.found.iter().all(|f| f.id != "other"),
        "recognised, so no resemblance"
    );
    assert!(!r.sets[0].satisfied());

    let only_markers = Manifest {
        media: vec![manifest.media[1].clone()],
        sets: Vec::new(),
    };
    let r = scan(&root, &only_markers).unwrap();
    assert_eq!(r.found[0].by, MatchedBy::Resembles);
}

/// The game's own mistakes are caught before any media is looked at.
#[test]
fn manifest_mistakes_are_caught() {
    let base = || KnownMedium {
        id: "a".into(),
        title: "A".into(),
        markers: vec!["X".into()],
        ..Default::default()
    };
    let check = |media: Vec<KnownMedium>, sets: Vec<Set>| {
        matches!(Manifest { media, sets }.validate(), Err(Error::Manifest(_)))
    };
    assert!(check(vec![base(), base()], vec![]), "duplicate id");
    assert!(
        check(
            vec![KnownMedium {
                holds: vec!["nope".into()],
                ..base()
            }],
            vec![]
        ),
        "unknown hold"
    );
    assert!(
        check(vec![base()], vec![set("s", &[("r", &["nope"])])]),
        "unknown role medium"
    );
    assert!(
        check(
            vec![KnownMedium {
                markers: vec![],
                ..base()
            }],
            vec![]
        ),
        "unrecognisable"
    );
    let text = r#"
        [[medium]]
        id = "a"
        title = "A"
        files = [{ path = "X", size = 1, md5 = "not hex" }]
    "#;
    assert!(matches!(Manifest::from_toml(text), Err(Error::Manifest(_))));
}

/// A manifest survives TOML both ways, verdicts and variants included.
#[test]
fn toml_round_trip() {
    let text = r#"
        [[medium]]
        id = "inst"
        title = "GOG installer"
        verdict = { flawed = "the audio tracks are damaged" }
        holds = ["cd"]
        [[medium.variant]]
        note = "a later repack"
        files = [{ path = "setup.exe", size = 3, sha256 = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad" }]

        [[medium]]
        id = "cd"
        title = "CD image"
        markers = ["LEVELS/LEVELS.DAT"]

        [[set]]
        id = "game"
        [[set.alternative]]
        roles = [{ role = "cd", media = ["inst", "cd"] }, { role = "music", media = ["cd"], optional = true }]
    "#;
    let m = Manifest::from_toml(text).unwrap();
    assert_eq!(
        m.media[0].verdict,
        Verdict::Flawed("the audio tracks are damaged".into())
    );
    assert!(m.sets[0].alternatives[0].roles[1].optional);
    assert_eq!(Manifest::from_toml(&m.to_toml()).unwrap(), m);
}

const SW: &str = "setup_shadoworlds_0.9.1_(47187).exe";

fn samples_with_sw() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?);
    dir.join(SW).exists().then_some(dir)
}

/// The real installer: recognised by its container; with the container unlisted, by its
/// content (GOG's own MD5s, nothing unpacked twice); a folder holding it is recognised by
/// what it holds; a changed file hash makes it only resemble the known copy.
#[test]
fn real_installer_container_content_holds() {
    let Some(dir) = samples_with_sw() else {
        eprintln!("skipped: no {SW} in UNI_ASSETS_SAMPLES");
        return;
    };
    let path = dir.join(SW);
    let known = KnownMedium::describe("sw-gog", &Medium::open(&path).unwrap()).unwrap();
    assert_eq!(known.variants.len(), 1);
    let mut manifest = Manifest {
        media: vec![known.clone()],
        sets: vec![set("game", &[("installer", &["sw-gog"])])],
    };
    manifest.validate().unwrap();

    let r = scan(&dir, &manifest).unwrap();
    let f = r.found.iter().find(|f| f.id == "sw-gog").expect("found");
    assert_eq!(f.by, MatchedBy::Container { variant: 0 });
    assert_eq!(f.kind, Kind::GogInstaller);
    assert_eq!(f.files, std::slice::from_ref(&path));
    assert!(r.sets[0].satisfied());

    // Container unlisted: the content, and a folder that holds it.
    manifest.media[0].variants.clear();
    manifest.media.push(KnownMedium {
        id: "bundle".into(),
        title: "a folder with the installer".into(),
        holds: vec!["sw-gog".into()],
        ..Default::default()
    });
    let r = scan(&dir, &manifest).unwrap();
    let f = r.found.iter().find(|f| f.id == "sw-gog").unwrap();
    assert_eq!(f.by, MatchedBy::Content);
    assert_eq!(f.at.last().unwrap(), SW);
    let b = r.found.iter().find(|f| f.id == "bundle").expect("holds");
    assert_eq!((b.by, b.kind), (MatchedBy::Content, Kind::Folder));

    // One file's hash changed: a resemblance, the difference named.
    manifest.media.truncate(1);
    let i = manifest.media[0]
        .files
        .iter()
        .position(|f| f.md5.is_some())
        .unwrap();
    manifest.media[0].files[i].md5 = Some("0".repeat(32));
    let name = manifest.media[0].files[i].path.clone().unwrap();
    let r = scan(&path, &manifest).unwrap();
    assert_eq!(r.found[0].by, MatchedBy::Resembles);
    assert_eq!(
        r.found[0].problems,
        [format!("{name} differs from the known copy")]
    );
    assert!(!r.sets[0].satisfied());
}
