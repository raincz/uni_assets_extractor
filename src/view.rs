//! [`View`]: the files of a satisfied set as one tree, whatever media hold them.
//!
//! The set's mounts (docs/manifest.md) are opened in order; a path is looked up in each in
//! turn, and the first that has it answers, so earlier mounts shadow later ones. Within a
//! mount, the path loses the mount's `at`, is tried under each alias that covers it and then
//! as it is, below the mount's `from`. Lookups ignore case and slash style.

use crate::manifest::{Alias, Manifest, Mount};
use crate::{Error, Found, Medium, Progress, Quiet, Report, Result};
use std::collections::BTreeMap;
use std::io::Write;

/// A satisfied set's files, by their path in the view.
pub struct View {
    mounts: Vec<Opened>,
}

struct Opened {
    /// The known medium's id, for messages.
    id: String,
    medium: Medium,
    from: String,
    at: String,
    aliases: Vec<Alias>,
}

/// Where a view path is: which known medium, and the entry's path inside it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Located {
    pub medium: String,
    pub path: String,
}

impl Found {
    /// Open the medium this was found as (following its nesting from the outermost file).
    pub fn open(&self) -> Result<Medium> {
        let (first, rest) = self
            .at
            .split_first()
            .ok_or_else(|| Error::NotFound(self.title.clone()))?;
        let mut m = Medium::open(std::path::Path::new(first))?;
        for entry in rest {
            m = m.open_nested(entry)?;
        }
        Ok(m)
    }
}

impl View {
    /// The view of set `set` over what `report` found: the first satisfied alternative's
    /// media, mounted as the set says. Fails when the set is not satisfied.
    pub fn open(manifest: &Manifest, report: &Report, set: &str) -> Result<View> {
        let def = manifest
            .sets
            .iter()
            .find(|s| s.id == set)
            .ok_or_else(|| Error::Manifest(format!("no set {set:?}")))?;
        let status = report
            .set(set)
            .ok_or_else(|| Error::Manifest(format!("no set {set:?} in the report")))?;
        let chosen = status.chosen.ok_or_else(|| {
            Error::NotFound(format!(
                "a complete {}",
                if def.title.is_empty() {
                    &def.id
                } else {
                    &def.title
                }
            ))
        })?;
        let roles = &status.alternatives[chosen].roles;
        let default: Vec<Mount>;
        let mounts = if def.mounts.is_empty() {
            default = roles
                .iter()
                .map(|r| Mount {
                    role: Some(r.role.clone()),
                    ..Default::default()
                })
                .collect();
            &default
        } else {
            &def.mounts
        };
        // The found media filling the chosen roles: a `medium` mount prefers one nested in
        // these.
        let filling: Vec<&Found> = roles
            .iter()
            .filter_map(|r| r.filled)
            .map(|i| &report.found[i])
            .collect();
        let mut opened = Vec::new();
        for mount in mounts {
            let found = match (&mount.role, &mount.medium) {
                (Some(role), _) => roles
                    .iter()
                    .find(|r| &r.role == role)
                    .and_then(|r| r.filled)
                    .map(|i| &report.found[i]),
                (None, Some(id)) => {
                    let usable = report.found.iter().filter(|f| &f.id == id && f.usable());
                    let inside = |f: &&Found| filling.iter().any(|o| f.at.starts_with(&o.at));
                    usable
                        .clone()
                        .find(inside)
                        .or_else(|| usable.clone().next())
                }
                (None, None) => None,
            };
            // An optional role left empty, or a medium not found: nothing to mount.
            let Some(found) = found else { continue };
            opened.push(Opened {
                id: found.id.clone(),
                medium: found.open()?,
                from: trim(&mount.from),
                at: trim(&mount.at),
                aliases: mount
                    .aliases
                    .iter()
                    .map(|a| Alias {
                        at: trim(&a.at),
                        from: trim(&a.from),
                    })
                    .collect(),
            });
        }
        Ok(View { mounts: opened })
    }

    /// The mounted medium of known medium `id` (the first, if mounted twice): for what a
    /// path cannot name, such as a disc's audio tracks ([`Medium::read_track`]).
    pub fn medium(&self, id: &str) -> Option<&Medium> {
        self.mounts.iter().find(|m| m.id == id).map(|m| &m.medium)
    }

    /// Where `path` is: the first mount that has it.
    pub fn locate(&self, path: &str) -> Option<Located> {
        self.find(path).map(|(m, i)| Located {
            medium: m.id.clone(),
            path: m.medium.entries()[i].path.clone(),
        })
    }

    pub fn exists(&self, path: &str) -> bool {
        self.find(path).is_some()
    }

    /// The entry's size, if the view has `path`.
    pub fn size(&self, path: &str) -> Option<u64> {
        self.find(path).map(|(m, i)| m.medium.entries()[i].size)
    }

    /// One file, read into memory, with every check its medium carries.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        self.extract(path, &mut out, &mut Quiet)?;
        Ok(out)
    }

    /// One file, streamed into `w` with byte progress (see [`Medium::extract`]).
    pub fn extract(
        &self,
        path: &str,
        w: &mut dyn Write,
        progress: &mut dyn Progress,
    ) -> Result<u64> {
        let (m, i) = self
            .find(path)
            .ok_or_else(|| Error::NotFound(path.to_owned()))?;
        m.medium.extract(&m.medium.entries()[i].path, w, progress)
    }

    /// Every path the view has, sorted, each once (as the mount that answers for it shows
    /// it), with the size of the entry that answers.
    pub fn list(&self) -> Vec<(String, u64)> {
        let mut out: BTreeMap<String, (String, u64)> = BTreeMap::new();
        for m in &self.mounts {
            for e in m.medium.entries() {
                let Some(rel) = strip_dir(&e.path, &m.from) else {
                    continue;
                };
                let shown = m
                    .aliases
                    .iter()
                    .find_map(|a| strip_dir(rel, &a.from).map(|rest| join(&a.at, rest)))
                    .unwrap_or_else(|| rel.to_owned());
                let shown = join(&m.at, &shown);
                // Earlier mounts shadow later ones, case ignored.
                out.entry(shown.to_ascii_lowercase())
                    .or_insert((shown, e.size));
            }
        }
        out.into_values().collect()
    }

    /// The first mount holding `path`, and the entry's index in its medium.
    fn find(&self, path: &str) -> Option<(&Opened, usize)> {
        let path = path.replace('\\', "/");
        let path = path.trim_matches('/');
        self.mounts.iter().find_map(|m| {
            let rest = strip_dir(path, &m.at)?;
            let aliased = m
                .aliases
                .iter()
                .filter_map(|a| strip_dir(rest, &a.at).map(|tail| join(&a.from, tail)));
            aliased
                .chain(std::iter::once(rest.to_owned()))
                .find_map(|c| m.medium.index(&join(&m.from, &c)))
                .map(|i| (m, i))
        })
    }
}

fn trim(p: &str) -> String {
    p.replace('\\', "/").trim_matches('/').to_owned()
}

/// `path` below folder `dir` (case ignored), or None; an empty `dir` is the root.
fn strip_dir<'a>(path: &'a str, dir: &str) -> Option<&'a str> {
    if dir.is_empty() {
        return Some(path);
    }
    let n = dir.len();
    (path.len() > n
        && path.is_char_boundary(n)
        && path[..n].eq_ignore_ascii_case(dir)
        && path.as_bytes()[n] == b'/')
        .then(|| &path[n + 1..])
}

fn join(dir: &str, rest: &str) -> String {
    if dir.is_empty() {
        rest.to_owned()
    } else {
        format!("{dir}/{rest}")
    }
}
