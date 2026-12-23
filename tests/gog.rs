//! Real GOG installers, when present. The tests look in `UNI_ASSETS_SAMPLES` (a folder of
//! retail media; never committed) and skip quietly when it is unset or a file is missing.

use std::path::PathBuf;
use uni_assets_extractor::gog::Installer;

fn sample(name: &str) -> Option<Vec<u8>> {
    let dir = PathBuf::from(std::env::var_os("UNI_ASSETS_SAMPLES")?);
    std::fs::read(dir.join(name)).ok()
}

/// Every file of every sample installer present unpacks with its checksums good, and the
/// product id is found.
#[test]
fn sample_installers_unpack() {
    let names = [
        "setup_shadoworlds_0.9.1_(47187).exe",
        "setup_magic_carpet_plus_1.0_(28186).exe",
        "setup_magic_carpet_2_1.0_(28044).exe",
    ];
    for name in names {
        let Some(data) = sample(name) else {
            eprintln!("skipped: {name}");
            continue;
        };
        let inst = Installer::parse(&data).unwrap_or_else(|e| panic!("{name}: {e}"));
        assert!(inst.product_id().is_some(), "{name}: no goggame-<id>.info");
        let mut n = 0;
        for e in inst.entries() {
            let bytes = inst
                .read(&e.path)
                .unwrap_or_else(|err| panic!("{name}: {}: {err}", e.path));
            assert_eq!(bytes.len() as u64, e.size, "{name}: {}", e.path);
            n += 1;
        }
        assert!(n > 0, "{name}: no files");
        eprintln!("{name}: {n} files, product {:?}", inst.product_id());
    }
}
