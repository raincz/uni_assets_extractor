//! A folder on disk as a medium: an installed game, a retail disc's files copied off.
//!
//! Every file under it is an entry, by its path relative to the folder (forward slashes, the
//! names' own case). Symbolic links are followed. A folder carries no checksums of its own:
//! its files are checked against the game's manifest (docs/manifest.md), not here.

use crate::medium::pump;
use crate::{Entry, Error, Progress, Result, safe_rel};
use std::io::Write;
use std::path::{Path, PathBuf};

pub(crate) struct Folder {
    root: PathBuf,
    entries: Vec<Entry>,
}

impl Folder {
    pub fn open(root: &Path) -> Result<Folder> {
        let mut entries = Vec::new();
        walk(root, "", &mut entries)?;
        entries.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(Folder {
            root: root.to_path_buf(),
            entries,
        })
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The file on disk for an entry's path.
    pub fn path_of(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    pub fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let e = &self.entries[i];
        let mut f = std::fs::File::open(self.path_of(&e.path))?;
        pump(&mut f, w, progress, done, total, &mut |_| {}, &|err| {
            Error::Io(err)
        })?;
        Ok(())
    }
}

fn walk(dir: &Path, prefix: &str, out: &mut Vec<Entry>) -> Result<()> {
    for item in std::fs::read_dir(dir)? {
        let item = item?;
        let name = item.file_name().to_string_lossy().into_owned();
        // A name that cannot be a safe relative path (it would need escaping) is skipped:
        // no game data is named so.
        let Some(rel) = safe_rel(&format!("{prefix}{name}")) else {
            continue;
        };
        let meta = std::fs::metadata(item.path())?;
        if meta.is_dir() {
            walk(&item.path(), &format!("{rel}/"), out)?;
        } else if meta.is_file() {
            out.push(Entry {
                path: rel,
                size: meta.len(),
                md5: None,
            });
        }
    }
    Ok(())
}
