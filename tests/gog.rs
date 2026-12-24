//! Real GOG installers, when present. The tests look in `UNI_ASSETS_SAMPLES` (a folder of
//! retail media; never committed) and skip quietly when it is unset or a file is missing.

use std::path::PathBuf;
use uni_assets_extractor::{Kind, Medium};

const INSTALLERS: [&str; 3] = [
    "setup_shadoworlds_0.9.1_(47187).exe",
    "setup_magic_carpet_plus_1.0_(28186).exe",
    "setup_magic_carpet_2_1.0_(28044).exe",
];

fn samples() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?))
}

fn sample(name: &str) -> Option<PathBuf> {
    let p = samples()?.join(name);
    p.exists().then_some(p)
}

/// Every file of every sample installer present unpacks with its checksums good, and the
/// product id is found.
#[test]
fn sample_installers_unpack() {
    for name in INSTALLERS {
        let Some(path) = sample(name) else {
            eprintln!("skipped: {name}");
            continue;
        };
        let m = Medium::open(&path).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert_eq!(m.kind(), Kind::GogInstaller, "{name}");
        assert_eq!(m.files(), std::slice::from_ref(&path), "{name}");
        assert!(m.gog_product_id().is_some(), "{name}: no goggame-<id>.info");
        for e in m.entries() {
            let bytes = m
                .read(&e.path)
                .unwrap_or_else(|err| panic!("{name}: {}: {err}", e.path));
            assert_eq!(bytes.len() as u64, e.size, "{name}: {}", e.path);
        }
        assert!(!m.entries().is_empty(), "{name}: no files");
        eprintln!(
            "{name}: {} files, product {:?}",
            m.entries().len(),
            m.gog_product_id()
        );
    }
}

/// The samples folder is a medium too, and an installer in it opens as a nested medium
/// with the same entries as when opened directly; lookups ignore case and slash style.
#[test]
fn installer_nested_in_a_folder() {
    let Some(dir) = samples() else {
        eprintln!("skipped: UNI_ASSETS_SAMPLES unset");
        return;
    };
    let Some(name) = INSTALLERS.into_iter().find(|n| dir.join(n).exists()) else {
        eprintln!("skipped: no sample installer");
        return;
    };
    let folder = Medium::open(&dir).unwrap();
    assert_eq!(folder.kind(), Kind::Folder);
    let entry = folder
        .entry(&name.to_uppercase())
        .expect("listed, any case");
    assert_eq!(entry.path, name);
    let nested = folder.open_nested(name).unwrap();
    let direct = Medium::open(&dir.join(name)).unwrap();
    assert_eq!(nested.kind(), Kind::GogInstaller);
    assert_eq!(nested.entries(), direct.entries());
    let deep = nested
        .entries()
        .iter()
        .find(|e| e.path.contains('/'))
        .expect("an entry in a sub-folder");
    let backslashed = deep.path.replace('/', "\\").to_lowercase();
    assert_eq!(nested.entry(&backslashed), Some(deep));
}

/// A plain Inno installer (Wizardry 7's lists some files twice, same data, same conditions)
/// offers each file once.
#[test]
fn plain_installer_lists_each_file_once() {
    let Some(path) = sample("setup_wizardry7_2.2.0.17.exe") else {
        eprintln!("skipped: no Wizardry 7 installer in UNI_ASSETS_SAMPLES");
        return;
    };
    let m = Medium::open(&path).unwrap();
    let mut paths: Vec<String> = m.entries().iter().map(|e| e.path.to_lowercase()).collect();
    let n = paths.len();
    paths.sort();
    paths.dedup();
    assert_eq!(paths.len(), n, "a path listed twice");
    assert!(m.entry("CDDATA.INI").is_some());
}
