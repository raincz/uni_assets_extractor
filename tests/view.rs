//! Views: a set's media as one tree. A layered copy made for the test (an installed folder
//! over a disc's files, with renamed folders), and a file inside a real GOG installer.

mod common;

use std::path::{Path, PathBuf};
use uni_assets_extractor::manifest::{Alias, Alternative, KnownMedium, Mount, Role, Set};
use uni_assets_extractor::{Error, Manifest, Medium, Quiet, Store, View, scan};

fn fresh(name: &str) -> PathBuf {
    let p = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn write(root: &Path, files: &[(&str, &str)]) {
    for (path, text) in files {
        let p = root.join(path);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
}

fn role(name: &str, optional: bool) -> Role {
    Role {
        role: name.into(),
        media: vec![name.into()],
        optional,
    }
}

/// A disc's files and an installed copy that keeps some of them under other folder names,
/// imported into a store; the set's view shows the installed copy over the disc.
fn layered(root: &Path) -> (Store, Manifest) {
    let cd = root.join("cd");
    write(
        &cd,
        &[
            ("DATA/PAL.DAT", "cd pal"),
            ("DATA/FONT.DAT", "cd font"),
            ("LEVELS/L1.DAT", "cd l1"),
            ("INTRO/A.FLC", "intro"),
        ],
    );
    let hd = root.join("hd");
    write(
        &hd,
        &[
            ("GAME/NETHERW/CDATA/PAL.DAT", "hd pal"),
            ("GAME/NETHERW/CLEVELS/L1.DAT", "hd l1"),
            ("GAME/NETHERW/CONFIG.INI", "config"),
        ],
    );
    let manifest = Manifest {
        media: vec![
            KnownMedium::describe("cd", &Medium::open(&cd).unwrap()).unwrap(),
            KnownMedium::describe("hd", &Medium::open(&hd).unwrap()).unwrap(),
        ],
        sets: vec![Set {
            id: "game".into(),
            title: "the game".into(),
            alternatives: vec![Alternative {
                roles: vec![role("cd", false), role("hd", true)],
            }],
            mounts: vec![
                Mount {
                    role: Some("hd".into()),
                    from: "GAME/NETHERW".into(),
                    aliases: vec![
                        Alias {
                            at: "DATA".into(),
                            from: "CDATA".into(),
                        },
                        Alias {
                            at: "LEVELS".into(),
                            from: "CLEVELS".into(),
                        },
                    ],
                    ..Default::default()
                },
                Mount {
                    role: Some("cd".into()),
                    ..Default::default()
                },
            ],
        }],
    };
    let mut store = Store::open(&root.join("gamedata"), &manifest).unwrap();
    for src in [&cd, &hd] {
        let report = scan(src, &manifest).unwrap();
        store.import(&report, &[0], false, &mut Quiet).unwrap();
    }
    (store, manifest)
}

/// Earlier mounts shadow later ones, aliases map folders, lookups ignore case and slash
/// style, the listing shows each path once under its view name.
#[test]
fn layered_view_reads_and_lists() {
    let root = fresh("view_layered");
    let (mut store, _) = layered(&root);
    let view = store.view("game").unwrap();
    let text = |p: &str| String::from_utf8(view.read(p).unwrap()).unwrap();
    assert_eq!(text("data/pal.dat"), "hd pal");
    assert_eq!(text("DATA\\FONT.DAT"), "cd font");
    assert_eq!(text("LEVELS/L1.DAT"), "hd l1");
    assert_eq!(text("CONFIG.INI"), "config");
    assert_eq!(text("INTRO/A.FLC"), "intro");
    let at = view.locate("DATA/PAL.DAT").unwrap();
    assert_eq!(
        (at.medium.as_str(), at.path.as_str()),
        ("hd", "GAME/NETHERW/CDATA/PAL.DAT")
    );
    assert!(matches!(
        view.read("DATA/NONE.DAT"),
        Err(Error::NotFound(_))
    ));
    assert!(
        !view.exists("GAME/NETHERW/CONFIG.INI"),
        "only below the mount's folder"
    );

    let paths: Vec<String> = view.list().into_iter().map(|(p, _)| p).collect();
    assert_eq!(
        paths,
        [
            "CONFIG.INI",
            "DATA/FONT.DAT",
            "DATA/PAL.DAT",
            "INTRO/A.FLC",
            "LEVELS/L1.DAT"
        ]
    );
    assert_eq!(view.size("data/pal.dat"), Some(6));
}

/// An optional role left empty is not mounted; the next mount answers. Without the
/// required one, there is no view.
#[test]
fn optional_and_missing_roles() {
    let root = fresh("view_optional");
    let (mut store, _) = layered(&root);
    std::fs::remove_dir_all(store.dir().join("hd")).unwrap();
    let view = store.view("game").unwrap();
    assert_eq!(view.read("DATA/PAL.DAT").unwrap(), b"cd pal");
    assert!(!view.exists("CONFIG.INI"));

    std::fs::remove_dir_all(store.dir().join("cd")).unwrap();
    assert!(matches!(store.view("game"), Err(Error::NotFound(_))));
}

/// A mount names one role of the set or one known medium, nothing else.
#[test]
fn mounts_are_validated() {
    let root = fresh("view_validated");
    let (_, mut manifest) = layered(&root);
    manifest.validate().unwrap();
    manifest.sets[0].mounts.push(Mount::default());
    assert!(matches!(manifest.validate(), Err(Error::Manifest(_))));
    manifest.sets[0].mounts.pop();
    manifest.sets[0].mounts.push(Mount {
        role: Some("music".into()),
        ..Default::default()
    });
    assert!(matches!(manifest.validate(), Err(Error::Manifest(_))));
}

/// A medium nested in the role's medium (an installer in a folder), mounted from one of its
/// folders at a path of the view: reads the same bytes as the installer itself.
#[test]
fn real_installer_mounted_inside_a_folder() {
    const SW: &str = "setup_shadoworlds_0.9.1_(47187).exe";
    let Some(samples) = std::env::var_os("UNI_ASSETS_SAMPLES").map(PathBuf::from) else {
        eprintln!("skipped: UNI_ASSETS_SAMPLES unset");
        return;
    };
    if !samples.join(SW).exists() {
        eprintln!("skipped: no {SW}");
        return;
    }
    let installer = Medium::open(&samples.join(SW)).unwrap();
    let manifest = Manifest {
        media: vec![
            KnownMedium::describe("sw-gog", &installer).unwrap(),
            KnownMedium {
                id: "bundle".into(),
                title: "a folder with the installer".into(),
                holds: vec!["sw-gog".into()],
                ..Default::default()
            },
        ],
        sets: vec![Set {
            id: "game".into(),
            title: String::new(),
            alternatives: vec![Alternative {
                roles: vec![role("bundle", false)],
            }],
            mounts: vec![Mount {
                medium: Some("sw-gog".into()),
                from: "CD".into(),
                at: "disc".into(),
                ..Default::default()
            }],
        }],
    };
    manifest.validate().unwrap();
    let report = scan(&samples, &manifest).unwrap();
    let view = View::open(&manifest, &report, "game").unwrap();
    let img = installer
        .entries()
        .iter()
        .find(|e| e.path.starts_with("CD/"))
        .unwrap();
    let name = img.path.strip_prefix("CD/").unwrap();
    assert_eq!(
        view.read(&format!("DISC/{}", name.to_lowercase())).unwrap(),
        installer.read(&img.path).unwrap()
    );
    assert!(view.list().iter().all(|(p, _)| p.starts_with("disc/")));
}

/// A medium matched by its container (an ADF, by the hash of the whole disk) still has what
/// is nested in it found, so a view can mount that (here an ISO image on the disk).
#[test]
fn medium_nested_in_a_container_match() {
    let dir = fresh("view-nested-in-container");
    let adf = dir.join("disk.adf");
    std::fs::write(
        &adf,
        common::adf(true, &[("GAME.ISO", &common::cooked_iso())]),
    )
    .unwrap();
    let disk = KnownMedium::describe("disk", &Medium::open(&adf).unwrap()).unwrap();
    let iso = dir.join("alone.iso");
    std::fs::write(&iso, common::cooked_iso()).unwrap();
    let files = KnownMedium::describe("iso", &Medium::open(&iso).unwrap())
        .unwrap()
        .files;
    std::fs::remove_file(&iso).unwrap();
    assert!(!disk.variants.is_empty());
    let manifest = Manifest {
        media: vec![
            disk,
            KnownMedium {
                id: "iso".into(),
                title: "the image on the disk".into(),
                files,
                ..Default::default()
            },
        ],
        sets: vec![Set {
            id: "game".into(),
            title: String::new(),
            alternatives: vec![Alternative {
                roles: vec![role("disk", false)],
            }],
            mounts: vec![Mount {
                medium: Some("iso".into()),
                ..Default::default()
            }],
        }],
    };
    manifest.validate().unwrap();
    let report = scan(&adf, &manifest).unwrap();
    assert!(report.found.iter().any(|f| f.id == "iso"), "{report:?}");
    let view = View::open(&manifest, &report, "game").unwrap();
    assert_eq!(view.read("hello.txt").unwrap(), common::HELLO);
}
