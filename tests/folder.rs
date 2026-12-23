//! A folder as a medium, on a tree made for the test.

use std::path::PathBuf;
use uni_assets_extractor::{Error, Kind, Medium, Progress};

fn tree(name: &str) -> PathBuf {
    let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("DATA/SUB")).unwrap();
    std::fs::write(root.join("GAME.EXE"), b"MZ not really").unwrap();
    std::fs::write(root.join("DATA/LEVELS.DAT"), vec![7u8; 3 << 20]).unwrap();
    std::fs::write(root.join("DATA/SUB/goggame-42.info"), b"{}").unwrap();
    root
}

/// Every file is an entry by its relative path, sorted; lookups ignore case and slash style;
/// reads and extraction give the bytes back.
#[test]
fn folder_lists_and_reads() {
    let root = tree("folder_lists_and_reads");
    let m = Medium::open(&root).unwrap();
    assert_eq!(m.kind(), Kind::Folder);
    assert_eq!(m.files(), std::slice::from_ref(&root));
    let paths: Vec<&str> = m.entries().iter().map(|e| e.path.as_str()).collect();
    assert_eq!(
        paths,
        ["DATA/LEVELS.DAT", "DATA/SUB/goggame-42.info", "GAME.EXE"]
    );
    assert_eq!(m.entry("data\\levels.dat").unwrap().size, 3 << 20);
    assert_eq!(m.gog_product_id(), Some("42"));
    assert_eq!(m.read("game.exe").unwrap(), b"MZ not really");
    assert!(matches!(m.read("NOPE.DAT"), Err(Error::NotFound(_))));

    let out = root.with_extension("out");
    let _ = std::fs::remove_dir_all(&out);
    let written = m
        .extract_all(
            &out,
            &|e| e.path.starts_with("DATA/"),
            &mut uni_assets_extractor::Quiet,
        )
        .unwrap();
    assert_eq!(written.len(), 2);
    assert_eq!(
        std::fs::read(out.join("DATA/LEVELS.DAT")).unwrap().len(),
        3 << 20
    );
    assert!(!out.join("GAME.EXE").exists());
}

/// An entry that is no medium is refused in words; a missing path is an I/O error (NotFound
/// is for entries).
#[test]
fn non_media_are_refused() {
    let root = tree("non_media_are_refused");
    let m = Medium::open(&root).unwrap();
    assert!(matches!(
        m.open_nested("DATA/LEVELS.DAT"),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        m.open_nested("GAME.EXE"),
        Err(Error::Unsupported(_))
    ));
    assert!(matches!(
        Medium::open(&root.join("missing")),
        Err(Error::Io(_))
    ));
}

/// Cancellation stops a copy between buffers.
#[test]
fn extraction_can_be_cancelled() {
    struct StopAfterFirst(bool);
    impl Progress for StopAfterFirst {
        fn report(&mut self, _: u64, _: u64) {
            self.0 = true;
        }
        fn cancelled(&self) -> bool {
            self.0
        }
    }
    let root = tree("extraction_can_be_cancelled");
    let m = Medium::open(&root).unwrap();
    let mut sink = Vec::new();
    let r = m.extract("DATA/LEVELS.DAT", &mut sink, &mut StopAfterFirst(false));
    assert!(matches!(r, Err(Error::Cancelled)));
    assert!(sink.len() < 3 << 20);
}
