//! The key schema's fingerprint: one digest over the shape of the compile and
//! build-script keys, reported next to the number by `bellows --key-schema` so a
//! deploy can compare both.

use super::*;

/// What `bellows --key-schema` prints: `<schema> <digest>` on one line. A deploy
/// tool compares the number, and refuses a digest change under the same number.
pub(super) fn key_schema_output() -> String {
    format!("{KEY_SCHEMA} {}", key_schema_fingerprint())
}

/// The invocation the argument fixtures are normalized against.
fn fixture_invocation() -> Invocation {
    Invocation {
        rustc: PathBuf::from("rustc"),
        args: vec![],
        crate_name: "fixture".into(),
        out_dir: PathBuf::from("/work/ws/target/debug/deps"),
        kind: OutputKind::Library,
        naming: Naming::for_target(None),
        stems: vec!["fixture-abc".into(), "libfixture-abc".into()],
        expected_names: BTreeSet::new(),
        explicit_inputs: vec![PathBuf::from("/work/ws/src/lib.rs")],
        proc_macros: vec![],
        incremental: None,
        unit: "fixture-abc".into(),
        proc_macro_crate: false,
        static_libraries: vec![],
        native_search: vec![],
        response_file: false,
    }
}

/// One digest over the compile and build-script keys' shape: the functions
/// that build both keys, run on fixed inputs, and every constant and list they
/// read. A change to any of them changes the digest and fails
/// `key_schema_matches_history` (in the unit tests of `main.rs`) until `KEY_SCHEMA` is bumped and a row is
/// appended to `KEY_SCHEMA_HISTORY`.
///
/// Covered:
/// - `compile_static_key` (the compile key's fields, their names and order:
///   header, args, remap, environment, linker, inputs) on fixed inputs, and
///   `hash_key_header` (`PROTOCOL_VERSION`, `COMPILE_KEYING`);
/// - `build_script::static_key` (its names and order, the `KEY_KIND` literal, the
///   cwd field, the compiler field, the driver digests, the environment) on
///   fixed inputs, and the `DRIVER_ENVIRONMENT` and `DEFAULT_DRIVERS` lists;
/// - `bellows_core::compiler_action_key` on fixed inputs;
/// - the `DEP_INFO_FORMAT` and `REMAP_KEYING` literals;
/// - both environment filters (`is_relevant_environment_name` and the
///   build-script one) over a sorted list built from every name and prefix
///   list (`EXACT_ENVIRONMENT`, `EXCLUDED_CARGO_CONTROL`,
///   `EXCLUDED_COMPILE_PREFIXES`, `BELLOWS_CONTROL`, `PREFIXES` and the profile
///   incremental switch) plus common names, and the lists' own contents;
/// - `environment_of` on a fixed environment in both case modes and for both
///   scopes;
/// - `compile_environment_of` (`TARGET_DIR_ENVIRONMENT`, `SHELL_ENVIRONMENT`,
///   `without_shell`, every `PathUse`) on a fixed environment;
/// - `normalized_compiler_arguments` on several fixed invocations (`--extern`,
///   `-L`, `--out-dir`, `-C metadata`, remap flags, a target, the incremental
///   and diagnostic-width rules);
/// - `hash_field`'s byte layout (every field here goes through it).
///
/// Not covered (a change there needs a `KEY_SCHEMA` bump by hand): the
/// dependency-info env-dep handling when a compile result is validated;
/// `remap_plan` (reads the working directory and the file system); the compiler
/// identity, the explicit-input digests and the linker lookup (file contents);
/// `path_use`, which picks the `PathUse` of a real invocation;
/// `without_shell`'s Windows-only `LD_LIBRARY_PATH` and `DYLD_LIBRARY_PATH`
/// removal (the golden must hold on every platform); the path normalizer's
/// base selection (`root_bases`, `normalizer`), which reads the file system;
/// how `build_identity` and `build_script::identity` gather their inputs.
pub(super) fn key_schema_fingerprint() -> String {
    let mut hasher = blake3::Hasher::new();
    hash_key_header(&mut hasher, b"compiler 1.2.3", DEP_INFO_FORMAT, "lib");
    hash_field(&mut hasher, "dep-info-format-literal", DEP_INFO_FORMAT);
    hash_field(&mut hasher, "remap-literal", REMAP_KEYING);

    let mut names: BTreeSet<String> = [
        "PATH",
        "HOME",
        "RUSTFLAGS",
        "CARGO_PKG_NAME",
        "CARGO_NET_OFFLINE",
        "CARGO_HTTP_PROXY",
        "CARGO_CACHE_AUTO_CLEAN_FREQUENCY",
        "CARGO_PROFILE_TEST_FAST_DEBUG",
        "CARGO_ENCODED_RUSTFLAGS",
        "SOURCE_DATE_EPOCH",
        "RUSTC_BOOTSTRAP",
        "CC",
        "CFLAGS",
        "CARGO_HOME",
        "CARGO_MANIFEST_DIR",
        "CARGO_CFG_TARGET_OS",
        "CARGO_FEATURE_STD",
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_TARGET_DIR",
        "CARGO_PROFILE_DEV_INCREMENTAL",
        "CARGO_PROFILE__INCREMENTAL",
        "CARGO_PROFILE_TEST_FAST_INCREMENTAL",
        "CARGO_PROFILE_RELEASE_OPT_LEVEL",
        "CARGO_PROFILE_",
        "CARGO_PROFILE_X_INCREMENTAL_X",
        "RUST_BACKTRACE",
        "RUSTUP_HOME",
        "RUSTDOC",
        "TERM",
        "USER",
        "TMPDIR",
        "LD_PRELOAD",
        "DEP_FOO_ROOT",
        "BELLOWS_UNLISTED",
        "BELLOWS_SERVER_X",
        "Path",
        "path",
        "UCRTVersion",
        "ucrtversion",
        "",
    ]
    .iter()
    .map(|name| (*name).to_owned())
    .collect();
    let lists: [(&str, &[&str]); 9] = [
        ("exact-environment", EXACT_ENVIRONMENT),
        ("excluded-cargo-control", EXCLUDED_CARGO_CONTROL),
        ("excluded-compile-prefixes", EXCLUDED_COMPILE_PREFIXES),
        ("bellows-control", BELLOWS_CONTROL),
        ("prefixes", PREFIXES),
        ("target-dir-environment", TARGET_DIR_ENVIRONMENT),
        ("shell-environment", SHELL_ENVIRONMENT),
        ("driver-environment", build_script::DRIVER_ENVIRONMENT),
        ("default-drivers", build_script::DEFAULT_DRIVERS),
    ];
    // The lists' own contents, so an edit to any entry changes the digest even
    // when no probe name below happens to cover it.
    for (list_name, list) in lists {
        hash_field(&mut hasher, "list", list_name.as_bytes());
        hash_field(&mut hasher, "list-len", &(list.len() as u64).to_le_bytes());
        for entry in list {
            hash_field(&mut hasher, "list-entry", entry.as_bytes());
            names.insert((*entry).to_owned());
            names.insert(format!("{entry}X"));
        }
    }
    for name in &names {
        for (scope, verdict) in [
            ("compile", is_relevant_environment_name(name)),
            (
                "build-script",
                is_relevant_build_script_environment_name(name),
            ),
        ] {
            let verdict: &[u8] = if verdict { b"relevant" } else { b"ignored" };
            hash_field(&mut hasher, &format!("{scope}-name:{name}"), verdict);
        }
    }

    let normalizer =
        PathNormalizer::new(vec![("$WORKSPACE".to_owned(), PathBuf::from("/work/ws"))]);
    let vars: Vec<(String, String)> = [
        ("PATH", "/work/ws/bin:/usr/bin"),
        ("Path", "/work/ws/other"),
        ("CC", "/usr/bin/cc"),
        ("cc", "clang"),
        ("RUSTFLAGS", "-Dwarnings"),
        ("CARGO_PKG_NAME", "fixture"),
        ("CARGO_NET_OFFLINE", "true"),
        ("CARGO_HTTP_TIMEOUT", "30"),
        ("CARGO_CACHE_AUTO_CLEAN_FREQUENCY", "never"),
        ("CARGO_HOLD_LABEL", "folder"),
        ("CARGO_PROFILE_TEST_FAST_INCREMENTAL", "true"),
        ("CARGO_INCREMENTAL", "1"),
        ("CARGO_ENCODED_RUSTFLAGS", "-Ctarget-cpu=native"),
        ("CARGO_TARGET_DIR", "/work/ws/target"),
        ("OUT_DIR", "/work/ws/target/out"),
        ("HOME", "/home/x"),
        ("LANG", "C"),
        ("LC_ALL", "C"),
        ("TZ", "UTC"),
        ("UcrtVersion", "10"),
        ("BELLOWS_SERVER", "http://x"),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect();
    for case_insensitive in [false, true] {
        let compile = relevant_environment_of(vars.clone(), &normalizer, case_insensitive);
        let build_script = environment_of(
            vars.clone(),
            &normalizer,
            case_insensitive,
            is_relevant_build_script_environment_name,
        );
        for (scope, environment) in [("compile", &compile), ("build-script", &build_script)] {
            for (name, value) in environment {
                hash_field(
                    &mut hasher,
                    &format!("env:{scope}:{case_insensitive}:{name}"),
                    value.as_bytes(),
                );
            }
        }
        for (label, path_use) in [
            ("none", PathUse::None),
            ("whole", PathUse::Whole),
            ("linker", PathUse::Linker("cc")),
        ] {
            for (name, value) in compile_environment_of(compile.clone(), &path_use) {
                hash_field(
                    &mut hasher,
                    &format!("compile-env:{label}:{case_insensitive}:{name}"),
                    value.as_bytes(),
                );
            }
        }
    }

    let mut invocation = fixture_invocation();
    let argument_fixtures: [&[&str]; 4] = [
        &[
            "--crate-name",
            "fixture",
            "/work/ws/src/lib.rs",
            "--out-dir=/work/ws/target/debug/deps",
            "-C",
            "incremental=/work/ws/target/debug/incremental",
            "--diagnostic-width",
            "120",
            "--diagnostic-width=80",
            "-Cincremental=/work/ws/inc",
            "--extern",
            "dep=/work/ws/target/debug/deps/libdep.rlib",
            "-L",
            "native=/work/ws/native",
            "-Ldependency=/work/ws/target/debug/deps",
            "-Cmetadata=abc",
        ],
        &[
            "--edition=2024",
            "/work/ws/src/main.rs",
            "--crate-type",
            "bin",
            "--out-dir",
            "/work/ws/target/release/deps",
            "--target",
            "x86_64-pc-windows-msvc",
            "-C",
            "metadata=def",
            "-C",
            "extra-filename=-def",
            "--extern",
            "noprelude:a=/work/ws/target/release/deps/liba-def.rmeta",
            "--extern=b=/work/ws/target/release/deps/libb-def.rlib",
            "-L",
            "dependency=/work/ws/target/release/deps",
        ],
        &[
            "--remap-path-prefix",
            "/work/ws=/bellows/checkout",
            "--remap-path-prefix=/home/x/.cargo=/bellows/cargo-home",
            "-Zremap-cwd-prefix=/work/ws",
            "-C",
            "link-arg=-fuse-ld=lld",
            "-Clinker=/usr/bin/cc",
            "/work/ws/src/lib.rs",
        ],
        &[
            "--emit=dep-info,metadata,link",
            "-C",
            "embed-bitcode=no",
            "-C",
            "debuginfo=0",
            "--check-cfg",
            "cfg(docsrs)",
            "--cfg",
            "feature=\"std\"",
            "-L",
            "native=/work/ws/target/debug/build/dep-abc/out",
            "--extern",
            "dep=/work/ws/target/debug/deps/libdep.so",
        ],
    ];
    for (index, args) in argument_fixtures.iter().enumerate() {
        invocation.args = args.iter().map(|arg| (*arg).to_owned()).collect();
        for arg in normalized_compiler_arguments(&invocation, &normalizer) {
            hash_field(
                &mut hasher,
                &format!("normalized-arg:{index}"),
                arg.as_bytes(),
            );
        }
    }

    // The key functions themselves, on fixed inputs.
    let compile_environment: BTreeMap<String, String> = [
        ("CARGO_PKG_NAME", "fixture"),
        ("RUSTFLAGS", "-Dwarnings"),
        ("CARGO_ENCODED_RUSTFLAGS", "-Ctarget-cpu=native"),
    ]
    .iter()
    .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
    .collect();
    let compile_args: Vec<String> = ["--crate-name", "fixture", "-Cmetadata=abc"]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    let compile_inputs = [
        ("$WORKSPACE/src/lib.rs".to_owned(), digest_bytes(b"source")),
        ("$WORKSPACE/src/other.rs".to_owned(), digest_bytes(b"other")),
    ];
    for (label, linker) in [("none", None), ("linker", Some("cc:digest"))] {
        hash_field(
            &mut hasher,
            &format!("compile-static-key:{label}"),
            compile_static_key(
                b"compiler 1.2.3",
                DEP_INFO_FORMAT,
                "lib",
                &compile_args,
                &compile_environment,
                linker,
                &compile_inputs,
            )
            .as_bytes(),
        );
    }
    let script_args = [OsString::from("--flag"), OsString::from("value")];
    let script_tools = [
        ("cc".to_owned(), digest_bytes(b"cc")),
        ("ar".to_owned(), digest_bytes(b"ar")),
    ];
    for (label, compiler) in [
        ("without-compiler", None),
        ("with-compiler", Some(&b"rustc 1.2.3"[..])),
    ] {
        hash_field(
            &mut hasher,
            &format!("build-script-static-key:{label}"),
            build_script::static_key(&build_script::StaticKeyInputs {
                script_digest: &digest_bytes(b"script"),
                args: &script_args,
                cwd: "$WORKSPACE/crate",
                compiler,
                tools: &script_tools,
                environment: &compile_environment,
            })
            .as_bytes(),
        );
    }
    hash_field(
        &mut hasher,
        "compiler-action-key",
        compiler_action_key(
            &digest_bytes(b"static"),
            &[FileInput {
                path: "$WORKSPACE/src/lib.rs".into(),
                digest: digest_bytes(b"source"),
            }],
            &[FileInput {
                path: "/host/tool".into(),
                digest: digest_bytes(b"tool"),
            }],
            &[
                EnvInput::capture("MODE", Some("release")),
                EnvInput::capture("UNSET", None),
            ],
        )
        .as_bytes(),
    );
    hasher.finalize().to_hex().to_string()
}

#[cfg(test)]
#[path = "../tests/src/key_schema_test.rs"]
mod tests;
