//! Optical disc images: the image file(s), the cue sheets that describe them, and the ISO 9660
//! file system of the data track. Games reach this through [`crate::Medium`].
//!
//! **What makes up a disc.** The image (one file, or one per track in a multi-`FILE` cue
//! sheet), every cue sheet beside it that names it (a `.cue`; GOG's `.ins` is one too;
//! CloneCD's `.ccd`), and CloneCD's `.sub` of the same name. Opening any of those files gives
//! the same disc with the same parts, so an import copies them all.
//!
//! **Layout.** From a cue sheet if there is one (preferred), else from a `.ccd`, else the image
//! is one data track, raw (2,352-byte sectors, found by the sync pattern) or cooked (2,048).
//! A track runs from its `INDEX 01` to the next track's `INDEX 00` (a pregap stored in the
//! file) or `INDEX 01`, the last of a file to the file's end. `PREGAP` is silence not stored.
//!
//! **Audio in files.** A cue sheet may give an audio track its own compressed file
//! (`FILE "Music\Track02.OGG" MP3`: GOG's releases, for DOSBox; the keyword says little, the
//! file's own bytes say what it is). Such a track is handed over as the file it is, not
//! decoded: [`Encoding::Ogg`] (Ogg Vorbis, the one format a served game has needed). Its
//! length in sectors comes from the file (its last page's sample count), so a game can still
//! time it as CD audio. `FILE` paths keep their folders, relative to the sheet; a path not
//! found there is looked for beside the sheet by its name alone.
//!
//! **Checks.** Every raw Mode 1 sector read carries an EDC (a CRC-32 over sync, header and
//! data); a mismatch is reported as damage. Some converters write the field as zero: those
//! sectors are not checked. Every page of an Ogg track carries a CRC-32, checked as it is
//! read.
//!
//! Merged from two working ports' readers (ISO 9660 cooked or raw, the cue semantics and the
//! Red Book track ranges).

use crate::medium::{Blob, Piece};
use crate::{Entry, Error, Medium, Progress, Result};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

const COOKED: usize = 2048;
const RAW: usize = 2352;
pub(crate) const SYNC: [u8; 12] = [
    0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0,
];
/// Cue sheets and `.ccd` files are small; anything larger is not read as one.
pub(crate) const SHEET_MAX: u64 = 64 * 1024;

/// One track of a disc.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Track {
    pub number: u32,
    /// An audio track (else data).
    pub audio: bool,
    /// Its length in sectors (2,352 bytes each for Red Book audio); for audio in a file, its
    /// playing time in sectors (75 a second), rounded up.
    pub sectors: u64,
    /// How its bytes are stored, and so what reading it gives.
    pub encoding: Encoding,
    /// How many bytes reading it gives (`Medium::read_track`).
    pub bytes: u64,
}

/// How a track's bytes are stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum Encoding {
    /// Sectors in the image: for audio, Red Book (16-bit little-endian stereo PCM at 44,100
    /// Hz), read as it is.
    Sectors,
    /// An Ogg Vorbis file the cue sheet names, read as the file it is (every page's CRC
    /// checked); decoding it is the game's.
    Ogg,
}

/// Where a disc's bytes are.
#[derive(Clone)]
pub(crate) enum Source {
    File {
        path: PathBuf,
        len: u64,
        file: Arc<std::fs::File>,
    },
    Bytes(Blob),
}

impl Source {
    fn open(path: &Path) -> Result<Source> {
        let file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Source::File {
            path: path.to_path_buf(),
            len,
            file: Arc::new(file),
        })
    }

    fn len(&self) -> u64 {
        match self {
            Source::File { len, .. } => *len,
            Source::Bytes(b) => b.len() as u64,
        }
    }

    fn read_at(&self, off: u64, buf: &mut [u8]) -> Result<()> {
        let truncated = || Error::Damaged("the disc image is truncated".into());
        match self {
            Source::File { file, .. } => {
                read_exact_at(file, buf, off).map_err(|e| match e.kind() {
                    std::io::ErrorKind::UnexpectedEof => truncated(),
                    _ => Error::Io(e),
                })
            }
            Source::Bytes(b) => {
                let at = usize::try_from(off).map_err(|_| truncated())?;
                let src = b.get(at..at + buf.len()).ok_or_else(truncated)?;
                buf.copy_from_slice(src);
                Ok(())
            }
        }
    }

    pub fn piece(&self) -> Piece<'_> {
        match self {
            Source::File { path, .. } => Piece::File(path),
            Source::Bytes(b) => Piece::Bytes(b),
        }
    }
}

fn read_exact_at(f: &std::fs::File, buf: &mut [u8], off: u64) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::FileExt;
        f.read_exact_at(buf, off)
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        let mut done = 0;
        while done < buf.len() {
            let n = f.seek_read(&mut buf[done..], off + done as u64)?;
            if n == 0 {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            done += n;
        }
        Ok(())
    }
}

/// Where a disc's files are looked up: a folder on disk, a folder inside another medium, or
/// nowhere (an image handed over alone).
pub(crate) enum Place<'a> {
    Dir(&'a Path),
    Within(&'a Medium, String),
    Alone(&'a str, Blob),
}

impl Place<'_> {
    /// The files here: (name, size).
    fn list(&self) -> Result<Vec<(String, u64)>> {
        Ok(match self {
            Place::Dir(dir) => {
                let mut out = Vec::new();
                for e in std::fs::read_dir(dir)?.flatten() {
                    if let Ok(meta) = std::fs::metadata(e.path())
                        && meta.is_file()
                    {
                        out.push((e.file_name().to_string_lossy().into_owned(), meta.len()));
                    }
                }
                out.sort();
                out
            }
            Place::Within(m, dir) => m
                .entries()
                .iter()
                .filter_map(|e| {
                    let (parent, name) = e.path.rsplit_once('/').unwrap_or(("", &e.path));
                    (parent.eq_ignore_ascii_case(dir)).then(|| (name.to_owned(), e.size))
                })
                .collect(),
            Place::Alone(name, b) => vec![((*name).to_owned(), b.len() as u64)],
        })
    }

    /// The file a sheet names, as it is really called here (a path relative to the sheet,
    /// case ignored): the path as given, else its name alone beside the sheet.
    fn resolve(&self, name: &str) -> Option<String> {
        let base = name.rsplit('/').next().unwrap_or(name);
        [name, base].into_iter().find_map(|n| self.lookup(n))
    }

    fn lookup(&self, rel: &str) -> Option<String> {
        match self {
            Place::Dir(dir) => {
                // One folder level at a time, each name matched ignoring case.
                let mut real = Vec::new();
                let mut at = dir.to_path_buf();
                let parts: Vec<&str> = rel.split('/').filter(|p| !p.is_empty()).collect();
                for (k, part) in parts.iter().enumerate() {
                    let name = std::fs::read_dir(&at)
                        .ok()?
                        .flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .find(|n| n.eq_ignore_ascii_case(part))?;
                    at.push(&name);
                    real.push(name);
                    if k + 1 == parts.len() && !at.is_file() {
                        return None;
                    }
                }
                (!real.is_empty()).then(|| real.join("/"))
            }
            Place::Within(m, dir) => {
                let path = &m.entry(&self.path(rel))?.path;
                Some(match dir.is_empty() {
                    true => path.clone(),
                    false => path.get(dir.len() + 1..)?.to_owned(),
                })
            }
            Place::Alone(own, _) => own.eq_ignore_ascii_case(rel).then(|| (*own).to_owned()),
        }
    }

    fn path(&self, name: &str) -> String {
        match self {
            Place::Dir(dir) => dir.join(name).display().to_string(),
            Place::Within(_, dir) if dir.is_empty() => name.to_owned(),
            Place::Within(_, dir) => format!("{dir}/{name}"),
            Place::Alone(..) => name.to_owned(),
        }
    }

    fn read(&self, name: &str) -> Result<Vec<u8>> {
        match self {
            Place::Dir(dir) => Ok(std::fs::read(dir.join(name))?),
            Place::Within(m, _) => m.read(&self.path(name)),
            Place::Alone(_, b) => Ok(b.to_vec()),
        }
    }

    fn source(&self, name: &str) -> Result<Source> {
        match self {
            Place::Dir(dir) => Source::open(&dir.join(name)),
            Place::Within(..) => Ok(Source::Bytes(Blob::new(self.read(name)?))),
            Place::Alone(_, b) => Ok(Source::Bytes(b.clone())),
        }
    }

    fn on_disk(&self, name: &str) -> Option<PathBuf> {
        match self {
            Place::Dir(dir) => Some(dir.join(name)),
            _ => None,
        }
    }
}

// ---- Cue sheets and CloneCD control files ----

/// How a track's sectors hold data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Audio,
    /// Sector size in the file, offset of the 2,048 user bytes in it, and whether the sector
    /// carries a Mode 1 EDC.
    Data {
        size: usize,
        offset: usize,
        edc: bool,
    },
}

impl Mode {
    fn sector(self) -> usize {
        match self {
            Mode::Audio => RAW,
            Mode::Data { size, .. } => size,
        }
    }
}

#[derive(Debug, Clone)]
struct SheetTrack {
    number: u32,
    mode: Mode,
    index0: Option<u64>,
    index1: u64,
}

#[derive(Debug, Clone)]
struct SheetFile {
    /// As the sheet names it: slashes forward, folders kept.
    name: String,
    /// Audio in a file of its own (any `FILE` type but `BINARY`), not sectors of an image.
    audio: bool,
    tracks: Vec<SheetTrack>,
}

/// A parsed cue sheet or `.ccd`: the image files in order, each with its tracks.
#[derive(Debug, Clone)]
struct Sheet {
    files: Vec<SheetFile>,
    /// A cue sheet (else a `.ccd`): preferred for the layout when both are present.
    cue: bool,
}

/// Whether `head` is the start of a cue sheet or a CloneCD control file.
pub(crate) fn looks_like_sheet(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(head);
    let text = text.trim_start_matches('\u{feff}').trim_start();
    if text.starts_with("[CloneCD]") {
        return true;
    }
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.to_ascii_uppercase().starts_with("REM"))
        .unwrap_or("");
    let word = first
        .split_whitespace()
        .next()
        .unwrap_or("")
        .to_ascii_uppercase();
    matches!(
        word.as_str(),
        "FILE" | "CATALOG" | "PERFORMER" | "TITLE" | "SONGWRITER" | "CDTEXTFILE"
    ) && text.to_ascii_uppercase().contains("TRACK")
}

/// The image files a sheet names (a `.ccd` names the `.img` of its own name).
pub(crate) fn sheet_targets(sheet_name: &str, text: &str) -> Vec<String> {
    parse_sheet(sheet_name, text)
        .map(|s| s.files.into_iter().map(|f| f.name).collect())
        .unwrap_or_default()
}

fn parse_sheet(sheet_name: &str, text: &str) -> std::result::Result<Sheet, String> {
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with("[CloneCD]") {
        let stem = sheet_name.rsplit_once('.').map_or(sheet_name, |(s, _)| s);
        parse_ccd(&format!("{stem}.img"), text)
    } else {
        parse_cue(text)
    }
}

fn parse_cue(text: &str) -> std::result::Result<Sheet, String> {
    let mut files: Vec<SheetFile> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        let mut words = line.split_whitespace();
        let Some(word) = words.next() else { continue };
        match word.to_ascii_uppercase().as_str() {
            "FILE" => {
                let rest = line[4..].trim_start();
                let (name, kind) = match rest.strip_prefix('"') {
                    Some(q) => {
                        let (name, after) = q.split_once('"').ok_or("unterminated FILE name")?;
                        (name.to_owned(), after.trim())
                    }
                    None => {
                        let mut w = rest.split_whitespace();
                        (w.next().unwrap_or("").to_owned(), w.next().unwrap_or(""))
                    }
                };
                // Big-endian sectors; anything else but BINARY is audio in its own file
                // (WAVE, AIFF, MP3; what it really is, its bytes say).
                if kind.eq_ignore_ascii_case("MOTOROLA") {
                    return Err(format!("{name}: MOTOROLA image files are not read"));
                }
                files.push(SheetFile {
                    name: name.replace('\\', "/").trim_start_matches("./").to_owned(),
                    audio: !kind.eq_ignore_ascii_case("BINARY"),
                    tracks: Vec::new(),
                });
            }
            "TRACK" => {
                let number = words
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or("TRACK without a number")?;
                let kind = words.next().unwrap_or("").to_ascii_uppercase();
                let mode = match kind.as_str() {
                    "AUDIO" => Mode::Audio,
                    "MODE1/2352" => Mode::Data {
                        size: RAW,
                        offset: 16,
                        edc: true,
                    },
                    "MODE1/2048" | "MODE2/2048" => Mode::Data {
                        size: COOKED,
                        offset: 0,
                        edc: false,
                    },
                    "MODE2/2352" => Mode::Data {
                        size: RAW,
                        offset: 24,
                        edc: false,
                    },
                    "MODE2/2336" => Mode::Data {
                        size: 2336,
                        offset: 8,
                        edc: false,
                    },
                    k => return Err(format!("track {number}: {k} tracks are not read")),
                };
                let file = files.last_mut().ok_or("TRACK before FILE")?;
                file.tracks.push(SheetTrack {
                    number,
                    mode,
                    index0: None,
                    index1: u64::MAX,
                });
            }
            "INDEX" => {
                let idx: u32 = words
                    .next()
                    .and_then(|n| n.parse().ok())
                    .ok_or("INDEX without a number")?;
                let at = msf(words.next().unwrap_or(""))?;
                let track = files
                    .last_mut()
                    .and_then(|f| f.tracks.last_mut())
                    .ok_or("INDEX before TRACK")?;
                match idx {
                    0 => track.index0 = Some(at),
                    1 => track.index1 = at,
                    _ => {}
                }
            }
            _ => {}
        }
    }
    finish(files, true)
}

fn parse_ccd(image: &str, text: &str) -> std::result::Result<Sheet, String> {
    let mut tracks: Vec<SheetTrack> = Vec::new();
    let mut in_track = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(section) = line.strip_prefix('[') {
            let section = section.trim_end_matches(']');
            in_track = false;
            if let Some(n) = section.strip_prefix("TRACK ") {
                let number = n
                    .trim()
                    .parse()
                    .map_err(|_| format!("bad section [{section}]"))?;
                tracks.push(SheetTrack {
                    number,
                    mode: Mode::Audio,
                    index0: None,
                    index1: u64::MAX,
                });
                in_track = true;
            }
            continue;
        }
        let (Some(t), true) = (tracks.last_mut(), in_track) else {
            continue;
        };
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "MODE" => {
                t.mode = match value {
                    "0" => Mode::Audio,
                    "1" => Mode::Data {
                        size: RAW,
                        offset: 16,
                        edc: true,
                    },
                    "2" => Mode::Data {
                        size: RAW,
                        offset: 24,
                        edc: false,
                    },
                    m => return Err(format!("track {}: mode {m} is not read", t.number)),
                }
            }
            "INDEX 0" => t.index0 = value.parse().ok(),
            "INDEX 1" => t.index1 = value.parse().map_err(|_| "bad INDEX 1")?,
            _ => {}
        }
    }
    finish(
        vec![SheetFile {
            name: image.to_owned(),
            audio: false,
            tracks,
        }],
        false,
    )
}

fn finish(files: Vec<SheetFile>, cue: bool) -> std::result::Result<Sheet, String> {
    if files.iter().all(|f| f.tracks.is_empty()) {
        return Err("no tracks".into());
    }
    if let Some(t) = files
        .iter()
        .flat_map(|f| &f.tracks)
        .find(|t| t.index1 == u64::MAX)
    {
        return Err(format!("track {} has no INDEX 01", t.number));
    }
    Ok(Sheet { files, cue })
}

fn msf(s: &str) -> std::result::Result<u64, String> {
    let p: Vec<u64> = s
        .split(':')
        .map(str::parse)
        .collect::<std::result::Result<_, _>>()
        .map_err(|_| format!("bad position {s:?}"))?;
    match p[..] {
        [m, s, f] if s < 60 && f < 75 => Ok((m * 60 + s) * 75 + f),
        _ => Err(format!("bad position {s:?}")),
    }
}

// ---- The disc ----

/// One track as read: which image file, the sector range in it, how sectors hold data.
#[derive(Debug, Clone)]
struct Run {
    track: Track,
    file: usize,
    start: u64,
    mode: Mode,
}

pub(crate) struct Disc {
    /// The image files, in sheet order.
    images: Vec<Source>,
    /// Everything it is made of (images, sheets, sub-channel files), for container hashes.
    pieces: Vec<(String, Source)>,
    on_disk: Vec<PathBuf>,
    runs: Vec<Run>,
    tracks: Vec<Track>,
    /// The run holding the ISO 9660 file system.
    data: Option<usize>,
    entries: Vec<Entry>,
    extents: Vec<(u32, u32)>,
    details: Vec<(&'static str, String)>,
}

fn stem(name: &str) -> &str {
    name.rsplit_once('.').map_or(name, |(s, _)| s)
}

impl Disc {
    /// The disc a sheet describes (its data image, and every part beside it).
    pub fn open_sheet(place: &Place, sheet: &str) -> Result<Disc> {
        let text = String::from_utf8_lossy(&place.read(sheet)?).into_owned();
        let parsed = parse_sheet(sheet, &text)
            .map_err(|e| Error::Damaged(format!("{}: {e}", place.path(sheet))))?;
        let first = &parsed.files[0].name;
        let Some(image) = place.resolve(first) else {
            return Err(Error::Incomplete(format!(
                "{} names {first}, which is not beside it",
                place.path(sheet)
            )));
        };
        Disc::open_image(place, &image)
    }

    /// The disc an image file belongs to, with the sheets beside it that name it.
    pub fn open_image(place: &Place, image: &str) -> Result<Disc> {
        let list = place.list()?;
        // The sheets here that name this image.
        let mut sheets: Vec<(String, Vec<u8>, Sheet)> = Vec::new();
        for (name, size) in &list {
            if *size > SHEET_MAX || name.eq_ignore_ascii_case(image) {
                continue;
            }
            let Ok(bytes) = place.read(name) else {
                continue;
            };
            if !looks_like_sheet(&bytes) {
                continue;
            }
            let Ok(sheet) = parse_sheet(name, &String::from_utf8_lossy(&bytes)) else {
                continue;
            };
            if sheet.files.iter().any(|f| {
                place
                    .resolve(&f.name)
                    .is_some_and(|r| r.eq_ignore_ascii_case(image))
            }) {
                sheets.push((name.clone(), bytes, sheet));
            }
        }
        let layout = sheets
            .iter()
            .find(|s| s.2.cue)
            .or_else(|| sheets.first())
            .map(|s| s.2.clone());
        let names: Vec<String> = match &layout {
            Some(sheet) => sheet.files.iter().map(|f| f.name.clone()).collect(),
            None => vec![image.to_owned()],
        };
        let mut images = Vec::new();
        let mut pieces = Vec::new();
        let mut on_disk = Vec::new();
        let mut reals = Vec::new();
        for name in &names {
            let Some(real) = place.resolve(name) else {
                return Err(Error::Incomplete(format!(
                    "the disc's cue sheet names {name}, which is not beside it"
                )));
            };
            let src = place.source(&real)?;
            images.push(src.clone());
            pieces.push((real.clone(), src));
            on_disk.extend(place.on_disk(&real));
            reals.push(real);
        }
        for (name, bytes, _) in &sheets {
            pieces.push((name.clone(), Source::Bytes(Blob::new(bytes.clone()))));
            on_disk.extend(place.on_disk(name));
        }
        for name in &reals {
            if let Some(sub) = place.lookup(&format!("{}.sub", stem(name))) {
                pieces.push((sub.clone(), place.source(&sub)?));
                on_disk.extend(place.on_disk(&sub));
            }
        }
        let runs = match &layout {
            Some(sheet) => runs_from(sheet, &images)?,
            None => vec![lone_run(&images[0])?],
        };
        let mut details = vec![(
            "layout",
            match sheets.iter().find(|s| s.2.cue).or_else(|| sheets.first()) {
                Some((name, _, s)) if s.cue => format!("cue sheet {name}"),
                Some((name, ..)) => format!("CloneCD control file {name}"),
                None => "no cue sheet: one data track".into(),
            },
        )];
        if sheets.len() > 1 {
            let names: Vec<&str> = sheets.iter().map(|s| s.0.as_str()).collect();
            details.push(("sheets", names.join(", ")));
        }
        if let Some(run) = runs.iter().find(|r| r.mode != Mode::Audio) {
            details.push(("data track", describe_mode(run.mode)));
        }
        let audio = runs.iter().filter(|r| r.mode == Mode::Audio).count();
        details.push((
            "tracks",
            format!("{} data, {audio} audio", runs.len() - audio),
        ));
        let ogg = runs
            .iter()
            .filter(|r| r.track.encoding == Encoding::Ogg)
            .count();
        if ogg > 0 {
            details.push(("audio files", format!("{ogg} tracks in Ogg Vorbis files")));
        }
        let mut disc = Disc {
            tracks: runs.iter().map(|r| r.track).collect(),
            data: runs.iter().position(|r| r.mode != Mode::Audio),
            images,
            pieces,
            on_disk,
            runs,
            entries: Vec::new(),
            extents: Vec::new(),
            details,
        };
        if disc.data.is_some() {
            disc.read_file_system()?;
        }
        Ok(disc)
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn tracks(&self) -> &[Track] {
        &self.tracks
    }

    pub fn details(&self) -> Vec<(&'static str, String)> {
        self.details.clone()
    }

    pub fn on_disk(&self) -> &[PathBuf] {
        &self.on_disk
    }

    pub fn pieces(&self) -> &[(String, Source)] {
        &self.pieces
    }

    /// Entry `i`'s bytes, every raw Mode 1 sector's EDC checked.
    pub fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let (lba, size) = self.extents[i];
        let path = &self.entries[i].path;
        let run = &self.runs[self.data.expect("entries come from the data track")];
        self.copy(
            run,
            u64::from(lba),
            u64::from(size),
            true,
            path,
            w,
            progress,
            done,
            total,
        )
    }

    /// Track `number`, whole: its sectors (raw for audio: PCM), or the audio file it is.
    pub fn extract_track(
        &self,
        number: u32,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
    ) -> Result<u64> {
        let run = self
            .runs
            .iter()
            .find(|r| r.track.number == number)
            .ok_or_else(|| Error::NotFound(format!("track {number}")))?;
        let bytes = run.track.bytes;
        let mut done = 0;
        let label = format!("track {number}");
        match run.track.encoding {
            Encoding::Sectors => {
                self.copy(run, 0, bytes, false, &label, w, progress, &mut done, bytes)?
            }
            Encoding::Ogg => self.copy_pages(run, &label, w, progress, &mut done)?,
        }
        Ok(done)
    }

    /// An Ogg track's file, page by page, every page's CRC checked.
    fn copy_pages(
        &self,
        run: &Run,
        label: &str,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
    ) -> Result<()> {
        let src = &self.images[run.file];
        let len = src.len();
        let damaged =
            |at: u64| Error::Damaged(format!("{label}: the Ogg file is damaged at byte {at}"));
        let mut buf = vec![0u8; crate::ogg::PAGE_MAX];
        let mut at = 0u64;
        while at < len {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            let head = (len - at).min(27 + 255) as usize;
            src.read_at(at, &mut buf[..head])?;
            let (hl, bl) = crate::ogg::page(&buf[..head]).ok_or_else(|| damaged(at))?;
            let whole = hl + bl;
            if at + whole as u64 > len {
                return Err(damaged(at));
            }
            src.read_at(at, &mut buf[..whole])?;
            if !crate::ogg::crc_ok(&buf[..whole]) {
                return Err(damaged(at));
            }
            w.write_all(&buf[..whole])?;
            at += whole as u64;
            *done += whole as u64;
            progress.report(*done, len);
        }
        Ok(())
    }

    /// Copy `len` bytes from sector `first` of a run: user data only when `user`, else the
    /// whole sectors.
    #[allow(clippy::too_many_arguments)]
    fn copy(
        &self,
        run: &Run,
        first: u64,
        len: u64,
        user: bool,
        label: &str,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let sector = run.mode.sector();
        let (offset, per, edc) = match (user, run.mode) {
            (true, Mode::Data { offset, edc, .. }) => (offset, COOKED, edc && sector == RAW),
            _ => (0, sector, false),
        };
        let count = len.div_ceil(per as u64);
        if first + count > run.track.sectors {
            return Err(Error::Damaged(format!(
                "{label} runs past the end of its track"
            )));
        }
        const BATCH: u64 = 32;
        let mut buf = vec![0u8; BATCH as usize * sector];
        let mut left = len;
        let mut s = 0;
        while s < count {
            if progress.cancelled() {
                return Err(Error::Cancelled);
            }
            let n = (count - s).min(BATCH);
            let chunk = &mut buf[..n as usize * sector];
            let at = (run.start + first + s) * sector as u64;
            self.images[run.file].read_at(at, chunk)?;
            for (k, raw) in chunk.chunks_exact(sector).enumerate() {
                if edc && !edc_ok(raw) {
                    return Err(Error::Damaged(format!(
                        "{label}: sector {} fails its checksum: the disc image may be damaged",
                        first + s + k as u64
                    )));
                }
                let take = left.min(per as u64) as usize;
                w.write_all(&raw[offset..offset + take])?;
                left -= take as u64;
                *done += take as u64;
            }
            progress.report(*done, total);
            s += n;
        }
        Ok(())
    }

    /// `len` user bytes from data-track sector `lba` into memory (for the file system).
    fn read_user(&self, lba: u32, len: usize) -> Result<Vec<u8>> {
        let mut out = Vec::with_capacity(len);
        let run = &self.runs[self.data.expect("a data track")];
        let mut done = 0;
        self.copy(
            run,
            u64::from(lba),
            len as u64,
            true,
            "the disc's directory",
            &mut out,
            &mut crate::Quiet,
            &mut done,
            0,
        )?;
        Ok(out)
    }

    fn read_file_system(&mut self) -> Result<()> {
        let pvd = self.read_user(16, COOKED)?;
        if pvd[0] != 1 || &pvd[1..6] != b"CD001" {
            return Err(Error::Unsupported(
                "the disc's data track holds no ISO 9660 file system".into(),
            ));
        }
        let volume = String::from_utf8_lossy(&pvd[40..72]).trim().to_owned();
        if !volume.is_empty() {
            self.details.push(("volume", volume));
        }
        let root = DirRecord::parse(&pvd[156..])
            .ok_or_else(|| Error::Damaged("the disc's root directory is damaged".into()))?;
        let mut files = BTreeMap::new();
        self.walk(&root, "", 0, &mut files)?;
        for (path, (lba, size)) in files {
            self.entries.push(Entry {
                path,
                size: u64::from(size),
                md5: None,
            });
            self.extents.push((lba, size));
        }
        Ok(())
    }

    fn walk(
        &self,
        dir: &DirRecord,
        prefix: &str,
        depth: usize,
        out: &mut BTreeMap<String, (u32, u32)>,
    ) -> Result<()> {
        if depth > 16 {
            return Err(Error::Damaged(
                "the disc's directory tree is too deep".into(),
            ));
        }
        let data = self.read_user(dir.lba, dir.size as usize)?;
        let mut pos = 0usize;
        while pos < data.len() {
            if data[pos] == 0 {
                // Records never span sectors; a zero length pads to the next one.
                pos = (pos / COOKED + 1) * COOKED;
                continue;
            }
            let Some(rec) = DirRecord::parse(&data[pos..]) else {
                break;
            };
            pos += rec.len;
            if rec.name.is_empty() {
                continue; // "." and ".."
            }
            let Some(path) = crate::safe_rel(&if prefix.is_empty() {
                rec.name.clone()
            } else {
                format!("{prefix}/{}", rec.name)
            }) else {
                continue;
            };
            if rec.is_dir {
                self.walk(&rec, &path, depth + 1, out)?;
            } else {
                out.insert(path, (rec.lba, rec.size));
            }
        }
        Ok(())
    }
}

fn describe_mode(mode: Mode) -> String {
    match mode {
        Mode::Audio => "audio".into(),
        Mode::Data { size: COOKED, .. } => "cooked (2,048-byte sectors)".into(),
        Mode::Data {
            size, offset: 16, ..
        } => format!("raw Mode 1 ({size}-byte sectors)"),
        Mode::Data { size, .. } => format!("Mode 2 ({size}-byte sectors)"),
    }
}

/// The runs a sheet lays out over its image files.
fn runs_from(sheet: &Sheet, images: &[Source]) -> Result<Vec<Run>> {
    let mut runs = Vec::new();
    for (fi, f) in sheet.files.iter().enumerate() {
        if f.audio {
            runs.push(file_run(f, fi, &images[fi])?);
            continue;
        }
        let Some(first) = f.tracks.first() else {
            continue;
        };
        let sector = first.mode.sector() as u64;
        let file_sectors = images[fi].len() / sector;
        for (k, t) in f.tracks.iter().enumerate() {
            let end = match f.tracks.get(k + 1) {
                Some(next) => next.index0.unwrap_or(next.index1),
                None => file_sectors,
            };
            if t.mode.sector() as u64 != sector || t.index1 >= end || end > file_sectors {
                return Err(Error::Damaged(format!(
                    "{}: track {} does not fit the image (sectors {}..{end} of {file_sectors})",
                    f.name, t.number, t.index1
                )));
            }
            runs.push(Run {
                track: Track {
                    number: t.number,
                    audio: t.mode == Mode::Audio,
                    sectors: end - t.index1,
                    encoding: Encoding::Sectors,
                    bytes: (end - t.index1) * sector,
                },
                file: fi,
                start: t.index1,
                mode: t.mode,
            });
        }
    }
    Ok(runs)
}

/// An audio track in a file of its own: one track from the file's start, an Ogg Vorbis file
/// (the one kind read), its length from its last page.
fn file_run(f: &SheetFile, fi: usize, src: &Source) -> Result<Run> {
    let [t] = &f.tracks[..] else {
        return Err(Error::Damaged(format!(
            "{}: an audio file holds one track, the sheet gives it {}",
            f.name,
            f.tracks.len()
        )));
    };
    if t.mode != Mode::Audio || t.index1 != 0 {
        return Err(Error::Damaged(format!(
            "{}: track {} must be audio from the file's start",
            f.name, t.number
        )));
    }
    let len = src.len();
    let mut head = vec![0u8; len.min(4096) as usize];
    src.read_at(0, &mut head)?;
    if !crate::ogg::looks_like(&head) {
        return Err(Error::Unsupported(format!(
            "{}: only Ogg Vorbis audio files are read",
            f.name
        )));
    }
    let rate = crate::ogg::vorbis_rate(&head)
        .map_err(|e| Error::Unsupported(format!("{}: {e}", f.name)))?;
    let take = len.min(crate::ogg::PAGE_MAX as u64);
    let mut tail = vec![0u8; take as usize];
    src.read_at(len - take, &mut tail)?;
    let samples = crate::ogg::last_granule(&tail)
        .ok_or_else(|| Error::Damaged(format!("{}: the Ogg file is truncated", f.name)))?;
    Ok(Run {
        track: Track {
            number: t.number,
            audio: true,
            sectors: (samples * 75).div_ceil(u64::from(rate)),
            encoding: Encoding::Ogg,
            bytes: len,
        },
        file: fi,
        start: 0,
        mode: Mode::Audio,
    })
}

/// An image with no sheet: one data track, raw (by its sync pattern) or cooked.
fn lone_run(image: &Source) -> Result<Run> {
    let mut head = [0u8; 16];
    image.read_at(0, &mut head)?;
    let mode = if head[..12] == SYNC {
        match head[15] {
            2 => Mode::Data {
                size: RAW,
                offset: 24,
                edc: false,
            },
            _ => Mode::Data {
                size: RAW,
                offset: 16,
                edc: true,
            },
        }
    } else {
        Mode::Data {
            size: COOKED,
            offset: 0,
            edc: false,
        }
    };
    Ok(Run {
        track: Track {
            number: 1,
            audio: false,
            sectors: image.len() / mode.sector() as u64,
            encoding: Encoding::Sectors,
            bytes: image.len() / mode.sector() as u64 * mode.sector() as u64,
        },
        file: 0,
        start: 0,
        mode,
    })
}

/// A raw Mode 1 sector's EDC: CRC-32 (reflected polynomial 0xD8018001) over bytes 0..2064,
/// stored little-endian at 2064. A zero field is not checked (some converters zero it).
fn edc_ok(sector: &[u8]) -> bool {
    let stored = u32::from_le_bytes(sector[2064..2068].try_into().unwrap());
    if stored == 0 || sector[15] != 1 {
        return true;
    }
    edc(&sector[..2064]) == stored
}

fn edc(data: &[u8]) -> u32 {
    static TABLE: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    let table = TABLE.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 {
                    (c >> 1) ^ 0xD801_8001
                } else {
                    c >> 1
                };
            }
            *v = c;
        }
        t
    });
    data.iter().fold(0u32, |c, &b| {
        (c >> 8) ^ table[((c ^ u32::from(b)) & 0xFF) as usize]
    })
}

struct DirRecord {
    len: usize,
    lba: u32,
    size: u32,
    is_dir: bool,
    name: String,
}

impl DirRecord {
    fn parse(raw: &[u8]) -> Option<DirRecord> {
        let len = *raw.first()? as usize;
        if len < 34 || raw.len() < len {
            return None;
        }
        let lba = u32::from_le_bytes(raw[2..6].try_into().ok()?);
        let size = u32::from_le_bytes(raw[10..14].try_into().ok()?);
        let name_len = raw[32] as usize;
        let name_raw = raw.get(33..33 + name_len)?;
        // "\0" and "\x01" are . and ..; real names drop the ";1" version and a trailing dot.
        let name = if name_raw == [0] || name_raw == [1] {
            String::new()
        } else {
            String::from_utf8_lossy(name_raw)
                .split(';')
                .next()
                .unwrap_or_default()
                .trim_end_matches('.')
                .to_owned()
        };
        Some(DirRecord {
            len,
            lba,
            size,
            is_dir: raw[25] & 2 != 0,
            name,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cue_with_stored_and_virtual_pregaps() {
        // GOG's shape: PREGAP is virtual; a retail CloneCD cue: INDEX 0 stored.
        let gog = "FILE \"game.gog\" BINARY\n  TRACK 01 MODE1/2352\n    INDEX 01 00:00:00\n  TRACK 02 AUDIO\n    PREGAP 00:02:00\n    INDEX 01 18:57:63\n  TRACK 03 AUDIO\n    INDEX 01 19:48:68\n";
        let s = parse_cue(gog).unwrap();
        assert!(s.cue);
        assert_eq!(s.files[0].name, "game.gog");
        let t = &s.files[0].tracks;
        assert_eq!((t[1].index0, t[1].index1), (None, (18 * 60 + 57) * 75 + 63));
        let retail = "FILE \"Magic Carpet 2.img\" BINARY\n   TRACK 1 MODE1/2352\n   INDEX 1 00:00:00\n   TRACK 2 AUDIO\n   INDEX 0 18:57:63\n   INDEX 1 18:59:63\n";
        let s = parse_cue(retail).unwrap();
        assert_eq!(s.files[0].tracks[1].index0, Some((18 * 60 + 57) * 75 + 63));
        assert!(looks_like_sheet(gog.as_bytes()) && looks_like_sheet(retail.as_bytes()));
        assert!(!looks_like_sheet(b"MZ\x90\x00"));
        // Any type but BINARY is audio in a file of its own (its bytes say which kind);
        // MOTOROLA (big-endian sectors) is not read.
        let wav =
            parse_cue("FILE \"Music\\x.wav\" WAVE\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n").unwrap();
        assert_eq!(
            (wav.files[0].name.as_str(), wav.files[0].audio),
            ("Music/x.wav", true)
        );
        assert!(!s.files[0].audio);
        assert!(
            parse_cue("FILE \"x.bin\" MOTOROLA\n TRACK 01 AUDIO\n INDEX 01 00:00:00\n").is_err()
        );
    }

    #[test]
    fn ccd_names_its_image() {
        let ccd = "[CloneCD]\nVersion=3\n[Disc]\nTocEntries=4\n[TRACK 1]\nMODE=1\nINDEX 1=0\n[TRACK 2]\nMODE=0\nINDEX 0=85338\nINDEX 1=85488\n";
        assert!(looks_like_sheet(ccd.as_bytes()));
        assert_eq!(sheet_targets("Game Disc.ccd", ccd), ["Game Disc.img"]);
        let s = parse_sheet("Game Disc.ccd", ccd).unwrap();
        assert!(!s.cue);
        assert_eq!(s.files[0].tracks[1].index0, Some(85338));
        assert_eq!(s.files[0].tracks[1].mode, Mode::Audio);
    }

    #[test]
    fn edc_of_a_made_sector() {
        let mut s = vec![0u8; RAW];
        s[..12].copy_from_slice(&SYNC);
        s[15] = 1;
        s[16..2064].fill(0x5A);
        let e = edc(&s[..2064]);
        s[2064..2068].copy_from_slice(&e.to_le_bytes());
        assert!(edc_ok(&s));
        s[100] ^= 1;
        assert!(!edc_ok(&s));
        s[2064..2068].fill(0);
        assert!(edc_ok(&s), "a zeroed field is not checked");
    }
}
