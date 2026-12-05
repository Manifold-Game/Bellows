use super::*;
use std::fs::{File, FileTimes};

const HOUR: Duration = Duration::from_secs(60 * 60);
const DAY: Duration = Duration::from_secs(24 * 60 * 60);

fn age(file: &Path, time: SystemTime) {
    File::options()
        .write(true)
        .open(file)
        .unwrap()
        .set_times(FileTimes::new().set_accessed(time).set_modified(time))
        .unwrap();
}

fn age_dir(dir: &Path, time: SystemTime) {
    #[cfg(windows)]
    let handle = {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_WRITE_ATTRIBUTES: u32 = 0x100;
        const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000; // opens directories
        File::options()
            .access_mode(FILE_WRITE_ATTRIBUTES)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
            .open(dir)
            .unwrap()
    };
    #[cfg(not(windows))]
    let handle = File::open(dir).unwrap();
    handle
        .set_times(FileTimes::new().set_accessed(time).set_modified(time))
        .unwrap();
}

/// A fake Cargo target directory with one profile, `debug`.
struct Target {
    root: tempfile::TempDir,
}

struct Fake<'a> {
    package: &'a str,
    hash: &'a str,
    kind: &'a str,
    fingerprint: u64,
    /// Sources that agree on these share a slot.
    path: u64,
    features: &'a str,
    deps: &'a [u64],
    built: SystemTime,
}

impl Target {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let profile = root.path().join("debug");
        fs::create_dir_all(profile.join(".fingerprint")).unwrap();
        fs::create_dir_all(profile.join("deps")).unwrap();
        fs::write(profile.join(".cargo-lock"), b"").unwrap();
        Self { root }
    }

    fn profile(&self) -> PathBuf {
        self.root.path().join("debug")
    }

    fn unit(&self, fake: Fake<'_>) {
        let dir = self
            .profile()
            .join(".fingerprint")
            .join(format!("{}-{}", fake.package, fake.hash));
        fs::create_dir_all(&dir).unwrap();
        let deps = fake
            .deps
            .iter()
            .enumerate()
            .map(|(index, fingerprint)| format!("[{index},\"dep\",false,{fingerprint}]"))
            .collect::<Vec<_>>()
            .join(",");
        let json = format!(
            "{{\"rustc\":1,\"features\":{:?},\"declared_features\":\"\",\"target\":7,\
             \"profile\":9,\"path\":{},\"deps\":[{deps}],\"local\":[],\"rustflags\":[],\
             \"config\":0,\"compile_kind\":0}}",
            fake.features, fake.path
        );
        let kind = dir.join(fake.kind);
        fs::write(&kind, fingerprint_hex(fake.fingerprint)).unwrap();
        let json_path = dir.join(format!("{}.json", fake.kind));
        fs::write(&json_path, json).unwrap();
        let dep_info = dir.join(format!("dep-{}", fake.kind));
        fs::write(&dep_info, b"").unwrap();
        let rlib = self.output(fake.package, fake.hash);
        fs::write(&rlib, vec![0u8; 1000]).unwrap();
        for file in [&kind, &json_path, &dep_info, &rlib] {
            age(file, fake.built);
        }
        let build = self
            .profile()
            .join("build")
            .join(format!("{}-{}", fake.package, fake.hash));
        fs::create_dir_all(build.join("out")).unwrap();
        fs::write(build.join("out").join("generated.rs"), b"// generated").unwrap();
    }

    fn output(&self, package: &str, hash: &str) -> PathBuf {
        self.profile()
            .join("deps")
            .join(format!("lib{package}-{hash}.rlib"))
    }

    fn has(&self, package: &str, hash: &str) -> bool {
        let fingerprint = self
            .profile()
            .join(".fingerprint")
            .join(format!("{package}-{hash}"));
        let build = self
            .profile()
            .join("build")
            .join(format!("{package}-{hash}"));
        let present = [
            fingerprint.exists(),
            self.output(package, hash).exists(),
            build.exists(),
        ];
        assert!(
            present.iter().all(|p| *p) || present.iter().all(|p| !*p),
            "{package}-{hash} was removed only in part: {present:?}"
        );
        present[0]
    }

    fn sweep(&self, grace: Duration) -> Report {
        sweep(
            self.root.path(),
            Options {
                grace,
                dry_run: false,
            },
        )
        .unwrap()
    }
}

fn unit<'a>(package: &'a str, hash: &'a str, fingerprint: u64, built: SystemTime) -> Fake<'a> {
    Fake {
        package,
        hash,
        kind: "lib-x",
        fingerprint,
        path: 1,
        features: "[]",
        deps: &[],
        built,
    }
}

/// A toolchain update rebuilt `app` and `left`; `shared` was untouched;
/// `win` exists in two versions the new `app` both needs.
fn updated_toolchain(target: &Target, now: SystemTime) {
    target.unit(unit("shared", "00000000000000a1", 0xa1, now - 20 * DAY));
    target.unit(unit("win", "00000000000000b1", 0xb1, now - 30 * DAY));
    target.unit(unit("win", "00000000000000b2", 0xb2, now - DAY));
    target.unit(unit("left", "00000000000000c1", 0xc1, now - 10 * DAY));
    target.unit(unit("left", "00000000000000c2", 0xc2, now - DAY));
    target.unit(Fake {
        kind: "test-bin-app",
        deps: &[0xa1, 0xc1],
        ..unit("app", "00000000000000d1", 0xd1, now - 10 * DAY)
    });
    target.unit(Fake {
        kind: "test-bin-app",
        deps: &[0xa1, 0xc2, 0xb1, 0xb2],
        ..unit("app", "00000000000000d2", 0xd2, now - DAY)
    });
}

#[test]
fn superseded_units_go_and_what_the_newest_build_needs_stays() {
    let target = Target::new();
    let now = SystemTime::now();
    updated_toolchain(&target, now);
    let report = target.sweep(DAY);
    assert_eq!(report.units, 7);
    assert_eq!(report.units_removed, 2);
    assert!(!target.has("app", "00000000000000d1"));
    assert!(!target.has("left", "00000000000000c1"));
    for (package, hash) in [
        ("app", "00000000000000d2"),
        ("left", "00000000000000c2"),
        ("shared", "00000000000000a1"),
        ("win", "00000000000000b1"),
        ("win", "00000000000000b2"),
    ] {
        assert!(target.has(package, hash), "{package}-{hash} was removed");
    }
    assert!(report.bytes_removed >= 2000);
    // A second sweep finds nothing more.
    assert_eq!(target.sweep(DAY).units_removed, 0);
}

#[test]
fn a_dry_run_removes_nothing() {
    let target = Target::new();
    let now = SystemTime::now();
    updated_toolchain(&target, now);
    let report = sweep(
        target.root.path(),
        Options {
            grace: DAY,
            dry_run: true,
        },
    )
    .unwrap();
    assert_eq!(report.units_removed, 2);
    assert!(!report.removed.is_empty());
    assert!(report.removed.iter().all(|path| path.exists()));
}

#[test]
fn a_unit_used_within_the_grace_of_its_replacement_stays() {
    let target = Target::new();
    let now = SystemTime::now();
    // Two Cargo commands alternate between two builds of `app`.
    target.unit(Fake {
        kind: "test-bin-app",
        ..unit("app", "00000000000000d1", 0xd1, now - 3 * HOUR)
    });
    target.unit(Fake {
        kind: "test-bin-app",
        ..unit("app", "00000000000000d2", 0xd2, now - HOUR)
    });
    assert_eq!(target.sweep(DAY).units_removed, 0);
    assert!(target.has("app", "00000000000000d1"));
    assert_eq!(target.sweep(Duration::ZERO).units_removed, 1);
    assert!(!target.has("app", "00000000000000d1"));
    assert!(target.has("app", "00000000000000d2"));
}

#[test]
fn different_features_or_sources_are_different_slots() {
    let target = Target::new();
    let now = SystemTime::now();
    target.unit(Fake {
        features: "[\"std\"]",
        ..unit("serde", "00000000000000e1", 0xe1, now - 30 * DAY)
    });
    target.unit(unit("serde", "00000000000000e2", 0xe2, now - DAY));
    target.unit(Fake {
        path: 2,
        ..unit("serde", "00000000000000e3", 0xe3, now - 30 * DAY)
    });
    assert_eq!(target.sweep(Duration::ZERO).units_removed, 0);
}

#[test]
fn a_target_a_build_holds_is_left_alone() {
    let target = Target::new();
    let now = SystemTime::now();
    updated_toolchain(&target, now);
    let held = File::options()
        .read(true)
        .write(true)
        .open(target.profile().join(".cargo-lock"))
        .unwrap();
    held.lock_exclusive().unwrap();
    let report = target.sweep(DAY);
    assert!(report.skipped.as_deref().unwrap().contains("holds debug"));
    assert_eq!(report.units_removed, 0);
    assert!(target.has("app", "00000000000000d1"));
    fs2::FileExt::unlock(&held).unwrap();
    assert_eq!(target.sweep(DAY).units_removed, 2);
}

#[test]
fn an_unreadable_fingerprint_stops_the_sweep_before_anything_goes() {
    let target = Target::new();
    let now = SystemTime::now();
    updated_toolchain(&target, now);
    fs::write(
        target
            .profile()
            .join(".fingerprint/shared-00000000000000a1/lib-x.json"),
        b"{\"deps\":\"unexpected\"}",
    )
    .unwrap();
    let error = sweep(
        target.root.path(),
        Options {
            grace: DAY,
            dry_run: false,
        },
    )
    .unwrap_err();
    assert!(format!("{error:#}").contains("shared-00000000000000a1"));
    assert!(target.has("app", "00000000000000d1"));
}

#[test]
fn outputs_no_fingerprint_names_go_once_stale() {
    let target = Target::new();
    let now = SystemTime::now();
    let orphan = target.output("gone", "00000000000000f1");
    fs::write(&orphan, b"orphan").unwrap();
    let fresh = target.output("gone", "00000000000000f2");
    fs::write(&fresh, b"being written").unwrap();
    age(&orphan, now - 2 * DAY);
    let leftover = target.profile().join("deps").join(".tmp-1-2-3");
    fs::write(&leftover, b"interrupted restore").unwrap();
    age(&leftover, now - 2 * HOUR);
    target.sweep(DAY);
    assert!(!orphan.exists());
    assert!(fresh.exists());
    assert!(!leftover.exists());
}

#[test]
fn incremental_directories_keep_their_newest_session() {
    let target = Target::new();
    let now = SystemTime::now();
    updated_toolchain(&target, now);
    let incremental = target.profile().join("incremental");
    let session = |dir: &str, name: &str, time: SystemTime| {
        let path = incremental.join(dir).join(name);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("query-cache.bin"), vec![0u8; 100]).unwrap();
        let lock = incremental.join(dir).join(format!("{name}.lock"));
        fs::write(&lock, b"").unwrap();
        age(&lock, time);
        age_dir(&path, time);
        path
    };
    let live = "app-bellows-00000000000000d2";
    let old_session = session(live, "s-old-abc", now - 2 * DAY);
    let working = session(live, "s-mid-working", now - DAY);
    let new_session = session(live, "s-new-def", now - HOUR);
    let dead = session("app-bellows-00000000000000d1", "s-x-abc", now - 10 * DAY);
    let native_old = session("bar-1abc", "s-y-abc", now - 10 * DAY);
    let native_new = session("bar-2def", "s-z-def", now - HOUR);
    // `left` was last built a day ago, nine days after its session: it no
    // longer compiles incrementally (or was restored), so the session goes.
    let unused = session("left-bellows-00000000000000c2", "s-u-abc", now - 10 * DAY);
    // rustc's own directory for a crate built since without it.
    let native_unused = session("shared-3ghi", "s-v-abc", now - 30 * DAY);
    let native_used = session("win-4jkl", "s-w-abc", now - HOUR);
    target.sweep(DAY);
    assert!(!unused.parent().unwrap().exists());
    assert!(!native_unused.parent().unwrap().exists());
    assert!(native_used.exists());
    assert!(!old_session.exists());
    assert!(!incremental.join(live).join("s-old-abc.lock").exists());
    assert!(working.exists(), "a session in progress stays");
    assert!(new_session.exists());
    assert!(!dead.parent().unwrap().exists());
    assert!(!native_old.parent().unwrap().exists());
    assert!(native_new.exists());
}

#[test]
fn unit_hashes_are_read_from_output_names() {
    assert_eq!(
        output_hash("libserde-0123456789abcdef.rlib"),
        Some("0123456789abcdef")
    );
    assert_eq!(
        output_hash("app-0123456789abcdef.exe"),
        Some("0123456789abcdef")
    );
    assert_eq!(
        output_hash("app-0123456789abcdef.dll.lib"),
        Some("0123456789abcdef")
    );
    assert_eq!(
        output_hash("app-0123456789abcdef"),
        Some("0123456789abcdef")
    );
    assert_eq!(output_hash("app.exe"), None);
    assert_eq!(output_hash("app-0123456789ABCDEF.exe"), None);
    assert_eq!(output_hash("app-0123456789abcdefg.exe"), None);
    assert_eq!(fingerprint_hex(1043072330567258388), "1411801ac2bc790e");
}
