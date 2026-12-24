//! The game's description of its media (docs/manifest.md): the known media, how to recognise
//! each, how good each is, and the sets of them the game can run from.
//!
//! Plain data: build it in code, or load it from any serde format ([`Manifest::from_toml`]
//! for TOML). [`Manifest::validate`] catches the game's own mistakes (unknown
//! ids, malformed hashes) before any player's media is looked at.

use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

/// Everything a game knows about its media.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(default, rename = "medium", skip_serializing_if = "Vec::is_empty")]
    pub media: Vec<KnownMedium>,
    #[serde(default, rename = "set", skip_serializing_if = "Vec::is_empty")]
    pub sets: Vec<Set>,
}

/// One disc, disk, installer or file set, as the game knows it.
///
/// Recognised, in this order, by its **container** (any of `variants`: the whole files, no
/// look inside), by its **content** (every one of `files` inside it, and every medium in
/// `holds` nested in it), or, failing both, **resembled** by `markers` (all of these paths
/// present) or by some of `files`: "looks like this, not a known copy".
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct KnownMedium {
    pub id: String,
    pub title: String,
    /// What kind of medium it must be: only a medium of this kind is ever matched against it
    /// (an installer and the folder it installs hold the same files; this tells them apart).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<crate::Kind>,
    #[serde(default, skip_serializing_if = "Verdict::is_good")]
    pub verdict: Verdict,
    #[serde(default, rename = "variant", skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<Variant>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileCheck>,
    /// Ids of known media that must be nested inside it (a disc image in an installer).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub holds: Vec<String>,
    /// Paths only this product has: enough to say it resembles this medium.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub markers: Vec<String>,
    /// How an import names it in the store (default: a single file directly in the store
    /// under its original name; several files, or a folder, in the folder `<id>`).
    #[serde(default, skip_serializing_if = "StoreAs::is_default")]
    pub store: StoreAs,
}

/// How an import names a medium in the store.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StoreAs {
    /// The store folder it goes in (default: its id). Named, it holds a single-file medium
    /// too, which is otherwise stored directly in the store.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<String>,
    /// Its file name, for a medium that is a single file (an installer without slices, a disk
    /// image, an ISO without a cue sheet). A medium of several files keeps their names, as
    /// they name each other (a cue sheet its image, an installer its slices).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

impl StoreAs {
    pub fn is_default(&self) -> bool {
        *self == StoreAs::default()
    }
}

impl KnownMedium {
    /// The store folder an import puts it in, when it goes in one (see [`StoreAs`]).
    pub fn store_folder(&self) -> &str {
        self.store.folder.as_deref().unwrap_or(&self.id)
    }
}

/// One container that is this medium: every file of it (an EXE and its slices; one image).
/// Variants of one medium all work, but may differ slightly (repacks, dumps).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variant {
    /// The container's files; their `path` is a label (players rename files), matching is
    /// by size and hash.
    pub files: Vec<FileCheck>,
    /// Worth telling the player when this variant is found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One hash check: what it covers, optionally which bytes of it, and at least one hash.
///
/// What it covers, one of: an entry by `path` (case and slash style ignored); any entry of
/// `size` bytes (no path); a disc's `track` (what reading it gives: its raw sectors, for Red Book audio
/// the PCM, or the Ogg file an audio track is kept in); a disk's
/// raw `image` (an Amiga or floppy disk with no file system the crate reads). `range`
/// (offset, length) hashes only those bytes of it: the parts a game uses, where the rest may
/// differ between good copies. `size`, when given, is the size of the whole thing covered.
/// In a container variant, `path` is a label and `size` is required.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub track: Option<u32>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub image: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub range: Option<[u64; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl FileCheck {
    /// What it covers, for messages: `DATA/X.DAT`, `track 3`, `the disk image`, with the
    /// range when there is one.
    pub fn label(&self) -> String {
        let what = match (&self.path, self.track, self.image) {
            (_, Some(n), _) => format!("track {n}"),
            (_, _, true) => "the disk image".into(),
            (Some(p), ..) => p.clone(),
            (None, ..) => format!("a file of {} bytes", self.size.unwrap_or(0)),
        };
        match self.range {
            Some([off, len]) => format!("bytes {off}..{} of {what}", off + len),
            None => what,
        }
    }

    /// Whether `d` agrees with every hash this names.
    pub fn matches(&self, d: &crate::Digests) -> bool {
        self.md5
            .as_ref()
            .is_none_or(|h| h.eq_ignore_ascii_case(&d.md5))
            && self
                .sha256
                .as_ref()
                .is_none_or(|h| h.eq_ignore_ascii_case(&d.sha256))
    }
}

/// How good a known medium is.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Verdict {
    /// A good copy.
    #[default]
    Good,
    /// Works, with a flaw worth telling the player.
    Flawed(String),
    /// Known, and not usable (the reason, for the player).
    Unusable(String),
}

impl Verdict {
    pub fn is_good(&self) -> bool {
        *self == Verdict::Good
    }

    pub fn is_usable(&self) -> bool {
        !matches!(self, Verdict::Unusable(_))
    }
}

/// What the game needs to run: alternatives in order of preference.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Set {
    pub id: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(rename = "alternative")]
    pub alternatives: Vec<Alternative>,
    /// How the set's media appear as one tree ([`crate::View`]), earlier mounts shadowing
    /// later ones. None: every role of the chosen alternative at the root, in role order.
    #[serde(default, rename = "mount", skip_serializing_if = "Vec::is_empty")]
    pub mounts: Vec<Mount>,
}

/// One medium in a set's view: a role's medium, or a known medium found anywhere (one
/// nested in a role's medium, typically), shown from one of its folders at a path of the
/// view.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mount {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub medium: Option<String>,
    /// The folder of the medium shown (empty: its root).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub from: String,
    /// Where it appears in the view (empty: the root).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub at: String,
    /// Folders the medium keeps under another name, tried before the view's own name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<Alias>,
}

/// View folder `at` (inside the mount's `at`) is the medium's folder `from` (inside the
/// mount's `from`): one port's installed copy keeps the disc's `DATA/` as `CDATA/`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alias {
    pub at: String,
    pub from: String,
}

/// One way to satisfy a set: every role that is not optional filled.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alternative {
    pub roles: Vec<Role>,
}

/// One part of a set ("cd", "data disk"), filled by any of `media`, in order of preference.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Role {
    pub role: String,
    pub media: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub optional: bool,
}

/// What [`KnownMedium::describe_with`] puts in a description.
#[derive(Debug, Clone, Default)]
pub struct DescribeOptions {
    /// Only entries matching one of these patterns become expected files (empty: all).
    /// Patterns ignore case; `*` and `?` stay within a folder, `**` crosses folders.
    pub files: Vec<String>,
    /// The container only, no expected files (a folder, having no container, keeps its
    /// files).
    pub container_only: bool,
}

impl KnownMedium {
    /// Describe a medium the game's maintainer has in hand: one variant (its container's
    /// files, when it has a container) and every entry as an expected file, each with both
    /// its MD5 and its SHA-256 (so the same file has the same entry whichever medium it came
    /// from; a quick check uses the MD5 a medium records without reading). Its kind is set.
    /// Trim what the game doesn't need before use.
    pub fn describe(id: &str, m: &crate::Medium) -> Result<KnownMedium> {
        KnownMedium::describe_with(id, m, &DescribeOptions::default())
    }

    /// [`KnownMedium::describe`], choosing what goes in.
    pub fn describe_with(
        id: &str,
        m: &crate::Medium,
        opts: &DescribeOptions,
    ) -> Result<KnownMedium> {
        let mut meter = crate::medium::Meter {
            progress: &mut crate::Quiet,
            done: 0,
            total: 0,
        };
        let mut variants = Vec::new();
        let pieces = m.container();
        if !pieces.is_empty() {
            let files = pieces
                .iter()
                .map(|(name, size, p)| {
                    let label = std::path::Path::new(name)
                        .file_name()
                        .map_or(name.clone(), |n| n.to_string_lossy().into_owned());
                    let d = p.digest(&mut meter)?;
                    Ok(FileCheck {
                        path: Some(label),
                        size: Some(*size),
                        md5: Some(d.md5),
                        sha256: Some(d.sha256),
                        ..Default::default()
                    })
                })
                .collect::<Result<_>>()?;
            variants.push(Variant { files, note: None });
        }
        let skip_files = opts.container_only && !variants.is_empty();
        let files = m
            .entries()
            .iter()
            .enumerate()
            .filter(|(_, e)| {
                !skip_files
                    && (opts.files.is_empty() || opts.files.iter().any(|g| glob(g, &e.path)))
            })
            .map(|(i, e)| {
                let d = m.digest(i, &mut meter)?;
                Ok(FileCheck {
                    path: Some(e.path.clone()),
                    size: Some(e.size),
                    md5: Some(d.md5),
                    sha256: Some(d.sha256),
                    ..Default::default()
                })
            })
            .collect::<Result<Vec<_>>>()?;
        let mut files = files;
        if !skip_files {
            // A disc's audio tracks (its data track is covered by its files, and its raw bytes
            // differ between a raw and a cooked dump of the same disc).
            for t in m.tracks().iter().filter(|t| t.audio) {
                let d = m.digest_part(crate::medium::Part::Track(t.number), None, &mut meter)?;
                files.push(FileCheck {
                    track: Some(t.number),
                    size: Some(t.bytes),
                    md5: Some(d.md5),
                    sha256: Some(d.sha256),
                    ..Default::default()
                });
            }
            // A disk in a format the crate does not read: its raw image.
            if m.entries().is_empty()
                && let Some(img) = m.disk_image()
            {
                let d = m.digest_part(crate::medium::Part::Image, None, &mut meter)?;
                files.push(FileCheck {
                    image: true,
                    size: Some(img.len() as u64),
                    md5: Some(d.md5),
                    sha256: Some(d.sha256),
                    ..Default::default()
                });
            }
        }
        Ok(KnownMedium {
            id: id.to_owned(),
            title: short_name(m.name()).to_owned(),
            kind: Some(m.kind()),
            verdict: Verdict::Good,
            variants,
            files,
            holds: Vec::new(),
            markers: Vec::new(),
            store: StoreAs::default(),
        })
    }
}

/// The last part of a medium's name: `game.gog` for `/x/setup.exe → game.gog`.
fn short_name(name: &str) -> &str {
    let last = name.rsplit(" → ").next().unwrap_or(name);
    last.rsplit(['/', '\\']).next().unwrap_or(last)
}

/// Whether `path` matches the pattern (case ignored; `*` and `?` within a folder, `**`
/// across folders).
pub fn glob(pattern: &str, path: &str) -> bool {
    fn m(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', rest @ ..] => {
                let (rest, whole) = match rest {
                    [b'/', r @ ..] => (r, true),
                    r => (r, false),
                };
                (0..=s.len()).any(|i| (!whole || i == 0 || s[i - 1] == b'/') && m(rest, &s[i..]))
            }
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| m(rest, &s[i..])),
            [b'?', rest @ ..] => s.first().is_some_and(|&c| c != b'/') && m(rest, &s[1..]),
            [c, rest @ ..] => {
                s.first().is_some_and(|x| x.eq_ignore_ascii_case(c)) && m(rest, &s[1..])
            }
        }
    }
    m(pattern.replace('\\', "/").as_bytes(), path.as_bytes())
}

/// What [`draft`] does besides describing.
#[derive(Debug, Clone, Default)]
pub struct DraftOptions {
    pub describe: DescribeOptions,
    /// Up to this many marker paths per medium: its largest entries whose paths no other
    /// drafted medium has.
    pub markers: usize,
}

/// A draft manifest, and what could not be looked into while making it.
#[derive(Debug, Clone)]
pub struct Draft {
    pub manifest: Manifest,
    pub notes: Vec<String>,
}

/// A first manifest for copies in hand: every path given, and every medium nested in them,
/// described ([`KnownMedium::describe_with`]), with `holds` from the nesting; one set,
/// `game`, with one alternative per path given (each the role `copy`). Ids come from the
/// file names. `files` patterns apply to every medium described, nested ones too. For exploring (a view reads from it at once) and for a maintainer to trim.
pub fn draft(paths: &[&std::path::Path], opts: &DraftOptions) -> Result<Draft> {
    let mut d = Drafting {
        opts,
        media: Vec::new(),
        paths: Vec::new(),
        notes: Vec::new(),
    };
    let mut alternatives = Vec::new();
    for path in paths {
        let m = crate::Medium::open(path).map_err(|e| match e {
            Error::Io(io) => Error::Io(std::io::Error::new(
                io.kind(),
                format!("{}: {io}", path.display()),
            )),
            e => e,
        })?;
        let id = d.walk(&m, 0)?;
        alternatives.push(Alternative {
            roles: vec![Role {
                role: "copy".into(),
                media: vec![id],
                optional: false,
            }],
        });
    }
    if opts.markers > 0 {
        for (k, km) in d.media.iter_mut().enumerate() {
            let mut own: Vec<&(String, u64)> = d.paths[k]
                .iter()
                .filter(|(p, _)| {
                    d.paths.iter().enumerate().all(|(j, other)| {
                        j == k || !other.iter().any(|(q, _)| q.eq_ignore_ascii_case(p))
                    })
                })
                .collect();
            own.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
            km.markers = own
                .iter()
                .take(opts.markers)
                .map(|(p, _)| p.clone())
                .collect();
        }
    }
    let manifest = Manifest {
        media: d.media,
        sets: vec![Set {
            id: "game".into(),
            title: "draft".into(),
            alternatives,
            mounts: Vec::new(),
        }],
    };
    if let Err(e) = manifest.validate() {
        d.notes
            .push(format!("the draft does not validate yet: {e}"));
    }
    Ok(Draft {
        manifest,
        notes: d.notes,
    })
}

struct Drafting<'o> {
    opts: &'o DraftOptions,
    media: Vec<KnownMedium>,
    /// Every entry path (and size) of each drafted medium, for markers.
    paths: Vec<Vec<(String, u64)>>,
    notes: Vec<String>,
}

impl Drafting<'_> {
    fn walk(&mut self, m: &crate::Medium, depth: usize) -> Result<String> {
        let name = short_name(m.name());
        let stem = name.rsplit_once('.').map_or(name, |(s, _)| s);
        let id = self.unique_id(stem);
        let km = KnownMedium::describe_with(&id, m, &self.opts.describe)?;
        // The same container met again (a disc image both in an installer and in the folder it
        // installed): one medium, with another variant if its companion files differ.
        if let Some(existing) = self.same_container(&km) {
            let theirs = &mut self.media[existing];
            let key = |v: &Variant| {
                let mut f: Vec<(u64, Option<String>)> = v
                    .files
                    .iter()
                    .map(|f| (f.size.unwrap_or(0), f.sha256.clone()))
                    .collect();
                f.sort();
                f
            };
            let ours = &km.variants[0];
            if !theirs.variants.iter().any(|v| key(v) == key(ours)) {
                theirs.variants.push(ours.clone());
            }
            return Ok(theirs.id.clone());
        }
        let k = self.media.len();
        self.media.push(km);
        self.paths.push(
            m.entries()
                .iter()
                .map(|e| (e.path.clone(), e.size))
                .collect(),
        );
        if depth < crate::scan::MAX_DEPTH {
            for (path, child) in m.nested() {
                match child {
                    Ok(child) => {
                        let cid = self.walk(&child, depth + 1)?;
                        self.media[k].holds.push(cid);
                    }
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(e) => self.notes.push(format!("{} → {path}: {e}", m.name())),
                }
            }
        }
        Ok(id)
    }

    /// The drafted medium of the same kind whose main file (its largest) is this one's.
    fn same_container(&self, km: &KnownMedium) -> Option<usize> {
        let main = |m: &KnownMedium| {
            m.variants
                .first()?
                .files
                .iter()
                .max_by_key(|f| f.size)
                .map(|f| (f.size, f.sha256.clone()))
        };
        let ours = main(km)?;
        self.media.iter().position(|m| {
            m.kind == km.kind
                && m.variants.iter().any(|v| {
                    v.files
                        .iter()
                        .max_by_key(|f| f.size)
                        .is_some_and(|f| (f.size, f.sha256.clone()) == ours)
                })
        })
    }

    /// An id from a file's stem: lowercase letters, digits and dashes, unique in the draft.
    fn unique_id(&self, name: &str) -> String {
        let mut base: String = name
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_lowercase()
                } else {
                    '-'
                }
            })
            .collect();
        while base.contains("--") {
            base = base.replace("--", "-");
        }
        let base = base.trim_matches('-');
        let base = if base.is_empty() { "medium" } else { base };
        let taken = |id: &str| self.media.iter().any(|m| m.id == id);
        if !taken(base) {
            return base.to_owned();
        }
        (2..)
            .map(|n| format!("{base}-{n}"))
            .find(|id| !taken(id))
            .unwrap()
    }
}

impl Manifest {
    /// Parse a TOML manifest and validate it.
    pub fn from_toml(text: &str) -> Result<Manifest> {
        let m: Manifest = toml::from_str(text).map_err(|e| Error::Manifest(e.to_string()))?;
        m.validate()?;
        Ok(m)
    }

    /// The manifest as TOML.
    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).expect("a manifest always serialises")
    }

    pub fn medium(&self, id: &str) -> Option<&KnownMedium> {
        self.media.iter().find(|m| m.id == id)
    }

    /// Check the manifest holds together: unique ids, every reference known, every file
    /// check with a well-formed hash, every medium recognisable some way.
    pub fn validate(&self) -> Result<()> {
        let bad = |s: String| Err(Error::Manifest(s));
        let mut ids = HashSet::new();
        for m in &self.media {
            if !ids.insert(m.id.as_str()) {
                return bad(format!("medium {:?} is listed twice", m.id));
            }
        }
        for m in &self.media {
            if m.variants.is_empty()
                && m.files.is_empty()
                && m.holds.is_empty()
                && m.markers.is_empty()
            {
                return bad(format!("medium {:?} has no way to be recognised", m.id));
            }
            for h in &m.holds {
                if !ids.contains(h.as_str()) || h == &m.id {
                    return bad(format!("medium {:?} holds unknown medium {h:?}", m.id));
                }
            }
            for f in &m.files {
                check_file(&m.id, f)?;
            }
            for f in m.variants.iter().flat_map(|v| &v.files) {
                check_variant_file(&m.id, f)?;
            }
            if m.variants.iter().any(|v| v.files.is_empty()) {
                return bad(format!("medium {:?} has a variant with no files", m.id));
            }
            let plain = |n: &str| {
                !n.is_empty() && !n.starts_with('.') && !n.contains(['/', '\\', ':']) && n != ".."
            };
            if m.store.folder.as_deref().is_some_and(|f| !plain(f))
                || m.store.file.as_deref().is_some_and(|f| !plain(f))
            {
                return bad(format!(
                    "medium {:?}: a store name must be a plain name, not a path or a dot-file",
                    m.id
                ));
            }
            if m.store.file.is_some() && m.variants.iter().any(|v| v.files.len() > 1) {
                return bad(format!(
                    "medium {:?}: only a medium that is a single file can be given a file name",
                    m.id
                ));
            }
        }
        let mut folders = HashSet::new();
        for m in &self.media {
            if !folders.insert(m.store_folder().to_ascii_lowercase()) {
                return bad(format!(
                    "medium {:?}: another medium is stored in the folder {:?} too",
                    m.id,
                    m.store_folder()
                ));
            }
        }
        // A file name given without a folder is stored directly in the store: it must not
        // meet another such name, nor a folder.
        let mut files = HashSet::new();
        for m in &self.media {
            if let (None, Some(file)) = (&m.store.folder, &m.store.file) {
                let key = file.to_ascii_lowercase();
                if folders.contains(&key) || !files.insert(key) {
                    return bad(format!(
                        "medium {:?}: the file name {file:?} is another medium's store name too",
                        m.id
                    ));
                }
            }
        }
        let mut sets = HashSet::new();
        for s in &self.sets {
            if !sets.insert(s.id.as_str()) {
                return bad(format!("set {:?} is listed twice", s.id));
            }
            if s.alternatives.is_empty() {
                return bad(format!("set {:?} has no alternatives", s.id));
            }
            for mount in &s.mounts {
                let ok = match (&mount.role, &mount.medium) {
                    (Some(r), None) => s
                        .alternatives
                        .iter()
                        .flat_map(|a| &a.roles)
                        .any(|x| &x.role == r),
                    (None, Some(m)) => ids.contains(m.as_str()),
                    _ => false,
                };
                if !ok {
                    return bad(format!(
                        "set {:?}: a mount must name one role of the set or one known medium",
                        s.id
                    ));
                }
            }
            for r in s.alternatives.iter().flat_map(|a| &a.roles) {
                if let Some(unknown) = r.media.iter().find(|id| !ids.contains(id.as_str())) {
                    return bad(format!(
                        "set {:?} role {:?}: unknown medium {unknown:?}",
                        s.id, r.role
                    ));
                }
            }
        }
        Ok(())
    }
}

fn check_variant_file(id: &str, f: &FileCheck) -> Result<()> {
    if f.size.is_none() || f.track.is_some() || f.image || f.range.is_some() {
        return Err(Error::Manifest(format!(
            "medium {id:?}: a container variant's files name a size, and no track, image or range"
        )));
    }
    check_file(id, f)
}

fn check_file(id: &str, f: &FileCheck) -> Result<()> {
    let label = f.label();
    let targets = [f.path.is_some(), f.track.is_some(), f.image]
        .iter()
        .filter(|&&t| t)
        .count();
    if targets > 1 {
        return Err(Error::Manifest(format!(
            "medium {id:?}: {label} names more than one of a path, a track and the image"
        )));
    }
    if targets == 0 && f.size.is_none() {
        return Err(Error::Manifest(format!(
            "medium {id:?}: a file check with no path needs a size"
        )));
    }
    if f.range.is_some_and(|[_, len]| len == 0) {
        return Err(Error::Manifest(format!(
            "medium {id:?}: {label} is an empty range"
        )));
    }
    let hex = |h: &Option<String>, len: usize| {
        h.as_ref()
            .is_none_or(|h| h.len() == len && h.bytes().all(|b| b.is_ascii_hexdigit()))
    };
    if f.md5.is_none() && f.sha256.is_none() {
        return Err(Error::Manifest(format!(
            "medium {id:?}: {label} has no hash"
        )));
    }
    if !hex(&f.md5, 32) || !hex(&f.sha256, 64) {
        return Err(Error::Manifest(format!(
            "medium {id:?}: {label} has a malformed hash"
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::glob;

    #[test]
    fn globs() {
        assert!(glob("*.DAT", "levels.dat"));
        assert!(!glob("*.DAT", "DATA/LEVELS.DAT"), "* stays within a folder");
        assert!(glob("DATA/*", "data/levels.dat"));
        assert!(glob("**/LEVELS.DAT", "LEVELS.DAT"));
        assert!(glob("**/LEVELS.DAT", "A/B/LEVELS.DAT"));
        assert!(!glob("**/X", "A/BX"), "**/ starts at a folder boundary");
        assert!(glob("DATA/**", "DATA/A/B.DAT"));
        assert!(glob("LEV?L.DAT", "LEVEL.DAT"));
        assert!(!glob("?", "/"));
        assert!(glob("DATA\\*.DAT", "DATA/A.DAT"));
    }
}
