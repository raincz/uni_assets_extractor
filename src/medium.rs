//! [`Medium`]: one interface over every kind of medium this crate reads.
//!
//! A medium is opened by its content, not its name: [`Medium::open`] takes a file or a folder
//! and works out what it is. Entries are listed and read the same way whatever holds them,
//! and an entry that is itself a medium (an installer in a folder, a disc image in an
//! installer) opens as one with [`Medium::open_nested`].
//!
//! Which reader sits behind a kind (a third-party crate, a workaround, our own code) is not
//! part of the interface (docs/design.md).

use crate::amiga::Adf;
use crate::disc::{Disc, Place, SHEET_MAX, SYNC, Track, looks_like_sheet};
use crate::floppy::Floppy;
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
    /// An optical disc image (cue/bin, CloneCD, ISO; raw or cooked sectors): the ISO 9660
    /// files of its data track, and its tracks.
    DiscImage,
    /// An Amiga disk image (ADF): the AmigaDOS files when it has them, else none (its raw
    /// image for the game's own format).
    AmigaDisk,
    /// A floppy disk image (Atari ST `.st`/`.msa`, PC `.img`): the FAT files when it has
    /// them, else none (its raw image for the game's own format).
    FloppyDisk,
}

impl std::str::FromStr for Kind {
    type Err = Error;

    /// A kind by name, for forcing one ([`Medium::open_as`]): `installer` (or `inno`,
    /// `gog`), `disc` (or `iso`, `cue`), `folder`, or the serialised names.
    fn from_str(s: &str) -> Result<Kind> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "gog-installer" | "gog" => Kind::GogInstaller,
            "inno-installer" | "inno" | "installer" => Kind::InnoInstaller,
            "disc-image" | "disc" | "iso" | "cue" | "image" => Kind::DiscImage,
            "folder" | "dir" => Kind::Folder,
            "amiga-disk" | "amiga" | "adf" => Kind::AmigaDisk,
            "floppy-disk" | "floppy" | "st" | "msa" => Kind::FloppyDisk,
            _ => {
                return Err(Error::Unsupported(format!(
                    "no kind of medium called {s:?} (installer, disc, amiga, floppy, folder)"
                )));
            }
        })
    }
}

impl Kind {
    /// A short player-facing name ("GOG installer").
    pub const fn label(self) -> &'static str {
        match self {
            Kind::GogInstaller => "GOG installer",
            Kind::InnoInstaller => "Inno Setup installer",
            Kind::Folder => "folder",
            Kind::DiscImage => "disc image",
            Kind::AmigaDisk => "Amiga disk",
            Kind::FloppyDisk => "floppy disk",
        }
    }
}

/// The bytes of a medium held in memory, shared by its readers and the media nested in it.
/// (One place to change when large media are mapped instead of read.)
#[derive(Clone)]
pub(crate) struct Blob(Arc<Vec<u8>>);

impl Blob {
    pub fn new(data: Vec<u8>) -> Blob {
        Blob(Arc::new(data))
    }
}

impl std::ops::Deref for Blob {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

enum Reader {
    Installer(Installer),
    Folder(Folder),
    Disc(Disc),
    Amiga(Adf),
    Floppy(Floppy),
}

/// One opened medium: its kind, its entries, and the means to read them.
pub struct Medium {
    name: String,
    files: Vec<PathBuf>,
    reader: Reader,
}

/// How much of a file [`sniff`] needs: a cooked disc image is told by sector 16.
pub(crate) const HEAD: usize = 16 * 2048 + 2048;

/// What a file may be, from its first [`HEAD`] bytes and its size (so a folder walk does not
/// read every large data file whole). A guess worth opening, not a verdict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Sniff {
    /// A Windows executable: maybe an installer.
    Exe,
    /// A cue sheet or CloneCD control file.
    Sheet,
    /// A disc image, raw (sync pattern) or cooked (ISO 9660 at sector 16).
    Image,
    /// An Amiga disk image (by its size, or a `DOS` bootblock at that size).
    Amiga,
    /// A floppy image (an MSA header, a FAT boot sector, or a common floppy size).
    Floppy,
}

/// [`sniff`], or what a forced kind reads as.
fn sniff_as(forced: Option<Kind>, head: &[u8], size: u64) -> Option<Sniff> {
    match forced {
        None => sniff(head, size),
        Some(Kind::GogInstaller | Kind::InnoInstaller) => Some(Sniff::Exe),
        Some(Kind::DiscImage) if looks_like_sheet(head) => Some(Sniff::Sheet),
        Some(Kind::DiscImage) => Some(Sniff::Image),
        Some(Kind::AmigaDisk) => Some(Sniff::Amiga),
        Some(Kind::FloppyDisk) => Some(Sniff::Floppy),
        Some(Kind::Folder) => None,
    }
}

pub(crate) fn sniff(head: &[u8], size: u64) -> Option<Sniff> {
    if head.starts_with(b"MZ") {
        return Some(Sniff::Exe);
    }
    if head.starts_with(&SYNC) && size.is_multiple_of(2352) {
        return Some(Sniff::Image);
    }
    if size.is_multiple_of(2048) && head.get(32768..32774) == Some(b"\x01CD001") {
        return Some(Sniff::Image);
    }
    if size <= SHEET_MAX && looks_like_sheet(head) {
        return Some(Sniff::Sheet);
    }
    let amiga = size == crate::amiga::DD || size == crate::amiga::HD;
    if amiga && head.starts_with(b"DOS") {
        return Some(Sniff::Amiga);
    }
    if crate::floppy::has_fat(head, size) {
        return Some(Sniff::Floppy);
    }
    if amiga {
        return Some(Sniff::Amiga);
    }
    if crate::floppy::looks_like_floppy(head, size) {
        return Some(Sniff::Floppy);
    }
    None
}

impl Medium {
    /// Open a file or folder by its content.
    pub fn open(path: &Path) -> Result<Medium> {
        Medium::open_with(path, None)
    }

    /// Open a file or folder as the kind given, skipping detection: for exploring what
    /// detection refuses, and for its real reason (an installer or a disc says what is wrong
    /// with it, where detection only says "not a medium"). Both installer kinds open an Inno
    /// installer; which it is still comes from its content.
    pub fn open_as(path: &Path, kind: Kind) -> Result<Medium> {
        Medium::open_with(path, Some(kind))
    }

    fn open_with(path: &Path, forced: Option<Kind>) -> Result<Medium> {
        let name = path.display().to_string();
        let meta = std::fs::metadata(path)?;
        if forced == Some(Kind::Folder) && !meta.is_dir() {
            return Err(Error::Unsupported("not a folder".into()));
        }
        if meta.is_dir() && forced.is_some_and(|k| k != Kind::Folder) {
            return Err(Error::Unsupported("a folder, not a file".into()));
        }
        if meta.is_dir() {
            return Ok(Medium {
                name,
                files: vec![path.to_path_buf()],
                reader: Reader::Folder(Folder::open(path)?),
            });
        }
        let mut head = vec![0u8; HEAD];
        let n = read_head(path, &mut head)?;
        let dir = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let file = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let disc = |d: Disc| Medium {
            name: name.clone(),
            files: d.on_disk().to_vec(),
            reader: Reader::Disc(d),
        };
        match sniff_as(forced, &head[..n], meta.len()) {
            Some(Sniff::Exe) => {
                let mut medium = Medium::installer(&name, std::fs::read(path)?)?;
                medium.files = vec![path.to_path_buf()];
                Ok(medium)
            }
            Some(Sniff::Image) => Ok(disc(Disc::open_image(&Place::Dir(dir), &file)?)),
            Some(Sniff::Sheet) => Ok(disc(Disc::open_sheet(&Place::Dir(dir), &file)?)),
            Some(k @ (Sniff::Amiga | Sniff::Floppy)) => Ok(Medium {
                name: name.clone(),
                files: vec![path.to_path_buf()],
                reader: disk(k, Blob::new(std::fs::read(path)?))?,
            }),
            None => Err(not_a_medium()),
        }
    }

    /// Open a medium held in memory (`name` is for messages). A disc image opened so has no
    /// cue sheet: its data track only.
    pub fn from_bytes(name: &str, data: Vec<u8>) -> Result<Medium> {
        Medium::from_bytes_as(name, data, None)
    }

    fn installer(name: &str, data: Vec<u8>) -> Result<Medium> {
        Medium::from_bytes_as(name, data, Some(Kind::InnoInstaller))
    }

    fn from_bytes_as(name: &str, data: Vec<u8>, forced: Option<Kind>) -> Result<Medium> {
        let head = &data[..data.len().min(HEAD)];
        let reader = match sniff_as(forced, head, data.len() as u64) {
            Some(Sniff::Exe) => Reader::Installer(Installer::parse(Blob::new(data))?),
            Some(Sniff::Image) => Reader::Disc(Disc::open_image(
                &Place::Alone(name, Blob::new(data)),
                name,
            )?),
            Some(Sniff::Sheet) => {
                return Err(Error::Incomplete(format!(
                    "{name} is a cue sheet; the disc image it describes is needed too"
                )));
            }
            Some(k @ (Sniff::Amiga | Sniff::Floppy)) => disk(k, Blob::new(data))?,
            None => return Err(not_a_medium()),
        };
        Ok(Medium {
            name: name.to_owned(),
            files: Vec::new(),
            reader,
        })
    }

    pub fn kind(&self) -> Kind {
        match &self.reader {
            Reader::Installer(i) if i.is_gog() => Kind::GogInstaller,
            Reader::Installer(_) => Kind::InnoInstaller,
            Reader::Folder(_) => Kind::Folder,
            Reader::Disc(_) => Kind::DiscImage,
            Reader::Amiga(_) => Kind::AmigaDisk,
            Reader::Floppy(_) => Kind::FloppyDisk,
        }
    }

    /// The raw image of an Amiga or floppy disk (an MSA archive unpacked), for a game's own
    /// disk format: many games read their disks with their own loader and file table.
    pub fn disk_image(&self) -> Option<&[u8]> {
        match &self.reader {
            Reader::Amiga(a) => Some(a.image()),
            Reader::Floppy(f) => Some(f.image()),
            _ => None,
        }
    }

    /// Where it came from, for messages: the path, or `outer → inner` for a nested medium.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The files on disk it is made of (the EXE; a disc image with its cue sheets and
    /// sub-channel file), what an import copies as they are. Empty for a medium opened from memory or
    /// nested inside another.
    pub fn files(&self) -> &[PathBuf] {
        &self.files
    }

    /// Its entries, in the medium's own order.
    pub fn entries(&self) -> &[Entry] {
        match &self.reader {
            Reader::Installer(i) => i.entries(),
            Reader::Folder(f) => f.entries(),
            Reader::Disc(d) => d.entries(),
            Reader::Amiga(a) => a.entries(),
            Reader::Floppy(f) => f.entries(),
        }
    }

    /// A disc image's tracks, in order (none for other media).
    pub fn tracks(&self) -> &[Track] {
        match &self.reader {
            Reader::Disc(d) => d.tracks(),
            _ => &[],
        }
    }

    /// One track, whole, into memory, as [`Track::encoding`] says: its sectors (for Red Book
    /// audio, 16-bit little-endian stereo PCM at 44,100 Hz), or the Ogg Vorbis file an audio
    /// track is kept in, as stored.
    pub fn read_track(&self, number: u32) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.extract_track(number, &mut out, &mut Quiet)?;
        Ok(out)
    }

    /// One track streamed into `w` (as [`Medium::read_track`]), with byte progress. Returns
    /// the size.
    pub fn extract_track(
        &self,
        number: u32,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
    ) -> Result<u64> {
        match &self.reader {
            Reader::Disc(d) => d.extract_track(number, w, progress),
            _ => Err(Error::NotFound(format!("track {number}"))),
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
        self.open_nested_with(path, None)
    }

    /// [`Medium::open_nested`], as the kind given (see [`Medium::open_as`]).
    pub fn open_nested_as(&self, path: &str, kind: Kind) -> Result<Medium> {
        self.open_nested_with(path, Some(kind))
    }

    fn open_nested_with(&self, path: &str, forced: Option<Kind>) -> Result<Medium> {
        let i = self
            .index(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        let rel = &self.entries()[i].path;
        if let Reader::Folder(f) = &self.reader {
            return Medium::open_with(&f.path_of(rel), forced);
        }
        if forced == Some(Kind::Folder) {
            return Err(Error::Unsupported("not a folder".into()));
        }
        let name = format!("{} → {rel}", self.name);
        let (dir, file) = rel.rsplit_once('/').unwrap_or(("", rel));
        let place = Place::Within(self, dir.to_owned());
        let disc = |d: Disc| Medium {
            name: name.clone(),
            files: Vec::new(),
            reader: Reader::Disc(d),
        };
        match sniff_as(forced, &self.head(i, HEAD)?, self.entries()[i].size) {
            Some(Sniff::Exe) => Medium::installer(&name, self.read(rel)?),
            Some(Sniff::Image) => Ok(disc(Disc::open_image(&place, file)?)),
            Some(Sniff::Sheet) => Ok(disc(Disc::open_sheet(&place, file)?)),
            Some(k @ (Sniff::Amiga | Sniff::Floppy)) => Ok(Medium {
                name: name.clone(),
                files: Vec::new(),
                reader: disk(k, Blob::new(self.read(rel)?))?,
            }),
            None => Err(not_a_medium()),
        }
    }

    /// The media nested in this one, opened one at a time, in the order a scan opens them:
    /// disc and disk images (a disc bringing the cue sheets beside it that name it), then cue
    /// sheets
    /// whose image is not beside them (so the missing image is reported), then executables
    /// that are installers. An executable that is no installer is game data and is skipped;
    /// anything else that fails to open is yielded with its error.
    pub fn nested(&self) -> impl Iterator<Item = (String, Result<Medium>)> + '_ {
        self.candidates()
            .into_iter()
            .filter_map(move |(path, kind)| match self.open_nested(&path) {
                Err(Error::Unsupported(_)) if kind == Sniff::Exe => None,
                r => Some((path, r)),
            })
    }

    /// The entries worth opening as media, and what each looks like (see [`Medium::nested`]).
    pub(crate) fn candidates(&self) -> Vec<(String, Sniff)> {
        let mut sniffed: Vec<(usize, Sniff)> = Vec::new();
        for (i, e) in self.entries().iter().enumerate() {
            if let Ok(head) = self.head(i, HEAD)
                && let Some(kind) = sniff(&head, e.size)
            {
                sniffed.push((i, kind));
            }
        }
        let path = |i: usize| self.entries()[i].path.clone();
        let mut out: Vec<(String, Sniff)> = Vec::new();
        out.extend(
            sniffed
                .iter()
                .filter(|s| matches!(s.1, Sniff::Image | Sniff::Amiga | Sniff::Floppy))
                .map(|&(i, k)| (path(i), k)),
        );
        for &(i, k) in sniffed.iter().filter(|s| s.1 == Sniff::Sheet) {
            let p = path(i);
            let (dir, name) = p.rsplit_once('/').unwrap_or(("", &p));
            let text = self
                .head(i, HEAD)
                .map(|h| String::from_utf8_lossy(&h).into_owned())
                .unwrap_or_default();
            let beside = crate::disc::sheet_targets(name, &text).iter().any(|t| {
                let full = if dir.is_empty() {
                    t.clone()
                } else {
                    format!("{dir}/{t}")
                };
                self.entry(&full).is_some()
            });
            if !beside {
                out.push((p, k));
            }
        }
        out.extend(
            sniffed
                .iter()
                .filter(|s| s.1 == Sniff::Exe)
                .map(|&(i, k)| (path(i), k)),
        );
        out
    }

    /// Facts about the medium for a person exploring it (a disc's layout and sector format,
    /// an installer's Inno version and compression), as (what, value) pairs.
    pub fn details(&self) -> Vec<(&'static str, String)> {
        match &self.reader {
            Reader::Installer(i) => i.details().to_vec(),
            Reader::Disc(d) => d.details(),
            Reader::Amiga(a) => a.details(),
            Reader::Floppy(f) => f.details(),
            Reader::Folder(f) => vec![("files", f.entries().len().to_string())],
        }
    }

    /// The files (or, nested, the bytes) the medium is made of, each with its size and
    /// hashes: what a manifest's container variant names. None for a folder.
    pub fn container_hashes(
        &self,
        progress: &mut dyn Progress,
    ) -> Result<Vec<(String, u64, Digests)>> {
        let pieces = self.container();
        let total = pieces.iter().map(|p| p.1).sum();
        let mut meter = Meter {
            progress,
            done: 0,
            total,
        };
        pieces
            .iter()
            .map(|(name, size, p)| Ok((name.clone(), *size, p.digest(&mut meter)?)))
            .collect()
    }

    /// The whole-container pieces, for matching a manifest's variants: the files on disk it
    /// is made of, or its bytes when it was opened from memory. None for a folder.
    pub(crate) fn container(&self) -> Vec<(String, u64, Piece<'_>)> {
        match &self.reader {
            Reader::Folder(_) => Vec::new(),
            Reader::Disc(d) => d
                .pieces()
                .iter()
                .map(|(name, src)| {
                    let piece = src.piece();
                    let size = match &piece {
                        Piece::File(p) => std::fs::metadata(p).map_or(0, |m| m.len()),
                        Piece::Bytes(b) => b.len() as u64,
                    };
                    (name.clone(), size, piece)
                })
                .collect(),
            Reader::Amiga(_) | Reader::Floppy(_) if self.files.is_empty() => {
                let b = match &self.reader {
                    Reader::Amiga(a) => a.blob(),
                    Reader::Floppy(f) => f.blob(),
                    _ => unreachable!(),
                };
                vec![(self.name.clone(), b.len() as u64, Piece::Bytes(b))]
            }
            Reader::Installer(i) if self.files.is_empty() => {
                vec![(
                    self.name.clone(),
                    i.bytes().len() as u64,
                    Piece::Bytes(i.bytes()),
                )]
            }
            Reader::Installer(_) | Reader::Amiga(_) | Reader::Floppy(_) => self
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

    /// The hashes of one part of the medium (an entry, a track, the raw disk image), whole or
    /// only the bytes of `range` (offset, length). A range stops reading once it is hashed
    /// (so the medium's own checks of the rest do not run).
    pub(crate) fn digest_part(
        &self,
        part: Part,
        range: Option<[u64; 2]>,
        meter: &mut Meter,
    ) -> Result<Digests> {
        let (skip, take) = match range {
            Some([off, len]) => (off, len),
            None => (0, u64::MAX),
        };
        let mut w = Window {
            skip,
            take,
            hasher: Hasher::default(),
        };
        let total = meter.total;
        let result = match part {
            Part::Image => {
                let img = self
                    .disk_image()
                    .ok_or_else(|| Error::NotFound("a raw disk image".into()))?;
                w.write_all(img).map_err(Error::Io)
            }
            Part::Entry(i) => self.unpack(i, &mut w, meter.progress, &mut meter.done, total),
            Part::Track(n) => self.extract_track(n, &mut w, meter.progress).map(|_| ()),
        };
        match result {
            Ok(()) => {}
            Err(_) if w.full() => {}
            Err(e) => return Err(e),
        }
        if range.is_some() && !w.full() {
            return Err(Error::Damaged(format!(
                "it is shorter than the range ({} bytes)",
                w.skip_left_total(skip)
            )));
        }
        Ok(w.hasher.finish())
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
            Reader::Disc(r) => r.unpack(i, w, progress, done, total),
            Reader::Amiga(r) => r.unpack(i, w, progress, done, total),
            Reader::Floppy(r) => r.unpack(i, w, progress, done, total),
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

/// A part of a medium a hash can cover.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Part {
    Entry(usize),
    Track(u32),
    Image,
}

/// A writer hashing only the bytes from `skip` on, `take` of them, then refusing more (which
/// stops the read early).
struct Window {
    skip: u64,
    take: u64,
    hasher: Hasher,
}

impl Window {
    fn full(&self) -> bool {
        self.take == 0
    }

    /// How many bytes it saw in all (for a message about a short part).
    fn skip_left_total(&self, skip: u64) -> u64 {
        skip - self.skip + self.hasher.len
    }
}

impl Write for Window {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        if self.take == 0 {
            return Err(std::io::Error::other("range done"));
        }
        let mut b = buf;
        let s = (self.skip.min(b.len() as u64)) as usize;
        self.skip -= s as u64;
        b = &b[s..];
        let t = (self.take.min(b.len() as u64)) as usize;
        self.hasher.write_all(&b[..t])?;
        self.take -= t as u64;
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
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

/// An Amiga or floppy disk from its bytes.
fn disk(kind: Sniff, data: Blob) -> Result<Reader> {
    Ok(match kind {
        Sniff::Amiga => Reader::Amiga(Adf::open(data)?),
        _ => Reader::Floppy(Floppy::open(data)?),
    })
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
