//! Read-only presence queries: does a store hold a compile's outputs now?
//!
//! A restore reads a static key's candidate index, picks the candidate and
//! copies its blobs out. This module answers the same question for action
//! keys without any of the side effects of a restore or a publication: it
//! never calls `record_use` (so the access journal and a collection's
//! last-use order are untouched), never creates a directory or a record,
//! never quarantines a record, never refreshes a blob's time, and never opens
//! a blob (it stats them). Index records are read with `O_NOATIME` where the
//! platform has it, so a read leaves their access time alone too.
use crate::{CandidateIndex, Store, validate_candidate_manifest, validate_content_key};
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::io::Read;
use std::path::Path;

impl Store {
    /// The action keys among `keys` whose candidate this store holds now: a
    /// valid record exists for the key and every blob it names (outputs and
    /// both compiler streams) is a file in the store. Blobs are checked by
    /// stat, not re-hashed; a restore still verifies their content.
    ///
    /// Read-only (see the module documentation). A record that does not
    /// parse or validate does not count as holding its keys, and is left
    /// where it is. An unreadable directory or record is an error.
    pub fn holds_actions(&self, keys: &BTreeSet<String>) -> Result<BTreeSet<String>> {
        for key in keys {
            validate_content_key(key)?;
        }
        let mut held = BTreeSet::new();
        if keys.is_empty() {
            return Ok(held);
        }
        let actions = self.root.join("actions");
        let Some(shards) = read_dir_if_present(&actions)? else {
            return Ok(held);
        };
        for shard in shards {
            let shard = shard.with_context(|| format!("read {}", actions.display()))?;
            if !shard.file_type()?.is_dir() {
                continue;
            }
            let Some(records) = read_dir_if_present(&shard.path())? else {
                continue;
            };
            for record in records {
                let record = record.with_context(|| format!("read {}", shard.path().display()))?;
                let name = record.file_name().to_string_lossy().into_owned();
                let Some(static_key) = name.strip_suffix(".json") else {
                    continue;
                };
                if name.starts_with(".tmp-") {
                    continue;
                }
                let Some(bytes) = read_record(&record.path())? else {
                    continue;
                };
                if !keys
                    .iter()
                    .filter(|key| !held.contains(*key))
                    .any(|key| contains(&bytes, key.as_bytes()))
                {
                    continue;
                }
                let Ok(index) = serde_json::from_slice::<CandidateIndex>(&bytes) else {
                    continue;
                };
                for candidate in &index.candidates {
                    if !keys.contains(&candidate.action_key)
                        || held.contains(&candidate.action_key)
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
                        held.insert(candidate.action_key.clone());
                    }
                }
                if held.len() == keys.len() {
                    return Ok(held);
                }
            }
        }
        Ok(held)
    }

    /// [`Store::holds_actions`] for a store directory that may not exist yet
    /// (nothing is created: a missing directory holds nothing).
    pub fn holds_actions_at(root: &Path, keys: &BTreeSet<String>) -> Result<BTreeSet<String>> {
        Store {
            root: root.to_path_buf(),
        }
        .holds_actions(keys)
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

fn read_dir_if_present(path: &Path) -> Result<Option<fs::ReadDir>> {
    match fs::read_dir(path) {
        Ok(entries) => Ok(Some(entries)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error).with_context(|| format!("read {}", path.display())),
    }
}

/// A record's bytes, without moving its access time; `None` when it is gone
/// (a collection removed it between the listing and the read).
fn read_record(path: &Path) -> Result<Option<Vec<u8>>> {
    let mut file = match open_for_read(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error).with_context(|| format!("open {}", path.display())),
    };
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)
        .with_context(|| format!("read {}", path.display()))?;
    Ok(Some(bytes))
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

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    haystack
        .windows(needle.len())
        .any(|window| window == needle)
}

#[cfg(test)]
#[path = "../tests/src/held_test.rs"]
mod tests;
