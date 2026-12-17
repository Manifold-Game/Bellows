//! Read-only presence queries: does a store hold a compile's outputs now?
//!
//! A restore reads a static key's candidate index, picks the candidate and
//! copies its blobs out. This module answers the same question for
//! `<static_key>:<action_key>` pairs without any of the side effects of a
//! restore or a publication, and without scanning the store: each pair reads
//! only the one record `actions/<shard>/<static_key>.json` (the path
//! [`Store::action_path`] gives, which is where writes put it). It never calls
//! `record_use` (so the access journal and a collection's last-use order are
//! untouched), never creates a directory or a record, never quarantines a
//! record, never refreshes a blob's time, and never opens a blob (it stats
//! them). Records are read with `O_NOATIME` where the platform has it, so a
//! read leaves their access time alone too.
use crate::{ActionPair, CandidateIndex, Store, validate_candidate_manifest};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::Read;
use std::path::Path;

impl Store {
    /// The pairs among `pairs` this store holds now: the static key's record
    /// exists and is valid, it lists the action key, and every blob that
    /// candidate names (outputs and both compiler streams) is a file in the
    /// store. Blobs are checked by stat, not re-hashed; a restore still
    /// verifies their content.
    ///
    /// Read-only (see the module documentation). A record that does not
    /// parse or validate holds nothing and is left where it is. A malformed
    /// key, or a record that exists but cannot be read, is an error.
    pub fn holds_actions(&self, pairs: &BTreeSet<ActionPair>) -> Result<BTreeSet<ActionPair>> {
        let mut by_static: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for pair in pairs {
            crate::validate_content_key(&pair.action_key)?;
            // Also validates the static key.
            self.action_path(&pair.static_key)?;
            by_static
                .entry(pair.static_key.as_str())
                .or_default()
                .push(pair.action_key.as_str());
        }
        let mut held = BTreeSet::new();
        for (static_key, action_keys) in by_static {
            let path = self.action_path(static_key)?;
            let Some(bytes) = read_record(&self.root, &path)? else {
                continue;
            };
            let Ok(index) = serde_json::from_slice::<CandidateIndex>(&bytes) else {
                continue;
            };
            for candidate in &index.candidates {
                if !action_keys.contains(&candidate.action_key.as_str())
                    || candidate.static_key != static_key
                    || validate_candidate_manifest(candidate).is_err()
                {
                    continue;
                }
                let digests = candidate
                    .artifacts
                    .iter()
                    .map(|artifact| artifact.digest.as_str())
                    .chain([candidate.stdout.digest.as_str()])
                    .chain([candidate.stderr.digest.as_str()]);
                if self.blobs_present(digests)? {
                    held.insert(ActionPair {
                        static_key: static_key.to_owned(),
                        action_key: candidate.action_key.clone(),
                    });
                }
            }
        }
        Ok(held)
    }

    /// [`Store::holds_actions`] for a store directory that may not exist yet
    /// (nothing is created: a missing directory holds nothing).
    pub fn holds_actions_at(
        root: &Path,
        pairs: &BTreeSet<ActionPair>,
    ) -> Result<BTreeSet<ActionPair>> {
        Store {
            root: root.to_path_buf(),
        }
        .holds_actions(pairs)
    }

    fn blobs_present<'a>(&self, digests: impl Iterator<Item = &'a str>) -> Result<bool> {
        for digest in digests {
            let Ok(path) = self.blob_path(digest) else {
                return Ok(false);
            };
            match fs::metadata(&path) {
                Ok(metadata) if metadata.is_file() => {}
                Ok(_) => return Ok(false),
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(error) => {
                    return Err(error).with_context(|| format!("stat blob {}", path.display()));
                }
            }
        }
        Ok(true)
    }
}

/// A record's bytes, without moving its access time; `None` when it is not
/// there (never stored, or collected).
///
/// Not there means no record at its place in a readable store. A file where
/// one of the record's folders under `root` belongs makes the store
/// unreadable, an error: Linux reports that as ENOTDIR, but Windows reports it
/// as not found, so a not-found answer is checked against the folders.
fn read_record(root: &Path, path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = match open_for_read(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            folders_readable(root, path)?;
            return Ok(None);
        }
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(Some(bytes))
}

/// An error when a folder between `root` and `path` exists but is not a
/// directory, or cannot be inspected. The nearest existing folder decides;
/// folders missing below it are a store that never held the record.
fn folders_readable(root: &Path, path: &Path) -> Result<()> {
    for folder in path.ancestors().skip(1) {
        match fs::metadata(folder) {
            Ok(metadata) if metadata.is_dir() => return Ok(()),
            Ok(_) => anyhow::bail!("{} is not a directory", folder.display()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("inspect {}", folder.display()));
            }
        }
        if folder == root {
            break;
        }
    }
    Ok(())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn open_for_read(path: &Path) -> std::io::Result<fs::File> {
    use std::os::unix::fs::OpenOptionsExt;
    match fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOATIME)
        .open(path)
    {
        // O_NOATIME is refused for a file the caller does not own.
        Err(error) if error.raw_os_error() == Some(libc::EPERM) => fs::File::open(path),
        other => other,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn open_for_read(path: &Path) -> std::io::Result<fs::File> {
    fs::File::open(path)
}

#[cfg(test)]
#[path = "../tests/src/held_test.rs"]
mod tests;
