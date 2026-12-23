//! [`Medium`]: one interface over every kind of medium this crate reads.
//!
//! A medium is opened by its content, not its name: [`Medium::open`] takes a file or a folder
//! and works out what it is. Entries are listed and read the same way whatever holds them,
//! and an entry that is itself a medium (an installer in a folder, later a disc image in an
//! installer) opens as one with [`Medium::open_nested`].
//!
//! Which reader sits behind a kind (a third-party crate, a workaround, our own code) is not
//! part of the interface (docs/design.md).

use crate::hash::{Digests, Hasher};
use crate::{Entry, Error, Progress, Quiet, Result, folder::Folder, gog::Installer};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// What kind of medium it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Kind {
    /// A GOG offline installer (Inno Setup with GOG's file hooks).
    GogInstaller,
    /// Another Inno Setup installer, its files listed by their `{app}` destination.
    InnoInstaller,
    /// A folder on disk: an installed game, a retail disc's files copied off.
    Folder,
}

impl Kind {
    /// A short player-facing name ("GOG installer").
    pub const fn label(self) -> &'static str {
        match self {
            Kind::GogInstaller => "GOG installer",
            Kind::InnoInstaller => "Inno Setup installer",
            Kind::Folder => "folder",
        }
    }
}

/// The bytes of a medium held in memory, shared by its readers and the media nested in it.
/// (One place to change when large media are mapped instead of read.)
#[derive(Clone)]
pub(crate) struct Blob(Arc<Vec<u8>>);

impl std::ops::Deref for Blob {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

enum Reader {
    Installer(Installer),
    Folder(Folder),
}

/// One opened medium: its kind, its entries, and the means to read them.
pub struct Medium {
    name: String,
    files: Vec<PathBuf>,
    reader: Reader,
}

/// The first bytes of a file are enough to rule it out as a medium (so a folder walk does
/// not read every large data file whole). True means "worth opening", not "is one".
pub(crate) fn may_be_medium(head: &[u8]) -> bool {
    head.starts_with(b"MZ")
}

impl Medium {
    /// Open a file or folder by its content.
    pub fn open(path: &Path) -> Result<Medium> {
        let name = path.display().to_string();
        let meta = std::fs::metadata(path)?;
        if meta.is_dir() {
            return Ok(Medium {
                name,
                files: vec![path.to_path_buf()],
                reader: Reader::Folder(Folder::open(path)?),
            });
        }
        let mut head = [0u8; 64];
        let n = read_head(path, &mut head)?;
        if !may_be_medium(&head[..n]) {
            return Err(not_a_medium());
        }
        let mut medium = Medium::from_bytes(&name, std::fs::read(path)?)?;
        medium.files = vec![path.to_path_buf()];
        Ok(medium)
    }

    /// Open a medium held in memory (`name` is for messages).
    pub fn from_bytes(name: &str, data: Vec<u8>) -> Result<Medium> {
        if !may_be_medium(&data) {
            return Err(not_a_medium());
        }
        let inst = Installer::parse(Blob(Arc::new(data)))?;
        Ok(Medium {
            name: name.to_owned(),
            files: Vec::new(),
            reader: Reader::Installer(inst),
        })
    }

    pub fn kind(&self) -> Kind {
        match &self.reader {
            Reader::Installer(i) if i.is_gog() => Kind::GogInstaller,
            Reader::Installer(_) => Kind::InnoInstaller,
            Reader::Folder(_) => Kind::Folder,
        }
    }

    /// Where it came from, for messages: the path, or `outer → inner` for a nested medium.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The files on disk it is made of (the EXE; later its slices, a cue sheet and its
    /// image), what an import copies as they are. Empty for a medium opened from memory or
    /// nested inside another.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Its entries, in the medium's own order.
    pub fn entries(&self) -> &[Entry] {
        match &self.reader {
            Reader::Installer(i) => i.entries(),
            Reader::Folder(f) => f.entries(),
        }
    }

    /// The entry at `path` (forward or back slashes; case ignored).
    pub fn entry(&self, path: &str) -> Option<&Entry> {
        self.index(path).map(|i| &self.entries()[i])
    }

    /// GOG's product id, when it holds a `goggame-<id>.info` (an installer, or the folder an
    /// installer laid down).
    pub fn gog_product_id(&self) -> Option<&str> {
        self.entries().iter().find_map(|e| {
            let name = e.path.rsplit('/').next()?;
            name.strip_prefix("goggame-")?.strip_suffix(".info")
        })
    }

    /// One entry, read into memory, with every check the medium carries.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.extract(path, &mut out, &mut Quiet)?;
        Ok(out)
    }

    /// One entry, streamed into `w`, with byte progress and every check the medium carries.
    /// What was written stays written when it fails: write to a staging place and keep it
    /// only on success. Returns the size.
    pub fn extract(
        &self,
        path: &str,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
    ) -> Result<u64> {
        let i = self
            .index(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        let mut done = 0;
        self.unpack(i, w, progress, &mut done, self.entries()[i].size)?;
        Ok(done)
    }

    /// Every entry `keep` accepts, written under `dir` at its path, with byte progress over
    /// the whole set. Returns the paths written.
    pub fn extract_all(
        &self,
        dir: &Path,
        keep: &dyn Fn(&Entry) -> bool,
        progress: &mut dyn Progress,
    ) -> Result<Vec<String>> {
        let chosen: Vec<usize> = (0..self.entries().len())
            .filter(|&i| keep(&self.entries()[i]))
            .collect();
        let total = chosen.iter().map(|&i| self.entries()[i].size).sum();
        let mut done = 0;
        let mut out = Vec::new();
        for i in chosen {
            let path = &self.entries()[i].path;
            let dest = dir.join(path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut w = std::io::BufWriter::new(std::fs::File::create(&dest)?);
            self.unpack(i, &mut w, progress, &mut done, total)?;
            w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            out.push(path.clone());
        }
        Ok(out)
    }

    /// Open the entry at `path` as a medium of its own. A file in a folder is opened in
    /// place (so its companions beside it are found); an entry of an installer is read into
    /// memory.
    pub fn open_nested(&self, path: &str) -> Result<Medium> {
        let i = self
            .index(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        let rel = &self.entries()[i].path;
        match &self.reader {
            Reader::Folder(f) => Medium::open(&f.path_of(rel)),
            Reader::Installer(_) => {
                let data = self.read(rel)?;
                Medium::from_bytes(&format!("{} → {rel}", self.name), data)
            }
        }
    }

    /// The whole-container pieces, for matching a manifest's variants: the files on disk it
    /// is made of, or its bytes when it was opened from memory. None for a folder.
    pub(crate) fn container(&self) -> Vec<(String, u64, Piece<'_>)> {
        match &self.reader {
            Reader::Folder(_) => Vec::new(),
            Reader::Installer(i) if self.files.is_empty() => {
                vec![(
                    self.name.clone(),
                    i.bytes().len() as u64,
                    Piece::Bytes(i.bytes()),
                )]
            }
            Reader::Installer(_) => self
                .files
                .iter()
                .map(|p| {
                    let size = std::fs::metadata(p).map_or(0, |m| m.len());
                    (p.display().to_string(), size, Piece::File(p))
                })
                .collect(),
        }
    }

    /// The hashes of entry `i`, read in full (so the medium's own checks run too).
    pub(crate) fn digest(&self, i: usize, meter: &mut Meter) -> Result<Digests> {
        let mut h = Hasher::default();
        let total = meter.total;
        self.unpack(i, &mut h, meter.progress, &mut meter.done, total)?;
        Ok(h.finish())
    }

    /// The first `n` bytes of entry `i` (no checks: for telling what it is).
    pub(crate) fn head(&self, i: usize, n: usize) -> Result<Vec<u8>> {
        struct Head(Vec<u8>, usize);
        impl Write for Head {
            fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
                let room = self.1 - self.0.len();
                self.0.extend_from_slice(&buf[..buf.len().min(room)]);
                if self.0.len() == self.1 {
                    return Err(std::io::Error::other("enough"));
                }
                Ok(buf.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let mut w = Head(Vec::with_capacity(n), n);
        match self.unpack(i, &mut w, &mut Quiet, &mut 0, 0) {
            Ok(()) => Ok(w.0),
            Err(_) if w.0.len() == n => Ok(w.0),
            Err(e) => Err(e),
        }
    }

    /// The index of the entry at `path` (slash style and case ignored).
    pub(crate) fn index(&self, path: &str) -> Option<usize> {
        let path = path.replace('\\', "/");
        self.entries()
            .iter()
            .position(|e| e.path.eq_ignore_ascii_case(&path))
    }

    fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        match &self.reader {
            Reader::Installer(r) => r.unpack(i, w, progress, done, total),
            Reader::Folder(r) => r.unpack(i, w, progress, done, total),
        }
    }
}

impl std::fmt::Debug for Medium {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Medium")
            .field("name", &self.name)
            .field("kind", &self.kind())
            .field("entries", &self.entries().len())
            .finish()
    }
}

/// Byte progress across many reads: the caller's [`Progress`], with the running count.
pub(crate) struct Meter<'p> {
    pub progress: &'p mut dyn Progress,
    pub done: u64,
    pub total: u64,
}

impl Meter<'_> {
    pub fn cancelled(&self) -> bool {
        self.progress.cancelled()
    }
}

/// Where a container's bytes are.
pub(crate) enum Piece<'a> {
    File(&'a Path),
    Bytes(&'a [u8]),
}

impl Piece<'_> {
    pub fn digest(&self, meter: &mut Meter) -> Result<Digests> {
        let mut h = Hasher::default();
        let total = meter.total;
        match self {
            Piece::File(p) => {
                let mut f = std::fs::File::open(p)?;
                pump(
                    &mut f,
                    &mut h,
                    meter.progress,
                    &mut meter.done,
                    total,
                    &mut |_| {},
                    &|e| Error::Io(e),
                )?;
            }
            Piece::Bytes(b) => {
                pump(
                    &mut &b[..],
                    &mut h,
                    meter.progress,
                    &mut meter.done,
                    total,
                    &mut |_| {},
                    &|e| Error::Io(e),
                )?;
            }
        }
        Ok(h.finish())
    }
}

fn not_a_medium() -> Error {
    Error::Unsupported("not a kind of medium this version reads".into())
}

fn read_head(path: &Path, buf: &mut [u8]) -> Result<usize> {
    use std::io::Read;
    let mut f = std::fs::File::open(path)?;
    let mut n = 0;
    while n < buf.len() {
        let k = f.read(&mut buf[n..])?;
        if k == 0 {
            break;
        }
        n += k;
    }
    Ok(n)
}

/// Copy `r` into `w` in buffers: byte progress against `total`, cancellation between buffers,
/// every buffer handed to `seen` (for checksums). Returns the bytes copied. Read errors go
/// through `bad`, so each reader words them for its medium.
pub(crate) fn pump(
    r: &mut dyn std::io::Read,
    w: &mut dyn Write,
    progress: &mut dyn Progress,
    done: &mut u64,
    total: u64,
    seen: &mut dyn FnMut(&[u8]),
    bad: &dyn Fn(std::io::Error) -> Error,
) -> Result<u64> {
    let mut buf = vec![0u8; 1 << 20];
    let mut got = 0u64;
    loop {
        if progress.cancelled() {
            return Err(Error::Cancelled);
        }
        let k = r.read(&mut buf).map_err(bad)?;
        if k == 0 {
            return Ok(got);
        }
        seen(&buf[..k]);
        w.write_all(&buf[..k])?;
        got += k as u64;
        *done += k as u64;
        progress.report(*done, total);
    }
}
