//! [`Store`]: the game's data folder, holding the player's media exactly as handed over.
//!
//! Every top-level item in the folder (a file or a folder) is a candidate, recognised by
//! content like anything the player points at, so media dropped in by hand count too.
//! [`Store::import`] keeps a medium that is a single file (an installer without slices, a
//! disk image, an ISO) as it is, directly in the store under its original name; a medium of
//! several files, or a folder, goes under `<store>/<known medium id>/` with its original
//! names. The manifest can name either (`store`). Names and dot-files are the crate's: items starting with `.` are its own (the
//! index, an import in progress) and never candidates.
//!
//! **The index** (`.uniextract-index.toml`) keeps each candidate's scan result, keyed by its
//! files' paths, sizes and modification times and by the manifest itself: a status check
//! rescans only what changed, and a new manifest (a game update) rescans everything once.

use crate::manifest::Manifest;
use crate::medium::{Meter, pump};
use crate::scan::candidate;
use crate::{Error, Found, MatchedBy, Progress, Quiet, Report, Result, Unrecognised};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const INDEX: &str = ".uniextract-index.toml";
/// Bumped when the index's shape or the meaning of a scan changes: old indexes are dropped.
const INDEX_VERSION: u32 = 1;

/// The game's data folder.
pub struct Store {
    dir: PathBuf,
    manifest: Manifest,
    index: Index,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Index {
    version: u32,
    /// The folder it was made for (a moved store rescans).
    store: String,
    /// SHA-256 of the manifest it was made against.
    manifest: String,
    #[serde(default, rename = "candidate")]
    candidates: Vec<Cached>,
}

/// One candidate's scan, and what it was made from.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Cached {
    name: String,
    /// Whether every expected file was hashed from its bytes (`verify`).
    thorough: bool,
    #[serde(default, rename = "stamp")]
    stamps: Vec<Stamp>,
    #[serde(default)]
    found: Vec<Found>,
    #[serde(default)]
    unrecognised: Vec<Unrecognised>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Stamp {
    path: String,
    size: u64,
    /// Nanoseconds since the Unix epoch.
    modified: u64,
}

impl Store {
    /// Open (creating it if needed) the data folder `dir` for a game with `manifest`.
    pub fn open(dir: &Path, manifest: &Manifest) -> Result<Store> {
        manifest.validate()?;
        std::fs::create_dir_all(dir)?;
        let dir = std::path::absolute(dir)?;
        let fresh = Index {
            version: INDEX_VERSION,
            store: dir.display().to_string(),
            manifest: crate::hex(&<sha2::Sha256 as sha2::Digest>::digest(
                manifest.to_toml().as_bytes(),
            )),
            candidates: Vec::new(),
        };
        let index = std::fs::read_to_string(dir.join(INDEX))
            .ok()
            .and_then(|t| toml::from_str::<Index>(&t).ok())
            .filter(|i| {
                i.version == fresh.version && i.store == fresh.store && i.manifest == fresh.manifest
            })
            .unwrap_or(fresh);
        Ok(Store {
            dir,
            manifest: manifest.clone(),
            index,
        })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// What the store holds and which sets it satisfies, quickly: candidates unchanged since
    /// they were last scanned are taken from the index.
    pub fn status(&mut self) -> Result<Report> {
        self.refresh(false, &mut Quiet)
    }

    /// The full check: every candidate scanned again, every expected file hashed from its
    /// bytes and every checksum the media carry run. Damage found is reported on the
    /// medium (`Found::problems`, so it fills no role) and kept in the index until the
    /// files change.
    pub fn verify(&mut self, progress: &mut dyn Progress) -> Result<Report> {
        self.refresh(true, progress)
    }

    fn refresh(&mut self, thorough: bool, progress: &mut dyn Progress) -> Result<Report> {
        let mut names: Vec<String> = std::fs::read_dir(&self.dir)?
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| !n.starts_with('.'))
            .collect();
        names.sort();
        let stamps: Vec<Vec<Stamp>> = names
            .iter()
            .map(|n| stamps_of(&self.dir.join(n)))
            .collect::<Result<_>>()?;
        let total = stamps.iter().flatten().map(|s| s.size).sum();
        let mut meter = Meter {
            progress,
            done: 0,
            total: if thorough { total } else { 0 },
        };
        let mut cached = Vec::new();
        for (name, stamps) in names.into_iter().zip(stamps) {
            let reuse = self
                .index
                .candidates
                .iter()
                .find(|c| c.name == name && c.stamps == stamps && !thorough);
            if let Some(c) = reuse {
                cached.push(c.clone());
                continue;
            }
            let path = self.dir.join(&name);
            let (found, unrecognised) = match candidate(&path, &self.manifest, thorough, &mut meter)
            {
                Ok(r) => r,
                Err(Error::Cancelled) => return Err(Error::Cancelled),
                Err(e) => (
                    Vec::new(),
                    vec![Unrecognised {
                        at: vec![path.display().to_string()],
                        kind: None,
                        problems: vec![e.to_string()],
                    }],
                ),
            };
            cached.push(Cached {
                name,
                thorough,
                stamps,
                found,
                unrecognised,
            });
        }
        self.index.candidates = cached;
        // The index is a cache: a store that cannot be written to still answers.
        if let Ok(text) = toml::to_string(&self.index) {
            write_atomically(&self.dir.join(INDEX), text.as_bytes());
        }
        let found = self
            .index
            .candidates
            .iter()
            .flat_map(|c| c.found.clone())
            .collect();
        let unrecognised = self
            .index
            .candidates
            .iter()
            .flat_map(|c| c.unrecognised.clone())
            .collect();
        Ok(Report::new(&self.manifest, found, unrecognised))
    }

    /// Copy media a scan found (`chosen`: indexes into `report.found`) into the store as
    /// they are: the files on disk that hold each (`Found::files`) go to the medium's store
    /// folder (`<store>/<id>/` unless the manifest names it; a single-file medium can be given
    /// its file name too, see [`crate::manifest::StoreAs`]). Each is copied into a staging folder first, scanned there and
    /// must read back as the same medium, recognised the same way, before it replaces what
    /// was stored under that id (refused unless `replace`). Byte progress over everything
    /// copied; cancellation leaves the store as it was. Returns the store's new status.
    ///
    /// A medium found nested in another (a disc image in an installer) is stored as its
    /// outermost files, under its own id; choose the outer medium instead when the manifest
    /// knows it.
    pub fn import(
        &mut self,
        report: &Report,
        chosen: &[usize],
        replace: bool,
        progress: &mut dyn Progress,
    ) -> Result<Report> {
        let picks: Vec<&Found> = chosen
            .iter()
            .map(|&i| {
                report
                    .found
                    .get(i)
                    .ok_or_else(|| Error::NotFound(format!("found medium {i}")))
            })
            .collect::<Result<_>>()?;
        let mut plans = Vec::new();
        for f in &picks {
            let km = self
                .manifest
                .medium(&f.id)
                .ok_or_else(|| Error::Manifest(format!("no medium {:?}", f.id)))?;
            // Files keep their place relative to the first (a disc's audio files in a
            // folder beside its cue sheet); a folder medium, its own tree.
            let base = f.files.first().and_then(|p| p.parent());
            let mut copies = Vec::new();
            for p in &f.files {
                let rel = match base.and_then(|b| p.strip_prefix(b).ok()) {
                    Some(rel) if p.is_file() => rel,
                    _ => Path::new(""),
                };
                collect(p, rel, &mut copies)?;
            }
            let (dest, flat) = place(&self.dir, km, f)?;
            if let Some(name) = &km.store.file {
                copies[0].1 = PathBuf::from(name);
            }
            if dest.exists() && !replace {
                return Err(Error::Exists(f.title.clone()));
            }
            plans.push((f, dest, copies, flat));
        }
        let total = plans
            .iter()
            .flat_map(|(_, _, c, _)| c)
            .map(|(src, _)| std::fs::metadata(src).map_or(0, |m| m.len()))
            .sum();
        let mut meter = Meter {
            progress,
            done: 0,
            total,
        };
        for (f, dest, copies, flat) in plans {
            let leaf = dest.file_name().unwrap_or_default().to_string_lossy();
            let staging = self.dir.join(format!(".import-{leaf}"));
            let _ = std::fs::remove_dir_all(&staging);
            // What moves into place: the staging folder, or the one file staged in it.
            let staged = if flat {
                staging.join(&copies[0].1)
            } else {
                staging.clone()
            };
            let result = stage(&staging, &copies, &mut meter)
                .and_then(|()| self.reads_back(f, &staged))
                .and_then(|()| swap_in(&staged, &dest));
            let _ = std::fs::remove_dir_all(&staging);
            result?;
        }
        self.status()
    }

    /// Where an import of `f` (found by a scan against `manifest`) puts it in the store at
    /// `dir`: the file itself for a single-file medium, else its folder (see
    /// [`crate::manifest::StoreAs`]).
    pub fn destination(dir: &Path, manifest: &Manifest, f: &Found) -> Result<PathBuf> {
        let km = manifest
            .medium(&f.id)
            .ok_or_else(|| Error::Manifest(format!("no medium {:?}", f.id)))?;
        place(dir, km, f).map(|(dest, _)| dest)
    }

    /// The files of set `set` as one tree, from what the store holds now (see
    /// [`crate::View::open`]). Fails when the store does not satisfy the set.
    pub fn view(&mut self, set: &str) -> Result<crate::View> {
        let report = self.status()?;
        crate::View::open(&self.manifest, &report, set)
    }

    /// The staged copy must be recognised as the same medium, the same way.
    fn reads_back(&self, f: &Found, staging: &Path) -> Result<()> {
        let mut meter = Meter {
            progress: &mut Quiet,
            done: 0,
            total: 0,
        };
        let (back, _) = candidate(staging, &self.manifest, false, &mut meter)?;
        let same = |b: &Found| {
            b.id == f.id
                && match (b.by, f.by) {
                    (MatchedBy::Container { .. }, MatchedBy::Container { .. }) => true,
                    (x, y) => x == y,
                }
        };
        if back.iter().any(same) {
            Ok(())
        } else {
            Err(Error::Damaged(format!(
                "the copy of {} does not read back as the same thing: the source may have \
                 changed while it was copied",
                f.title
            )))
        }
    }
}

/// Every file under `path` (or `path` itself), with the relative path it gets in the store:
/// a file keeps its name, a folder's contents keep their paths inside it.
/// Write `path` whole or not at all: to a temporary file beside it (named for this process
/// and call, so stores refreshed in parallel do not share one), then renamed over it.
fn write_atomically(path: &Path, bytes: &[u8]) {
    static CALLS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = CALLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.{n}.tmp", std::process::id()));
    let tmp = path.with_file_name(name);
    if std::fs::write(&tmp, bytes).is_err() || std::fs::rename(&tmp, path).is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
}

fn collect(path: &Path, rel: &Path, out: &mut Vec<(PathBuf, PathBuf)>) -> Result<()> {
    let meta = std::fs::metadata(path)?;
    if meta.is_dir() {
        let mut items: Vec<_> = std::fs::read_dir(path)?.filter_map(|e| e.ok()).collect();
        items.sort_by_key(|e| e.file_name());
        for e in items {
            collect(&e.path(), &rel.join(e.file_name()), out)?;
        }
    } else if rel.as_os_str().is_empty() {
        let name = path
            .file_name()
            .ok_or_else(|| Error::NotFound(path.display().to_string()))?;
        out.push((path.to_path_buf(), PathBuf::from(name)));
    } else {
        out.push((path.to_path_buf(), rel.to_path_buf()));
    }
    Ok(())
}

fn stage(staging: &Path, copies: &[(PathBuf, PathBuf)], meter: &mut Meter) -> Result<()> {
    for (src, rel) in copies {
        let dest = staging.join(rel);
        let full = |e: std::io::Error| disk_full(e, &dest);
        std::fs::create_dir_all(dest.parent().unwrap_or(staging)).map_err(full)?;
        let mut r = std::fs::File::open(src)?;
        let mut w = std::io::BufWriter::new(std::fs::File::create(&dest).map_err(full)?);
        let total = meter.total;
        pump(
            &mut r,
            &mut w,
            meter.progress,
            &mut meter.done,
            total,
            &mut |_| {},
            &|e| Error::Io(e),
        )
        .map_err(|e| match e {
            Error::Io(e) => disk_full(e, &dest),
            e => e,
        })?;
        w.into_inner()
            .map_err(|e| disk_full(e.into_error(), &dest))?
            .sync_all()
            .map_err(full)?;
    }
    Ok(())
}

/// An I/O error, worded for the player when the disk is full.
fn disk_full(e: std::io::Error, dest: &Path) -> Error {
    let full = e.kind() == std::io::ErrorKind::StorageFull
        || e.raw_os_error() == Some(28) // ENOSPC
        || e.raw_os_error() == Some(112); // ERROR_DISK_FULL
    if full {
        Error::Io(std::io::Error::new(
            std::io::ErrorKind::StorageFull,
            format!(
                "not enough disk space to copy {}: free some space and try again",
                dest.display()
            ),
        ))
    } else {
        Error::Io(e)
    }
}

/// Move `staging` to `dest`, the old `dest` aside first and back if the move fails.
fn swap_in(staging: &Path, dest: &Path) -> Result<()> {
    let name = dest.file_name().unwrap_or_default().to_string_lossy();
    let old = dest.with_file_name(format!(".replaced-{name}"));
    remove(&old);
    let had = dest.exists();
    if had {
        std::fs::rename(dest, &old)?;
    }
    if let Err(e) = std::fs::rename(staging, dest) {
        if had {
            let _ = std::fs::rename(&old, dest);
        }
        return Err(e.into());
    }
    if had {
        remove(&old);
    }
    Ok(())
}

/// Where `f`, known as `km`, goes in the store at `dir`, and whether it goes there as a single
/// file. A single file is stored as it is, directly in the store under its own name (or the
/// manifest's), unless the manifest names a folder for it; a medium of several files, or a
/// folder, goes in its folder.
fn place(dir: &Path, km: &crate::manifest::KnownMedium, f: &Found) -> Result<(PathBuf, bool)> {
    let single = f.files.len() == 1 && f.files[0].is_file();
    if let Some(name) = &km.store.file
        && !single
    {
        return Err(Error::Manifest(format!(
            "medium {:?} is given the file name {name:?}, but {} is not a single file",
            f.id,
            f.location()
        )));
    }
    let name = match &km.store.file {
        Some(name) => Some(name.clone()),
        None => f.files[0]
            .file_name()
            .map(|n| n.to_string_lossy().into_owned()),
    };
    match name {
        Some(name) if single && km.store.folder.is_none() && !name.starts_with('.') => {
            Ok((dir.join(name), true))
        }
        _ => Ok((dir.join(km.store_folder()), false)),
    }
}

/// Remove a file or a folder, if it is there.
fn remove(path: &Path) {
    if path.is_dir() {
        let _ = std::fs::remove_dir_all(path);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

/// What a candidate is made of: every file under it, with size and modification time.
fn stamps_of(path: &Path) -> Result<Vec<Stamp>> {
    fn walk(path: &Path, rel: &str, out: &mut Vec<Stamp>) -> Result<()> {
        let meta = std::fs::metadata(path)?;
        if meta.is_dir() {
            let mut items: Vec<_> = std::fs::read_dir(path)?.filter_map(|e| e.ok()).collect();
            items.sort_by_key(|e| e.file_name());
            for e in items {
                let name = e.file_name().to_string_lossy().into_owned();
                let rel = if rel.is_empty() {
                    name
                } else {
                    format!("{rel}/{name}")
                };
                walk(&e.path(), &rel, out)?;
            }
        } else {
            let modified = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_nanos() as u64);
            out.push(Stamp {
                path: rel.to_owned(),
                size: meta.len(),
                modified,
            });
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(path, "", &mut out)?;
    Ok(out)
}
