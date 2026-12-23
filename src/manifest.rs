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

/// One file: its size and at least one hash. In `files`, `path` is where it is inside the
/// medium (case and slash style ignored); without a path, any entry of that size and hash
/// will do.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileCheck {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub md5: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

impl FileCheck {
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

impl KnownMedium {
    /// Describe a medium the game's maintainer has in hand: one variant (its container's
    /// files, when it has a container) and every entry as an expected file. Entries are
    /// checked by the MD5 the medium records when it records one (no reading needed to
    /// check them later), else by SHA-256. Trim what the game doesn't need before use.
    pub fn describe(id: &str, m: &crate::Medium) -> Result<KnownMedium> {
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
                    Ok(FileCheck {
                        path: Some(label),
                        size: *size,
                        md5: None,
                        sha256: Some(p.digest(&mut meter)?.sha256),
                    })
                })
                .collect::<Result<_>>()?;
            variants.push(Variant { files, note: None });
        }
        let files = m
            .entries()
            .iter()
            .enumerate()
            .map(|(i, e)| {
                let (md5, sha256) = match &e.md5 {
                    Some(md5) => (Some(md5.clone()), None),
                    None => (None, Some(m.digest(i, &mut meter)?.sha256)),
                };
                Ok(FileCheck {
                    path: Some(e.path.clone()),
                    size: e.size,
                    md5,
                    sha256,
                })
            })
            .collect::<Result<_>>()?;
        Ok(KnownMedium {
            id: id.to_owned(),
            title: m
                .name()
                .rsplit(['/', '\\'])
                .next()
                .unwrap_or_default()
                .to_owned(),
            verdict: Verdict::Good,
            variants,
            files,
            holds: Vec::new(),
            markers: Vec::new(),
        })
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
            let checks = m
                .files
                .iter()
                .chain(m.variants.iter().flat_map(|v| &v.files));
            for f in checks {
                check_file(&m.id, f)?;
            }
            if m.variants.iter().any(|v| v.files.is_empty()) {
                return bad(format!("medium {:?} has a variant with no files", m.id));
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

fn check_file(id: &str, f: &FileCheck) -> Result<()> {
    let label = f.path.as_deref().unwrap_or("(any path)");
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
