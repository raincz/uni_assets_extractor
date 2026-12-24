//! GOG offline installers (Inno Setup), read in process from the EXE: no install, no external
//! tool, any platform. Games reach this through [`crate::Medium`]; this module is internal.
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
//! Where each part lies is worked out once, at parse time. Anything else goes through
//! `innospect`, whose parser is kept beside the bytes it borrows: it caches every chunk it
//! decompresses, so the files of a solid LZMA chunk (plain Inno installers) are not each
//! unpacked from the chunk's start again. The cost is memory: a decompressed chunk stays
//! while the installer is open.
//!
//! **Not yet:** external slices (`setup-1.bin`, `setup-2.bin`, … beside the EXE, used by the
//! larger releases): `innospect` 0.2.0 refuses them (`ExternalSlice`) and this module reports
//! [`Error::Unsupported`]. Roadmap M2.
//!
//! Merged from two working ports' readers; every part's and every file's MD5 and size are
//! checked, so a damaged download is reported, never silently imported.

use crate::medium::{Blob, pump};
use crate::{Entry, Error, Progress, Result, hex, safe_rel};
use md5::{Digest, Md5};
use std::io::Write;

/// Where an entry's bytes are.
enum Source {
    /// GOG parts, in order.
    Gog(Vec<Part>),
    /// A plain Inno file entry (installer file index).
    Plain(usize),
}

/// One GOG part: one zlib stream, with its own MD5 and unpacked size.
struct Part {
    /// The installer file entry holding it.
    index: usize,
    md5: String,
    size: u64,
    at: Stored,
}

/// Where a part's stored (zlib) bytes are, found at parse time.
enum Stored {
    /// Directly in the EXE, at this byte range.
    Slice(usize, usize),
    /// In a chunk only `innospect` unpacks (compressed, encrypted, filtered, or spanning
    /// slices).
    Inno,
    /// In external `setup-N.bin` slices.
    External,
    /// Its location does not hold together: the reason, reported when it is read.
    Damaged(&'static str),
}

type Inno<'a> = innospect::InnoInstaller<'a>;

self_cell::self_cell!(
    /// The installer's bytes and `innospect`'s parser over them.
    struct Parsed {
        owner: Blob,
        #[covariant]
        dependent: Inno,
    }
);

/// A GOG (or plain Inno) installer, parsed: its file list, and the means to unpack any file.
pub(crate) struct Installer {
    parsed: Parsed,
    entries: Vec<Entry>,
    sources: Vec<Source>,
    gog: bool,
    details: Vec<(&'static str, String)>,
}

impl Installer {
    /// Parse the installer EXE's bytes (the whole file).
    pub fn parse(data: Blob) -> Result<Self> {
        let parsed = Parsed::try_new(data, |data| {
            innospect::InnoInstaller::from_bytes(data).map_err(|e| {
                Error::Unsupported(format!(
                    "not an Inno Setup installer this version reads ({e})"
                ))
            })
        })?;
        let (data, inst) = (parsed.borrow_owner(), parsed.borrow_dependent());
        let mut found = gog_entries(inst, data)?;
        let gog = !found.is_empty();
        if !gog {
            found = plain_entries(inst);
        }
        let v = inst.version();
        let mut details = vec![("inno setup", format!("{}.{}.{}.{}", v.a, v.b, v.c, v.d))];
        if let Some(h) = inst.header() {
            details.extend(h.app_name().map(|n| ("product", n.to_owned())));
            details.extend(h.app_version().map(|n| ("product version", n.to_owned())));
        }
        details.push((
            "compression",
            format!("{:?}", inst.compression()).to_lowercase(),
        ));
        details.push((
            "data",
            if inst.offset_table().offset_setup1 == 0 {
                "in separate setup-N.bin slices".into()
            } else {
                "inside the EXE".into()
            },
        ));
        details.push((
            "files named by",
            if gog {
                "GOG's install hooks".into()
            } else {
                "their {app} destinations".into()
            },
        ));
        let (entries, sources) = found.into_iter().unzip();
        Ok(Installer {
            parsed,
            entries,
            sources,
            gog,
            details,
        })
    }

    /// Whether the files came from GOG's hooks (else: plain Inno destinations).
    pub fn is_gog(&self) -> bool {
        self.gog
    }

    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    pub fn details(&self) -> &[(&'static str, String)] {
        &self.details
    }

    /// The installer's own bytes.
    pub fn bytes(&self) -> &[u8] {
        self.parsed.borrow_owner()
    }

    /// Entry `i`, unpacked into `w` as it streams, every part's and the whole file's MD5 and
    /// size checked.
    pub fn unpack(
        &self,
        i: usize,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
        done: &mut u64,
        total: u64,
    ) -> Result<()> {
        let e = &self.entries[i];
        match &self.sources[i] {
            Source::Gog(parts) => {
                let mut whole = Md5::new();
                for (n, p) in parts.iter().enumerate() {
                    let bad = |what: &str| {
                        Error::Damaged(format!(
                            "{} part {} of {} {what}: the installer may be damaged",
                            e.path,
                            n + 1,
                            parts.len()
                        ))
                    };
                    let mut raw: Box<dyn std::io::Read + '_> = match p.at {
                        Stored::Slice(a, b) => Box::new(&self.bytes()[a..b]),
                        Stored::Inno => {
                            let inst = self.inno();
                            Box::new(inst.extract(&inst.files()[p.index]).map_err(inno_error)?)
                        }
                        Stored::External => return Err(external_slices()),
                        Stored::Damaged(why) => return Err(Error::Damaged(why.into())),
                    };
                    let mut z = flate2::read::ZlibDecoder::new(&mut raw);
                    let mut part = Md5::new();
                    let got = pump(
                        &mut z,
                        w,
                        progress,
                        done,
                        total,
                        &mut |b| {
                            part.update(b);
                            whole.update(b);
                        },
                        &|_| bad("does not unpack"),
                    )?;
                    if got != p.size {
                        return Err(bad("has the wrong size"));
                    }
                    if !hex(&part.finalize()).eq_ignore_ascii_case(&p.md5) {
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
                let inst = self.inno();
                let mut r = inst.extract(&inst.files()[*index]).map_err(inno_error)?;
                pump(&mut r, w, progress, done, total, &mut |_| {}, &|err| {
                    Error::Damaged(format!("{}: {err}", e.path))
                })?;
            }
        }
        Ok(())
    }

    /// `innospect`'s parser, for the reads only it can do (its chunk cache shared by all).
    fn inno(&self) -> &Inno<'_> {
        self.parsed.borrow_dependent()
    }
}

/// Where installer file `index`'s stored bytes are (for GOG, one zlib part).
fn locate(inst: &innospect::InnoInstaller, data: &[u8], index: usize) -> Stored {
    use innospect::DataFlag;
    let file = &inst.files()[index];
    let Some(loc) = inst.file_location_for(file) else {
        return Stored::Damaged("a part has no data: the installer may be damaged");
    };
    let setup1 = inst.offset_table().offset_setup1;
    if setup1 == 0 {
        return Stored::External;
    }
    let plain = !loc.flags.contains(&DataFlag::ChunkCompressed)
        && !loc.flags.contains(&DataFlag::ChunkEncrypted)
        && !loc.flags.contains(&DataFlag::CallInstructionOptimized)
        && loc.first_slice == loc.last_slice;
    if !plain {
        return Stored::Inno;
    }
    let damaged = Stored::Damaged("a data chunk is damaged: the installer may be damaged");
    let truncated = Stored::Damaged("the installer is truncated");
    let at = |n: u64| usize::try_from(n).ok();
    let (Some(chunk), Some(size), Some(sub), Some(len)) = (
        at(setup1 + u64::from(loc.start_offset)),
        at(loc.chunk_compressed_size),
        at(loc.chunk_sub_offset),
        at(loc.original_size),
    ) else {
        return damaged;
    };
    match data.get(chunk..chunk + 4) {
        None => return truncated,
        Some(m) if m != b"zlb\x1a" => return damaged,
        Some(_) => {}
    }
    let body = chunk + 4;
    let (start, stop, end) = (body + sub, body + sub + len, body + size);
    if stop > end {
        return damaged;
    }
    if stop > data.len() {
        return truncated;
    }
    Stored::Slice(start, stop)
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
fn gog_entries(inst: &innospect::InnoInstaller, data: &[u8]) -> Result<Vec<(Entry, Source)>> {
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
            parts.push(Part {
                index: i + k,
                md5: after[0].clone(),
                size,
                at: locate(inst, data, i + k),
            });
        }
        let size = parts.iter().map(|p| p.size).sum();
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
/// A plain installer's files under `{app}`. One file listed twice with the same data (GOG's
/// plain installers repeat some, under the same conditions) is offered once; the same path
/// with other data (a variant an install would choose by condition) is kept twice.
fn plain_entries(inst: &innospect::InnoInstaller) -> Vec<(Entry, Source)> {
    let mut seen = std::collections::HashSet::new();
    inst.files()
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let dest = f.destination.replace('\\', "/");
            let rel = dest
                .strip_prefix("{app}/")
                .or_else(|| dest.strip_prefix("{app}"))?;
            let path = safe_rel(rel)?;
            if !seen.insert((path.to_ascii_lowercase(), f.location_index)) {
                return None;
            }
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
