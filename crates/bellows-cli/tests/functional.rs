use bellows_core::PROTOCOL_VERSION;
use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BELLOWS: &str = env!("CARGO_BIN_EXE_bellows");

struct Fixture {
    temp: tempfile::TempDir,
    workspace: PathBuf,
    cache: PathBuf,
}
impl Fixture {
    fn new(lib: &str, main: &str) -> Self {
        let temp = tempfile::tempdir_in(fixture_temp_root()).unwrap();
        let workspace = temp.path().join("workspace with spaces");
        fs::create_dir_all(workspace.join("src")).unwrap();
        fs::write(
            workspace.join("Cargo.toml"),
            "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n",
        )
        .unwrap();
        fs::write(workspace.join("src/lib.rs"), lib).unwrap();
        fs::write(workspace.join("src/main.rs"), main).unwrap();
        let cache = temp.path().join("cache");
        Self {
            temp,
            workspace,
            cache,
        }
    }
    fn command(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
        let mut cmd = Command::new(program);
        cmd.current_dir(&self.workspace);
        for (name, _) in std::env::vars_os() {
            if !inherited(&name.to_string_lossy()) {
                cmd.env_remove(name);
            }
        }
        cmd.env("CARGO_HOME", fixture_cargo_home());
        cmd.env("BELLOWS_COLOR", "never");
        cmd
    }
    fn local(&self) -> Command {
        settle();
        let mut cmd = self.command(BELLOWS);
        cmd.args(["local", "--cache-dir"])
            .arg(&self.cache)
            .arg("--");
        cmd
    }
    fn build(&self) -> Output {
        checked(
            self.local()
                .args(["cargo", "build", "--release", "--offline"]),
        )
    }
    fn clean(&self) {
        fs::remove_dir_all(self.workspace.join("target")).unwrap();
    }
    fn value(&self, root: &str) -> String {
        let output = checked(
            &mut self.command(
                self.workspace
                    .join(root)
                    .join("release")
                    .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
            ),
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    }
    fn explain(&self, flags: &[&str]) -> Value {
        let result = checked(
            self.command(BELLOWS)
                .args(["explain", "--local", "--cache-dir"])
                .arg(&self.cache)
                .args(flags)
                .arg("--json"),
        );
        serde_json::from_slice(&result.stdout).unwrap()
    }
    fn declared(&self) -> Command {
        let mut cmd = self.command(BELLOWS);
        cmd.args(["action", "run", "--local", "--cache-dir"])
            .arg(&self.cache)
            .args([
                "--name",
                "fixture",
                "--input",
                "Cargo.toml",
                "--input",
                "Cargo.lock",
                "--input",
                "src",
                "--output",
                "output",
            ]);
        cmd
    }
    fn lock(&self) {
        checked(
            self.command("cargo")
                .args(["generate-lockfile", "--offline"]),
        );
    }
}
/// Whether a fixture's commands inherit a variable of the test process. The
/// build under test must not see the Bellows, Cargo and rustc settings of the
/// build that runs the tests, with one exception: the marks of a build
/// scheduler in front of Cargo (cargo-hold's `CARGO_HOLD_*`). Those say that
/// this process already runs inside a hold; without them a fixture's Cargo
/// waits for the hold its own `cargo test` holds. No cache key covers them.
/// `CARGO_HOME` is not inherited either: fixtures get fixture_cargo_home.
fn inherited(name: &str) -> bool {
    let from_the_outer_build = name.starts_with("BELLOWS_")
        || name.starts_with("CARGO_")
        || matches!(
            name,
            "RUSTC_WRAPPER" | "RUSTC_WORKSPACE_WRAPPER" | "RUSTFLAGS" | "RUSTDOCFLAGS" | "RUSTC"
        );
    !from_the_outer_build || name.starts_with("CARGO_HOLD_")
}

/// The `CARGO_HOME` of every fixture command: an empty one, shared by the
/// fixtures of this test run. A fixture's Cargo reads the configuration in its
/// home, and the home of the machine that runs the tests can hold settings the
/// build under test must not see: the build host's sets `BELLOWS_L1 = "0"`
/// under `[env]`, which turned the fixtures' local store off and failed every
/// test that expects a local hit (ready 8335, 2026-11-19). The fixtures depend
/// only on path crates and build offline, so they need nothing from a real
/// home. The toolchain is found as before, through `PATH` and `RUSTUP_HOME`.
fn fixture_cargo_home() -> &'static Path {
    static HOME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    HOME.get_or_init(|| {
        let home = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fixture-cargo-home");
        fs::create_dir_all(&home).unwrap();
        for config in ["config.toml", "config", "credentials.toml", "credentials"] {
            let _ = fs::remove_file(home.join(config));
        }
        home
    })
}

/// The Cargo configuration files in `dir` and its ancestors, which a Cargo
/// started below `dir` reads before (and whatever) `CARGO_HOME` says.
fn ancestor_cargo_configs(dir: &Path) -> Vec<PathBuf> {
    dir.ancestors()
        .flat_map(|d| [d.join(".cargo/config.toml"), d.join(".cargo/config")])
        .filter(|config| config.is_file())
        .collect()
}

/// Where fixtures make their temporary directories: the first of the system
/// temp directory, this run's `CARGO_TARGET_TMPDIR` and the filesystem's own
/// temp folder whose ancestors hold no Cargo configuration. An empty
/// `CARGO_HOME` keeps the machine's home configuration out only when no
/// ancestor of the fixture is that home: on Windows `%TEMP%` lies under
/// `%USERPROFILE%`, whose `.cargo/config.toml` Cargo would read as an ancestor
/// configuration (review of #58). With none of them free, the run stops,
/// naming the files, rather than letting a setting reach the build under test.
fn fixture_temp_root() -> &'static Path {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    ROOT.get_or_init(|| {
        let system = std::env::temp_dir();
        let own = Path::new(env!("CARGO_TARGET_TMPDIR")).join("fixtures");
        let top = system
            .ancestors()
            .last()
            .map(|root| root.join(if cfg!(windows) { "Temp" } else { "tmp" }))
            .unwrap_or_else(|| system.clone());
        let mut seen = Vec::new();
        for candidate in [system, own, top] {
            if fs::create_dir_all(&candidate).is_err() {
                continue;
            }
            let configs = ancestor_cargo_configs(&candidate);
            if configs.is_empty() {
                return candidate;
            }
            seen.extend(configs);
        }
        panic!(
            "every fixture root has a Cargo configuration above it, which the fixtures' Cargo would read: {seen:?}; point TMPDIR (TEMP on Windows) at a directory with no .cargo/config.toml above it"
        );
    })
}

#[test]
fn fixtures_shed_the_outer_build_but_keep_what_a_nested_cargo_needs() {
    for name in [
        "BELLOWS_STATE_DIR",
        "BELLOWS_MAX_MB",
        "CARGO_HOME",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_JOBS",
        "CARGO_MANIFEST_DIR",
        "RUSTC_WRAPPER",
        "RUSTFLAGS",
    ] {
        assert!(!inherited(name), "{name}");
    }
    for name in ["PATH", "HOME", "RUSTUP_HOME", "RUSTUP_TOOLCHAIN"] {
        assert!(inherited(name), "{name}");
    }
    // A scheduler in front of Cargo (cargo-hold) marks everything inside a
    // hold. A nested Cargo that does not see the mark queues behind the very
    // `cargo test` that is running it, and never starts.
    for name in ["CARGO_HOLD_ACTIVE", "CARGO_HOLD_LABEL", "CARGO_HOLD_SKIP"] {
        assert!(inherited(name), "{name}");
    }
}

#[test]
fn fixtures_read_no_cargo_configuration_of_the_machine_running_the_tests() {
    // The home of the machine that runs the tests may set `[env]` values for
    // Bellows (the build host's turns the local store off); a fixture's Cargo
    // must not apply them to the build under test.
    let home = fixture_cargo_home();
    assert!(
        home.starts_with(env!("CARGO_TARGET_TMPDIR")),
        "{}",
        home.display()
    );
    for config in ["config.toml", "config"] {
        assert!(
            !home.join(config).exists(),
            "{}",
            home.join(config).display()
        );
    }
    // Nor any configuration above a fixture: Cargo reads those before its
    // home, whatever CARGO_HOME says.
    let f = Fixture::new("pub fn value() -> u32 { 1 }", "fn main() {}");
    assert_eq!(
        ancestor_cargo_configs(&f.workspace),
        Vec::<PathBuf>::new(),
        "{}",
        f.workspace.display()
    );
    #[cfg(unix)]
    {
        let seen = checked(f.command("sh").args(["-c", "printf %s \"$CARGO_HOME\""]));
        assert_eq!(
            String::from_utf8(seen.stdout).unwrap(),
            home.to_string_lossy()
        );
    }
}

fn checked(command: &mut Command) -> Output {
    let result = command.output().unwrap();
    assert!(
        result.status.success(),
        "{command:?}\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    result
}
fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}
/// Whether `log` names one of the wrapper's virtual roots (`/bellows/checkout`, `/bellows/target`, ...). A real path
/// that only has a `bellows` directory in it (a checkout under `.../buildhost/bellows/lanes/...`) doesn't count.
fn names_a_virtual_root(log: &str) -> bool {
    ["cargo-home", "checkout", "workspace", "target", "profile"]
        .iter()
        .any(|root| {
            let virtual_root = format!("/bellows/{root}");
            log.match_indices(&virtual_root).any(|(at, _)| {
                !log[..at].ends_with(|c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
            })
        })
}

/// A deploy tool asks the live binary for its key schema.
#[test]
fn key_schema_flag_prints_the_number_and_the_digest() {
    let output = checked(Command::new(BELLOWS).arg("--key-schema"));
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.ends_with('\n'), "{text:?}");
    assert_eq!(text.trim().lines().count(), 1, "{text:?}");
    let fields: Vec<&str> = text.trim().split(' ').collect();
    assert_eq!(fields.len(), 2, "{text:?}");
    assert!(fields[0].parse::<u32>().is_ok(), "{text:?}");
    assert_eq!(fields[1].len(), 64, "{text:?}");
    assert!(fields[1].bytes().all(|b| b.is_ascii_hexdigit()), "{text:?}");
}

#[test]
fn virtual_roots_are_told_apart_from_real_bellows_directories() {
    assert!(names_a_virtual_root(
        " --> /bellows/checkout/ui/warn.rs:1:17"
    ));
    assert!(names_a_virtual_root(
        "\"file_name\":\"/bellows/target/out/gen.rs\""
    ));
    assert!(!names_a_virtual_root(
        "RUNNING local  /home/builder/buildhost/bellows/lanes/x/target/debug/bellows rustc /tmp/w/ui/warn.rs"
    ));
    assert!(!names_a_virtual_root(" --> /tmp/x/bellows/target/warn.rs"));
}

#[test]
fn explicit_target_directories_share_verified_library_outputs() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let first = f.temp.path().join("first target");
    let second = f.temp.path().join("second target");
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", &first),
    );
    let restored = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", &second),
    );
    assert!(
        stderr(&restored).contains("LOCAL HIT"),
        "{}",
        stderr(&restored)
    );
    let output = checked(
        &mut f.command(
            second
                .join("release")
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        ),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

/// A fixture whose binary depends on a registry package, already unpacked into
/// Cargo's home so that no measured build compiles sources written moments
/// before. Cargo runs rustc for that package in its unpacked folder, not in the
/// workspace, which is where a relative `CARGO_TARGET_DIR` goes wrong.
#[cfg(unix)]
fn registry_fixture() -> Fixture {
    let f = Fixture::new("", "fn main() { println!(\"{}\", dep::value()); }");
    depend_on_registry_package(&f);
    f.lock();
    checked(
        f.command("cargo")
            .args(["build", "--release", "--offline", "--target-dir"])
            .arg(f.temp.path().join("unpack-target")),
    );
    f
}

#[cfg(unix)]
#[test]
fn a_relative_cargo_target_dir_shares_a_registry_packages_outputs() {
    // The package compiles in its own folder, so a relative CARGO_TARGET_DIR
    // resolved against rustc's directory named a root that holds nothing of
    // the build, and every argument that names the target directory stayed
    // absolute in the key: the second build missed.
    let f = registry_fixture();
    let first = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", f.workspace.join("target")),
    );
    assert_eq!(
        decisions(&first, "dep"),
        ["CACHE MISS"],
        "{}",
        stderr(&first)
    );
    let second = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", "target/nodefault"),
    );
    assert_eq!(
        decisions(&second, "dep"),
        ["LOCAL HIT"],
        "{}",
        stderr(&second)
    );
    assert_eq!(f.value("target/nodefault"), "7");
}

#[cfg(unix)]
#[test]
fn a_target_dir_flag_overrides_an_exported_cargo_target_dir_in_the_key() {
    // The exported directory holds the build's out-dir but is not its root.
    let f = registry_fixture();
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", f.workspace.join("target")),
    );
    let second = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .args(["--target-dir", "target/nodefault"])
            .env("CARGO_TARGET_DIR", f.workspace.join("target")),
    );
    assert_eq!(
        decisions(&second, "dep"),
        ["LOCAL HIT"],
        "{}",
        stderr(&second)
    );
    assert_eq!(f.value("target/nodefault"), "7");
}

/// Every blob in a local cache directory still hashes to its name.
fn assert_store_intact(cache: &Path) {
    let mut checked = 0;
    for shard in fs::read_dir(cache.join("store-v6").join("blobs")).unwrap() {
        for blob in fs::read_dir(shard.unwrap().path()).unwrap() {
            let blob = blob.unwrap();
            let name = blob.file_name().to_string_lossy().into_owned();
            if name.starts_with(".tmp-") {
                continue;
            }
            assert_eq!(bellows_core::digest_file(&blob.path()).unwrap(), name);
            checked += 1;
        }
    }
    assert!(checked > 0, "the store holds blobs");
}

/// Overwrites the start of every library a build left in `target`, in
/// place, as a later compile rewriting its outputs would.
fn rewrite_libraries_in_place(target: &Path) -> usize {
    use std::io::Write;
    let mut rewritten = 0;
    for entry in fs::read_dir(target.join("release").join("deps")).unwrap() {
        let path = entry.unwrap().path();
        let name = path.file_name().unwrap().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".tmp-"),
            "a staged output was left: {name}"
        );
        if name.ends_with(".rlib") || name.ends_with(".rmeta") {
            let mut file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.write_all(b"rewritten in place").unwrap();
            rewritten += 1;
        }
    }
    rewritten
}

#[test]
fn outputs_shared_with_the_store_are_rewritten_without_changing_it() {
    // Stored outputs and restored ones share blocks with the store's blobs
    // where the filesystem clones (a Dev Drive, Btrfs, XFS); elsewhere they
    // are copies. Either way, rewriting them must leave every blob whole.
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let first = f.temp.path().join("first");
    let second = f.temp.path().join("second");
    let third = f.temp.path().join("third");
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", &first),
    );
    let restored = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", &second),
    );
    assert!(
        stderr(&restored).contains("LOCAL HIT"),
        "{}",
        stderr(&restored)
    );
    assert!(rewrite_libraries_in_place(&first) > 0);
    assert!(rewrite_libraries_in_place(&second) > 0);
    assert_store_intact(&f.cache);
    let again = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_TARGET_DIR", &third),
    );
    assert!(stderr(&again).contains("LOCAL HIT"), "{}", stderr(&again));
    let output = checked(
        &mut f.command(
            third
                .join("release")
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        ),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn a_sweep_removes_superseded_units_and_the_next_build_compiles_nothing() {
    let f = Fixture::new(
        "pub fn value() -> u32 { helper::value() }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let helper = |version: &str| {
        write_files(
            &f.workspace.join("helper"),
            &[
                (
                    "Cargo.toml",
                    &format!(
                        "[package]
name=\"helper\"
version=\"{version}\"
edition=\"2024\"
"
                    ),
                ),
                ("src/lib.rs", "pub fn value() -> u32 { 42 }"),
            ],
        );
        fs::write(
            f.workspace.join("Cargo.toml"),
            format!(
                "[package]
name=\"fixture\"
version=\"0.1.0\"
edition=\"2024\"
                 [dependencies]
helper={{path=\"helper\",version=\"{version}\"}}
[workspace]
"
            ),
        )
        .unwrap();
    };
    let build = || checked(f.command("cargo").args(["build", "--offline"]));
    helper("0.1.0");
    build();
    settle();
    // A new version of a dependency: Cargo builds new copies of it and of
    // everything above it, and keeps the old ones.
    helper("0.2.0");
    build();
    let deps = f.workspace.join("target/debug/deps");
    let rlibs = || {
        fs::read_dir(&deps)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                let name = name.to_string_lossy();
                name.starts_with("libhelper-") && name.ends_with(".rlib")
            })
            .count()
    };
    assert_eq!(rlibs(), 2);
    let swept = checked(
        f.command(BELLOWS)
            .args(["sweep", "--grace-hours", "0", "--json"])
            .arg(f.workspace.join("target")),
    );
    let reports: Value = serde_json::from_slice(&swept.stdout).unwrap();
    assert!(
        reports[0]["units_removed"].as_u64().unwrap() >= 2,
        "{reports}"
    );
    assert_eq!(rlibs(), 1);
    let again = build();
    assert!(
        !stderr(&again).contains("Compiling"),
        "the sweep removed something the build needs: {}",
        stderr(&again)
    );
    let output = checked(
        &mut f.command(
            f.workspace
                .join("target/debug")
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        ),
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn cargo_from_a_subdirectory_resolves_compiler_inputs_in_cargos_working_directory() {
    let f = Fixture::new("pub fn value() -> u32 { 42 }", "fn main() {}");
    let subdir = f.workspace.join("launcher");
    fs::create_dir(&subdir).unwrap();
    for warm in [false, true] {
        let output = checked(f.local().current_dir(&subdir).args([
            "cargo",
            "build",
            "--release",
            "--offline",
            "--manifest-path",
            "../Cargo.toml",
        ]));
        assert!(!stderr(&output).contains("FALLBACK"), "{}", stderr(&output));
        if warm {
            assert!(stderr(&output).contains("LOCAL HIT"), "{}", stderr(&output));
        }
        f.clean();
    }
}

#[test]
fn restored_cargo_json_artifact_messages_remain_valid() {
    let f = Fixture::new("pub fn value() -> u32 { 42 }", "fn main() {}");
    let target = f.temp.path().join("json target");
    for warm in [false, true] {
        let output = checked(
            f.local()
                .env(
                    "CARGO_TARGET_DIR",
                    target.to_string_lossy().replace('\\', "/"),
                )
                .args([
                    "cargo",
                    "build",
                    "--release",
                    "--offline",
                    "--message-format=json",
                ]),
        );
        let stdout = String::from_utf8(output.stdout).unwrap();
        let messages: Vec<Value> = stdout
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        assert!(
            messages
                .iter()
                .any(|v| v["reason"] == "build-finished" && v["success"] == true)
        );
        for message in messages
            .iter()
            .filter(|v| v["reason"] == "compiler-artifact")
        {
            for path in message["filenames"].as_array().unwrap() {
                assert!(std::path::Path::new(path.as_str().unwrap()).is_file());
            }
        }
        if warm {
            assert!(String::from_utf8_lossy(&output.stderr).contains("LOCAL HIT"));
        }
        fs::remove_dir_all(&target).unwrap();
    }
}

#[test]
fn restored_dep_info_preserves_forward_slash_environment_paths() {
    let f = Fixture::new(
        "pub fn value() -> &'static str { env!(\"FORWARD_BUILD_PATH\") }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let value = f.workspace.to_string_lossy().replace('\\', "/");
    for warm in [false, true] {
        let output = checked(f.local().env("FORWARD_BUILD_PATH", &value).args([
            "cargo",
            "build",
            "--release",
            "--offline",
        ]));
        if warm {
            assert!(stderr(&output).contains("LOCAL HIT"), "{}", stderr(&output));
        }
        assert_eq!(f.value("target"), value);
        f.clean();
    }
}

#[test]
fn long_unicode_source_paths_restore_and_track_edits() {
    let f = Fixture::new("", "fn main() { println!(\"{}\", fixture::value()); }");
    let mut parent = f.workspace.join("src/長い workspace café");
    while parent.as_os_str().len() < 280 {
        parent = parent.join("a-long-source-directory-component");
    }
    fs::create_dir_all(&parent).unwrap();
    let source = parent.join("café value.rs");
    let relative = source
        .strip_prefix(f.workspace.join("src"))
        .unwrap()
        .to_string_lossy()
        .replace('\\', "/");
    fs::write(
        f.workspace.join("src/lib.rs"),
        format!("#[path={relative:?}] mod value; pub fn value() -> u32 {{ value::value() }}"),
    )
    .unwrap();
    fs::write(&source, "pub fn value() -> u32 { 42 }").unwrap();
    // Keep linker output short: this verifies long source paths without
    // silently depending on every native tool supporting long output paths.
    let target = f.temp.path().join("target");
    let build = || {
        checked(f.local().env("CARGO_TARGET_DIR", &target).args([
            "cargo",
            "build",
            "--release",
            "--offline",
        ]))
    };
    build();
    fs::remove_dir_all(&target).unwrap();
    let restored = build();
    assert!(
        stderr(&restored).contains("LOCAL HIT"),
        "{}",
        stderr(&restored)
    );
    fs::write(&source, "pub fn value() -> u32 { 43 }").unwrap();
    build();
    let output = checked(
        &mut f.command(
            target
                .join("release")
                .join(format!("fixture{}", std::env::consts::EXE_SUFFIX)),
        ),
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "43");
}

#[test]
fn relocated_dep_info_tracks_transitive_inputs_with_spaces() {
    let lib = "#[path=\"value part.rs\"] mod value; pub fn value() -> u32 { value::value() }";
    let main = "fn main() { println!(\"{}\", fixture::value()); }";
    let first = Fixture::new(lib, main);
    let mut second = Fixture::new(lib, main);
    second.cache = first.cache.clone();
    for fixture in [&first, &second] {
        fs::write(
            fixture.workspace.join("src/value part.rs"),
            "pub fn value() -> u32 { 42 }",
        )
        .unwrap();
    }
    first.build();
    let restored = second.build();
    assert!(
        stderr(&restored).contains("LOCAL HIT"),
        "{}",
        stderr(&restored)
    );
    assert_eq!(second.value("target"), "42");
    // Keep Cargo output intact: Cargo must now track the receiving workspace's
    // transitive path, not the original producer's path in the restored .d file.
    fs::write(
        second.workspace.join("src/value part.rs"),
        "pub fn value() -> u32 { 43 }",
    )
    .unwrap();
    second.build();
    assert_eq!(second.value("target"), "43");
}

#[cfg(any(unix, windows))]
fn link_directory(f: &Fixture, source: &std::path::Path, destination: &std::path::Path) {
    #[cfg(unix)]
    {
        let _ = f;
        std::os::unix::fs::symlink(source, destination).unwrap();
    }
    #[cfg(windows)]
    {
        // NTFS junctions need neither administrator rights nor Developer Mode.
        checked(
            f.command("cmd")
                .args(["/D", "/C", "mklink", "/J"])
                .arg(destination)
                .arg(source),
        );
    }
}

#[cfg(windows)]
#[test]
fn junction_retargeting_never_restores_old_code() {
    let f = Fixture::new(
        "#[path=\"../selected/value.rs\"] mod selected; pub fn value() -> u32 { selected::value() }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let link = f.workspace.join("selected");
    for value in [1, 2] {
        let source = f.temp.path().join(format!("source-{value}"));
        fs::create_dir(&source).unwrap();
        fs::write(
            source.join("value.rs"),
            format!("pub fn value() -> u32 {{ {value} }}"),
        )
        .unwrap();
        link_directory(&f, &source, &link);
        assert!(stderr(&f.build()).contains("symlinked compiler input"));
        assert_eq!(f.value("target"), value.to_string());
        fs::remove_dir(&link).unwrap();
        f.clean();
    }
}

#[test]
fn embedded_environment_paths_are_not_reused_between_checkouts() {
    let mut f = Fixture::new(
        "pub fn value() -> &'static str { env!(\"CARGO_MANIFEST_DIR\") }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.build();
    assert_eq!(f.value("target"), f.workspace.to_str().unwrap());
    let other = f.temp.path().join("other");
    fs::create_dir_all(other.join("src")).unwrap();
    for path in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "src/main.rs"] {
        fs::copy(f.workspace.join(path), other.join(path)).unwrap();
    }
    f.workspace = other;
    let result = f.build();
    assert_eq!(f.value("target"), f.workspace.to_str().unwrap());
    assert!(stderr(&result).contains("environment changed: CARGO_MANIFEST_DIR"));
    f.clean();
    let warm = stderr(&f.build());
    assert!(warm.contains("LOCAL HIT"), "{warm}");
}

#[cfg(unix)]
#[test]
fn symlink_retargeting_never_restores_old_code() {
    let f = Fixture::new(
        "mod selected; pub fn value() -> u32 { selected::value() }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    fs::write(
        f.workspace.join("src/one.rs"),
        "pub fn value() -> u32 { 1 }",
    )
    .unwrap();
    fs::write(
        f.workspace.join("src/two.rs"),
        "pub fn value() -> u32 { 2 }",
    )
    .unwrap();
    let link = f.workspace.join("src/selected.rs");
    std::os::unix::fs::symlink("one.rs", &link).unwrap();
    assert!(stderr(&f.build()).contains("symlinked compiler input"));
    assert_eq!(f.value("target"), "1");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink("two.rs", &link).unwrap();
    f.clean();
    f.build();
    assert_eq!(f.value("target"), "2");
}

#[test]
fn unsupported_emit_products_are_produced_on_every_invocation() {
    let f = Fixture::new("pub fn value() -> u32 { 1 }", "fn main() {}");
    for _ in 0..2 {
        fs::create_dir_all(f.workspace.join("out")).unwrap();
        let result = checked(f.local().arg(BELLOWS).args([
            "rustc",
            "--crate-name",
            "fixture",
            "--crate-type",
            "rlib",
            "--emit=dep-info,metadata,llvm-ir",
            "-C",
            "extra-filename=-audit",
            "--out-dir",
            "out",
            "src/lib.rs",
        ]));
        assert!(stderr(&result).contains("unsupported emit set"));
        assert!(f.workspace.join("out/fixture-audit.ll").is_file());
        fs::remove_dir_all(f.workspace.join("out")).unwrap();
    }
}

#[test]
fn declared_actions_preserve_environment_and_configuration_rustflags() {
    let f = Fixture::new(
        "pub fn value() -> bool { cfg!(audit_flag) }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.lock();
    for (name, value) in [
        ("RUSTFLAGS", "--cfg audit_flag"),
        ("CARGO_ENCODED_RUSTFLAGS", "--cfg\u{1f}audit_flag"),
    ] {
        checked(
            f.declared()
                .args([
                    "--env",
                    name,
                    "--",
                    "cargo",
                    "build",
                    "--release",
                    "--locked",
                    "--offline",
                    "--target-dir",
                    "output",
                ])
                .env(name, value),
        );
        assert_eq!(f.value("output"), "true");
    }
    fs::create_dir(f.workspace.join(".cargo")).unwrap();
    fs::write(
        f.workspace.join(".cargo/config.toml"),
        "[build]\nrustflags = [\"--cfg\", \"audit_flag\"]\n",
    )
    .unwrap();
    checked(f.declared().args([
        "--input",
        ".cargo",
        "--",
        "cargo",
        "build",
        "--release",
        "--locked",
        "--offline",
        "--target-dir",
        "output",
    ]));
    assert_eq!(f.value("output"), "true");
}

#[test]
fn declared_roots_replace_stale_files_and_allow_nested_declarations() {
    let f = Fixture::new("pub fn value() {}", "fn main() {}");
    f.lock();
    let build = || {
        checked(f.declared().args([
            "--output",
            "output/release",
            "--",
            "cargo",
            "build",
            "--release",
            "--locked",
            "--offline",
            "--target-dir",
            "output",
        ]))
    };
    build();
    fs::write(f.workspace.join("output/stale"), "obsolete artifact").unwrap();
    fs::write(f.workspace.join("unrelated"), "keep me").unwrap();
    assert!(String::from_utf8_lossy(&build().stdout).contains("CACHE HIT"));
    assert!(!f.workspace.join("output/stale").exists());
    assert!(f.workspace.join("unrelated").exists());
    assert!(
        f.workspace
            .join("output/release")
            .join(format!("fixture{}", std::env::consts::EXE_SUFFIX))
            .is_file()
    );
    let rejected = f
        .declared()
        .args([
            "--output",
            "src",
            "--",
            "cargo",
            "build",
            "--release",
            "--locked",
            "--offline",
            "--target-dir",
            "output",
        ])
        .output()
        .unwrap();
    assert!(!rejected.status.success());
    assert!(stderr(&rejected).contains("input/output overlap"));
    assert!(f.workspace.join("src/lib.rs").exists());
}

#[test]
fn broken_local_cache_does_not_prevent_cargo_from_running() {
    let f = Fixture::new("", "fn main() {}");
    fs::write(&f.cache, "not a directory").unwrap();
    let result = checked(f.local().args(["cargo", "--version"]));
    assert!(String::from_utf8_lossy(&result.stdout).starts_with("cargo "));
    assert!(stderr(&result).contains("cache initialization failed"));
    // The wrapped command's own failure status is still returned.
    let result = f
        .local()
        .args(["cargo", "not-a-real-subcommand"])
        .output()
        .unwrap();
    assert!(!result.status.success());
}

#[test]
fn diagnostics_distinguish_source_environment_flags_corruption_and_sessions() {
    let f = Fixture::new(
        "mod value; pub fn value() -> u32 { value::value() }",
        "fn main() {}",
    );
    fs::write(
        f.workspace.join("src/value.rs"),
        "pub fn value() -> u32 { 1 }",
    )
    .unwrap();
    f.build();
    // The library and the final binary are both cacheable.
    let first = f.explain(&["--latest", "--summary"]);
    assert_eq!(first["decisions"]["miss"], 2);
    let first_id = first["session_ids"][0].as_str().unwrap().to_owned();
    f.clean();
    let warm = stderr(&f.build());
    assert!(warm.contains("LOCAL HIT"), "{warm}");
    let summary = f.explain(&["--latest", "--summary"]);
    assert_eq!(summary["decisions"]["l1_hit"], 2);
    assert!(summary["decisions"].get("miss").is_none());
    assert_eq!(
        f.explain(&["--session", &first_id, "--summary"])["decisions"]["miss"],
        2
    );
    fs::write(
        f.workspace.join("src/value.rs"),
        "pub fn value() -> u32 { 2 }",
    )
    .unwrap();
    f.clean();
    let edited = stderr(&f.build());
    assert!(
        edited.contains(&format!(
            "input changed: $WORKSPACE{0}src{0}value.rs",
            std::path::MAIN_SEPARATOR
        )),
        "{edited}"
    );
    let events = f.explain(&["--latest", "--crate", "fixture"]);
    assert!(
        events
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["reason"] == "input_changed")
    );
    // A primary source edit changes the static key; explain the component delta.
    fs::write(
        f.workspace.join("src/lib.rs"),
        "mod value; pub fn value() -> u32 { value::value() + 1 }",
    )
    .unwrap();
    f.clean();
    let edited = stderr(&f.build());
    assert!(
        edited.contains(&format!(
            "explicit input changed: $WORKSPACE{0}src{0}lib.rs",
            std::path::MAIN_SEPARATOR
        )),
        "{edited}"
    );
    f.clean();
    let flags = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("RUSTFLAGS", "--cfg private_value_123"),
    );
    assert!(stderr(&flags).contains("environment changed: RUSTFLAGS"));
    let latest = f.explain(&["--latest", "--summary"]);
    assert!(!latest.to_string().contains("private_value_123"));
    // Restore the unflagged identity, then damage its artifact.
    f.clean();
    f.build();
    let store =
        bellows_core::Store::open(f.cache.join(format!("store-v{PROTOCOL_VERSION}"))).unwrap();
    let events: Vec<bellows_core::Event> = fs::read_to_string(f.cache.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let key = events
        .iter()
        .rev()
        .find(|e| e.kind == "l1_hit" && e.detail.contains("library output"))
        .unwrap()
        .static_key
        .as_ref()
        .unwrap();
    let index = store.read_candidates(key).unwrap();
    let artifact = index.candidates[0]
        .artifacts
        .iter()
        .find(|a| a.file_name.ends_with(".rlib"))
        .unwrap();
    fs::write(store.blob_path(&artifact.digest).unwrap(), "broken").unwrap();
    f.clean();
    let rebuilt = f.build();
    assert!(stderr(&rebuilt).contains("corrupt blob"));
    assert!(
        f.explain(&["--latest", "--summary"])["decisions"]["corrupt"]
            .as_u64()
            .unwrap()
            > 0
    );
}

#[test]
fn explain_finds_default_local_log_and_honors_event_log_override() {
    let f = Fixture::new("pub fn value() {}", "fn main() {}");
    checked(
        f.command(BELLOWS)
            .args(["cargo", "build", "--release", "--offline"])
            .env("XDG_CACHE_HOME", f.temp.path().join("xdg")),
    );
    let result = checked(
        f.command(BELLOWS)
            .args(["explain", "--latest", "--json"])
            .env("XDG_CACHE_HOME", f.temp.path().join("xdg")),
    );
    assert!(
        !serde_json::from_slice::<Vec<Value>>(&result.stdout)
            .unwrap()
            .is_empty()
    );
    let path = f.temp.path().join("custom.jsonl");
    checked(
        f.local()
            .args(["cargo", "check", "--release", "--offline"])
            .env("BELLOWS_EVENT_LOG", &path),
    );
    let result = checked(
        f.command(BELLOWS)
            .args(["stats", "--local", "--cache-dir"])
            .arg(&f.cache)
            .args(["--latest", "--json"])
            .env("BELLOWS_EVENT_LOG", &path),
    );
    assert!(
        !serde_json::from_slice::<Value>(&result.stdout).unwrap()["events"]
            .as_object()
            .unwrap()
            .is_empty()
    );
}

#[cfg(any(unix, windows))]
#[test]
fn restore_refuses_symlink_destinations_without_touching_other_outputs() {
    let f = Fixture::new("pub fn value() {}", "fn main() {}");
    f.lock();
    let build = || {
        f.declared()
            .args([
                "--",
                "cargo",
                "build",
                "--release",
                "--locked",
                "--offline",
                "--target-dir",
                "output",
            ])
            .output()
            .unwrap()
    };
    assert!(build().status.success());
    fs::remove_dir_all(f.workspace.join("output")).unwrap();
    let elsewhere = f.temp.path().join("elsewhere");
    fs::create_dir(&elsewhere).unwrap();
    fs::write(elsewhere.join("keep"), "untouched").unwrap();
    link_directory(&f, &elsewhere, &f.workspace.join("output"));
    let rejected = build();
    assert!(!rejected.status.success());
    assert!(!stderr(&rejected).contains("stale cached result will be rebuilt"));
    assert_eq!(
        fs::read_to_string(elsewhere.join("keep")).unwrap(),
        "untouched"
    );
    assert!(!elsewhere.join("release").exists());
}

#[test]
fn cfg_literals_containing_checkout_paths_are_hashed_exactly() {
    let mut f = Fixture::new("", "fn main() { println!(\"{}\", fixture::value()); }");
    let first = f.workspace.clone();
    fs::write(
        first.join("src/lib.rs"),
        format!(
            "pub fn value() -> bool {{ cfg!(audit_path={:?}) }}",
            first.to_string_lossy()
        ),
    )
    .unwrap();
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env(
                "CARGO_ENCODED_RUSTFLAGS",
                format!("--cfg\u{1f}audit_path={:?}", first.to_string_lossy()),
            ),
    );
    assert_eq!(f.value("target"), "true");
    let other = f.temp.path().join("other");
    fs::create_dir_all(other.join("src")).unwrap();
    for path in ["Cargo.toml", "Cargo.lock", "src/lib.rs", "src/main.rs"] {
        fs::copy(first.join(path), other.join(path)).unwrap();
    }
    f.workspace = other;
    let result = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env(
                "CARGO_ENCODED_RUSTFLAGS",
                format!("--cfg\u{1f}audit_path={:?}", f.workspace.to_string_lossy()),
            ),
    );
    assert!(!stderr(&result).contains("LOCAL HIT"));
    assert_eq!(f.value("target"), "false");
    assert!(stderr(&result).contains("argument --cfg"));
}

#[test]
fn native_archives_on_unqualified_and_all_search_paths_never_hit() {
    let f = Fixture::new(
        "#[link(name=\"audit_native\", kind=\"static\")] unsafe extern \"C\" { fn native_value() -> i32; } pub fn value() -> i32 { unsafe { native_value() } }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    fs::create_dir(f.workspace.join("native")).unwrap();
    for search in ["native", "all=native"] {
        for value in [1, 2] {
            fs::write(
                f.workspace.join("native/value.c"),
                format!("int native_value(void) {{ return {value}; }}"),
            )
            .unwrap();
            #[cfg(unix)]
            {
                checked(
                    f.command("cc")
                        .args(["-c", "native/value.c", "-o", "native/value.o"]),
                );
                checked(f.command("ar").args([
                    "rcs",
                    "native/libaudit_native.a",
                    "native/value.o",
                ]));
            }
            #[cfg(windows)]
            {
                let finder = PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap())
                    .join("Microsoft Visual Studio/Installer/vswhere.exe");
                let found = checked(f.command(finder).args([
                    "-latest",
                    "-products",
                    "*",
                    "-requires",
                    "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
                    "-property",
                    "installationPath",
                ]));
                let installation = PathBuf::from(String::from_utf8(found.stdout).unwrap().trim());
                let version = fs::read_to_string(
                    installation.join("VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt"),
                )
                .unwrap();
                let tools = installation
                    .join("VC/Tools/MSVC")
                    .join(version.trim())
                    .join("bin/Hostx64/x64");
                checked(f.command(tools.join("cl.exe")).args([
                    "/nologo",
                    "/c",
                    "native/value.c",
                    "/Fonative/value.obj",
                ]));
                checked(f.command(tools.join("lib.exe")).args([
                    "/nologo",
                    "/OUT:native/audit_native.lib",
                    "native/value.obj",
                ]));
            }
            fs::create_dir_all(f.workspace.join("out")).unwrap();
            let result = checked(f.local().arg(BELLOWS).args([
                "rustc",
                "src/lib.rs",
                "--edition=2024",
                "--crate-name=fixture",
                "--crate-type=rlib",
                "--emit=dep-info,link",
                "-Cextra-filename=-audit",
                "--out-dir=out",
                "-L",
                search,
            ]));
            assert!(stderr(&result).contains("native linker or external codegen inputs"));
            assert!(!stderr(&result).contains("LOCAL HIT"));
            checked(f.command("rustc").args([
                "src/main.rs",
                "--edition=2024",
                "--extern",
                "fixture=out/libfixture-audit.rlib",
                "-o",
                if cfg!(windows) { "app.exe" } else { "app" },
            ]));
            let result = checked(
                &mut f.command(
                    f.workspace
                        .join(format!("app{}", std::env::consts::EXE_SUFFIX)),
                ),
            );
            assert_eq!(
                String::from_utf8(result.stdout).unwrap().trim(),
                value.to_string()
            );
            fs::remove_dir_all(f.workspace.join("out")).unwrap();
        }
    }
}

#[test]
fn waiting_build_reacquires_released_lease_without_timing_out() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::time::Duration;

    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let server_url = format!("http://{}", listener.local_addr().unwrap());
    listener.set_nonblocking(true).unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    let lease_requests = Arc::new(AtomicUsize::new(0));
    let stop = stopped.clone();
    let requests = lease_requests.clone();
    let server = std::thread::spawn(move || {
        while !stop.load(Ordering::SeqCst) {
            let (mut stream, _) = match listener.accept() {
                Ok(connection) => connection,
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                    continue;
                }
                Err(error) => panic!("accept: {error}"),
            };
            stream.set_nonblocking(false).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            let mut request = String::new();
            reader.read_line(&mut request).unwrap();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" || line.is_empty() {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse::<u64>().unwrap();
                }
            }
            std::io::copy(&mut reader.take(length), &mut std::io::sink()).unwrap();
            let (status, body) = if request.starts_with("POST /v1/leases/") {
                let attempt = requests.fetch_add(1, Ordering::SeqCst);
                let response = if attempt == 0 {
                    serde_json::json!({"status":"wait","retry_after_ms":50,"expires_ms":bellows_core::now_ms()+60_000})
                } else {
                    serde_json::json!({"status":"owned","token":"test-lease","expires_ms":bellows_core::now_ms()+60_000})
                };
                ("200 OK", response.to_string())
            } else if request.starts_with("GET /v1/actions/") {
                ("200 OK", "{\"candidates\":[]}".to_owned())
            } else if request.starts_with("HEAD ") {
                ("404 Not Found", String::new())
            } else {
                ("200 OK", "{}".to_owned())
            };
            write!(stream, "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    let events = f.temp.path().join("events.jsonl");
    let output = f
        .command(BELLOWS)
        .env("BELLOWS_L1", "0")
        .env("BELLOWS_STATE_DIR", f.temp.path().join("state"))
        .env("BELLOWS_EVENT_LOG", &events)
        .env("BELLOWS_MAX_WAIT_MS", "1000")
        .args([
            "run",
            "--server",
            &server_url,
            "--",
            "cargo",
            "build",
            "--release",
            "--offline",
        ])
        .output()
        .unwrap();
    stopped.store(true, Ordering::SeqCst);
    server.join().unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    // Library: wait, then acquire the released lease. Binary: acquire.
    assert_eq!(lease_requests.load(Ordering::SeqCst), 3);
    let recorded = fs::read_to_string(events).unwrap();
    assert!(
        recorded.contains("\"kind\":\"lease_acquired\""),
        "{recorded}"
    );
    assert!(!recorded.contains("\"kind\":\"fallback\""), "{recorded}");
    assert_eq!(f.value("target"), "42");
}

fn write_files(root: &std::path::Path, files: &[(&str, &str)]) {
    for (path, contents) in files {
        let path = root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }
}

/// Copy the fixture's sources (not its target) into a sibling checkout.
/// Let inputs written just now age past the slack within which Bellows treats
/// a file as possibly changed during the compile (`changed_during_compile`).
/// Tests write a source and build within milliseconds, which no edit does;
/// every `Fixture::local` invocation waits this long first.
fn settle() {
    std::thread::sleep(std::time::Duration::from_millis(150));
}

fn second_checkout(f: &mut Fixture, name: &str) {
    fn copy(from: &std::path::Path, to: &std::path::Path) {
        fs::create_dir_all(to).unwrap();
        for entry in fs::read_dir(from).unwrap() {
            let entry = entry.unwrap();
            let name = entry.file_name();
            if name == "target" || name == ".bellows" {
                continue;
            }
            if entry.file_type().unwrap().is_dir() {
                copy(&entry.path(), &to.join(&name));
            } else {
                fs::copy(entry.path(), to.join(&name)).unwrap();
            }
        }
    }
    let other = f.temp.path().join(name);
    copy(&f.workspace, &other);
    f.workspace = other;
}

/// Cache decisions for one crate from wrapper status lines, e.g. "LOCAL HIT".
fn decisions(output: &Output, crate_name: &str) -> Vec<String> {
    stderr(output)
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let (label, rest) = line.split_once(&format!(" {crate_name} "))?;
            let label = label.trim();
            (!rest.is_empty() && label.chars().all(|c| c.is_ascii_uppercase() || c == ' '))
                .then(|| label.to_owned())
        })
        .collect()
}

fn events(f: &Fixture) -> Vec<bellows_core::Event> {
    fs::read_to_string(f.cache.join("events.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn test_harnesses_share_across_checkouts_unless_they_embed_a_checkout_path() {
    let mut f = Fixture::new(
        "pub fn value() -> u32 { 42 }\n#[cfg(test)] mod tests { #[test] fn unit() { assert_eq!(super::value(), 42); } }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "tests/pure.rs",
                "#[test] fn pure() { assert_eq!(fixture::value(), 42); assert!(file!().ends_with(\"pure.rs\")); }",
            ),
            (
                "tests/baked.rs",
                "#[test] fn baked() { let manifest = concat!(env!(\"CARGO_MANIFEST_DIR\"), \"/Cargo.toml\"); assert!(std::fs::read_to_string(manifest).unwrap().contains(\"fixture\")); eprintln!(\"BAKED={}\", env!(\"CARGO_MANIFEST_DIR\")); }",
            ),
        ],
    );
    f.lock();
    let test = |f: &Fixture| {
        checked(
            f.local()
                .args(["cargo", "test", "--offline", "--", "--nocapture"]),
        )
    };
    let first = test(&f);
    assert_eq!(
        decisions(&first, "pure"),
        ["CACHE MISS"],
        "{}",
        stderr(&first)
    );
    second_checkout(&mut f, "second checkout");
    let second = test(&f);
    let log = stderr(&second);
    assert_eq!(decisions(&second, "pure"), ["LOCAL HIT"], "{log}");
    assert_eq!(decisions(&second, "baked"), ["CACHE MISS"], "{log}");
    assert!(
        log.contains("environment changed: CARGO_MANIFEST_DIR"),
        "{log}"
    );
    // The recompiled path-baking test reads this checkout's files. It
    // reports on stderr: on stdout, under --nocapture, its line could land
    // inside libtest's own "test baked ... " line, and the results compared
    // below would differ by checkout path (job 10947, 2026-12-06).
    assert!(
        log.contains(&format!("BAKED={}", f.workspace.display())),
        "{log}"
    );
    // Identical results: every harness passes in both checkouts.
    let results = |output: &Output| {
        String::from_utf8_lossy(&output.stdout)
            .lines()
            .filter(|line| line.starts_with("test ") && line.contains(" ... "))
            .map(str::to_owned)
            .collect::<std::collections::BTreeSet<_>>()
    };
    assert_eq!(results(&first), results(&second));
    assert_eq!(results(&second).len(), 3);
    assert!(results(&second).iter().all(|line| line.ends_with("... ok")));

    // A clean target in the same checkout restores even the pinned harness.
    f.clean();
    let warm = test(&f);
    assert_eq!(
        decisions(&warm, "baked"),
        ["LOCAL HIT"],
        "{}",
        stderr(&warm)
    );
    if cfg!(windows) {
        let deps = f.workspace.join("target/debug/deps");
        let names = fs::read_dir(&deps)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        for suffix in [".exe", ".pdb"] {
            assert!(
                names
                    .iter()
                    .any(|name| name.starts_with("pure-") && name.ends_with(suffix)),
                "restored {suffix} missing: {names:?}"
            );
        }
    }
}

fn native_archive(f: &Fixture, value: i32) {
    fs::create_dir_all(f.workspace.join("native")).unwrap();
    fs::write(
        f.workspace.join("native/value.c"),
        format!("int native_value(void) {{ return {value}; }}"),
    )
    .unwrap();
    #[cfg(unix)]
    {
        checked(
            f.command("cc")
                .args(["-c", "native/value.c", "-o", "native/value.o"]),
        );
        let _ = fs::remove_file(f.workspace.join("native/libaudit_native.a"));
        checked(
            f.command("ar")
                .args(["rcs", "native/libaudit_native.a", "native/value.o"]),
        );
    }
    #[cfg(windows)]
    {
        let finder = PathBuf::from(std::env::var_os("ProgramFiles(x86)").unwrap())
            .join("Microsoft Visual Studio/Installer/vswhere.exe");
        let found = checked(f.command(finder).args([
            "-latest",
            "-products",
            "*",
            "-requires",
            "Microsoft.VisualStudio.Component.VC.Tools.x86.x64",
            "-property",
            "installationPath",
        ]));
        let installation = PathBuf::from(String::from_utf8(found.stdout).unwrap().trim());
        let version = fs::read_to_string(
            installation.join("VC/Auxiliary/Build/Microsoft.VCToolsVersion.default.txt"),
        )
        .unwrap();
        let tools = installation
            .join("VC/Tools/MSVC")
            .join(version.trim())
            .join("bin/Hostx64/x64");
        checked(f.command(tools.join("cl.exe")).args([
            "/nologo",
            "/c",
            "native/value.c",
            "/Fonative/value.obj",
        ]));
        checked(f.command(tools.join("lib.exe")).args([
            "/nologo",
            "/OUT:native/audit_native.lib",
            "native/value.obj",
        ]));
    }
}

#[test]
fn native_library_changes_invalidate_a_cached_link() {
    let f = Fixture::new("", "");
    fs::write(
        f.workspace.join("src/app.rs"),
        "unsafe extern \"C\" { fn native_value() -> i32; } fn main() { println!(\"{}\", unsafe { native_value() }); }",
    )
    .unwrap();
    let link = || {
        checked(f.local().arg(BELLOWS).args([
            "rustc",
            "src/app.rs",
            "--edition=2024",
            "--crate-name=app",
            "--crate-type=bin",
            "--emit=dep-info,link",
            "-Cextra-filename=-audit",
            "--out-dir=out",
            "-L",
            "native=native",
            "-l",
            "static=audit_native",
        ]))
    };
    let run = || {
        let output = checked(
            &mut f.command(
                f.workspace
                    .join(format!("out/app-audit{}", std::env::consts::EXE_SUFFIX)),
            ),
        );
        String::from_utf8(output.stdout).unwrap().trim().to_owned()
    };
    native_archive(&f, 1);
    assert_eq!(decisions(&link(), "app"), ["CACHE MISS"]);
    assert_eq!(run(), "1");
    fs::remove_dir_all(f.workspace.join("out")).unwrap();
    let restored = link();
    assert_eq!(
        decisions(&restored, "app"),
        ["LOCAL HIT"],
        "{}",
        stderr(&restored)
    );
    assert_eq!(run(), "1");
    native_archive(&f, 2);
    fs::remove_dir_all(f.workspace.join("out")).unwrap();
    let relinked = link();
    assert_eq!(
        decisions(&relinked, "app"),
        ["CACHE MISS"],
        "{}",
        stderr(&relinked)
    );
    assert!(
        stderr(&relinked).contains("input changed"),
        "{}",
        stderr(&relinked)
    );
    assert_eq!(run(), "2");
}

#[test]
fn incremental_compiles_publish_only_from_scratch_sessions() {
    let mut f = Fixture::new(
        "pub fn value() -> u32 { 1 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.lock();
    let build = |f: &Fixture| {
        checked(
            f.local()
                .args(["cargo", "build", "--offline"])
                .env("CARGO_INCREMENTAL", "1"),
        )
    };
    let stored = |f: &Fixture| {
        events(f)
            .iter()
            .filter(|e| e.kind == "store" && e.detail.contains("library output"))
            .count()
    };
    build(&f);
    assert_eq!(stored(&f), 1);
    second_checkout(&mut f, "second checkout");
    let restored = build(&f);
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
    // No session existed here: the first edit compiles from scratch.
    fs::write(
        f.workspace.join("src/lib.rs"),
        "pub fn value() -> u32 { 2 }",
    )
    .unwrap();
    build(&f);
    assert_eq!(stored(&f), 2);
    // The next edit reuses that session and stays in this checkout.
    fs::write(
        f.workspace.join("src/lib.rs"),
        "pub fn value() -> u32 { 3 }",
    )
    .unwrap();
    build(&f);
    assert_eq!(stored(&f), 2);
    assert!(
        events(&f)
            .iter()
            .any(|e| e.kind == "not_stored" && e.detail.contains("reused an existing session"))
    );
    let binary = f.workspace.join(format!(
        "target/debug/fixture{}",
        std::env::consts::EXE_SUFFIX
    ));
    let output = checked(&mut f.command(binary));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "3");
}

#[test]
fn an_incremental_result_and_a_non_incremental_one_never_stand_in_for_each_other() {
    let mut f = Fixture::new(
        "pub fn value() -> u32 { 1 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.lock();
    let build = |f: &Fixture, incremental: &str| {
        checked(
            f.local()
                .args(["cargo", "build", "--offline"])
                .env("CARGO_INCREMENTAL", incremental),
        )
    };
    // A from-scratch incremental compile is stored ...
    build(&f, "1");
    // ... but a non-incremental build of the same sources elsewhere does not
    // restore it, and stores its own result.
    second_checkout(&mut f, "non-incremental checkout");
    let plain = build(&f, "0");
    assert!(
        !decisions(&plain, "fixture")
            .iter()
            .any(|d| d.contains("HIT")),
        "{}",
        stderr(&plain)
    );
    // Each kind restores its own kind.
    second_checkout(&mut f, "third checkout");
    assert_eq!(
        decisions(&build(&f, "0"), "fixture"),
        ["LOCAL HIT", "LOCAL HIT"]
    );
    second_checkout(&mut f, "fourth checkout");
    assert_eq!(
        decisions(&build(&f, "1"), "fixture"),
        ["LOCAL HIT", "LOCAL HIT"]
    );
    // The other way round, on sources neither kind has built: a plain result
    // stored first is not restored into an incremental build.
    second_checkout(&mut f, "fifth checkout");
    fs::write(
        f.workspace.join("src/lib.rs"),
        "pub fn value() -> u32 { 2 }",
    )
    .unwrap();
    let plain = build(&f, "0");
    let stored = decisions(&plain, "fixture");
    assert!(
        !stored.is_empty() && stored.iter().all(|d| d == "CACHE MISS"),
        "the plain build must compile and store the new sources: {}",
        stderr(&plain)
    );
    second_checkout(&mut f, "sixth checkout");
    let incremental = build(&f, "1");
    let restored = decisions(&incremental, "fixture");
    assert!(
        !restored.is_empty() && !restored.iter().any(|d| d.contains("HIT")),
        "{}",
        stderr(&incremental)
    );
}

/// Cargo builds only its local units incremental, so an incremental build's
/// dependencies are the same compiles as a non-incremental build's. Turned on
/// by either of Cargo's switches (`CARGO_INCREMENTAL`, or build.incremental
/// as `CARGO_BUILD_INCREMENTAL`), the build restores them; its own crate,
/// compiled with `-C incremental=`, stays keyed apart.
#[cfg(unix)]
#[test]
fn an_incremental_build_restores_its_dependencies_whichever_switch_turns_it_on() {
    let mut f = Fixture::new("", "fn main() { println!(\"{}\", dep::value()); }");
    depend_on_registry_package(&f);
    f.lock();
    // Unpack the package into Cargo's home before the measured builds, as a
    // build host's prepare step does, so the first measured build does not
    // compile sources written moments before.
    checked(
        f.command("cargo")
            .args(["build", "--release", "--offline", "--target-dir"])
            .arg(f.temp.path().join("unpack-target")),
    );
    let build = |f: &Fixture, incremental: &[(&str, &str)]| {
        let mut command = f.local();
        command.args(["cargo", "build", "--release", "--offline"]);
        for (name, value) in incremental {
            command.env(name, value);
        }
        checked(&mut command)
    };
    let plain = build(&f, &[]);
    assert_eq!(
        decisions(&plain, "dep"),
        ["CACHE MISS"],
        "{}",
        stderr(&plain)
    );

    // build.incremental: the dependency is restored; the crate itself is
    // compiled incrementally, and no non-incremental result stands in for it.
    second_checkout(&mut f, "build.incremental checkout");
    let output = build(&f, &[("CARGO_BUILD_INCREMENTAL", "true")]);
    let log = stderr(&output);
    assert_eq!(decisions(&output, "dep"), ["LOCAL HIT"], "{log}");
    let own = decisions(&output, "fixture");
    assert!(
        !own.is_empty() && !own.iter().any(|d| d.contains("HIT")),
        "{log}"
    );
    let sessions = f.workspace.join("target/release/incremental");
    assert!(
        fs::read_dir(&sessions).is_ok_and(|mut entries| entries.next().is_some()),
        "no incremental session in {}: {log}",
        sessions.display()
    );
    assert_eq!(f.value("target"), "7");

    // CARGO_INCREMENTAL: the dependency again, and the crate's incremental
    // result from the build above, since both switches make the same compile.
    second_checkout(&mut f, "CARGO_INCREMENTAL checkout");
    let output = build(&f, &[("CARGO_INCREMENTAL", "1")]);
    let log = stderr(&output);
    assert_eq!(decisions(&output, "dep"), ["LOCAL HIT"], "{log}");
    assert_eq!(
        decisions(&output, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{log}"
    );
    assert_eq!(f.value("target"), "7");
}

#[test]
fn proc_macro_consumers_share_across_checkouts() {
    let mut f = Fixture::new(
        "pub fn value() -> u32 { derive::answer!() }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\nderive={path=\"derive\"}\n[workspace]\nmembers=[\"derive\"]\n",
            ),
            (
                "derive/Cargo.toml",
                "[package]\nname=\"derive\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[lib]\nproc-macro=true\n",
            ),
            // Like wit-bindgen: export the (empty) OUT_DIR and bake it in.
            (
                "derive/build.rs",
                "fn main() { println!(\"cargo:rustc-env=MACRO_DEBUG_DIR={}\", std::env::var(\"OUT_DIR\").unwrap()); }",
            ),
            (
                "derive/src/lib.rs",
                "use proc_macro::TokenStream;\nconst DEBUG: &str = env!(\"MACRO_DEBUG_DIR\");\n#[proc_macro]\npub fn answer(_: TokenStream) -> TokenStream {\n    if std::env::var_os(\"FIXTURE_MACRO_DEBUG\").is_some() { std::fs::write(std::path::Path::new(DEBUG).join(\"expanded.rs\"), \"42\").unwrap(); }\n    \"42u32\".parse().unwrap()\n}\n",
            ),
        ],
    );
    f.lock();
    f.build();
    second_checkout(&mut f, "second checkout");
    let restored = f.build();
    let log = stderr(&restored);
    assert_eq!(decisions(&restored, "derive"), ["LOCAL HIT"], "{log}");
    assert_eq!(
        decisions(&restored, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{log}"
    );
    assert!(log.contains("proc macros: derive"), "{log}");
    assert_eq!(f.value("target"), "42");
    // The substituted directory is real and writable for the macro.
    f.clean();
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("FIXTURE_MACRO_DEBUG", "1")
            .env("CARGO_INCREMENTAL", "0"),
    );
    assert_eq!(f.value("target"), "42");
}

#[test]
fn restore_replaces_an_executable_that_is_still_running() {
    let f = Fixture::new("", "");
    fs::write(
        f.workspace.join("src/app.rs"),
        "fn main() { if std::env::args().nth(1).is_some() { std::thread::sleep(std::time::Duration::from_secs(20)); } println!(\"ready\"); }",
    )
    .unwrap();
    let link = || {
        checked(f.local().arg(BELLOWS).args([
            "rustc",
            "src/app.rs",
            "--edition=2024",
            "--crate-name=app",
            "--crate-type=bin",
            "--emit=dep-info,link",
            "-Cextra-filename=-running",
            "--out-dir=out",
        ]))
    };
    assert_eq!(decisions(&link(), "app"), ["CACHE MISS"]);
    let binary = f
        .workspace
        .join(format!("out/app-running{}", std::env::consts::EXE_SUFFIX));
    // A test binary still executing (Windows locks its image) while Cargo
    // asks for the same unit again.
    let mut running = f.command(&binary).arg("wait").spawn().unwrap();
    std::thread::sleep(std::time::Duration::from_millis(300));
    let restored = link();
    assert_eq!(
        decisions(&restored, "app"),
        ["LOCAL HIT"],
        "{}",
        stderr(&restored)
    );
    let output = checked(&mut f.command(&binary));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "ready");
    running.kill().unwrap();
    let _ = running.wait();
}

/// PATH with `first` in front, and the inherited entries in reverse order:
/// the same programs, spelled as a different shell would.
fn shell_path(first: &Path) -> std::ffi::OsString {
    let mut entries: Vec<PathBuf> =
        std::env::split_paths(&std::env::var_os("PATH").unwrap()).collect();
    entries.reverse();
    entries.insert(0, first.to_owned());
    std::env::join_paths(entries).unwrap()
}

#[test]
fn the_same_compile_from_another_shell_is_a_hit() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let empty = f.temp.path().join("empty bin");
    fs::create_dir_all(&empty).unwrap();
    // rustup finds its toolchains through HOME outside Windows: the same
    // directory, spelled differently, is still another value.
    let home = match std::env::var_os("HOME") {
        Some(home) if !cfg!(windows) => Path::new(&home).join("."),
        _ => f.temp.path().to_owned(),
    };
    // A POSIX shell: HOME, LANG and LC_ALL set, its own PATH in front.
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("HOME", &home)
            .env("LANG", "C.UTF-8")
            .env("LC_ALL", "C.UTF-8")
            .env("TZ", "UTC")
            .env("PATH", shell_path(&empty)),
    );
    f.clean();
    // Another shell: none of them (HOME as inherited outside Windows), the
    // inherited PATH as it is.
    let mut other = f.local();
    if cfg!(windows) {
        other.env_remove("HOME");
    }
    let other = checked(
        other
            .args(["cargo", "build", "--release", "--offline"])
            .env_remove("LANG")
            .env_remove("LC_ALL")
            .env_remove("TZ"),
    );
    let log = stderr(&other);
    // A C compiler driver (the default on Linux and macOS) may find its own
    // tools through PATH, so there the linked binary keeps PATH in its key.
    let expected: &[&str] = if cfg!(windows) {
        &["LOCAL HIT", "LOCAL HIT"]
    } else {
        &["LOCAL HIT", "CACHE MISS"]
    };
    assert_eq!(decisions(&other, "fixture"), expected, "{log}");
    assert!(!log.contains("environment changed: HOME"), "{log}");
    assert_eq!(f.value("target"), "42");
}

/// Keys still follow the linker that PATH selects: the same lld-link found
/// through another directory shares results, a different one misses.
#[cfg(windows)]
#[test]
fn a_different_lld_link_on_path_misses() {
    let found = Command::new("where").arg("lld-link").output();
    let Some(lld) = found
        .ok()
        .and_then(|found| {
            String::from_utf8_lossy(&found.stdout)
                .lines()
                .next()
                .map(|line| PathBuf::from(line.trim()))
        })
        .filter(|path| path.is_file())
    else {
        // The only end-to-end proof that a different linker misses: CI must
        // not pass without running it.
        assert!(
            std::env::var_os("CI").is_none(),
            "lld-link is not on PATH, so the linker-on-PATH key is untested"
        );
        eprintln!("skipped: no lld-link on PATH");
        return;
    };
    let f = Fixture::new(
        "pub fn value() -> u32 { 7 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let build = |dir: &Path| {
        checked(
            f.local()
                .args(["cargo", "build", "--release", "--offline"])
                .env("RUSTFLAGS", "-Clinker-flavor=lld-link")
                .env("PATH", shell_path(dir)),
        )
    };
    let same = f.temp.path().join("same lld");
    let other = f.temp.path().join("other lld");
    for dir in [&same, &other] {
        fs::create_dir_all(dir).unwrap();
    }
    fs::copy(&lld, same.join("lld-link.exe")).unwrap();
    // The same program with trailing bytes: it still links, but it is not
    // the linker the cached binary was made with.
    let mut bytes = fs::read(&lld).unwrap();
    bytes.extend_from_slice(b"another build");
    fs::write(other.join("lld-link.exe"), bytes).unwrap();

    build(&same);
    f.clean();
    let empty = f.temp.path().join("empty");
    fs::create_dir_all(&empty).unwrap();
    let again = build(&empty);
    assert_eq!(
        decisions(&again, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{}",
        stderr(&again)
    );
    f.clean();
    let changed = build(&other);
    let log = stderr(&changed);
    assert_eq!(
        decisions(&changed, "fixture"),
        ["LOCAL HIT", "CACHE MISS"],
        "{log}"
    );
    assert!(log.contains("linker on PATH changed: lld-link"), "{log}");
    assert_eq!(f.value("target"), "7");
}

/// Build scripts may run any program and read any variable, so their runs
/// keep the shell in the key: unlike a compile, another PATH or LANG misses.
#[test]
fn a_build_script_run_misses_when_path_or_lang_change() {
    let f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]
name=\"fixture\"
version=\"0.1.0\"
edition=\"2024\"
build=\"build.rs\"
[workspace]
",
            ),
            (
                "build.rs",
                "fn main() {
    let out = std::env::var(\"OUT_DIR\").unwrap();
    std::fs::write(format!(\"{out}/generated.rs\"), \"pub fn value() -> u32 { 5 }\").unwrap();
}
",
            ),
        ],
    );
    f.lock();
    let script = || {
        events(&f)
            .into_iter()
            .filter(|e| e.crate_name == "build-script:fixture")
            .map(|e| e.kind)
            .collect::<Vec<_>>()
    };
    let empty = f.temp.path().join("empty bin");
    fs::create_dir_all(&empty).unwrap();
    let build = |path: Option<&Path>, lang: Option<&str>| {
        let mut command = f.local();
        command.args(["cargo", "build", "--release", "--offline"]);
        if let Some(path) = path {
            command.env("PATH", shell_path(path));
        }
        if let Some(lang) = lang {
            command.env("LANG", lang);
        }
        checked(&mut command);
        f.clean();
        script().len()
    };
    let first = build(None, None);
    assert_eq!(first, 2, "{:?}", script());
    // The same environment restores the run: no new miss.
    let again = build(None, None);
    assert_eq!(script()[first..again], ["l1_hit"], "{:?}", script());
    // Another PATH or LANG is another run.
    let moved = build(Some(&empty), None);
    assert_eq!(
        script()[again..moved].first().map(String::as_str),
        Some("miss")
    );
    // A value no CI image sets, so it is always a change.
    let relanged = build(Some(&empty), Some("bellows-test-lang"));
    assert_eq!(
        script()[moved..relanged].first().map(String::as_str),
        Some("miss")
    );
}

#[test]
fn profiles_with_identical_compiler_arguments_share_results() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let manifest = fs::read_to_string(f.workspace.join("Cargo.toml")).unwrap();
    fs::write(
        f.workspace.join("Cargo.toml"),
        format!("{manifest}[profile.fast]\ninherits=\"release\"\n"),
    )
    .unwrap();
    f.build();
    let fast = checked(
        f.local()
            .args(["cargo", "build", "--profile", "fast", "--offline"]),
    );
    assert_eq!(
        decisions(&fast, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{}",
        stderr(&fast)
    );
    let output = checked(&mut f.command(f.workspace.join(format!(
        "target/fast/fixture{}",
        std::env::consts::EXE_SUFFIX
    ))));
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn read_only_clients_restore_but_never_publish() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let read_only = || {
        checked(
            f.local()
                .args(["cargo", "build", "--release", "--offline"])
                .env("BELLOWS_READ_ONLY", "1"),
        )
    };
    read_only();
    assert!(!events(&f).iter().any(|e| e.kind == "store"));
    f.clean();
    let still_cold = read_only();
    assert!(
        !stderr(&still_cold).contains("HIT"),
        "{}",
        stderr(&still_cold)
    );
    f.clean();
    f.build();
    f.clean();
    let restored = read_only();
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
    assert_eq!(f.value("target"), "42");
}

#[test]
fn build_script_runs_are_restored_and_track_declared_inputs() {
    let mut f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
            ),
            ("data.txt", "7"),
            (
                "build.rs",
                "fn main() {\n    println!(\"cargo:rerun-if-changed=data.txt\");\n    let value = std::fs::read_to_string(\"data.txt\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{out}/generated.rs\"), format!(\"pub fn value() -> u32 {{ {} }}\", value.trim())).unwrap();\n    println!(\"cargo:rustc-cfg=generated\");\n    // Restored directives become later rustc arguments; spelled differently,\n    // they would split every dependent's cache key (Windows verbatim paths).\n    println!(\"cargo:rustc-link-search=native={out}\");\n    println!(\"cargo:rustc-link-search=native={}\", std::env::var(\"CARGO_MANIFEST_DIR\").unwrap());\n}\n",
            ),
        ],
    );
    f.lock();
    let script = |f: &Fixture| {
        events(f)
            .into_iter()
            .filter(|e| e.crate_name == "build-script:fixture")
            .map(|e| e.kind)
            .collect::<Vec<_>>()
    };
    f.build();
    assert_eq!(script(&f), ["miss", "store"]);
    assert_eq!(f.value("target"), "7");
    second_checkout(&mut f, "second checkout");
    let restored = f.build();
    let log = stderr(&restored);
    assert_eq!(script(&f), ["miss", "store", "l1_hit"], "{log}");
    assert_eq!(
        decisions(&restored, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{log}"
    );
    assert_eq!(f.value("target"), "7");
    // A declared input changes: the script runs again and so does the crate.
    fs::write(f.workspace.join("data.txt"), "9").unwrap();
    f.build();
    // The rerun starts over the restored OUT_DIR, so it stays local.
    assert_eq!(
        script(&f),
        ["miss", "store", "l1_hit", "miss", "not_stored"]
    );
    assert_eq!(f.value("target"), "9");
    // Plain Cargo in the same target directory still runs the real script.
    fs::write(f.workspace.join("data.txt"), "11").unwrap();
    checked(f.command("cargo").args(["build", "--release", "--offline"]));
    assert_eq!(f.value("target"), "11");
}

/// A fixture whose build script reports how many entries `notes/` holds,
/// declaring the directory (or nothing at all, which makes the whole package
/// its input).
fn notes_fixture(declare: bool) -> Fixture {
    let f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let rerun = if declare {
        "    println!(\"cargo:rerun-if-changed=notes\");\n"
    } else {
        ""
    };
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
            ),
            (
                "build.rs",
                &format!(
                    "fn main() {{\n{rerun}    let count = std::fs::read_dir(\"notes\").unwrap().count();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{{out}}/generated.rs\"), format!(\"pub fn value() -> usize {{{{ {{count}} }}}}\")).unwrap();\n}}\n"
                ),
            ),
        ],
    );
    fs::create_dir_all(f.workspace.join("notes")).unwrap();
    f.lock();
    f
}

/// Build a fresh checkout after `change`; the script's value and its cache
/// decision there.
fn notes_checkout(f: &mut Fixture, name: &str, change: impl FnOnce(&Path)) -> (String, String) {
    second_checkout(f, name);
    change(&f.workspace.join("notes"));
    let before = events(f).len();
    f.build();
    let decision = events(f)[before..]
        .iter()
        .filter(|e| e.crate_name == "build-script:fixture")
        .map(|e| e.kind.clone())
        .next()
        .expect("a build-script decision");
    (f.value("target"), decision)
}

#[test]
fn build_script_directory_inputs_track_added_removed_and_renamed_files() {
    let mut f = notes_fixture(true);
    // Recorded with an empty watched directory, as manifold-net-protocol's
    // protocol-bumps/ once was.
    f.build();
    assert_eq!(f.value("target"), "0");
    let add = |notes: &Path| fs::write(notes.join("a.toml"), "").unwrap();
    assert_eq!(
        notes_checkout(&mut f, "added", add),
        ("1".into(), "miss".into())
    );
    let rename = |notes: &Path| fs::rename(notes.join("a.toml"), notes.join("b.toml")).unwrap();
    assert_eq!(
        notes_checkout(&mut f, "renamed", rename),
        ("1".into(), "miss".into())
    );
    let add_c = |notes: &Path| fs::write(notes.join("c.toml"), "").unwrap();
    assert_eq!(
        notes_checkout(&mut f, "two", add_c),
        ("2".into(), "miss".into())
    );
    let remove = |notes: &Path| fs::remove_file(notes.join("b.toml")).unwrap();
    assert_eq!(
        notes_checkout(&mut f, "removed", remove),
        ("1".into(), "miss".into())
    );
    let nested = |notes: &Path| fs::create_dir(notes.join("drafts")).unwrap();
    assert_eq!(
        notes_checkout(&mut f, "nested", nested),
        ("2".into(), "miss".into())
    );
    // An unchanged directory is still a hit.
    assert_eq!(
        notes_checkout(&mut f, "same", |_| ()),
        ("2".into(), "l1_hit".into())
    );
}

#[test]
fn build_scripts_without_declared_inputs_track_new_package_files() {
    let mut f = notes_fixture(false);
    f.build();
    assert_eq!(f.value("target"), "0");
    let add = |notes: &Path| fs::write(notes.join("a.toml"), "").unwrap();
    assert_eq!(
        notes_checkout(&mut f, "added", add),
        ("1".into(), "miss".into())
    );
    assert_eq!(
        notes_checkout(&mut f, "same", |_| ()),
        ("1".into(), "l1_hit".into())
    );
}

#[test]
fn repeated_builds_stay_cargo_no_ops_after_compiles_and_restores() {
    let mut f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            // A build-dependency compiled in the same build: Cargo compares
            // its rlib's mtime with the build-script executable's.
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[build-dependencies]\nhelper={path=\"helper\"}\n[workspace]\nmembers=[\"helper\"]\n",
            ),
            (
                "helper/Cargo.toml",
                "[package]\nname=\"helper\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
            ),
            ("helper/src/lib.rs", "pub fn value() -> u32 { 5 }"),
            (
                "build.rs",
                "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); let out = std::env::var(\"OUT_DIR\").unwrap(); std::fs::write(format!(\"{out}/generated.rs\"), format!(\"pub fn value() -> u32 {{ {} }}\", helper::value())).unwrap(); }",
            ),
        ],
    );
    f.lock();
    // An installed Bellows is usually older than anything it builds; a
    // launcher that inherited its mtime made Cargo rebuild every dependent.
    let aged = f
        .temp
        .path()
        .join(format!("bellows-aged{}", std::env::consts::EXE_SUFFIX));
    fs::copy(BELLOWS, &aged).unwrap();
    fs::File::options()
        .write(true)
        .open(&aged)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(3600))
        .unwrap();
    let build = |f: &Fixture| {
        checked(
            f.command(&aged)
                .args(["local", "--cache-dir"])
                .arg(&f.cache)
                .args(["--", "cargo", "build", "--release", "--offline"]),
        )
    };
    let decisions_so_far = |f: &Fixture| {
        events(f)
            .iter()
            .filter(|e| matches!(e.kind.as_str(), "hit" | "l1_hit" | "miss" | "bypass"))
            .count()
    };
    build(&f);
    let after_compile = decisions_so_far(&f);
    let noop = build(&f);
    assert!(
        stderr(&noop).contains("0 reused · 0 rebuilt"),
        "{}",
        stderr(&noop)
    );
    assert_eq!(decisions_so_far(&f), after_compile);
    // The same holds after every unit was restored in another checkout.
    second_checkout(&mut f, "second checkout");
    build(&f);
    let after_restore = decisions_so_far(&f);
    let noop = build(&f);
    assert!(
        stderr(&noop).contains("0 reused · 0 rebuilt"),
        "{}",
        stderr(&noop)
    );
    assert_eq!(decisions_so_far(&f), after_restore);
    assert_eq!(f.value("target"), "5");
}

#[test]
fn diagnostics_show_real_paths_for_snapshot_tests() {
    let f = Fixture::new("", "");
    let source = f.workspace.join("ui/warn.rs");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, "fn main() { let unused = 1; }").unwrap();
    let compile = |path: &std::path::Path| {
        f.local()
            .arg(BELLOWS)
            .arg("rustc")
            .arg(path)
            .args([
                "--edition=2024",
                "--crate-name=warn",
                "--crate-type=bin",
                "--emit=dep-info,link",
                "-Cextra-filename=-ui",
                "--out-dir=out",
            ])
            .output()
            .unwrap()
    };
    // trybuild compiles files by absolute path and snapshots the messages.
    let expected = format!("{}", source.display());
    for attempt in ["miss", "hit"] {
        let output = compile(&source);
        let log = stderr(&output);
        assert!(output.status.success(), "{log}");
        assert!(log.contains(&expected), "{attempt}: {log}");
        assert!(!names_a_virtual_root(&log), "{attempt}: {log}");
        fs::remove_dir_all(f.workspace.join("out")).unwrap();
    }
    let failing = f.workspace.join("ui/fail.rs");
    fs::write(&failing, "fn main() { let x: u32 = \"no\"; }").unwrap();
    let output = compile(&failing);
    assert!(!output.status.success());
    let log = stderr(&output);
    assert!(log.contains(&format!("{}", failing.display())), "{log}");
    assert!(!names_a_virtual_root(&log), "{log}");
}

#[test]
fn repeated_clippy_runs_stay_no_ops_with_intact_dependency_info() {
    let f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
            ),
            (
                "build.rs",
                "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); let out = std::env::var(\"OUT_DIR\").unwrap(); std::fs::write(format!(\"{out}/generated.rs\"), \"pub fn value() -> u32 { 5 }\").unwrap(); }",
            ),
        ],
    );
    f.lock();
    let clippy = || {
        checked(
            f.local()
                .args(["cargo", "clippy", "--all-targets", "--offline"]),
        )
    };
    clippy();
    let noop = clippy();
    assert!(
        stderr(&noop).contains("0 reused · 0 rebuilt"),
        "{}",
        stderr(&noop)
    );
    let build = f.workspace.join("target/debug/build");
    for entry in fs::read_dir(build).unwrap() {
        for file in fs::read_dir(entry.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            if path.extension().is_some_and(|ext| ext == "d") {
                let text = fs::read_to_string(&path).unwrap();
                for line in text.lines().filter(|l| l.starts_with("# env-dep:")) {
                    assert!(
                        line.starts_with("# env-dep:CLIPPY")
                            || line.starts_with("# env-dep:OUT_DIR"),
                        "{}: {line}",
                        path.display()
                    );
                }
            }
        }
    }
}

#[test]
fn diagnostics_quote_restored_dependency_sources_like_plain_cargo() {
    let f = Fixture::new("", "");
    // Like trybuild: a separate package (compiled from its own directory as
    // a path dependency) whose bound is quoted in a consumer's error.
    write_files(
        &f.workspace,
        &[
            (
                "engine/Cargo.toml",
                "[package]\nname=\"engine\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n",
            ),
            (
                "engine/src/lib.rs",
                "pub struct Server;\npub trait Side {}\nimpl Side for Server {}\npub fn register<S: Side>() {}\n",
            ),
            (
                "ui/Cargo.toml",
                "[package]\nname=\"ui\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\nengine={path=\"../engine\"}\n[workspace]\n",
            ),
            (
                "ui/src/lib.rs",
                "pub fn wrong() { engine::register::<u8>(); }\n",
            ),
        ],
    );
    let manifest = |f: &Fixture| f.workspace.join("ui/Cargo.toml");
    let bellows = |f: &Fixture| {
        f.local()
            .args(["cargo", "build", "--offline", "--manifest-path"])
            .arg(manifest(f))
            .env("CARGO_TARGET_DIR", f.workspace.join("target"))
            .output()
            .unwrap()
    };
    let diagnostic = |output: &Output| {
        let text = stderr(output);
        let start = text.find("error[E0277]").expect(&text);
        let end = text[start..]
            .find("\n\n")
            .map_or(text.len(), |end| start + end);
        text[start..end].to_owned()
    };
    assert!(!bellows(&f).status.success());
    // Restore the dependency into a clean target. (Across checkouts Cargo
    // itself gives an out-of-workspace path dependency a different
    // `-C metadata`, so it is rebuilt there.)
    f.clean();
    let cached = bellows(&f);
    let log = stderr(&cached);
    assert_eq!(decisions(&cached, "engine"), ["LOCAL HIT"], "{log}");
    let plain = f
        .command("cargo")
        .args(["build", "--offline", "--manifest-path"])
        .arg(manifest(&f))
        .env("CARGO_TARGET_DIR", f.workspace.join("plain-target"))
        .output()
        .unwrap();
    assert_eq!(diagnostic(&cached), diagnostic(&plain));
    assert!(
        diagnostic(&cached).contains("pub fn register<S: Side>()"),
        "{log}"
    );
    assert!(!names_a_virtual_root(&log), "{log}");
}

#[test]
fn diagnostics_quote_checkout_sources_from_a_project_outside_the_checkout() {
    // Like trybuild with a target directory outside the checkout: Cargo runs
    // the consumer from a generated project there, but its crate root and the
    // path dependency it quotes live in the checkout.
    let f = Fixture::new("", "");
    write_files(
        &f.workspace,
        &[
            (
                "engine/Cargo.toml",
                "[package]\nname=\"engine\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[workspace]\n",
            ),
            (
                "engine/src/lib.rs",
                "pub struct Server;\npub trait Side {}\nimpl Side for Server {}\npub fn register<S: Side>() {}\n",
            ),
            (
                "ui/wrong.rs",
                "pub fn wrong() { engine::register::<u8>(); }\n",
            ),
        ],
    );
    let outside = f.temp.path().join("target outside/tests/trybuild/ui");
    let path = |p: &std::path::Path| p.display().to_string().replace('\\', "/");
    write_files(
        &outside,
        &[(
            "Cargo.toml",
            &format!(
                "[package]\nname=\"ui\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[lib]\npath=\"{}\"\n[dependencies]\nengine={{path=\"{}\"}}\n[workspace]\n",
                path(&f.workspace.join("ui/wrong.rs")),
                path(&f.workspace.join("engine")),
            ),
        )],
    );
    let build = |command: &mut Command, target: &str| {
        command
            .args(["build", "--offline", "--manifest-path"])
            .arg(outside.join("Cargo.toml"))
            .env("CARGO_TARGET_DIR", f.temp.path().join(target))
            .output()
            .unwrap()
    };
    let diagnostic = |output: &Output| {
        let text = stderr(output);
        let start = text.find("error[E0277]").expect(&text);
        let end = text[start..]
            .find("\n\n")
            .map_or(text.len(), |end| start + end);
        text[start..end].to_owned()
    };
    let bellows = build(f.local().arg("cargo"), "target outside");
    let plain = build(&mut f.command("cargo"), "plain target");
    let log = stderr(&bellows);
    assert_eq!(diagnostic(&bellows), diagnostic(&plain), "{log}");
    assert!(
        diagnostic(&bellows).contains("pub fn register<S: Side>()"),
        "{log}"
    );
    assert!(
        !names_a_virtual_root(&log) && !log.contains("trybuild/ui/engine"),
        "{log}"
    );
}

#[test]
fn sessions_launched_from_subdirectories_never_share_another_checkouts_inputs() {
    // Like manifold-mod-macros: a build script bakes the absolute path of a
    // sibling data tree (its WIT files), and the macro reads that path while
    // expanding. A session launched from a crate subdirectory must still
    // treat the whole git checkout as this checkout.
    let mut f = Fixture::new(
        "pub fn value() -> &'static str { macros::data!() }",
        "fn main() { println!(\"{}\", fixture::value().trim()); }",
    );
    write_files(
        &f.workspace,
        &[
            (".git/HEAD", "ref: refs/heads/main\n"),
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n[dependencies]\nmacros={path=\"macros\"}\n[workspace]\nmembers=[\"macros\"]\n",
            ),
            (
                "macros/Cargo.toml",
                "[package]\nname=\"macros\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[lib]\nproc-macro=true\n",
            ),
            (
                "macros/build.rs",
                "fn main() {\n    let data = std::path::Path::new(\"../data\").canonicalize().unwrap().join(\"value.txt\");\n    println!(\"cargo:rerun-if-changed=../data\");\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{out}/paths.rs\"), format!(\"const DATA: &str = {:?};\", data.display().to_string())).unwrap();\n}\n",
            ),
            (
                "macros/src/lib.rs",
                "use proc_macro::TokenStream;\ninclude!(concat!(env!(\"OUT_DIR\"), \"/paths.rs\"));\n#[proc_macro]\npub fn data(_: TokenStream) -> TokenStream { format!(\"include_str!({DATA:?})\").parse().unwrap() }\n",
            ),
            ("data/value.txt", "one"),
            ("sub/README", "launch directory"),
        ],
    );
    f.lock();
    let build = |f: &Fixture| {
        let mut command = f.local();
        command
            .args([
                "cargo",
                "build",
                "--release",
                "--offline",
                "--manifest-path",
            ])
            .arg(f.workspace.join("Cargo.toml"))
            .current_dir(f.workspace.join("sub"));
        checked(&mut command)
    };
    build(&f);
    assert_eq!(f.value("target"), "one");
    second_checkout(&mut f, "second checkout");
    fs::write(f.workspace.join("data/value.txt"), "two").unwrap();
    build(&f);
    assert_eq!(f.value("target"), "two");
    // A changed input in this checkout invalidates every dependent result.
    fs::write(f.workspace.join("data/value.txt"), "three").unwrap();
    build(&f);
    assert_eq!(f.value("target"), "three");
}

#[test]
fn collection_dry_runs_change_nothing_and_reuse_is_journaled() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let gc = |flags: &[&str]| -> Value {
        let output = checked(
            f.command(BELLOWS)
                .args(["gc", "--local", "--cache-dir"])
                .arg(&f.cache)
                .args(flags)
                .arg("--json"),
        );
        serde_json::from_slice(&output.stdout).unwrap()
    };
    f.build();
    let published = gc(&["--max-mb", "0", "--dry-run"]);
    assert_eq!(published["dry_run"], true);
    assert!(published["records"].as_u64().unwrap() >= 2, "{published}");
    assert_eq!(
        published["records_evicted"], published["records"],
        "{published}"
    );
    let publications = published["journal_entries"].as_u64().unwrap();
    assert!(publications >= 2, "{published}");

    // The dry run removed nothing: a clean build is restored, and each reuse
    // is recorded for least-recently-used collection.
    f.clean();
    let restored = f.build();
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
    let reused = gc(&["--max-mb", "0", "--dry-run"]);
    assert_eq!(
        reused["journal_entries"].as_u64().unwrap(),
        publications,
        "a reuse refreshes an existing entry: {reused}"
    );
    assert!(
        reused["breakdown"]
            .as_array()
            .unwrap()
            .iter()
            .any(|bucket| bucket["group"] == "kind" && bucket["label"] == "executable"),
        "{reused}"
    );

    // An executable budget of zero plans to evict the binary alone, however
    // generous the overall budget, and keeps the library it links.
    let executables = gc(&[
        "--max-mb",
        "100000",
        "--max-executable-mb",
        "0",
        "--dry-run",
    ]);
    assert_eq!(executables["records_evicted"], 1, "{executables}");
    assert_eq!(
        executables["max_executable_bytes"], 0,
        "the collection applied the executable budget: {executables}"
    );
    assert!(
        executables["breakdown"]
            .as_array()
            .unwrap()
            .iter()
            .any(|bucket| {
                bucket["group"] == "kind"
                    && bucket["label"] == "executable"
                    && bucket["evicted_records"] == 1
            }),
        "{executables}"
    );

    // Within budget nothing is evicted; at zero every record goes, and the
    // next build recompiles correctly.
    let kept = gc(&["--max-mb", "100000"]);
    assert_eq!(kept["records_evicted"], 0, "{kept}");
    let collected = gc(&["--max-mb", "0"]);
    assert_eq!(
        collected["records_evicted"], collected["records"],
        "{collected}"
    );
    f.clean();
    let rebuilt = f.build();
    assert!(!stderr(&rebuilt).contains("HIT"), "{}", stderr(&rebuilt));
    assert_eq!(f.value("target"), "42");
}

#[test]
fn has_lists_what_the_local_store_holds_and_events_name_their_unit() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.build();
    let recorded = events(&f);
    let wrapped = recorded
        .iter()
        .filter(|event| event.crate_name == "fixture")
        .collect::<Vec<_>>();
    assert!(!wrapped.is_empty());
    // Every event of a wrapped compile names its unit: the hash in the
    // library's file name under target/release/deps. Cargo gives an MSVC
    // executable no `-C extra-filename`, so there only the library's do.
    if !cfg!(all(windows, target_env = "msvc")) {
        assert!(
            wrapped.iter().all(|event| event.unit_hash.is_some()),
            "{wrapped:#?}"
        );
    }
    let library_hashes = fs::read_dir(f.workspace.join("target/release/deps"))
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            let stem = name.strip_prefix("libfixture-")?;
            Some(stem.strip_suffix(".rlib")?.to_owned())
        })
        .collect::<Vec<_>>();
    assert_eq!(library_hashes.len(), 1, "{library_hashes:?}");
    assert!(
        wrapped
            .iter()
            .any(|event| event.unit_hash.as_deref() == Some(library_hashes[0].as_str()))
    );
    // And every hash names the unit's fingerprint folder on this toolchain.
    for (event, hash) in wrapped
        .iter()
        .filter_map(|event| Some((event, event.unit_hash.as_deref()?)))
    {
        let folder = f
            .workspace
            .join(format!("target/release/.fingerprint/fixture-{hash}"));
        assert!(folder.is_dir(), "no {} for {event:#?}", folder.display());
    }
    // Session events carry none.
    assert!(
        recorded
            .iter()
            .filter(|event| event.crate_name == "build")
            .all(|event| event.unit_hash.is_none())
    );

    let keys = wrapped
        .iter()
        .filter(|event| event.kind == "store")
        .filter_map(|event| {
            Some(format!(
                "{}:{}",
                event.static_key.as_ref()?,
                event.action_key.as_ref()?
            ))
        })
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 2, "{wrapped:#?}");
    let absent = format!("{}:{}", "0".repeat(64), "1".repeat(64));
    let journal = f
        .cache
        .join(format!("store-v{PROTOCOL_VERSION}"))
        .join("access")
        .join("journal.log");
    let journal_before = fs::read(&journal).unwrap();
    let has = |keys: &[&str]| -> Vec<String> {
        let output = checked(
            f.command(BELLOWS)
                .args(["has", "--local", "--cache-dir"])
                .arg(&f.cache)
                .args(keys),
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .lines()
            .map(str::to_owned)
            .collect()
    };
    assert_eq!(
        has(&[&absent, &keys[1], &keys[0]]),
        [keys[1].clone(), keys[0].clone()]
    );
    assert!(has(&[&absent]).is_empty());
    // The wrappers' BELLOWS_LOCAL_ONLY=1 without --local answers for the
    // same store: the state directory `bellows local` gave them.
    let wrapper_side = checked(
        f.command(BELLOWS)
            .env("BELLOWS_LOCAL_ONLY", "1")
            .env("BELLOWS_STATE_DIR", &f.cache)
            .args(["has", &keys[0], &absent]),
    );
    assert_eq!(
        String::from_utf8(wrapper_side.stdout).unwrap(),
        format!("{}\n", keys[0])
    );
    assert_eq!(
        fs::read(&journal).unwrap(),
        journal_before,
        "asking recorded a use"
    );

    // A bare action key is a usage error, exit 2, whatever the store holds.
    let action_key = keys[0].split_once(':').unwrap().1;
    let bare = f
        .command(BELLOWS)
        .args(["has", "--local", "--cache-dir"])
        .arg(&f.cache)
        .arg(action_key)
        .output()
        .unwrap();
    assert_eq!(bare.status.code(), Some(2), "{}", stderr(&bare));
    assert!(stderr(&bare).contains("<static_key>:<action_key>"));
    assert!(bare.stdout.is_empty());

    // After a collection evicts everything, nothing is held, and that is not
    // an error.
    checked(
        f.command(BELLOWS)
            .args(["gc", "--local", "--cache-dir"])
            .arg(&f.cache)
            .args(["--max-mb", "0"]),
    );
    assert!(has(&[&keys[0], &keys[1]]).is_empty());
}

/// A process killed when the test ends, pass or fail.
struct Killed(std::process::Child);

impl Drop for Killed {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// `bellowsd`, built beside `bellows` by `cargo test --workspace` (as CI and
/// the build host run it), serving `data` on a free port.
fn start_bellowsd(data: &Path) -> (Killed, String) {
    use std::net::{TcpListener, TcpStream};
    let program =
        Path::new(BELLOWS).with_file_name(format!("bellowsd{}", std::env::consts::EXE_SUFFIX));
    assert!(
        program.is_file(),
        "{} is not built: run the tests with `cargo test --workspace`",
        program.display()
    );
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let daemon = Killed(
        Command::new(program)
            .args(["--listen", &format!("127.0.0.1:{port}")])
            .arg("--data-dir")
            .arg(data)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap(),
    );
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(
            std::time::Instant::now() < deadline,
            "bellowsd never listened"
        );
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    (daemon, format!("http://127.0.0.1:{port}"))
}

/// A server that answers every request, read whole, with `status` and no
/// body: a bellowsd from before `/v1/held-actions`.
fn answer_every_request_with(status: &'static str) -> String {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let mut request = Vec::new();
            let mut chunk = [0u8; 4096];
            loop {
                let Ok(read) = stream.read(&mut chunk) else {
                    break;
                };
                if read == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..read]);
                let text = String::from_utf8_lossy(&request);
                if let Some(end) = text.find("\r\n\r\n") {
                    let length = text[..end]
                        .lines()
                        .find_map(|line| {
                            let (name, value) = line.split_once(':')?;
                            name.eq_ignore_ascii_case("content-length")
                                .then(|| value.trim().parse::<usize>().ok())
                                .flatten()
                        })
                        .unwrap_or(0);
                    if request.len() >= end + 4 + length {
                        break;
                    }
                }
            }
            let _ = write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    format!("http://127.0.0.1:{port}")
}

/// `bellows has` against a real bellowsd: a build through the server stores
/// its results there, and with L1 off `has` asks the server, which lists them
/// in the order given and leaves out an absent pair. With L1 on but empty,
/// the server answers for what L1 lacks. A server without the endpoint (404
/// or 405) is an error that names the upgrade, never an empty answer.
#[test]
fn has_asks_a_real_server_and_names_one_that_cannot_answer() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let (_daemon, server) = start_bellowsd(&f.temp.path().join("server"));
    let events = f.temp.path().join("events.jsonl");
    checked(
        f.command(BELLOWS)
            .env("BELLOWS_L1", "0")
            .env("BELLOWS_STATE_DIR", f.temp.path().join("state"))
            .env("BELLOWS_EVENT_LOG", &events)
            .args([
                "run",
                "--server",
                &server,
                "--",
                "cargo",
                "build",
                "--release",
                "--offline",
            ]),
    );
    let keys = fs::read_to_string(&events)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str::<bellows_core::Event>(line).unwrap())
        .filter(|event| event.crate_name == "fixture" && event.kind == "store")
        .filter_map(|event| Some(format!("{}:{}", event.static_key?, event.action_key?)))
        .collect::<Vec<_>>();
    assert_eq!(keys.len(), 2, "{keys:?}");
    let absent = format!("{}:{}", "0".repeat(64), "1".repeat(64));
    let has = |l1: &str, url: &str| {
        f.command(BELLOWS)
            .env("BELLOWS_L1", l1)
            .env("BELLOWS_STATE_DIR", f.temp.path().join("empty-state"))
            .args(["has", "--server", url, &keys[1], &absent, &keys[0]])
            .output()
            .unwrap()
    };
    let expected = format!("{}\n{}\n", keys[1], keys[0]);
    for l1 in ["0", "1"] {
        let answer = has(l1, &server);
        assert!(answer.status.success(), "{}", stderr(&answer));
        assert_eq!(
            String::from_utf8(answer.stdout).unwrap(),
            expected,
            "BELLOWS_L1={l1}"
        );
    }
    for status in ["404 Not Found", "405 Method Not Allowed"] {
        let old = has("0", &answer_every_request_with(status));
        assert!(!old.status.success(), "{status}");
        assert!(old.stdout.is_empty(), "{status}");
        assert!(
            stderr(&old).contains("does not answer /v1/held-actions: upgrade bellowsd"),
            "{}",
            stderr(&old)
        );
    }
}

/// The file names of what the local store recorded for `event`'s action.
fn stored_outputs(f: &Fixture, event: &bellows_core::Event) -> Vec<String> {
    let static_key = event.static_key.as_deref().unwrap();
    let record = f
        .cache
        .join(format!("store-v{PROTOCOL_VERSION}"))
        .join("actions")
        .join(&static_key[..2])
        .join(format!("{static_key}.json"));
    let index: Value = serde_json::from_slice(&fs::read(&record).unwrap()).unwrap();
    index["candidates"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|candidate| candidate["action_key"].as_str() == event.action_key.as_deref())
        .flat_map(|candidate| candidate["artifacts"].as_array().unwrap().iter())
        .map(|artifact| artifact["file_name"].as_str().unwrap().to_owned())
        .collect()
}

/// Cargo gives a local cdylib no `-C extra-filename` (its output has no hash),
/// so its events carry no unit hash. The binary beside it carries one that
/// names its fingerprint folder, except on MSVC, where Cargo gives a local
/// executable no extra-filename either. (The binary has a name of its own:
/// on MSVC an unhashed `fixture.dll` and `fixture.exe` would both write
/// `fixture.pdb`.)
#[test]
fn a_local_cdylib_s_events_carry_no_unit_hash() {
    let f = Fixture::new(
        "#[unsafe(no_mangle)] pub extern \"C\" fn value() -> u32 { 42 }",
        "fn main() {}",
    );
    fs::write(
        f.workspace.join("Cargo.toml"),
        "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\n\
         [lib]\ncrate-type=[\"cdylib\"]\n\
         [[bin]]\nname=\"fixture-bin\"\npath=\"src/main.rs\"\n[workspace]\n",
    )
    .unwrap();
    f.build();
    let release = f.workspace.join("target/release");
    let library = format!(
        "{}fixture{}",
        std::env::consts::DLL_PREFIX,
        std::env::consts::DLL_SUFFIX
    );
    assert!(
        release.join("deps").join(&library).is_file(),
        "the cdylib's output {library} carries no hash"
    );
    let recorded = events(&f);
    let stored = |crate_name: &str| {
        recorded
            .iter()
            .filter(|event| event.crate_name == crate_name && event.kind == "store")
            .collect::<Vec<_>>()
    };
    let (cdylib, bin) = (stored("fixture"), stored("fixture_bin"));
    assert_eq!((cdylib.len(), bin.len()), (1, 1), "{recorded:#?}");
    assert!(
        stored_outputs(&f, cdylib[0]).contains(&library),
        "{:?}",
        stored_outputs(&f, cdylib[0])
    );
    assert_eq!(cdylib[0].unit_hash, None, "{:#?}", cdylib[0]);
    if cfg!(all(windows, target_env = "msvc")) {
        assert_eq!(bin[0].unit_hash, None, "{:#?}", bin[0]);
    } else {
        let hash = bin[0].unit_hash.as_deref().unwrap();
        let folder = release.join(format!(".fingerprint/fixture-{hash}"));
        assert!(folder.is_dir(), "no {}", folder.display());
    }
}

#[test]
fn a_server_lost_during_a_build_is_reported_once() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    // A server that answers the session's health check, then goes away (a
    // bellowsd restart mid-build).
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        use std::io::{Read, Write};
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0u8; 4096];
        let _ = stream.read(&mut request);
        stream
            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    let output = checked(f.command(BELLOWS).args([
        "run",
        "--server",
        &format!("http://127.0.0.1:{port}"),
        "--",
        "cargo",
        "build",
        "--release",
        "--offline",
    ]));
    server.join().unwrap();
    let text = stderr(&output);
    assert_eq!(
        text.matches("stopped answering during this build").count(),
        1,
        "one warning for the session: {text}"
    );
    assert_eq!(f.value("target"), "42");
}

#[test]
fn an_unreachable_server_is_reported_loudly_and_can_be_required() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let run = || {
        let mut command = f.command(BELLOWS);
        command.args([
            "run",
            "--server",
            "http://127.0.0.1:1",
            "--",
            "cargo",
            "build",
            "--release",
            "--offline",
        ]);
        command
    };
    let fallback = checked(&mut run());
    let text = stderr(&fallback);
    assert_eq!(
        text.matches("server unreachable").count(),
        2,
        "warned before and after the build: {text}"
    );
    assert_eq!(f.value("target"), "42");
    let required = run().env("BELLOWS_REQUIRE_SERVER", "1").output().unwrap();
    assert!(!required.status.success());
    assert!(stderr(&required).contains("BELLOWS_REQUIRE_SERVER"));
}

/// A compile whose input `src/value.rs` is rewritten from 42 to 43 by `edit`
/// (a shell command run once, after the real rustc has read the old content
/// and before Bellows hashes the inputs). Neither the edit nor any later build
/// may restore the artifact compiled from 42.
#[cfg(unix)]
fn assert_input_edited_during_the_compile_is_never_stored(edit: &str) {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new(
        "mod value; pub fn value() -> u32 { value::value() }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let value = f.workspace.join("src/value.rs");
    fs::write(&value, "pub fn value() -> u32 { 42 }").unwrap();
    let marker = f.temp.path().join("edit-once");
    fs::write(&marker, "").unwrap();
    let staged = f.temp.path().join("value-43.rs");
    fs::write(&staged, "pub fn value() -> u32 { 43 }").unwrap();
    let shim = f.temp.path().join("rustc-shim");
    let real = String::from_utf8(checked(Command::new("rustup").args(["which", "rustc"])).stdout)
        .unwrap()
        .trim()
        .to_owned();
    fs::write(
        &shim,
        format!(
            "#!/bin/sh\n\"{real}\" \"$@\"\nstatus=$?\n\
             case \" $* \" in *\" --crate-name fixture \"*\"--crate-type lib\"*)\n\
             if [ -e \"{marker}\" ]; then rm \"{marker}\"; sleep 1; \
             STAGED=\"{staged}\" VALUE=\"{value}\"; {edit}; fi ;;\nesac\nexit $status\n",
            marker = marker.display(),
            staged = staged.display(),
            value = value.display(),
        ),
    )
    .unwrap();
    fs::set_permissions(&shim, fs::Permissions::from_mode(0o755)).unwrap();
    let build = || {
        checked(
            f.local()
                .env("RUSTC", &shim)
                .args(["cargo", "build", "--release", "--offline"]),
        )
    };
    let first = build();
    assert!(!marker.exists(), "the shim never edited value.rs");
    assert_eq!(
        fs::read_to_string(&value).unwrap(),
        "pub fn value() -> u32 { 43 }"
    );
    assert!(
        stderr(&first).contains("changed during the compile"),
        "{}",
        stderr(&first)
    );
    // Rebuild until cargo has compiled the library again (an edit that keeps
    // an old modification time does not make cargo's own record stale).
    fs::remove_dir_all(f.workspace.join("target")).unwrap();
    let second = build();
    assert!(
        !stderr(&second).contains("LOCAL HIT fixture"),
        "{}",
        stderr(&second)
    );
    assert_eq!(f.value("target"), "43");
}

/// An input that changes while rustc runs (an editor save, or a `git checkout`
/// into the same worktree) must never be recorded with the artifact compiled
/// from its earlier content: the next build of the new content would restore
/// the old code (Manifold #722 bisect, a stale `manifold_mod_types`).
#[cfg(unix)]
#[test]
fn an_input_edited_during_the_compile_is_never_stored() {
    assert_input_edited_during_the_compile_is_never_stored("cat \"$STAGED\" > \"$VALUE\"");
}

/// The same when the replacement keeps an older modification time (`cp -p`,
/// `rsync -t`, archive extraction): the change time still moves.
#[cfg(unix)]
#[test]
fn an_input_replaced_with_an_old_modification_time_is_never_stored() {
    assert_input_edited_during_the_compile_is_never_stored(
        "touch -d '2001-01-01' \"$STAGED\"; cp -p \"$STAGED\" \"$VALUE\"",
    );
}

/// The build-script counterpart of `an_input_edited_during_the_compile_is_never_stored`:
/// a declared input rewritten while the script runs must not be recorded with
/// the output generated from its earlier content.
#[test]
fn a_build_script_input_edited_while_it_runs_is_never_stored() {
    let f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let marker = f.temp.path().join("edit-once");
    fs::write(&marker, "").unwrap();
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
            ),
            ("data.txt", "7"),
            (
                "build.rs",
                &format!(
                    "fn main() {{\n    println!(\"cargo:rerun-if-changed=data.txt\");\n    let value = std::fs::read_to_string(\"data.txt\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{{out}}/generated.rs\"), format!(\"pub fn value() -> u32 {{{{ {{}} }}}}\", value.trim())).unwrap();\n    // Once: the input changes after the script read it.\n    if std::fs::remove_file({marker:?}).is_ok() {{\n        std::thread::sleep(std::time::Duration::from_millis(200));\n        std::fs::write(\"data.txt\", \"9\").unwrap();\n    }}\n}}\n",
                    marker = marker.to_string_lossy()
                ),
            ),
        ],
    );
    f.lock();
    let first = f.build();
    assert!(!marker.exists(), "the build script never edited data.txt");
    assert!(
        stderr(&first).contains("changed while the build script ran"),
        "{}",
        stderr(&first)
    );
    assert_eq!(f.value("target"), "7");
    // data.txt is newer than cargo's record: the script reruns, and it reads 9.
    f.build();
    assert_eq!(f.value("target"), "9");
}

/// A build script that declares no inputs is recorded against its whole
/// package directory, judged by the directory's listing from before the run
/// (Cargo creates `target` there just before, in a fresh checkout): a change
/// that leaves the listing as it was keeps the result storable, and an entry
/// removed meanwhile does not.
#[test]
fn undeclared_build_script_inputs_are_judged_by_the_package_listing() {
    let run = |during: &str| {
        let f = Fixture::new(
            "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
            "fn main() { println!(\"{}\", fixture::value()); }",
        );
        write_files(
            &f.workspace,
            &[
                (
                    "Cargo.toml",
                    "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
                ),
                ("spare.txt", "spare"),
                (
                    "build.rs",
                    &format!(
                        "fn main() {{\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{{out}}/generated.rs\"), \"pub fn value() -> u32 {{ 1 }}\").unwrap();\n    {during}\n}}\n"
                    ),
                ),
            ],
        );
        f.lock();
        f.build();
        events(&f)
            .into_iter()
            .filter(|e| e.crate_name == "build-script:fixture")
            .map(|e| (e.kind, e.detail))
            .collect::<Vec<_>>()
    };
    // The package directory's timestamp moves, its listing does not.
    let unchanged = run(
        "std::thread::sleep(std::time::Duration::from_millis(200)); std::fs::write(\"scratch.tmp\", \"\").unwrap(); std::fs::remove_file(\"scratch.tmp\").unwrap();",
    );
    assert!(
        unchanged.iter().any(|(kind, _)| kind == "store"),
        "{unchanged:?}"
    );
    // A package file disappears while the script runs.
    let removed = run(
        "std::thread::sleep(std::time::Duration::from_millis(200)); std::fs::remove_file(\"spare.txt\").unwrap();",
    );
    assert!(
        removed.iter().any(|(kind, detail)| kind == "not_stored"
            && detail.contains("changed while the build script ran")),
        "{removed:?}"
    );
}

/// A build script that declares no inputs is keyed by every file in its
/// package directory, by content, not only by the directory's listing: an
/// in-place edit with an unchanged listing reruns it.
#[test]
fn undeclared_build_script_inputs_track_content_edits() {
    let mut f = Fixture::new(
        "include!(concat!(env!(\"OUT_DIR\"), \"/generated.rs\"));",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    write_files(
        &f.workspace,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"fixture\"\nversion=\"0.1.0\"\nedition=\"2024\"\nbuild=\"build.rs\"\n[workspace]\n",
            ),
            ("data.txt", "7"),
            (
                "build.rs",
                "fn main() {\n    let value = std::fs::read_to_string(\"data.txt\").unwrap();\n    let out = std::env::var(\"OUT_DIR\").unwrap();\n    std::fs::write(format!(\"{out}/generated.rs\"), format!(\"pub fn value() -> u32 {{ {} }}\", value.trim())).unwrap();\n}\n",
            ),
        ],
    );
    f.lock();
    let script = |f: &Fixture, before: usize| {
        events(f)[before..]
            .iter()
            .filter(|e| e.crate_name == "build-script:fixture")
            .map(|e| e.kind.clone())
            .next()
            .expect("a build-script decision")
    };
    f.build();
    assert_eq!(f.value("target"), "7");
    // Same listing, new content.
    second_checkout(&mut f, "edited");
    fs::write(f.workspace.join("data.txt"), "9").unwrap();
    let before = events(&f).len();
    f.build();
    assert_eq!(script(&f, before), "miss");
    assert_eq!(f.value("target"), "9");
    // The edited content is itself reusable.
    second_checkout(&mut f, "edited again");
    fs::write(f.workspace.join("data.txt"), "9").unwrap();
    let before = events(&f).len();
    f.build();
    assert_eq!(script(&f, before), "l1_hit");
    assert_eq!(f.value("target"), "9");
}

fn open_store(root: &Path) -> bellows_core::Store {
    bellows_core::Store::open(root).unwrap()
}

/// Stores a blob of `megabytes` MiB that no record references, aged past the
/// grace that protects a publication in flight: a collection may delete it.
fn stale_blob(store: &bellows_core::Store, megabytes: usize, fill: u8) -> PathBuf {
    let bytes = vec![fill; megabytes * 1024 * 1024];
    let digest = bellows_core::digest_bytes(&bytes);
    store.put_blob(&digest, &bytes).unwrap();
    let path = store.blob_path(&digest).unwrap();
    fs::OpenOptions::new()
        .append(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 60 * 60))
        .unwrap();
    path
}

#[test]
fn a_configured_budget_collects_the_local_store_when_a_build_finishes() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let store = open_store(&f.cache.join(format!("store-v{PROTOCOL_VERSION}")));
    let stale = stale_blob(&store, 12, 7);
    // Without a budget a build never collects, and a small store is not news.
    let unbounded = f.build();
    assert!(stale.exists());
    let text = stderr(&unbounded);
    assert!(
        !text.contains("COLLECTED") && !text.contains("BELLOWS_MAX_MB"),
        "{text}"
    );
    // With one, the build that finishes over budget collects, and says so once.
    let budgeted = || {
        let mut command = f.local();
        command
            .env("BELLOWS_MAX_MB", "8")
            .args(["cargo", "build", "--release", "--offline"]);
        command
    };
    f.clean();
    let collected = checked(&mut budgeted());
    let text = stderr(&collected);
    assert_eq!(text.matches("COLLECTED").count(), 1, "{text}");
    let line = text
        .lines()
        .find(|line| line.contains("COLLECTED"))
        .unwrap();
    assert!(line.contains("8.0 MiB budget"), "{line}");
    assert!(!stale.exists(), "{text}");
    assert!(store.blob_bytes().unwrap() <= 8 * 1024 * 1024);
    // What the build itself just used is the most recently used: it stays,
    // and a store within its budget is left alone and not mentioned.
    f.clean();
    let restored = checked(&mut budgeted());
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
    assert!(
        !stderr(&restored).contains("COLLECTED"),
        "{}",
        stderr(&restored)
    );
    assert_eq!(f.value("target"), "42");
}

#[test]
fn the_wrapper_mode_store_keeps_the_same_budget() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let state = f.temp.path().join("state");
    let store = open_store(&state.join(format!("l1-v{PROTOCOL_VERSION}")));
    let stale = stale_blob(&store, 12, 9);
    // No server answers, so `bellows run` works from its local store alone.
    let output = checked(
        f.command(BELLOWS)
            .env("BELLOWS_STATE_DIR", &state)
            .env("BELLOWS_MAX_MB", "8")
            .args([
                "run",
                "--server",
                "http://127.0.0.1:1",
                "--",
                "cargo",
                "build",
                "--release",
                "--offline",
            ]),
    );
    let text = stderr(&output);
    assert_eq!(text.matches("COLLECTED").count(), 1, "{text}");
    assert!(!stale.exists(), "{text}");
    assert!(store.blob_bytes().unwrap() > 0, "the build's results stay");
    assert_eq!(f.value("target"), "42");
}

#[test]
fn a_malformed_budget_stops_the_command_before_it_builds() {
    let f = Fixture::new("pub fn value() -> u32 { 42 }", "fn main() {}");
    for (name, value, message) in [
        ("BELLOWS_MAX_MB", "100GB", "BELLOWS_MAX_MB"),
        ("BELLOWS_MAX_EXECUTABLE_MB", "10", "needs BELLOWS_MAX_MB"),
    ] {
        let output = f
            .local()
            .env(name, value)
            .args(["cargo", "build", "--release", "--offline"])
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(stderr(&output).contains(message), "{}", stderr(&output));
        assert!(!f.workspace.join("target").exists());
    }
}

#[test]
fn local_statistics_show_the_budget_and_what_is_stored() {
    let f = Fixture::new("pub fn value() -> u32 { 42 }", "fn main() {}");
    f.build();
    let stats = |budget: Option<&str>, json: bool| {
        let mut command = f.command(BELLOWS);
        command
            .args(["stats", "--local", "--cache-dir"])
            .arg(&f.cache);
        if json {
            command.arg("--json");
        }
        if let Some(budget) = budget {
            command.env("BELLOWS_MAX_MB", budget);
        }
        String::from_utf8(checked(&mut command).stdout).unwrap()
    };
    let unset = stats(None, false);
    assert!(unset.contains("stored"), "{unset}");
    assert!(
        unset.contains("budget") && unset.contains("BELLOWS_MAX_MB"),
        "{unset}"
    );
    let limited = stats(Some("2048"), false);
    assert!(limited.contains("2.0 GiB"), "{limited}");
    assert!(limited.contains("1.6 GiB"), "collects to 80%: {limited}");
    let unbounded = stats(Some("0"), false);
    assert!(unbounded.contains("unbounded"), "{unbounded}");
    let json: Value = serde_json::from_str(&stats(Some("2048"), true)).unwrap();
    assert_eq!(json["budget"]["max_bytes"], 2048u64 * 1024 * 1024, "{json}");
    assert_eq!(
        json["budget"]["collect_to_bytes"],
        2048u64 * 1024 * 1024 / 100 * 80,
        "{json}"
    );
    assert!(json["remote"]["blob_bytes"].as_u64().unwrap() > 0, "{json}");
    let json: Value = serde_json::from_str(&stats(None, true)).unwrap();
    assert_eq!(json["budget"]["state"], "unset", "{json}");
    assert!(json["budget"]["max_bytes"].is_null(), "{json}");
}

/// A canonical path as a fresh process spells it.
fn ordinary(path: &Path) -> String {
    let canonical = path.canonicalize().unwrap();
    let text = canonical.to_string_lossy();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn scope_records(report: &Value, label: &str) -> u64 {
    report["breakdown"]
        .as_array()
        .unwrap()
        .iter()
        .find(|bucket| bucket["group"] == "scope" && bucket["label"] == label)
        .map_or(0, |bucket| bucket["records"].as_u64().unwrap())
}

#[test]
fn collection_evicts_results_pinned_to_a_checkout_that_was_deleted() {
    let mut f = Fixture::new(
        "pub fn value() -> &'static str { env!(\"CARGO_MANIFEST_DIR\") }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    let gc = |f: &Fixture, flags: &[&str]| -> Output {
        checked(
            f.command(BELLOWS)
                .args(["gc", "--local", "--max-mb", "100000", "--cache-dir"])
                .arg(&f.cache)
                .args(flags),
        )
    };
    let json = |f: &Fixture, flags: &[&str]| -> Value {
        serde_json::from_slice(&gc(f, &[flags, &["--json"]].concat()).stdout).unwrap()
    };
    f.build();
    let first = f.workspace.clone();
    let first_spelled = ordinary(&first);
    second_checkout(&mut f, "second");
    f.build();
    // Both checkouts exist: the library and the binary of each are pinned,
    // and none of them to a checkout that is gone.
    let both = json(&f, &["--dry-run"]);
    assert_eq!(scope_records(&both, "pinned to a checkout"), 4, "{both}");
    assert_eq!(both["deleted_checkout_records"], 0, "{both}");
    assert_eq!(both["records_evicted"], 0, "{both}");

    fs::remove_dir_all(&first).unwrap();
    let plan = json(&f, &["--dry-run"]);
    assert_eq!(plan["deleted_checkout_records"], 2, "{plan}");
    assert_eq!(plan["records_evicted"], 2, "{plan}");
    assert!(
        plan["deleted_checkout_bytes"].as_u64().unwrap() > 0,
        "{plan}"
    );
    assert_eq!(plan["deleted_checkouts"][0]["path"], first_spelled.as_str());
    assert_eq!(plan["deleted_checkouts"][0]["records"], 2, "{plan}");
    assert_eq!(
        scope_records(&plan, "pinned to a deleted checkout"),
        2,
        "{plan}"
    );
    assert_eq!(scope_records(&plan, "pinned to a checkout"), 2, "{plan}");
    let text = String::from_utf8(gc(&f, &["--dry-run"]).stdout).unwrap();
    assert!(
        text.contains("would evict 2 records") && text.contains("pinned to 1 deleted checkout"),
        "{text}"
    );
    assert!(text.contains(&first_spelled), "{text}");
    // They can be left to the budget instead.
    let kept = json(&f, &["--dry-run", "--keep-missing-checkouts"]);
    assert_eq!(kept["records_evicted"], 0, "{kept}");

    let collected = json(&f, &[]);
    assert_eq!(collected["records_evicted"], 2, "{collected}");
    assert_eq!(collected["deleted_checkout_records"], 2, "{collected}");
    let after = json(&f, &["--dry-run"]);
    assert_eq!(after["deleted_checkout_records"], 0, "{after}");
    // The checkout that still exists restores everything it built.
    f.clean();
    let restored = f.build();
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
    assert_eq!(f.value("target"), f.workspace.to_str().unwrap());
}

#[test]
fn a_cleaned_target_directory_is_not_a_deleted_checkout() {
    let f = Fixture::new(
        "pub fn value() -> &'static str { env!(\"CARGO_MANIFEST_DIR\") }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.build();
    f.clean();
    let output = checked(
        f.command(BELLOWS)
            .args([
                "gc",
                "--local",
                "--max-mb",
                "100000",
                "--json",
                "--cache-dir",
            ])
            .arg(&f.cache),
    );
    let report: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["records_evicted"], 0, "{report}");
    assert_eq!(decisions(&f.build(), "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
}

#[test]
fn a_build_that_collects_also_evicts_results_of_deleted_checkouts() {
    let mut f = Fixture::new(
        "pub fn value() -> &'static str { env!(\"CARGO_MANIFEST_DIR\") }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    f.build();
    let first = f.workspace.clone();
    second_checkout(&mut f, "second");
    fs::remove_dir_all(&first).unwrap();
    let store = open_store(&f.cache.join(format!("store-v{PROTOCOL_VERSION}")));
    stale_blob(&store, 12, 3);
    let output = checked(f.local().env("BELLOWS_MAX_MB", "8").args([
        "cargo",
        "build",
        "--release",
        "--offline",
    ]));
    let text = stderr(&output);
    let line = text
        .lines()
        .find(|line| line.contains("COLLECTED"))
        .unwrap_or_else(|| panic!("{text}"));
    assert!(
        line.contains("2 of them pinned to 1 deleted checkout"),
        "{line}"
    );
    // What this build stored for the checkout that exists is still there.
    f.clean();
    let restored = checked(f.local().env("BELLOWS_MAX_MB", "8").args([
        "cargo",
        "build",
        "--release",
        "--offline",
    ]));
    assert_eq!(decisions(&restored, "fixture"), ["LOCAL HIT", "LOCAL HIT"]);
}

fn unlink_directory(link: &Path) {
    // A junction is removed as a directory, a symlink as a file.
    if cfg!(windows) {
        fs::remove_dir(link).unwrap();
    } else {
        fs::remove_file(link).unwrap();
    }
}

/// Makes the fixture's binary depend on the package `dep` at `path`, a
/// package outside the workspace, as an engine checked out elsewhere is.
fn depend_on(f: &Fixture, path: &str) {
    let manifest = f.workspace.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace(
            "[workspace]",
            &format!("[dependencies]\ndep = {{ path = \"{path}\" }}\n[workspace]"),
        ),
    )
    .unwrap();
}

/// Writes the package `<root>/dep`, whose `value()` comes from a module file.
fn dependency(root: &Path, value: u32) {
    write_files(
        &root.join("dep"),
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"dep\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
            ),
            (
                "src/lib.rs",
                "mod inner;\npub fn value() -> u32 { inner::value() }\npub fn here() -> &'static str { file!() }\n",
            ),
            (
                "src/inner.rs",
                &format!("pub fn value() -> u32 {{ {value} }}\n"),
            ),
        ],
    );
}

#[cfg(any(unix, windows))]
#[test]
fn a_dependency_reached_through_a_directory_link_is_cached_and_never_stale() {
    let f = Fixture::new("", "fn main() { println!(\"{}\", dep::value()); }");
    depend_on(&f, "../engine/dep");
    let real = f.temp.path().join("engine-real");
    let other = f.temp.path().join("engine-other");
    let link = f.temp.path().join("engine");
    dependency(&real, 1);
    dependency(&other, 3);
    link_directory(&f, &real, &link);

    let cold = f.build();
    assert!(
        !stderr(&cold).contains("symlinked compiler input"),
        "{}",
        stderr(&cold)
    );
    assert_eq!(decisions(&cold, "dep"), ["CACHE MISS"]);
    assert_eq!(f.value("target"), "1");
    f.clean();
    let warm = f.build();
    assert_eq!(decisions(&warm, "dep"), ["LOCAL HIT"], "{}", stderr(&warm));
    assert_eq!(f.value("target"), "1");

    // An edit behind the link is an edit.
    fs::write(
        real.join("dep/src/inner.rs"),
        "pub fn value() -> u32 { 2 }\n",
    )
    .unwrap();
    f.clean();
    let edited = f.build();
    assert_eq!(decisions(&edited, "dep"), ["CACHE MISS"]);
    assert_eq!(f.value("target"), "2");

    // Pointing the link somewhere else never restores what the old target
    // compiled to, although the old target is still there, unchanged.
    unlink_directory(&link);
    link_directory(&f, &other, &link);
    f.clean();
    let retargeted = f.build();
    assert_eq!(
        decisions(&retargeted, "dep"),
        ["CACHE MISS"],
        "{}",
        stderr(&retargeted)
    );
    assert_eq!(f.value("target"), "3");

    // Pointing it back finds the first target's result again: the files
    // behind the link decide, wherever it points.
    unlink_directory(&link);
    link_directory(&f, &real, &link);
    f.clean();
    let back = f.build();
    assert_eq!(decisions(&back, "dep"), ["LOCAL HIT"], "{}", stderr(&back));
    assert_eq!(f.value("target"), "2");
}

#[cfg(any(unix, windows))]
#[test]
fn a_result_made_through_one_link_never_carries_its_path_through_another() {
    let main = "fn main() { println!(\"{}\", dep::here()); }";
    let first = Fixture::new("", main);
    let mut second = Fixture::new("", main);
    depend_on(&first, "../engine/dep");
    depend_on(&second, "../elsewhere/dep");
    // One package, reached by each workspace through a link of its own.
    let real = first.temp.path().join("engine-real");
    dependency(&real, 1);
    link_directory(&first, &real, &first.temp.path().join("engine"));
    link_directory(&second, &real, &second.temp.path().join("elsewhere"));

    // What the second workspace's binary says with nothing cached.
    second.build();
    let uncached = second.value("target");
    second.clean();
    // With the first workspace's results in its cache it must say the same:
    // a result that embeds the first link's path is not the second's.
    first.build();
    second.cache = first.cache.clone();
    second.build();
    assert_eq!(second.value("target"), uncached);
    assert!(
        !second.value("target").contains("engine"),
        "{}",
        second.value("target")
    );
}

/// A package that reads a sibling package's file: with the link above the
/// checkout root, the file is still inside the checkout the link stands for.
#[cfg(windows)]
#[test]
fn files_beside_a_linked_package_are_tracked_inside_its_checkout() {
    let f = Fixture::new("", "fn main() { println!(\"{}\", dep::value()); }");
    depend_on(&f, "../engine/dep");
    let real = f.temp.path().join("engine-real");
    let link = f.temp.path().join("engine");
    let package = |checkout: bool, value: &str| {
        write_files(
            &real,
            &[
                (
                    "dep/Cargo.toml",
                    "[package]\nname=\"dep\"\nversion=\"0.1.0\"\nedition=\"2024\"\n",
                ),
                (
                    "dep/src/lib.rs",
                    "pub fn value() -> &'static str { include_str!(\"../../shared/value.txt\") }\n",
                ),
                ("shared/value.txt", value),
            ],
        );
        if checkout {
            fs::create_dir_all(real.join(".git")).unwrap();
        }
    };

    // Outside any checkout the link is not one of the compile's own roots
    // for the sibling file: the compile stays uncached, as before.
    package(false, "1");
    link_directory(&f, &real, &link);
    let bypassed = f.build();
    assert!(
        stderr(&bypassed).contains("symlinked compiler input"),
        "{}",
        stderr(&bypassed)
    );
    assert_eq!(f.value("target"), "1");

    // In a checkout the link stands for the checkout root.
    package(true, "1");
    f.clean();
    let cold = f.build();
    assert!(
        !stderr(&cold).contains("symlinked compiler input"),
        "{}",
        stderr(&cold)
    );
    f.clean();
    let warm = f.build();
    assert_eq!(decisions(&warm, "dep"), ["LOCAL HIT"], "{}", stderr(&warm));
    fs::write(real.join("shared/value.txt"), "2").unwrap();
    f.clean();
    let edited = f.build();
    assert_eq!(decisions(&edited, "dep"), ["CACHE MISS"]);
    assert_eq!(f.value("target"), "2");
}

/// The dep-info file Cargo reads for the fixture's dependency `dep`.
fn dependency_dep_info(f: &Fixture) -> String {
    let deps = f.workspace.join("target/release/deps");
    let path = fs::read_dir(&deps)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .find(|path| {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            name.starts_with("dep-") && name.ends_with(".d")
        })
        .unwrap();
    fs::read_to_string(path).unwrap()
}

#[cfg(any(unix, windows))]
#[test]
fn a_restore_names_files_through_the_link_so_cargo_follows_it_when_it_moves() {
    let f = Fixture::new("", "fn main() { println!(\"{}\", dep::value()); }");
    depend_on(&f, "../engine/dep");
    let real = f.temp.path().join("engine-real");
    let other = f.temp.path().join("engine-other");
    let link = f.temp.path().join("engine");
    dependency(&real, 1);
    link_directory(&f, &real, &link);
    f.build();
    let compiled = dependency_dep_info(&f);
    f.clean();
    let restored = f.build();
    assert_eq!(
        decisions(&restored, "dep"),
        ["LOCAL HIT"],
        "{}",
        stderr(&restored)
    );
    // The restored dep-info names the same files as the one rustc wrote:
    // through the link, never by where the link led.
    let restored_info = dependency_dep_info(&f);
    assert!(!compiled.contains("engine-real"), "{compiled}");
    assert!(!restored_info.contains("engine-real"), "{restored_info}");
    assert_eq!(
        restored_info.replace('\\', "/").lines().next(),
        compiled.replace('\\', "/").lines().next()
    );

    // The link now leads to newer files. Cargo, reading that dep-info,
    // rebuilds without being told to; it would not if the restore had named
    // the old target, whose files have not changed.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    dependency(&other, 3);
    unlink_directory(&link);
    link_directory(&f, &other, &link);
    let moved = f.build();
    assert_eq!(
        decisions(&moved, "dep"),
        ["CACHE MISS"],
        "{}",
        stderr(&moved)
    );
    assert_eq!(f.value("target"), "3");
}

/// A build scheduler in front of Cargo (cargo-hold) marks everything it runs
/// with a label, by default the name of the folder Cargo was started in. That
/// is bookkeeping about who is building, not an input to any compile.
#[test]
fn the_same_compile_under_another_hold_label_is_a_hit() {
    let f = Fixture::new(
        "pub fn value() -> u32 { 42 }",
        "fn main() { println!(\"{}\", fixture::value()); }",
    );
    checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_HOLD_ACTIVE", "worktree-one"),
    );
    f.clean();
    let other = checked(
        f.local()
            .args(["cargo", "build", "--release", "--offline"])
            .env("CARGO_HOLD_ACTIVE", "worktree-two")
            .env("CARGO_HOLD_LABEL", "worktree-two"),
    );
    let log = stderr(&other);
    assert_eq!(
        decisions(&other, "fixture"),
        ["LOCAL HIT", "LOCAL HIT"],
        "{log}"
    );
    assert!(!log.contains("CARGO_HOLD"), "{log}");
    assert_eq!(f.value("target"), "42");
}

/// Serves the package `dep` 0.1.0 from a local registry at `<temp>/registry`
/// and makes the fixture's binary depend on it, with line tables so its
/// library records the directory it was compiled in. Cargo unpacks the
/// package into the `registry/src` of whichever home it is given, and runs
/// rustc in the unpacked directory, as for any crates.io package.
#[cfg(unix)]
fn depend_on_registry_package(f: &Fixture) {
    let source = f.temp.path().join("dep-source");
    write_files(
        &source,
        &[
            (
                "Cargo.toml",
                "[package]\nname=\"dep\"\nversion=\"0.1.0\"\nedition=\"2024\"\ndescription=\"fixture\"\nlicense=\"MIT\"\n",
            ),
            (
                "src/lib.rs",
                "mod inner;\npub fn value() -> u32 { inner::value() }\npub fn here() -> &'static str { file!() }\n",
            ),
            ("src/inner.rs", "pub fn value() -> u32 { 7 }\n"),
        ],
    );
    checked(f.command("cargo").current_dir(&source).args([
        "package",
        "--offline",
        "--no-verify",
        "--allow-dirty",
    ]));
    let registry = f.temp.path().join("registry");
    let packaged = registry.join("dep-0.1.0.crate");
    fs::create_dir_all(registry.join("index/3/d")).unwrap();
    fs::copy(source.join("target/package/dep-0.1.0.crate"), &packaged).unwrap();
    let sum = checked(f.command("sha256sum").arg(&packaged));
    let sum = String::from_utf8(sum.stdout).unwrap();
    let cksum = sum.split_whitespace().next().unwrap();
    fs::write(
        registry.join("index/3/d/dep"),
        format!(
            "{{\"name\":\"dep\",\"vers\":\"0.1.0\",\"deps\":[],\"cksum\":\"{cksum}\",\"features\":{{}},\"yanked\":false}}\n"
        ),
    )
    .unwrap();
    write_files(
        &f.workspace,
        &[(
            ".cargo/config.toml",
            &format!(
                "[source.crates-io]\nreplace-with = \"fixture-registry\"\n[source.fixture-registry]\nlocal-registry = \"{}\"\n",
                registry.display()
            ),
        )],
    );
    let manifest = f.workspace.join("Cargo.toml");
    let text = fs::read_to_string(&manifest).unwrap();
    fs::write(
        &manifest,
        text.replace(
            "[workspace]",
            "[dependencies]\ndep = \"0.1.0\"\n[profile.release]\ndebug = \"line-tables-only\"\n[workspace]",
        ),
    )
    .unwrap();
}
