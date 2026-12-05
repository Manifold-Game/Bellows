use super::*;
use std::io::{Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::time::Duration;

/// Not a multiple of any cluster size, so the last cluster is partial.
fn sample() -> Vec<u8> {
    (0..(1usize << 20) + 4099)
        .map(|index| (index % 251) as u8)
        .collect()
}

fn overwrite_start(path: &Path, bytes: &[u8]) {
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(0)).unwrap();
    file.write_all(bytes).unwrap();
    file.sync_all().unwrap();
}

/// Both files stay as they were when the other is rewritten in place, as
/// Cargo and rustc rewrite their outputs.
fn assert_independent(source: &Path, copy: &Path, original: &[u8]) {
    overwrite_start(copy, b"rewritten by a later build");
    assert_eq!(fs::read(source).unwrap(), original);
    overwrite_start(copy, &original[..32]);
    assert_eq!(fs::read(copy).unwrap(), original);
    overwrite_start(source, b"changed source");
    assert_eq!(fs::read(copy).unwrap(), original);
}

/// A directory on a volume that clones (a ReFS Dev Drive, Btrfs or XFS),
/// named by `BELLOWS_TEST_CLONE_DIR`; the clone tests are skipped without one.
fn cloning_dir() -> Option<tempfile::TempDir> {
    let root = PathBuf::from(std::env::var_os("BELLOWS_TEST_CLONE_DIR")?);
    fs::create_dir_all(&root).unwrap();
    Some(tempfile::tempdir_in(root).unwrap())
}

#[test]
fn copies_hold_the_source_bytes_and_stay_independent() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source.rlib");
    let bytes = sample();
    fs::write(&source, &bytes).unwrap();
    let old = SystemTime::now() - Duration::from_secs(3600);
    File::options()
        .write(true)
        .open(&source)
        .unwrap()
        .set_modified(old)
        .unwrap();
    let copy = temp.path().join("copy.rlib");
    clone_or_copy(&source, &copy).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    // Fresh, like a newly written file, whatever the source's age.
    let modified = fs::metadata(&copy).unwrap().modified().unwrap();
    assert!(modified > old + Duration::from_secs(1800));
    assert_independent(&source, &copy, &bytes);
}

#[test]
fn an_empty_file_copies() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("empty");
    fs::write(&source, b"").unwrap();
    let copy = temp.path().join("copy");
    clone_or_copy(&source, &copy).unwrap();
    assert_eq!(fs::read(&copy).unwrap(), b"");
}

#[test]
fn an_existing_destination_is_never_replaced() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let existing = temp.path().join("existing");
    fs::write(&source, b"new").unwrap();
    fs::write(&existing, b"old").unwrap();
    let error = clone_or_copy(&source, &existing).unwrap_err();
    assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&existing).unwrap(), b"old");
}

#[test]
fn a_missing_source_leaves_no_destination() {
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("copy");
    assert!(clone_or_copy(&temp.path().join("missing"), &copy).is_err());
    assert!(!copy.exists());
}

#[test]
fn a_volume_that_cannot_clone_falls_back_to_a_copy() {
    // The system temporary directory: NTFS on Windows, tmpfs or ext4 on most
    // Linux machines. Where it does clone there is nothing to test here.
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let bytes = sample();
    fs::write(&source, &bytes).unwrap();
    let probe = temp.path().join("probe");
    if clone_file(&source, &probe).is_ok() {
        eprintln!("skipped: {} clones", temp.path().display());
        return;
    }
    assert!(!probe.exists(), "a failed clone leaves no file behind");
    let copy = temp.path().join("copy");
    assert_eq!(clone_or_copy(&source, &copy).unwrap(), CopyMethod::Copied);
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    assert_independent(&source, &copy, &bytes);
}

#[test]
fn a_cloning_volume_shares_blocks_copy_on_write() {
    let Some(temp) = cloning_dir() else {
        eprintln!("skipped: set BELLOWS_TEST_CLONE_DIR to a directory on a cloning volume");
        return;
    };
    let source = temp.path().join("source.rlib");
    let bytes = sample();
    fs::write(&source, &bytes).unwrap();
    let strict = temp.path().join("strict.rlib");
    clone_file(&source, &strict).unwrap();
    assert_eq!(fs::read(&strict).unwrap(), bytes);
    let copy = temp.path().join("copy.rlib");
    assert_eq!(clone_or_copy(&source, &copy).unwrap(), CopyMethod::Cloned);
    assert_eq!(fs::read(&copy).unwrap(), bytes);
    assert_independent(&source, &copy, &bytes);
    // Deleting the source leaves the clone whole.
    fs::remove_file(&source).unwrap();
    assert_eq!(fs::read(&strict).unwrap(), bytes);
}
