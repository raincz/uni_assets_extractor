//! GOG offline installers (Inno Setup), read in process from the EXE: no install, no external
//! tool, any platform.
//!
//! **GOG's layout.** Every game file is stored under an MD5-hash name in `{tmp}`, split into
//! parts (10 MiB each), each part zlib-compressed. The real name rides the first part's Inno
//! script hook, `before_install('<file md5>', '<path>', <parts>)`, and every part's own
//! `after_install('<part md5>', <stored>, <real size>)`. The remaining parts follow the first
//! as entries with no `before_install`. `before_install_dependency(…)` entries are GOG's
//! bundled DOSBox, ScummVM and helpers, never game data: they are skipped.
//!
//! **Plain Inno files.** An installer with no GOG hooks at all (older GOG releases, other
//! publishers) lists its files under their real destination (`{app}\…`): those are offered
//! as they are, through `innospect`'s own extractor.
//!
//! **Chunks.** GOG stores its chunks uncompressed (the parts are zlib already), and
//! `innospect` 0.2.0 decompresses every chunk with the installer's method regardless (an LZMA
//! error on these). So a plain single-slice chunk is sliced here directly: setup-1 + the
//! entry's offset, the 4-byte `zlb\x1a` magic, then the file at its offset in the chunk.
//! Anything else goes through `innospect`.
//!
//! **Not yet:** external slices (`setup-1.bin`, `setup-2.bin`, … beside the EXE, used by the
//! larger releases): `innospect` 0.2.0 refuses them (`ExternalSlice`) and this module reports
//! [`Error::Unsupported`]. Roadmap M2.
//!
//! Merged from two working ports' readers (docs/sources.md); every part's and every file's
//! MD5 and size are checked, so a damaged download is reported, never silently imported.

use crate::{Error, Progress, Quiet, Result, hex, safe_rel};
use md5::{Digest, Md5};
use std::io::{Read, Write};
use std::path::Path;

/// One file the installer holds, by its install-relative path.
#[derive(Debug, Clone)]
pub struct Entry {
    /// Install-relative, forward slashes, made safe (`crate::safe_rel`).
    pub path: String,
    /// Unpacked size in bytes.
    pub size: u64,
    /// GOG's MD5 of the whole file (lowercase hex); None for plain Inno files.
    pub md5: Option<String>,
}

/// Where an entry's bytes are.
#[derive(Debug, Clone)]
enum Source {
    /// GOG parts: (installer file index, part md5, real size), in order.
    Gog(Vec<(usize, String, u64)>),
    /// A plain Inno file entry.
    Plain(usize),
}

/// A GOG offline installer, parsed: its file list, and the means to unpack any file.
pub struct Installer<'a> {
    data: &'a [u8],
    inst: innospect::InnoInstaller<'a>,
    entries: Vec<(Entry, Source)>,
}

impl<'a> Installer<'a> {
    /// Parse the installer EXE's bytes (the whole file).
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let inst = innospect::InnoInstaller::from_bytes(data).map_err(|e| {
            Error::Unsupported(format!(
                "not an Inno Setup installer this version reads ({e})"
            ))
        })?;
        let mut entries = gog_entries(&inst)?;
        if entries.is_empty() {
            entries = plain_entries(&inst);
        }
        Ok(Installer {
            data,
            inst,
            entries,
        })
    }

    /// The files, in installer order.
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        self.entries.iter().map(|(e, _)| e)
    }

    /// The entry at install-relative `path` (case-insensitive).
    pub fn entry(&self, path: &str) -> Option<&Entry> {
        self.find(path).map(|(e, _)| e)
    }

    /// GOG's product id: the `<id>` of the `goggame-<id>.info` the installer installs (how a
    /// port tells which game an installer is, before unpacking anything).
    pub fn product_id(&self) -> Option<&str> {
        self.entries().find_map(|e| {
            let name = e.path.rsplit('/').next()?;
            name.strip_prefix("goggame-")?.strip_suffix(".info")
        })
    }

    /// One file, unpacked into memory, checked.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.extract(path, &mut out, &mut Quiet)?;
        Ok(out)
    }

    /// One file, unpacked into `w` as it streams, every part's and the whole file's MD5 and
    /// size checked. The bytes written so far stay written when it fails: write to a staging
    /// place and keep it only on success. Returns the size.
    pub fn extract(
        &self,
        path: &str,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
    ) -> Result<u64> {
        let (e, src) = self
            .find(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        let mut done = 0;
        self.unpack(e, src, w, progress, &mut done, e.size)?;
        Ok(done)
    }

    /// Every file `keep` accepts, unpacked under `dir` at its install-relative path, with
    /// byte progress over the whole set. Returns the paths written.
    pub fn extract_all(
        &self,
        dir: &Path,
        keep: &dyn Fn(&Entry) -> bool,
        progress: &mut dyn Progress,
    ) -> Result<Vec<String>> {
        let chosen: Vec<_> = self.entries.iter().filter(|(e, _)| keep(e)).collect();
        let total = chosen.iter().map(|(e, _)| e.size).sum();
        let mut done = 0;
        let mut out = Vec::new();
        for (e, src) in chosen {
            let dest = dir.join(&e.path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut w = std::io::BufWriter::new(std::fs::File::create(&dest)?);
            self.unpack(e, src, &mut w, progress, &mut done, total)?;
            w.into_inner().map_err(|e| e.into_error())?.sync_all()?;
            out.push(e.path.clone());
        }
        Ok(out)
    }

    fn find(&self, path: &str) -> Option<&(Entry, Source)> {
        let path = path.replace('\\', "/");
        self.entries
            .iter()
            .find(|(e, _)| e.path.eq_ignore_ascii_case(&path))
    }

    fn unpack(
        &self,
        e: &Entry,
        src: &Source,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let mut buf = vec![0u8; 1 << 20];
        match src {
            Source::Gog(parts) => {
                let mut whole = Md5::new();
                for (n, (index, part_md5, size)) in parts.iter().enumerate() {
                    let bad = |what: &str| {
                        Error::Damaged(format!(
                            "{} part {} of {} {what}: the installer may be damaged",
                            e.path,
                            n + 1,
                            parts.len()
                        ))
                    };
                    let raw = self.part(*index)?;
                    let mut z = flate2::read::ZlibDecoder::new(raw);
                    let mut part = Md5::new();
                    let mut got = 0u64;
                    loop {
                        if progress.cancelled() {
                            return Err(Error::Cancelled);
                        }
                        let k = z.read(&mut buf).map_err(|_| bad("does not unpack"))?;
                        if k == 0 {
                            break;
                        }
                        part.update(&buf[..k]);
                        whole.update(&buf[..k]);
                        w.write_all(&buf[..k])?;
                        got += k as u64;
                        *done += k as u64;
                        progress.report(*done, total);
                    }
                    if got != *size {
                        return Err(bad("has the wrong size"));
                    }
                    if !hex(&part.finalize()).eq_ignore_ascii_case(part_md5) {
                        return Err(bad("fails its checksum"));
                    }
                }
                let want = e.md5.as_deref().unwrap_or_default();
                if !hex(&whole.finalize()).eq_ignore_ascii_case(want) {
                    return Err(Error::Damaged(format!(
                        "{} fails its checksum: the installer may be damaged",
                        e.path
                    )));
                }
            }
            Source::Plain(index) => {
                let file = &self.inst.files()[*index];
                let mut r = self.inst.extract(file).map_err(inno_error)?;
                loop {
                    if progress.cancelled() {
                        return Err(Error::Cancelled);
                    }
                    let k = r
                        .read(&mut buf)
                        .map_err(|err| Error::Damaged(format!("{}: {err}", e.path)))?;
                    if k == 0 {
                        break;
                    }
                    w.write_all(&buf[..k])?;
                    *done += k as u64;
                    progress.report(*done, total);
                }
            }
        }
        Ok(())
    }

    /// The bytes of installer file `index` as Inno stores them (for GOG, one zlib part).
    fn part(&self, index: usize) -> Result<Box<dyn Read + '_>> {
        use innospect::DataFlag;
        let file = &self.inst.files()[index];
        let loc = self
            .inst
            .file_location_for(file)
            .ok_or_else(|| Error::Damaged("a part has no data".into()))?;
        let plain = !loc.flags.contains(&DataFlag::ChunkCompressed)
            && !loc.flags.contains(&DataFlag::ChunkEncrypted)
            && !loc.flags.contains(&DataFlag::CallInstructionOptimized)
            && loc.first_slice == loc.last_slice;
        let setup1 = self.inst.offset_table().offset_setup1;
        if setup1 == 0 {
            return Err(external_slices());
        }
        if !plain {
            let r = self.inst.extract(file).map_err(inno_error)?;
            return Ok(Box::new(r));
        }
        let at = |n: u64| {
            usize::try_from(n).map_err(|_| Error::Unsupported("the installer is too large".into()))
        };
        let chunk = at(setup1 + u64::from(loc.start_offset))?;
        let truncated = || Error::Damaged("the installer is truncated".into());
        if self.data.get(chunk..chunk + 4).ok_or_else(truncated)? != b"zlb\x1a" {
            return Err(Error::Damaged("a data chunk is damaged".into()));
        }
        let body = chunk + 4;
        let end = body + at(loc.chunk_compressed_size)?;
        let start = body + at(loc.chunk_sub_offset)?;
        let stop = start + at(loc.original_size)?;
        if stop > end {
            return Err(Error::Damaged("a data chunk is damaged".into()));
        }
        let bytes = self.data.get(start..stop).ok_or_else(truncated)?;
        Ok(Box::new(bytes))
    }
}

fn external_slices() -> Error {
    Error::Unsupported(
        "this installer keeps its data in separate setup-N.bin files, which this version \
         doesn't read yet"
            .into(),
    )
}

fn inno_error(e: innospect::Error) -> Error {
    match e {
        innospect::Error::ExternalSlice => external_slices(),
        e => Error::Damaged(format!("the installer can't be unpacked ({e})")),
    }
}

/// GOG's game files, from the script hooks (none: not a GOG-hooked installer).
fn gog_entries(inst: &innospect::InnoInstaller) -> Result<Vec<(Entry, Source)>> {
    let files = inst.files();
    let bad = |s: String| Error::Damaged(s);
    let mut out = Vec::new();
    let mut i = 0;
    while i < files.len() {
        let c = &files[i].item.conditions;
        let Some(args) = hook_args(&c.before_install, "before_install") else {
            i += 1;
            continue;
        };
        let (Some(md5), Some(path), Some(count)) = (args.first(), args.get(1), args.get(2)) else {
            return Err(bad(format!(
                "unreadable install hook {:?}",
                c.before_install
            )));
        };
        let count: usize = count
            .parse()
            .map_err(|_| bad(format!("unreadable part count in {:?}", c.before_install)))?;
        let path = safe_rel(path).ok_or_else(|| bad(format!("unsafe install path {path:?}")))?;
        let mut parts = Vec::with_capacity(count);
        for k in 0..count {
            let missing = || bad(format!("{path}: part {} of {count} is missing", k + 1));
            let entry = files.get(i + k).ok_or_else(missing)?;
            if k > 0 && !entry.item.conditions.before_install.is_empty() {
                return Err(missing());
            }
            let after = hook_args(&entry.item.conditions.after_install, "after_install")
                .filter(|a| a.len() >= 3)
                .ok_or_else(|| bad(format!("{path}: part {} has no size record", k + 1)))?;
            let size: u64 = after[2]
                .parse()
                .map_err(|_| bad(format!("{path}: unreadable part size")))?;
            parts.push((i + k, after[0].clone(), size));
        }
        let size = parts.iter().map(|p| p.2).sum();
        out.push((
            Entry {
                path,
                size,
                md5: Some(md5.to_ascii_lowercase()),
            },
            Source::Gog(parts),
        ));
        i += count.max(1);
    }
    Ok(out)
}

/// A plain installer's files under `{app}`, by their destination.
fn plain_entries(inst: &innospect::InnoInstaller) -> Vec<(Entry, Source)> {
    inst.files()
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let dest = f.destination.replace('\\', "/");
            let rel = dest
                .strip_prefix("{app}/")
                .or_else(|| dest.strip_prefix("{app}"))?;
            let path = safe_rel(rel)?;
            let size = inst.file_location_for(f).map_or(0, |l| l.original_size);
            Some((
                Entry {
                    path,
                    size,
                    md5: None,
                },
                Source::Plain(i),
            ))
        })
        .collect()
}

/// The arguments of one script hook call: `name('a', 'b', 3)` → the quoted strings (`''` is a
/// quote) and bare tokens, in order. None when `hook` isn't a call of `name` (so
/// `before_install_dependency(…)` is not a `before_install`).
fn hook_args(hook: &str, name: &str) -> Option<Vec<String>> {
    let rest = hook
        .trim()
        .strip_prefix(name)?
        .trim_start()
        .strip_prefix('(')?;
    let body = rest.trim_end().strip_suffix(')')?;
    let mut out = Vec::new();
    let mut chars = body.chars().peekable();
    loop {
        while chars.peek().is_some_and(|c| c.is_whitespace() || *c == ',') {
            chars.next();
        }
        let Some(&c) = chars.peek() else { break };
        let mut arg = String::new();
        if c == '\'' {
            chars.next();
            loop {
                match chars.next()? {
                    '\'' if chars.peek() == Some(&'\'') => {
                        chars.next();
                        arg.push('\'');
                    }
                    '\'' => break,
                    ch => arg.push(ch),
                }
            }
        } else {
            while let Some(&ch) = chars.peek() {
                if ch == ',' {
                    break;
                }
                arg.push(ch);
                chars.next();
            }
            arg = arg.trim().to_owned();
        }
        out.push(arg);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::hook_args;

    #[test]
    fn hooks_parse() {
        assert_eq!(
            hook_args(
                "before_install('ab12', 'app\\it''s.dat', 3)",
                "before_install"
            ),
            Some(vec!["ab12".into(), "app\\it's.dat".into(), "3".into()])
        );
        assert_eq!(
            hook_args("before_install_dependency('x')", "before_install"),
            None
        );
        assert_eq!(hook_args("", "after_install"), None);
    }
}
