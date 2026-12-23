//! [`scan`]: what a candidate the player points at holds, against the game's manifest.
//!
//! The candidate is opened as a medium and walked: every entry that may be a medium is
//! opened in turn (to a few levels), and each medium met is matched against the known
//! media, container first, then content, then resemblance (docs/manifest.md). The sets are
//! then filled from what was recognised.

use crate::disc::sheet_targets;
use crate::manifest::{FileCheck, KnownMedium, Manifest, Verdict};
use crate::medium::{HEAD, Meter, Sniff, sniff};
use crate::{Digests, Error, Kind, Medium, Quiet, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// How deep nested media are followed (a folder, an installer in it, a disc image in that).
const MAX_DEPTH: usize = 4;

/// What a candidate holds.
#[derive(Debug, Clone)]
pub struct Report {
    /// Known media recognised, outermost first.
    pub found: Vec<Found>,
    /// Media met that match nothing in the manifest.
    pub unrecognised: Vec<Unrecognised>,
    /// Every set of the manifest, filled from `found`.
    pub sets: Vec<SetStatus>,
}

/// A known medium, recognised.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Found {
    /// The known medium's id and title.
    pub id: String,
    pub title: String,
    /// Where: the candidate's path, then the entry path at each level of nesting.
    pub at: Vec<String>,
    pub kind: Kind,
    pub by: MatchedBy,
    pub verdict: Verdict,
    /// Worth telling the player (a variant's note), never blocking.
    pub notes: Vec<String>,
    /// What is wrong: for a resemblance, what differs from the known medium; for a
    /// recognised medium, damage a thorough check found (`Store::verify`).
    pub problems: Vec<String>,
    /// The files on disk that hold it: what an import copies as they are.
    pub files: Vec<PathBuf>,
}

impl Found {
    /// Recognised (not only resembled), not known to be unusable, not damaged: it can fill
    /// a role.
    pub fn usable(&self) -> bool {
        self.by != MatchedBy::Resembles && self.verdict.is_usable() && self.problems.is_empty()
    }

    /// `at` as one line: `path → entry → entry`.
    pub fn location(&self) -> String {
        self.at.join(" → ")
    }
}

/// How a known medium was recognised.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MatchedBy {
    /// Its whole container matched this variant (index into `variants`).
    Container { variant: usize },
    /// Everything expected inside it is there, the container is not a listed variant.
    Content,
    /// It looks like this medium, but is not a known copy (see `problems`).
    Resembles,
}

/// A medium that matched nothing known, or a file that could not be read as one.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Unrecognised {
    pub at: Vec<String>,
    /// None: it could not be opened as a medium at all (see `problems`).
    pub kind: Option<Kind>,
    /// Why it could not be read through, when it could not (a damaged installer).
    pub problems: Vec<String>,
}

/// One set, filled from what was found.
#[derive(Debug, Clone)]
pub struct SetStatus {
    pub id: String,
    /// The first satisfied alternative, in the manifest's order of preference.
    pub chosen: Option<usize>,
    pub alternatives: Vec<AlternativeStatus>,
}

impl SetStatus {
    pub fn satisfied(&self) -> bool {
        self.chosen.is_some()
    }
}

#[derive(Debug, Clone)]
pub struct AlternativeStatus {
    pub roles: Vec<RoleStatus>,
    pub satisfied: bool,
}

#[derive(Debug, Clone)]
pub struct RoleStatus {
    pub role: String,
    pub optional: bool,
    /// Index into [`Report::found`] of the medium filling it.
    pub filled: Option<usize>,
}

/// Open `path` and report which known media it holds and which sets they satisfy.
pub fn scan(path: &Path, manifest: &Manifest) -> Result<Report> {
    let mut meter = Meter {
        progress: &mut Quiet,
        done: 0,
        total: 0,
    };
    let (found, unrecognised) = candidate(path, manifest, false, &mut meter)?;
    Ok(Report::new(manifest, found, unrecognised))
}

impl Report {
    pub(crate) fn new(
        manifest: &Manifest,
        found: Vec<Found>,
        unrecognised: Vec<Unrecognised>,
    ) -> Report {
        let sets = fill_sets(manifest, &found);
        Report {
            found,
            unrecognised,
            sets,
        }
    }

    /// The status of set `id`, if the manifest has it.
    pub fn set(&self, id: &str) -> Option<&SetStatus> {
        self.sets.iter().find(|s| s.id == id)
    }
}

/// What one candidate holds. `thorough` hashes every expected file from its bytes (running
/// the medium's own checks), where a quick scan trusts the checksums a medium records.
pub(crate) fn candidate(
    path: &Path,
    manifest: &Manifest,
    thorough: bool,
    meter: &mut Meter,
) -> Result<(Vec<Found>, Vec<Unrecognised>)> {
    let root = Medium::open(path)?;
    let mut s = Scan {
        manifest,
        thorough,
        meter,
        found: Vec::new(),
        unrecognised: Vec::new(),
    };
    s.visit(&root, vec![path.display().to_string()], &[], 0)?;
    Ok((s.found, s.unrecognised))
}

struct Scan<'m, 'b, 'p> {
    manifest: &'m Manifest,
    thorough: bool,
    meter: &'b mut Meter<'p>,
    found: Vec<Found>,
    unrecognised: Vec<Unrecognised>,
}

/// One medium's hashes, computed once however many known media ask.
struct Hashes<'a, 'b, 'p> {
    m: &'a Medium,
    meter: &'b mut Meter<'p>,
    thorough: bool,
    entries: HashMap<usize, std::result::Result<Digests, String>>,
    container: Option<Vec<(u64, std::result::Result<Digests, String>)>>,
}

impl Hashes<'_, '_, '_> {
    fn entry(&mut self, i: usize) -> std::result::Result<&Digests, &String> {
        let (m, meter) = (self.m, &mut *self.meter);
        self.entries
            .entry(i)
            .or_insert_with(|| m.digest(i, meter).map_err(|e| e.to_string()))
            .as_ref()
    }

    /// Whether every file of a variant is one of the container's pieces (sizes compared
    /// before anything is hashed).
    fn variant(&mut self, files: &[FileCheck]) -> bool {
        let m = self.m;
        let pieces = m.container();
        if pieces.is_empty()
            || !files
                .iter()
                .all(|f| pieces.iter().any(|(_, size, _)| *size == f.size))
        {
            return false;
        }
        let meter = &mut *self.meter;
        let digests = self.container.get_or_insert_with(|| {
            pieces
                .iter()
                .map(|(_, size, p)| (*size, p.digest(meter).map_err(|e| e.to_string())))
                .collect()
        });
        files.iter().all(|f| {
            digests
                .iter()
                .any(|(size, d)| *size == f.size && d.as_ref().is_ok_and(|d| f.matches(d)))
        })
    }

    /// Check one expected file: None when it matches, else what is wrong.
    fn file(&mut self, f: &FileCheck) -> Option<String> {
        let entries = self.m.entries();
        let Some(path) = &f.path else {
            let candidates: Vec<usize> = (0..entries.len())
                .filter(|&i| entries[i].size == f.size)
                .collect();
            let hit = candidates
                .into_iter()
                .any(|i| self.entry_matches(i, f) == Ok(true));
            return (!hit).then(|| format!("no file of {} bytes with the expected hash", f.size));
        };
        let Some(i) = self.m.index(path) else {
            return Some(format!("no {path}"));
        };
        if entries[i].size != f.size {
            return Some(format!("{path} has the wrong size"));
        }
        match self.entry_matches(i, f) {
            Ok(true) => None,
            Ok(false) => Some(format!("{path} differs from the known copy")),
            Err(e) => Some(e),
        }
    }

    fn entry_matches(&mut self, i: usize, f: &FileCheck) -> std::result::Result<bool, String> {
        // The medium's own MD5 answers an MD5-only check without reading the file (a
        // thorough scan reads it anyway: the record is not the bytes).
        if let (false, Some(want), None, Some(have)) =
            (self.thorough, &f.md5, &f.sha256, &self.m.entries()[i].md5)
        {
            return Ok(want.eq_ignore_ascii_case(have));
        }
        self.entry(i).map(|d| f.matches(d)).map_err(Clone::clone)
    }
}

impl Scan<'_, '_, '_> {
    /// Match `m` and everything nested in it; returns the ids recognised in its subtree.
    fn visit(
        &mut self,
        m: &Medium,
        at: Vec<String>,
        outer: &[PathBuf],
        depth: usize,
    ) -> Result<Vec<String>> {
        let files = if m.files().is_empty() {
            outer.to_vec()
        } else {
            m.files().to_vec()
        };
        let found = |km: &KnownMedium, by, notes: Vec<String>, problems| Found {
            id: km.id.clone(),
            title: km.title.clone(),
            at: at.clone(),
            kind: m.kind(),
            by,
            verdict: km.verdict.clone(),
            notes,
            problems,
            files: files.clone(),
        };

        // The container: an exact release, without looking inside.
        let mut h = Hashes {
            m,
            meter: &mut *self.meter,
            thorough: self.thorough,
            entries: HashMap::new(),
            container: None,
        };
        let matched = self.manifest.media.iter().find_map(|km| {
            let v = km.variants.iter().position(|v| h.variant(&v.files))?;
            Some((km, v))
        });
        if self.meter.cancelled() {
            return Err(Error::Cancelled);
        }
        if let Some((km, v)) = matched {
            {
                let notes = km.variants[v].note.iter().cloned().collect();
                self.found.push(found(
                    km,
                    MatchedBy::Container { variant: v },
                    notes,
                    Vec::new(),
                ));
                return Ok(vec![km.id.clone()]);
            }
        }

        // What is nested inside, first: `holds` needs it.
        let mut inside = Vec::new();
        if depth < MAX_DEPTH {
            for (path, kind) in nested(m) {
                let mut at = at.clone();
                at.push(path.clone());
                match m.open_nested(&path) {
                    Ok(child) => inside.extend(self.visit(&child, at, &files, depth + 1)?),
                    // An EXE that is no installer: game data, not a medium.
                    Err(Error::Unsupported(_)) if kind == Sniff::Exe => {}
                    Err(Error::Cancelled) => return Err(Error::Cancelled),
                    Err(err) => self.unrecognised.push(Unrecognised {
                        at,
                        kind: None,
                        problems: vec![err.to_string()],
                    }),
                }
            }
        }

        // The content.
        let mut h = Hashes {
            m,
            meter: &mut *self.meter,
            thorough: self.thorough,
            entries: HashMap::new(),
            container: None,
        };
        let start = self.found.len();
        for km in &self.manifest.media {
            if km.files.is_empty() && km.holds.is_empty() {
                continue;
            }
            let holds_all = km.holds.iter().all(|id| inside.contains(id));
            if holds_all && km.files.iter().all(|f| h.file(f).is_none()) {
                self.found
                    .push(found(km, MatchedBy::Content, Vec::new(), Vec::new()));
            }
        }

        // Nothing recognised here: what does it resemble?
        if self.found.len() == start {
            for km in &self.manifest.media {
                let marked =
                    !km.markers.is_empty() && km.markers.iter().all(|p| m.entry(p).is_some());
                let problems: Vec<String> = km.files.iter().filter_map(|f| h.file(f)).collect();
                let some_files = problems.len() < km.files.len();
                if marked || some_files {
                    let mut problems = problems;
                    problems.extend(
                        km.holds
                            .iter()
                            .filter(|id| !inside.contains(id))
                            .map(|id| format!("does not hold {id}")),
                    );
                    self.found
                        .push(found(km, MatchedBy::Resembles, Vec::new(), problems));
                }
            }
        }

        if self.meter.cancelled() {
            return Err(Error::Cancelled);
        }
        let here: Vec<String> = self.found[start..]
            .iter()
            .filter(|f| f.by != MatchedBy::Resembles)
            .map(|f| f.id.clone())
            .collect();
        // A folder is only worth listing as unrecognised when it is the candidate itself and
        // holds nothing known; an installer always is.
        let nothing = self.found.len() == start;
        if nothing && (m.kind() != Kind::Folder || (depth == 0 && inside.is_empty())) {
            self.unrecognised.push(Unrecognised {
                at: at.clone(),
                kind: Some(m.kind()),
                problems: Vec::new(),
            });
        }
        inside.extend(here);
        Ok(inside)
    }
}

/// The entries of `m` worth opening as media, in the order to open them: disc images (each
/// brings the cue sheets beside it that name it), then sheets whose image is not beside them
/// (so the missing image is reported), then executables that may be installers.
fn nested(m: &Medium) -> Vec<(String, Sniff)> {
    let mut sniffed: Vec<(usize, Sniff)> = Vec::new();
    for (i, e) in m.entries().iter().enumerate() {
        if let Ok(head) = m.head(i, HEAD)
            && let Some(kind) = sniff(&head, e.size)
        {
            sniffed.push((i, kind));
        }
    }
    let path = |i: usize| m.entries()[i].path.clone();
    let mut out: Vec<(String, Sniff)> = Vec::new();
    for &(i, k) in &sniffed {
        if k == Sniff::Image {
            out.push((path(i), k));
        }
    }
    for &(i, k) in &sniffed {
        if k != Sniff::Sheet {
            continue;
        }
        let p = path(i);
        let dir = p.rsplit_once('/').map_or("", |(d, _)| d);
        let name = p.rsplit('/').next().unwrap_or(&p);
        let text = m
            .head(i, HEAD)
            .map(|h| String::from_utf8_lossy(&h).into_owned())
            .unwrap_or_default();
        let beside = sheet_targets(name, &text).iter().any(|t| {
            let full = if dir.is_empty() {
                t.clone()
            } else {
                format!("{dir}/{t}")
            };
            m.entry(&full).is_some()
        });
        if !beside {
            out.push((p, k));
        }
    }
    for &(i, k) in &sniffed {
        if k == Sniff::Exe {
            out.push((path(i), k));
        }
    }
    out
}

fn fill_sets(manifest: &Manifest, found: &[Found]) -> Vec<SetStatus> {
    let rank = |f: &Found| match f.by {
        MatchedBy::Container { .. } => 0,
        MatchedBy::Content => 1,
        MatchedBy::Resembles => 2,
    };
    manifest
        .sets
        .iter()
        .map(|set| {
            let alternatives: Vec<AlternativeStatus> = set
                .alternatives
                .iter()
                .map(|alt| {
                    let roles: Vec<RoleStatus> = alt
                        .roles
                        .iter()
                        .map(|r| RoleStatus {
                            role: r.role.clone(),
                            optional: r.optional,
                            filled: r.media.iter().find_map(|id| {
                                (0..found.len())
                                    .filter(|&i| found[i].id == *id && found[i].usable())
                                    .min_by_key(|&i| rank(&found[i]))
                            }),
                        })
                        .collect();
                    let satisfied = roles.iter().all(|r| r.optional || r.filled.is_some());
                    AlternativeStatus { roles, satisfied }
                })
                .collect();
            SetStatus {
                id: set.id.clone(),
                chosen: alternatives.iter().position(|a| a.satisfied),
                alternatives,
            }
        })
        .collect()
}
