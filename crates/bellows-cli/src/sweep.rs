//! `bellows sweep`: delete what Cargo has superseded in a target directory.
//!
//! Cargo never deletes a compiled unit it no longer uses. Every toolchain
//! update, dependency bump, feature change or `RUSTFLAGS` change builds new
//! copies beside the old ones (`deps/libserde-<hash>.rlib`, its
//! `.fingerprint/serde-<hash>/` and `build/serde-<hash>/`), so a long-lived
//! target directory holds several copies of most crates.
//!
//! The rule. Every unit has a fingerprint directory, which names the unit's
//! kind and, in its JSON, the source target, profile, platform and features
//! it was built for, and the fingerprints of the units it depends on. Units
//! that agree on all of those (a *slot*: the same crate built the same way)
//! replace one another as sources, dependencies and toolchains change. A
//! unit is kept when
//!
//! 1. it is the newest unit in its slot, or it was built no more than the
//!    grace period (24 hours by default) before the newest one, or
//! 2. a kept unit depends on it.
//!
//! Everything else goes: its fingerprint, its `deps/` and `examples/` files,
//! its `build/` directory and its Bellows incremental session.
//!
//! Cargo writes nothing for a unit it finds fresh, and access times are not
//! kept on many filesystems (`noatime`, ReFS) and are refreshed by any reader
//! (this sweep included) on others, so the only record of use is when a unit
//! was built. Two Cargo commands that alternate between two builds of a
//! crate (`cargo test -p a` and `cargo test --workspace` unify features
//! differently) keep both while each is rebuilt within the grace period of
//! the other. Past it the older one goes, and the command that needed it
//! builds it again: from the Bellows cache when that still holds it.
//!
//! Incremental directories keep only their newest session, and a crate's
//! older incremental directories go once a newer one has existed for the
//! grace period. Removing incremental state never makes Cargo rebuild
//! anything.
//!
//! A target directory is swept only while Cargo's locks on every profile in
//! it can be taken, so a build running in it is never touched (it is
//! reported as busy). A fingerprint this version cannot read stops the sweep
//! of that target directory before anything is removed.
use anyhow::{Context, Result, bail};
use fs2::FileExt;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Lock files Cargo holds on a profile directory while it builds in it.
const CARGO_LOCKS: &[&str] = &[".cargo-lock", ".cargo-build-lock", ".cargo-artifact-lock"];

/// Leftovers of interrupted Bellows restores and links in `deps/`.
const LEFTOVER_PREFIXES: &[&str] = &[".tmp-", ".bellows-replaced-", ".bellows-link-"];
const LEFTOVER_AGE: Duration = Duration::from_secs(60 * 60);

#[derive(Clone, Copy, Debug)]
pub struct Options {
    pub grace: Duration,
    pub dry_run: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct Report {
    pub target: PathBuf,
    /// Why nothing was removed (a build holds the directory), if so.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    pub dry_run: bool,
    pub profiles: Vec<String>,
    pub units: usize,
    pub units_removed: usize,
    pub files_removed: usize,
    pub incremental_removed: usize,
    /// Sum of the removed files' sizes. Where their blocks were shared with
    /// another file (a block clone, a hard link), less space is freed.
    pub bytes_removed: u64,
    /// Every path removed (or, in a dry run, that would be).
    #[serde(skip)]
    pub removed: Vec<PathBuf>,
}

/// One compiled unit: `<profile>/.fingerprint/<package>-<hash>/`.
#[derive(Debug)]
struct Unit {
    profile: usize,
    dir_name: String,
    package: String,
    hash: String,
    /// One per kind file (`lib-serde`, `run-build-script-build-script-build`).
    kinds: Vec<Kind>,
    written: SystemTime,
}

#[derive(Debug)]
struct Kind {
    fingerprint: String,
    slot: Slot,
    deps: Vec<String>,
}

/// What a unit was built for. Units in one slot replace each other.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Slot {
    profile: usize,
    package: String,
    kind: String,
    target: u64,
    profile_hash: u64,
    path: u64,
    compile_kind: u64,
    features: String,
}

struct Profile {
    dir: PathBuf,
    name: String,
}

/// Cargo's lock files on every profile, held for the sweep.
struct Locks(Vec<fs::File>);

impl Drop for Locks {
    fn drop(&mut self) {
        for file in &self.0 {
            let _ = fs2::FileExt::unlock(file);
        }
    }
}

pub fn sweep(target: &Path, options: Options) -> Result<Report> {
    if !target.is_dir() {
        bail!("{} is not a directory", target.display())
    }
    let mut report = Report {
        target: std::path::absolute(target).unwrap_or_else(|_| target.to_path_buf()),
        dry_run: options.dry_run,
        ..Report::default()
    };
    let profiles = find_profiles(target)?;
    report.profiles = profiles
        .iter()
        .map(|profile| profile.name.clone())
        .collect();
    if profiles.is_empty() {
        return Ok(report);
    }
    let _locks = match lock_profiles(&profiles)? {
        Ok(locks) => locks,
        Err(reason) => {
            report.skipped = Some(reason);
            return Ok(report);
        }
    };
    let now = SystemTime::now();
    let mut units = Vec::new();
    for (index, profile) in profiles.iter().enumerate() {
        units.extend(read_units(index, &profile.dir)?);
    }
    report.units = units.len();
    let outputs = profiles
        .iter()
        .map(|profile| index_outputs(&profile.dir))
        .collect::<Result<Vec<_>>>()?;
    let keep = kept_units(&units, options.grace);
    let mut remover = Remover {
        dry_run: options.dry_run,
        report: &mut report,
    };
    // When each kept unit, and the latest unit of each crate, was built.
    let mut live = vec![BTreeMap::<&str, SystemTime>::new(); profiles.len()];
    let mut crates = vec![BTreeMap::<String, SystemTime>::new(); profiles.len()];
    for (unit, kept) in units.iter().zip(&keep) {
        let latest = crates[unit.profile]
            .entry(unit.package.replace('-', "_"))
            .or_insert(unit.written);
        *latest = (*latest).max(unit.written);
        if *kept {
            live[unit.profile].insert(unit.hash.as_str(), unit.written);
            continue;
        }
        let profile = &profiles[unit.profile].dir;
        remover.report.units_removed += 1;
        remover.remove(&profile.join(".fingerprint").join(&unit.dir_name))?;
        remover.remove(&profile.join("build").join(&unit.dir_name))?;
        if let Some(files) = outputs[unit.profile].get(&unit.hash) {
            for file in files {
                remover.remove(&file.path)?;
                remover.report.files_removed += 1;
            }
        }
    }
    for (index, profile) in profiles.iter().enumerate() {
        let known = units
            .iter()
            .filter(|unit| unit.profile == index)
            .map(|unit| unit.hash.as_str())
            .collect::<BTreeSet<_>>();
        let stale = |written: SystemTime| written + options.grace < now;
        // Outputs and build directories no fingerprint names: Cargo would
        // rebuild them before using them.
        for (hash, files) in &outputs[index] {
            if known.contains(hash.as_str()) {
                continue;
            }
            for file in files.iter().filter(|file| stale(file.written)) {
                remover.remove(&file.path)?;
                remover.report.files_removed += 1;
            }
        }
        for entry in read_dir_sorted(&profile.dir.join("build"))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some((_, hash)) = split_hash(&name)
                && !known.contains(hash)
                && stale(entry_written(&entry))
            {
                remover.remove(&entry.path())?;
            }
        }
        for entry in read_dir_sorted(&profile.dir.join("deps"))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if LEFTOVER_PREFIXES
                .iter()
                .any(|prefix| name.starts_with(prefix))
                && entry_written(&entry) + LEFTOVER_AGE < now
            {
                // A replaced executable that still runs cannot be removed yet.
                let _ = remover.remove(&entry.path());
            }
        }
        sweep_incremental(
            &profile.dir.join("incremental"),
            &live[index],
            &crates[index],
            &known,
            options.grace,
            now,
            &mut remover,
        )?;
    }
    Ok(report)
}

/// Directories holding Cargo's per-profile `.fingerprint`: `<target>/<profile>`
/// and, for builds with `--target`, `<target>/<triple>/<profile>`.
fn find_profiles(target: &Path) -> Result<Vec<Profile>> {
    let mut profiles = Vec::new();
    for entry in read_dir_sorted(target)? {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if dir.join(".fingerprint").is_dir() {
            profiles.push(Profile { dir, name });
            continue;
        }
        for nested in read_dir_sorted(&dir)? {
            if nested.file_type()?.is_dir() && nested.path().join(".fingerprint").is_dir() {
                profiles.push(Profile {
                    name: format!("{name}/{}", nested.file_name().to_string_lossy()),
                    dir: nested.path(),
                });
            }
        }
    }
    Ok(profiles)
}

/// Takes every Cargo lock in every profile, or says why it cannot.
fn lock_profiles(profiles: &[Profile]) -> Result<std::result::Result<Locks, String>> {
    let mut locks = Locks(Vec::new());
    for profile in profiles {
        let mut found = false;
        for name in CARGO_LOCKS {
            let path = profile.dir.join(name);
            let file = match fs::OpenOptions::new().read(true).write(true).open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(error).with_context(|| format!("open {}", path.display()));
                }
            };
            found = true;
            if file.try_lock_exclusive().is_err() {
                return Ok(Err(format!(
                    "a Cargo build holds {} (its {name})",
                    profile.name
                )));
            }
            locks.0.push(file);
        }
        if !found {
            return Ok(Err(format!(
                "{} has no Cargo lock file to hold while sweeping",
                profile.name
            )));
        }
    }
    Ok(Ok(locks))
}

fn read_units(profile: usize, dir: &Path) -> Result<Vec<Unit>> {
    let mut units = Vec::new();
    for entry in read_dir_sorted(&dir.join(".fingerprint"))? {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().into_owned();
        let Some((package, hash)) = split_hash(&dir_name) else {
            continue;
        };
        let (package, hash) = (package.to_owned(), hash.to_owned());
        let mut unit = Unit {
            profile,
            dir_name,
            package,
            hash,
            kinds: Vec::new(),
            written: SystemTime::UNIX_EPOCH,
        };
        let mut kind_names = Vec::new();
        for file in read_dir_sorted(&entry.path())? {
            let metadata = file.metadata()?;
            if let Ok(modified) = metadata.modified() {
                unit.written = unit.written.max(modified);
            }
            let name = file.file_name().to_string_lossy().into_owned();
            if metadata.is_file()
                && !name.contains('.')
                && !name.starts_with("dep-")
                && !name.starts_with("output-")
            {
                kind_names.push(name);
            }
        }
        for name in kind_names {
            let path = entry.path().join(&name);
            let kind = read_kind(profile, &unit.package, &name, &path)
                .with_context(|| format!("read Cargo fingerprint {}", path.display()))?;
            unit.kinds.push(kind);
        }
        units.push(unit);
    }
    Ok(units)
}

fn read_kind(profile: usize, package: &str, name: &str, path: &Path) -> Result<Kind> {
    let fingerprint = fs::read_to_string(path)?.trim().to_owned();
    if fingerprint.len() != 16 || !fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
        bail!("unexpected fingerprint {fingerprint:?}")
    }
    let json_path = path.with_file_name(format!("{name}.json"));
    let json: Value = serde_json::from_slice(
        &fs::read(&json_path).with_context(|| format!("read {}", json_path.display()))?,
    )?;
    let number = |field: &str| -> Result<u64> {
        json.get(field)
            .and_then(Value::as_u64)
            .with_context(|| format!("no numeric {field:?}"))
    };
    let mut deps = Vec::new();
    for dep in json
        .get("deps")
        .and_then(Value::as_array)
        .context("no \"deps\" list")?
    {
        // [package id hash, crate name, public, fingerprint]
        let value = dep
            .as_array()
            .and_then(|fields| fields.last())
            .and_then(Value::as_u64)
            .with_context(|| format!("unexpected dependency {dep}"))?;
        deps.push(fingerprint_hex(value));
    }
    Ok(Kind {
        fingerprint,
        slot: Slot {
            profile,
            package: package.to_owned(),
            kind: name.to_owned(),
            target: number("target")?,
            profile_hash: number("profile")?,
            path: number("path")?,
            compile_kind: number("compile_kind")?,
            features: json
                .get("features")
                .and_then(Value::as_str)
                .context("no \"features\"")?
                .to_owned(),
        },
        deps,
    })
}

/// Cargo writes a fingerprint as the hex of its little-endian bytes.
fn fingerprint_hex(value: u64) -> String {
    value
        .to_le_bytes()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Which units to keep (see the module documentation).
fn kept_units(units: &[Unit], grace: Duration) -> Vec<bool> {
    let mut newest = BTreeMap::<&Slot, SystemTime>::new();
    for unit in units {
        for kind in &unit.kinds {
            let entry = newest.entry(&kind.slot).or_insert(unit.written);
            *entry = (*entry).max(unit.written);
        }
    }
    let mut keep = units
        .iter()
        .map(|unit| {
            // A unit Cargo left without a fingerprint is kept: nothing says
            // what it is or what it needs.
            unit.kinds.is_empty()
                || unit
                    .kinds
                    .iter()
                    .any(|kind| unit.written + grace >= newest[&kind.slot])
        })
        .collect::<Vec<_>>();
    let mut by_fingerprint = BTreeMap::<&str, Vec<usize>>::new();
    for (index, unit) in units.iter().enumerate() {
        for kind in &unit.kinds {
            by_fingerprint
                .entry(kind.fingerprint.as_str())
                .or_default()
                .push(index);
        }
    }
    let mut pending = (0..units.len()).filter(|&i| keep[i]).collect::<Vec<_>>();
    while let Some(index) = pending.pop() {
        for kind in &units[index].kinds {
            for dep in &kind.deps {
                for &found in by_fingerprint.get(dep.as_str()).into_iter().flatten() {
                    if !keep[found] {
                        keep[found] = true;
                        pending.push(found);
                    }
                }
            }
        }
    }
    keep
}

#[derive(Debug)]
struct Output {
    path: PathBuf,
    written: SystemTime,
}

/// `deps/` and `examples/` entries by the unit hash in their names.
fn index_outputs(profile: &Path) -> Result<BTreeMap<String, Vec<Output>>> {
    let mut outputs = BTreeMap::<String, Vec<Output>>::new();
    for dir in ["deps", "examples"] {
        for entry in read_dir_sorted(&profile.join(dir))? {
            let name = entry.file_name().to_string_lossy().into_owned();
            if let Some(hash) = output_hash(&name) {
                outputs.entry(hash.to_owned()).or_default().push(Output {
                    path: entry.path(),
                    written: entry_written(&entry),
                });
            }
        }
    }
    Ok(outputs)
}

/// The unit hash in an output's name: `libserde-0123456789abcdef.rlib`,
/// `serde-0123456789abcdef.d`, `app-0123456789abcdef.exe`.
fn output_hash(name: &str) -> Option<&str> {
    let bytes = name.as_bytes();
    (0..bytes.len()).rev().find_map(|dash| {
        let hash = name.get(dash + 1..dash + 17)?;
        let end = bytes.get(dash + 17).copied();
        (bytes[dash] == b'-' && is_unit_hash(hash) && matches!(end, None | Some(b'.')))
            .then_some(hash)
    })
}

/// Cargo's unit hashes: 16 lowercase hex digits.
fn is_unit_hash(hash: &str) -> bool {
    hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `serde-0123456789abcdef` as `("serde", "0123456789abcdef")`.
fn split_hash(name: &str) -> Option<(&str, &str)> {
    let (package, hash) = name.rsplit_once('-')?;
    is_unit_hash(hash).then_some((package, hash))
}

fn entry_written(entry: &fs::DirEntry) -> SystemTime {
    entry
        .metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or(SystemTime::UNIX_EPOCH)
}

fn read_dir_sorted(dir: &Path) -> Result<Vec<fs::DirEntry>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error).with_context(|| format!("list {}", dir.display())),
    };
    let mut entries = entries.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(fs::DirEntry::file_name);
    Ok(entries)
}

/// Bellows gives each unit's incremental session its own directory,
/// `<crate>-bellows-<hash>`; rustc's own are `<crate>-<id>`. Each holds
/// sessions `s-<...>` with a `.lock` file beside each. A directory goes with
/// its unit, and when its unit (or, for rustc's, its crate) has been built
/// since without it for the grace period: the profile no longer compiles
/// incrementally, or Bellows restored the unit instead.
fn sweep_incremental(
    dir: &Path,
    live: &BTreeMap<&str, SystemTime>,
    crates: &BTreeMap<String, SystemTime>,
    known: &BTreeSet<&str>,
    grace: Duration,
    now: SystemTime,
    remover: &mut Remover<'_>,
) -> Result<()> {
    let mut native = BTreeMap::<String, Vec<(PathBuf, SystemTime)>>::new();
    for entry in read_dir_sorted(dir)? {
        if !entry.file_type()?.is_dir() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let newest = newest_session(&entry.path())?;
        if let Some((_, hash)) = name
            .rsplit_once("-bellows-")
            .filter(|(_, hash)| is_unit_hash(hash))
        {
            let unused = match live.get(hash) {
                Some(built) => newest + grace < *built,
                // The unit went (or never had a fingerprint: once stale).
                None => known.contains(hash) || newest + grace < now,
            };
            if unused {
                remover.remove(&entry.path())?;
                remover.report.incremental_removed += 1;
            } else {
                trim_sessions(&entry.path(), remover)?;
            }
        } else if let Some((crate_name, _)) = name.rsplit_once('-') {
            native
                .entry(crate_name.to_owned())
                .or_default()
                .push((entry.path(), newest));
        }
    }
    for (crate_name, dirs) in &native {
        let newest = dirs.iter().map(|(_, time)| *time).max();
        let built = crates.get(crate_name).copied();
        for (path, time) in dirs {
            let superseded = newest.is_some_and(|newest| *time + grace < newest);
            let unused = built.is_some_and(|built| *time + grace < built);
            if superseded || unused {
                remover.remove(path)?;
                remover.report.incremental_removed += 1;
            } else {
                trim_sessions(path, remover)?;
            }
        }
    }
    Ok(())
}

fn is_finalized_session(name: &str) -> bool {
    name.starts_with("s-") && !name.ends_with("-working") && !name.ends_with(".lock")
}

/// When the newest session in an incremental directory was last written.
fn newest_session(dir: &Path) -> Result<SystemTime> {
    let mut newest = SystemTime::UNIX_EPOCH;
    for entry in read_dir_sorted(dir)? {
        if let Ok(modified) = entry.metadata().and_then(|metadata| metadata.modified()) {
            newest = newest.max(modified);
        }
    }
    Ok(newest)
}

/// Keeps a directory's newest finished session and anything in progress.
fn trim_sessions(dir: &Path, remover: &mut Remover<'_>) -> Result<()> {
    let mut sessions = read_dir_sorted(dir)?
        .into_iter()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_dir())
                && is_finalized_session(&entry.file_name().to_string_lossy())
        })
        .map(|entry| {
            let time = entry
                .metadata()
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH);
            (time, entry.path())
        })
        .collect::<Vec<_>>();
    sessions.sort();
    sessions.pop();
    for (_, session) in sessions {
        remover.remove(&session)?;
        let mut lock = session.clone().into_os_string();
        lock.push(".lock");
        let lock = PathBuf::from(lock);
        if lock.exists() {
            remover.remove(&lock)?;
        }
        remover.report.incremental_removed += 1;
    }
    Ok(())
}

struct Remover<'a> {
    dry_run: bool,
    report: &'a mut Report,
}

impl Remover<'_> {
    fn remove(&mut self, path: &Path) -> Result<()> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error).with_context(|| format!("inspect {}", path.display())),
        };
        let bytes = if metadata.is_dir() {
            directory_bytes(path)
        } else {
            metadata.len()
        };
        if !self.dry_run {
            if metadata.is_dir() {
                fs::remove_dir_all(path)
            } else {
                fs::remove_file(path)
            }
            .with_context(|| format!("remove {}", path.display()))?;
        }
        self.report.bytes_removed += bytes;
        self.report.removed.push(path.to_path_buf());
        Ok(())
    }
}

fn directory_bytes(path: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(path) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| match entry.file_type() {
            Ok(kind) if kind.is_dir() => directory_bytes(&entry.path()),
            Ok(kind) if kind.is_file() => entry.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

#[cfg(test)]
#[path = "../tests/src/sweep_test.rs"]
mod tests;
