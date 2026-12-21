use super::*;
use crate::{
    ActionCandidate, ActionPair, Artifact, FileInput, PROTOCOL_VERSION, StreamArtifact,
    collect_paths, compiler_action_key, digest_bytes,
};
use std::path::PathBuf;
use std::time::SystemTime;

struct Fixture {
    root: PathBuf,
    store: Store,
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!(
            "bellows-held-{name}-{}-{}",
            std::process::id(),
            crate::now_ms()
        ));
        let store = Store::open(&root).unwrap();
        Self { root, store }
    }

    /// Publishes a candidate with one output of 100 bytes of `fill`.
    fn publish(&self, name: &str, fill: u8) -> ActionCandidate {
        let payload = vec![fill; 100];
        let digest = digest_bytes(&payload);
        self.store.put_blob(&digest, &payload).unwrap();
        let empty = digest_bytes(b"");
        self.store.put_blob(&empty, b"").unwrap();
        let static_key = digest_bytes(name.as_bytes());
        let files = vec![FileInput {
            path: "$WORKSPACE/src/lib.rs".into(),
            digest: digest_bytes(name.as_bytes()),
        }];
        let candidate = ActionCandidate {
            protocol: PROTOCOL_VERSION,
            action_key: compiler_action_key(&static_key, &files, &[], &[]),
            static_key,
            crate_name: name.into(),
            created_ms: 1,
            files,
            host_files: vec![],
            env: vec![],
            artifacts: vec![Artifact {
                file_name: format!("lib{name}.rlib"),
                digest,
                executable: false,
            }],
            stdout: StreamArtifact {
                digest: empty.clone(),
                len: 0,
            },
            stderr: StreamArtifact {
                digest: empty,
                len: 0,
            },
            proc_macros: vec![],
            pinned_checkouts: vec![],
        };
        self.store.put_candidate(candidate.clone(), 8).unwrap();
        candidate
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn pair(candidate: &ActionCandidate) -> ActionPair {
    ActionPair {
        static_key: candidate.static_key.clone(),
        action_key: candidate.action_key.clone(),
    }
}

fn pairs(candidates: &[&ActionCandidate]) -> BTreeSet<ActionPair> {
    candidates.iter().map(|candidate| pair(candidate)).collect()
}

/// A pair no store holds.
fn unknown_pair() -> ActionPair {
    ActionPair {
        static_key: digest_bytes(b"never published"),
        action_key: digest_bytes(b"never published either"),
    }
}

/// Every file under `root` with its length and its modification and access
/// times, from stat alone (reading a file here would move its access time).
type Snapshot = Vec<(PathBuf, u64, SystemTime, SystemTime)>;

fn snapshot(root: &Path) -> Snapshot {
    let mut files = Vec::new();
    collect_paths(root, &mut files).unwrap();
    files.sort();
    files
        .into_iter()
        .map(|path| {
            let metadata = fs::metadata(&path).unwrap();
            (
                path,
                metadata.len(),
                metadata.modified().unwrap(),
                metadata.accessed().unwrap(),
            )
        })
        .collect()
}

#[test]
fn holds_exactly_the_pairs_whose_outputs_are_in_the_store() {
    let fixture = Fixture::new("presence");
    let first = fixture.publish("first", 1);
    let second = fixture.publish("second", 2);
    let mut asked = pairs(&[&first, &second]);
    asked.insert(unknown_pair());
    // The right action key under the wrong static key is not held either.
    asked.insert(ActionPair {
        static_key: first.static_key.clone(),
        action_key: second.action_key.clone(),
    });
    let held = fixture.store.holds_actions(&asked).unwrap();
    assert_eq!(held, pairs(&[&first, &second]));
    assert!(
        fixture
            .store
            .holds_actions(&[unknown_pair()].into_iter().collect())
            .unwrap()
            .is_empty()
    );
    assert!(
        fixture
            .store
            .holds_actions(&BTreeSet::new())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn a_record_whose_blob_is_gone_holds_nothing() {
    let fixture = Fixture::new("missing-blob");
    let kept = fixture.publish("kept", 3);
    let lost = fixture.publish("lost", 4);
    fs::remove_file(fixture.store.blob_path(&lost.artifacts[0].digest).unwrap()).unwrap();
    let held = fixture
        .store
        .holds_actions(&pairs(&[&kept, &lost]))
        .unwrap();
    assert_eq!(held, pairs(&[&kept]));
}

#[test]
fn a_held_pair_is_found_among_many_unrelated_records() {
    let fixture = Fixture::new("many");
    let wanted = fixture.publish("wanted", 7);
    for index in 0..200 {
        fixture.publish(&format!("unrelated-{index}"), (index % 250) as u8);
    }
    assert_eq!(
        fixture.store.holds_actions(&pairs(&[&wanted])).unwrap(),
        pairs(&[&wanted])
    );
}

/// Pins "reads only the named record": every other record is made unreadable
/// (a directory in the place of its file), so any scan would fail.
#[test]
fn only_the_named_record_is_read() {
    let fixture = Fixture::new("one-record");
    let wanted = fixture.publish("wanted", 8);
    let other = fixture.publish("other", 9);
    let record = fixture.store.action_path(&other.static_key).unwrap();
    fs::remove_file(&record).unwrap();
    fs::create_dir(&record).unwrap();
    assert_eq!(
        fixture.store.holds_actions(&pairs(&[&wanted])).unwrap(),
        pairs(&[&wanted])
    );
    // Asking about the unreadable record itself is the error.
    assert!(fixture.store.holds_actions(&pairs(&[&other])).is_err());
}

#[test]
fn a_malformed_key_and_an_unreadable_actions_directory_are_errors() {
    let fixture = Fixture::new("errors");
    let bad = ActionPair {
        static_key: "not-a-key".into(),
        action_key: digest_bytes(b"x"),
    };
    assert!(
        fixture
            .store
            .holds_actions(&[bad].into_iter().collect())
            .is_err()
    );
    // A file where the actions directory belongs cannot be listed.
    fs::remove_dir_all(fixture.root.join("actions")).unwrap();
    fs::write(fixture.root.join("actions"), b"not a directory").unwrap();
    assert!(
        fixture
            .store
            .holds_actions(&[unknown_pair()].into_iter().collect())
            .is_err()
    );
}

#[test]
fn a_store_that_does_not_exist_holds_nothing_and_is_not_created() {
    let temp = std::env::temp_dir().join(format!("bellows-held-absent-{}", std::process::id()));
    let _ = fs::remove_dir_all(&temp);
    let held = Store::holds_actions_at(&temp, &[unknown_pair()].into_iter().collect()).unwrap();
    assert!(held.is_empty());
    assert!(!temp.exists());
}

#[test]
fn pairs_parse_and_print_as_static_colon_action() {
    let text = format!("{}:{}", digest_bytes(b"s"), digest_bytes(b"a"));
    let parsed = ActionPair::parse(&text).unwrap();
    assert_eq!(parsed.to_string(), text);
    // A bare key, a malformed half and an extra colon are all rejected.
    assert!(ActionPair::parse(&digest_bytes(b"s")).is_err());
    assert!(ActionPair::parse(&format!("nope:{}", digest_bytes(b"a"))).is_err());
    assert!(ActionPair::parse(&format!("{text}:{}", digest_bytes(b"a"))).is_err());
}

/// The no-LRU, no-atime proof: asking leaves the access journal (what
/// `record_use` writes and a collection orders by), every record, every blob
/// and every file's modification and access time exactly as they were.
#[test]
fn asking_changes_no_use_record_and_no_file_time() {
    let fixture = Fixture::new("untouched");
    let first = fixture.publish("first", 5);
    let second = fixture.publish("second", 6);
    let journal = fixture.root.join("access").join("journal.log");
    assert!(journal.is_file(), "publishing records a use");
    // Make the stored times old, so a refreshed time could not hide as equal.
    let old = SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 60 * 60);
    let mut files = Vec::new();
    collect_paths(&fixture.root, &mut files).unwrap();
    for path in &files {
        let times = fs::FileTimes::new().set_accessed(old).set_modified(old);
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(times)
            .unwrap();
    }
    let before = snapshot(&fixture.root);
    let held = fixture
        .store
        .holds_actions(&{
            let mut asked = pairs(&[&first, &second]);
            asked.insert(unknown_pair());
            asked
        })
        .unwrap();
    assert_eq!(held.len(), 2);
    let after = snapshot(&fixture.root);
    assert_eq!(before.len(), after.len(), "a file appeared or went");
    for (before, after) in before.iter().zip(&after) {
        let name = before.0.display();
        assert_eq!(before.0, after.0);
        assert_eq!(before.1, after.1, "length of {name}");
        assert_eq!(before.2, after.2, "mtime of {name}");
        // Blobs are only statted, so their access time holds on every
        // platform. Records are read: Linux keeps their access time from
        // moving (O_NOATIME) even though the times were just set equal,
        // which a relatime mount would otherwise refresh on a read.
        let is_blob = before.0.starts_with(fixture.root.join("blobs"));
        if is_blob || cfg!(any(target_os = "linux", target_os = "android")) {
            assert_eq!(before.3, after.3, "atime of {name}");
        }
    }
    let journal_lines = fs::read_to_string(&journal).unwrap().lines().count();
    assert_eq!(journal_lines, 2, "no use was recorded");
}
