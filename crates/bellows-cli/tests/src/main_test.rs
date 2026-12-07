use super::*;

#[test]
fn a_budget_is_a_whole_number_of_mebibytes_and_zero_means_unbounded() {
    assert_eq!(Budget::parse(None, None).unwrap(), Budget::Unset);
    assert_eq!(Budget::parse(Some(""), None).unwrap(), Budget::Unset);
    assert_eq!(Budget::parse(Some("0"), None).unwrap(), Budget::Unbounded);
    assert_eq!(
        Budget::parse(Some(" 100000 "), Some("20000")).unwrap(),
        Budget::Limited {
            max_bytes: 100_000 * MEBIBYTE,
            max_executable_bytes: Some(20_000 * MEBIBYTE),
        }
    );
    for (max, executables) in [
        (Some("100GB"), None),
        (Some("-1"), None),
        (Some("1.5"), None),
        (Some("100"), Some("many")),
        // A share of a budget that does not exist.
        (None, Some("10")),
        (Some("0"), Some("10")),
    ] {
        assert!(
            Budget::parse(max, executables).is_err(),
            "{max:?} {executables:?}"
        );
    }
}

#[test]
fn a_build_collects_only_above_the_budget_and_then_to_four_fifths_of_it() {
    let budget = Budget::Limited {
        max_bytes: 1000 * MEBIBYTE,
        max_executable_bytes: None,
    };
    assert_eq!(budget.action(1000 * MEBIBYTE), BudgetAction::Nothing);
    assert_eq!(
        budget.action(1000 * MEBIBYTE + 1),
        BudgetAction::Collect {
            max_bytes: 1000 * MEBIBYTE,
            to_bytes: 800 * MEBIBYTE,
            max_executable_bytes: None,
        }
    );
    // Without a budget nothing is collected. A large store is reported,
    // unless it is unbounded on purpose.
    assert_eq!(
        Budget::Unset.action(UNBUDGETED_NOTICE_BYTES - 1),
        BudgetAction::Nothing
    );
    assert_eq!(
        Budget::Unset.action(UNBUDGETED_NOTICE_BYTES),
        BudgetAction::Notice
    );
    assert_eq!(Budget::Unbounded.action(u64::MAX), BudgetAction::Nothing);
    assert_eq!(Budget::collect_to(u64::MAX), u64::MAX / 100 * 80);
}

#[test]
fn budget_settings_never_reach_a_cache_key() {
    for name in ["BELLOWS_MAX_MB", "BELLOWS_MAX_EXECUTABLE_MB"] {
        assert!(!is_relevant_environment_name(name), "{name}");
    }
}

#[test]
fn protocol_skew_is_rejected_in_both_directions() {
    assert!(validate_protocol(PROTOCOL_VERSION).is_ok());
    assert!(validate_protocol(PROTOCOL_VERSION - 1).is_err());
    assert!(validate_protocol(PROTOCOL_VERSION + 1).is_err());
}

#[test]
fn remote_configuration_rejects_unsafe_urls_and_unbounded_timeouts() {
    for url in [
        "file:///tmp/cache",
        "http://user:secret@localhost:7878",
        "http://localhost:7878?token=secret",
        "://not-a-url",
    ] {
        assert!(Remote::new(url, None).is_err(), "accepted {url}");
    }
    assert!(Remote::new("http://127.0.0.1:7878", None).is_ok());
    assert!(bounded_timeout("TEST", Some("99"), 2_000, 100, 30_000).is_err());
    assert!(bounded_timeout("TEST", Some("30001"), 2_000, 100, 30_000).is_err());
    assert_eq!(
        bounded_timeout("TEST", Some("2500"), 2_000, 100, 30_000).unwrap(),
        Duration::from_millis(2_500)
    );
}

#[cfg(unix)]
#[test]
fn normalizer_bases_resolve_symlinked_mounts() {
    use std::os::unix::fs::symlink;

    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    let alias = temp.path().join("alias");
    fs::create_dir(&real).unwrap();
    symlink(&real, &alias).unwrap();
    assert_eq!(canonical_base(alias), real.canonicalize().unwrap());
}

#[test]
fn ordinary_spellings_drop_verbatim_prefixes() {
    assert_eq!(
        ordinary_spelling(Path::new(r"\\?\C:\Users\x")),
        r"C:\Users\x"
    );
    assert_eq!(
        ordinary_spelling(Path::new(r"\\?\UNC\server\share\x")),
        r"\\server\share\x"
    );
    assert_eq!(ordinary_spelling(Path::new("/home/x")), "/home/x");
}

#[cfg(unix)]
#[test]
fn a_checkout_found_from_the_crate_root_keeps_cargos_spelling() {
    use std::os::unix::fs::symlink;

    // The checkout is reached through an alias (a symlink here, an 8.3
    // name on Windows); the working directory is outside it.
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real checkout");
    fs::create_dir_all(real.join(".git")).unwrap();
    fs::create_dir_all(real.join("ui")).unwrap();
    fs::write(real.join("ui/wrong.rs"), "").unwrap();
    let alias = temp.path().join("alias");
    symlink(&real, &alias).unwrap();
    let elsewhere = temp.path().join("target/tests/trybuild/ui");
    fs::create_dir_all(&elsewhere).unwrap();
    let source = alias.join("ui/wrong.rs");
    let checkout = compile_checkout(&elsewhere, Some(&source)).unwrap();
    assert_eq!(checkout, real.canonicalize().unwrap());
    assert_eq!(
        source_spelling(&elsewhere, Some(&source), &checkout),
        Some(alias)
    );
    assert_eq!(compile_checkout(&elsewhere, None), None);
}

#[test]
fn infers_custom_cargo_target_roots_from_deps_outputs() {
    assert_eq!(
        infer_target_root(Path::new("/tmp/runner-a/release/deps"), None, &[]),
        Some(PathBuf::from("/tmp/runner-a"))
    );
    // The triple level lies between the root and the profile.
    assert_eq!(
        infer_target_root(
            Path::new("/tmp/runner-b/wasm32-unknown-unknown/release/deps"),
            None,
            &[]
        ),
        Some(PathBuf::from("/tmp/runner-b"))
    );
}

#[test]
fn the_target_root_follows_the_out_dir_not_a_relative_cargo_target_dir() {
    // A registry crate compiles in its own folder: a relative value joined to
    // that folder named a directory that holds nothing of this build.
    let out_dir = Path::new("/work/ws/target/nodefault/release/deps");
    assert_eq!(
        target_root(out_dir, Some(Path::new("target/nodefault")), &[]),
        Some(PathBuf::from("/work/ws/target/nodefault"))
    );
    assert_eq!(
        target_root(
            Path::new("/work/ws/target/nodefault/release/build/dep-abc/out"),
            Some(Path::new("target/nodefault")),
            &[]
        ),
        Some(PathBuf::from("/work/ws/target/nodefault"))
    );
}

#[test]
fn an_absolute_cargo_target_dir_that_does_not_hold_the_out_dir_is_ignored() {
    let out_dir = Path::new("/work/ws/target/release/deps");
    assert_eq!(
        target_root(out_dir, Some(Path::new("/elsewhere/target")), &[]),
        Some(PathBuf::from("/work/ws/target"))
    );
    // A sibling whose name only starts like the root does not hold it either.
    assert_eq!(
        target_root(out_dir, Some(Path::new("/work/ws/tar")), &[]),
        Some(PathBuf::from("/work/ws/target"))
    );
}

/// An absolute path on this platform: `/work/ws` on Unix, `C:/work/ws` on
/// Windows, where a path without a drive is not absolute and an exported
/// `CARGO_TARGET_DIR` like it is ignored.
fn abs(path: &str) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(format!("C:{path}"))
    } else {
        PathBuf::from(path)
    }
}

#[test]
fn an_absolute_cargo_target_dir_settles_the_triple_level() {
    // `custom` is no triple's name; the exported root says it is not a root.
    let out_dir = abs("/work/ws/out/custom/release/deps");
    assert_eq!(
        target_root(&out_dir, Some(abs("/work/ws/out").as_path()), &[]),
        Some(abs("/work/ws/out"))
    );
    assert_eq!(
        target_root(
            &abs("/work/ws/target/x86_64-unknown-linux-gnu/release/deps"),
            Some(abs("/work/ws/target").as_path()),
            &[]
        ),
        Some(abs("/work/ws/target"))
    );
    assert_eq!(
        target_root(
            &abs("/work/ws/t/aarch64-apple-darwin/debug/deps"),
            None,
            &[]
        ),
        Some(abs("/work/ws/t"))
    );
}

#[test]
fn the_directories_tell_a_nested_target_dir_from_a_triple_level() {
    // `--target-dir target/nodefault` under an exported `CARGO_TARGET_DIR=target`:
    // the exported value holds the out-dir but is not its root. Cargo writes
    // `.rustc_info.json` into every root it uses, so the nearest directory
    // holding one is the root. (`CACHEDIR.TAG` marks triple levels too, so it
    // decides nothing.)
    let temp = tempfile::tempdir().unwrap();
    let outer = temp.path().join("target");
    let inner = outer.join("nodefault");
    let deps = inner.join("release").join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(outer.join(".rustc_info.json"), "{}").unwrap();
    fs::write(inner.join(".rustc_info.json"), "{}").unwrap();
    assert_eq!(
        target_root(&deps, Some(outer.as_path()), &[]),
        Some(inner.clone())
    );
    // A custom target (a JSON file's stem) is no triple's name; the marker is
    // on the root above it.
    let custom = outer.join("my_board").join("release").join("deps");
    fs::create_dir_all(&custom).unwrap();
    assert_eq!(target_root(&custom, None, &[]), Some(outer));
}

#[test]
fn a_custom_target_without_markers_is_its_own_root() {
    // No marker anywhere and no triple-like name: the lower level stays.
    let temp = tempfile::tempdir().unwrap();
    let custom = temp.path().join("my_board").join("release").join("deps");
    fs::create_dir_all(&custom).unwrap();
    assert_eq!(
        target_root(&custom, None, &[]),
        Some(temp.path().join("my_board"))
    );
}

#[test]
fn a_cachedir_tag_on_the_triple_level_does_not_make_it_the_root() {
    // The layout Cargo writes: the root holds `.rustc_info.json`, the triple
    // level only `CACHEDIR.TAG`.
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("target");
    let triple = root.join("wasm32-unknown-unknown");
    let deps = triple.join("release").join("deps");
    fs::create_dir_all(&deps).unwrap();
    fs::write(root.join(".rustc_info.json"), "{}").unwrap();
    fs::write(triple.join("CACHEDIR.TAG"), "").unwrap();
    assert_eq!(target_root(&deps, None, &[]), Some(root.clone()));
    // A root with neither marker is found through the triple's name.
    let bare = temp.path().join("bare");
    let deps = bare.join("x86_64-pc-windows-msvc/release/deps");
    fs::create_dir_all(&deps).unwrap();
    assert_eq!(target_root(&deps, None, &[]), Some(bare.clone()));
    // A tag on a lower level with a name that is no triple's stays the root.
    let lower = bare.join("my_board");
    fs::create_dir_all(lower.join("release/deps")).unwrap();
    fs::write(lower.join("CACHEDIR.TAG"), "").unwrap();
    assert_eq!(
        target_root(&lower.join("release/deps"), None, &[]),
        Some(lower)
    );
}

#[test]
fn a_triple_like_name_never_lifts_the_root_over_the_workspace_or_cargo_home() {
    // `/home/u/wasm-out` only looks like a triple level; `/home/u` holds the
    // workspace, so the lower level is the root.
    let out_dir = Path::new("/home/u/wasm-out/release/deps");
    let workspace = PathBuf::from("/home/u/ws");
    assert_eq!(
        target_root(out_dir, None, std::slice::from_ref(&workspace)),
        Some(PathBuf::from("/home/u/wasm-out"))
    );
    // The same for Cargo's home, and for a parent that is the checkout itself.
    assert_eq!(
        target_root(out_dir, None, &[PathBuf::from("/home/u/.cargo")]),
        Some(PathBuf::from("/home/u/wasm-out"))
    );
    assert_eq!(
        target_root(out_dir, None, &[PathBuf::from("/home/u")]),
        Some(PathBuf::from("/home/u/wasm-out"))
    );
    // A real triple's parent that holds neither is still the root.
    assert_eq!(
        target_root(out_dir, None, &[PathBuf::from("/srv/ws")]),
        Some(PathBuf::from("/home/u"))
    );
}

#[test]
fn an_absolute_cargo_target_dir_equal_to_the_lower_level_wins() {
    // The exported root is the triple-named directory itself.
    let out_dir = abs("/work/ws/aarch64-apple-darwin/release/deps");
    assert_eq!(
        target_root(
            &out_dir,
            Some(abs("/work/ws/aarch64-apple-darwin").as_path()),
            &[]
        ),
        Some(abs("/work/ws/aarch64-apple-darwin"))
    );
}

#[test]
fn rustc_applies_the_last_remap_so_the_longer_root_comes_last() {
    // `$TARGET` holds the workspace (the working directory), so the
    // workspace's mapping, the more specific one, must come after it.
    let workspace = env::current_dir().unwrap().canonicalize().unwrap();
    let target = workspace.parent().unwrap().to_path_buf();
    let bases = vec![
        ("$WORKSPACE".to_owned(), workspace.clone()),
        ("$TARGET".to_owned(), target),
    ];
    let mut identity = test_identity(&workspace);
    identity.normalizer = PathNormalizer::new(bases.clone());
    identity.root_normalizer = PathNormalizer::new(bases);
    let plan = remap_plan(&identity);
    let position = |virtual_root: &str| {
        plan.iter()
            .position(|(_, mapped)| mapped.starts_with(virtual_root))
            .unwrap()
    };
    assert!(position("/bellows/target") < position("/bellows/checkout"));
}

#[test]
fn the_joined_native_search_path_is_normalized_like_the_dependency_one() {
    let workspace = Path::new("/work/ws");
    let mut invocation = test_invocation(&workspace.join("target/release/deps"), &[], vec![]);
    invocation.args = vec![
        "-Lnative=/work/ws/target/release/build/sys-abc/out".to_owned(),
        "-L".to_owned(),
        "native=/work/ws/native".to_owned(),
    ];
    let normalizer = PathNormalizer::new(vec![("$WORKSPACE".to_owned(), workspace.to_path_buf())]);
    assert_eq!(
        normalized_compiler_arguments(&invocation, &normalizer),
        [
            "-Lnative=$WORKSPACE/target/release/build/sys-abc/out",
            "-L",
            "native=$WORKSPACE/native",
        ]
    );
}

fn test_identity(workspace: &Path) -> Identity {
    let bases = vec![("$WORKSPACE".to_owned(), workspace.to_path_buf())];
    Identity {
        static_key: digest_bytes(b"identity"),
        fingerprint: diagnostics::Fingerprint::default(),
        diagnostic_group: String::new(),
        normalizer: PathNormalizer::new(bases.clone()),
        root_normalizer: PathNormalizer::new(bases),
        workspace: workspace.to_path_buf(),
        digests: digests::Digests::uncached(),
        pins: vec![(
            format!("{PIN_PREFIX}$WORKSPACE"),
            workspace.to_string_lossy().into_owned(),
        )],
        virtual_env: BTreeMap::new(),
        checkout: None,
        own_roots: vec![workspace.to_path_buf()],
        diagnostic_width: None,
    }
}

fn test_invocation(out_dir: &Path, expected: &[&str], inputs: Vec<PathBuf>) -> Invocation {
    Invocation {
        rustc: PathBuf::from("rustc"),
        args: vec![],
        crate_name: "fixture".into(),
        out_dir: out_dir.to_path_buf(),
        kind: OutputKind::Library,
        naming: Naming::for_target(None),
        stems: vec!["fixture-abc".into(), "libfixture-abc".into()],
        expected_names: expected.iter().map(|name| (*name).to_owned()).collect(),
        explicit_inputs: inputs,
        proc_macros: vec![],
        incremental: None,
        unit: "fixture-abc".into(),
        proc_macro_crate: false,
        static_libraries: vec![],
        native_search: vec![],
        response_file: false,
    }
}

fn empty_candidate(identity: &Identity, protocol: u32) -> ActionCandidate {
    ActionCandidate {
        protocol,
        static_key: identity.static_key.clone(),
        action_key: compiler_action_key(&identity.static_key, &[], &[], &[]),
        crate_name: "fixture".into(),
        created_ms: 0,
        files: vec![],
        host_files: vec![],
        env: vec![],
        artifacts: vec![],
        stdout: StreamArtifact {
            digest: digest_bytes(b""),
            len: 0,
        },
        stderr: StreamArtifact {
            digest: digest_bytes(b""),
            len: 0,
        },
        proc_macros: vec![],
        pinned_checkouts: vec![],
    }
}

#[test]
fn a_pinned_candidate_names_its_checkout_locally_and_never_to_a_server() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // A git checkout holding a package and its target directory.
    let checkout = root.join("checkout");
    let package = checkout.join("crates").join("fixture");
    fs::create_dir_all(&package).unwrap();
    fs::create_dir_all(checkout.join(".git")).unwrap();
    fs::create_dir_all(checkout.join("target")).unwrap();
    let workspace_pin = format!("{PIN_PREFIX}$WORKSPACE");
    let target_pin = format!("{PIN_PREFIX}$TARGET");
    let mut identity = test_identity(&package);
    identity.pins.push((
        target_pin.clone(),
        checkout.join("target").to_string_lossy().into_owned(),
    ));
    let pins = |identity: &Identity, names: &[&String]| {
        names
            .iter()
            .map(|name| EnvInput::capture(name.as_str(), identity.pin_value(name)))
            .collect::<Vec<_>>()
    };
    let expected = PinnedCheckout::locate(&checkout).unwrap();
    // Both roots lie in one checkout. It is named once, and the target
    // directory, which `cargo clean` removes, is not named itself.
    assert_eq!(
        pinned_checkouts(&identity, &pins(&identity, &[&workspace_pin, &target_pin])),
        vec![expected.clone()]
    );
    assert!(pinned_checkouts(&identity, &[EnvInput::capture("MODE", Some("release"))]).is_empty());
    // A target directory shared by several checkouts belongs to none.
    if git_root(&root).is_none() {
        let shared = root.join("shared-target");
        fs::create_dir_all(&shared).unwrap();
        identity.pins[1].1 = shared.to_string_lossy().into_owned();
        assert!(pinned_checkouts(&identity, &pins(&identity, &[&target_pin])).is_empty());
    }

    // A candidate restored from a server carries no checkout; the local
    // store's copy names this compile's, under the same action key.
    let mut candidate = empty_candidate(&identity, PROTOCOL_VERSION);
    candidate.env = pins(&identity, &[&workspace_pin]);
    candidate.action_key = compiler_action_key(&identity.static_key, &[], &[], &candidate.env);
    let local = for_local_store(&candidate, &identity);
    assert_eq!(local.pinned_checkouts, vec![expected]);
    assert_eq!(local.action_key, candidate.action_key);
    validate_candidate_manifest(&local).unwrap();
    let sent = for_server(&local);
    assert_eq!(sent, candidate);
    assert!(
        !serde_json::to_string(&sent)
            .unwrap()
            .contains("pinned_checkouts")
    );
}

/// Links `link` to the directory `target`: a symlink, or on Windows a
/// junction, which needs no privilege.
#[cfg(any(unix, windows))]
fn link_dir(target: &Path, link: &Path) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(target, link).unwrap();
    #[cfg(windows)]
    assert!(
        Command::new("cmd")
            .args(["/D", "/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .stdout(Stdio::null())
            .status()
            .unwrap()
            .success()
    );
}

/// `<root>/real/{pkg/src/lib.rs, shared/data.txt}` and `<root>/outside`,
/// with `<root>/link` leading to `real` and `pkg/selected` to `outside`.
/// Returns the canonical `real`, and `link` as Cargo would spell it.
#[cfg(any(unix, windows))]
fn linked_tree(temp: &Path) -> (PathBuf, PathBuf) {
    let root = temp.canonicalize().unwrap();
    let real = root.join("real");
    for (directory, file) in [
        (real.join("pkg").join("src"), "lib.rs"),
        (real.join("shared"), "data.txt"),
        (root.join("outside"), "value.rs"),
    ] {
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(file), "contents").unwrap();
    }
    let link = PathBuf::from(ordinary_spelling(&root)).join("link");
    link_dir(&real, &link);
    link_dir(&root.join("outside"), &real.join("pkg").join("selected"));
    (real, link)
}

#[cfg(any(unix, windows))]
#[test]
fn a_link_is_followed_only_at_or_above_the_compiles_own_roots() {
    let temp = tempfile::tempdir().unwrap();
    let (real, link) = linked_tree(temp.path());
    let package = real.join("pkg");
    let spelled = link.join("pkg");
    let source = package.join("src").join("lib.rs");
    let refused = |path: &Path, roots: &[PathBuf]| {
        let error = canonical_compiler_input(path, roots).unwrap_err();
        assert!(
            format!("{error:#}").contains("symlinked compiler input is not cacheable"),
            "{error:#}"
        );
    };

    // No link on the way: as it always was, whatever the roots.
    assert_eq!(canonical_compiler_input(&source, &[]).unwrap(), source);
    // Reached through the spelling of the compile's own root: the record
    // names the file under that root, so the link is the root's affair.
    let own = vec![package.clone(), spelled.clone()];
    assert_eq!(
        canonical_compiler_input(&spelled.join("src").join("lib.rs"), &own).unwrap(),
        source
    );
    assert_eq!(
        canonical_compiler_input(
            &spelled.join("src").join("..").join("src").join("lib.rs"),
            &own
        )
        .unwrap(),
        source
    );
    // The same path when the link is not a spelling of a root.
    refused(
        &spelled.join("src").join("lib.rs"),
        std::slice::from_ref(&package),
    );
    // A link below the root still loses what it pointed at.
    for base in [&spelled, &package] {
        refused(&base.join("selected").join("value.rs"), &own);
    }
    // A file beside the package is inside the link only as far as the
    // checkout the link stands for is one of the roots.
    let sibling = spelled
        .join("src")
        .join("..")
        .join("..")
        .join("shared")
        .join("data.txt");
    refused(&sibling, &own);
    let with_checkout = [own, vec![real.clone(), link.clone()]].concat();
    assert_eq!(
        canonical_compiler_input(&sibling, &with_checkout).unwrap(),
        real.join("shared").join("data.txt")
    );
    // `..` straight after a link is not judged by its spelling.
    refused(
        &link
            .join("..")
            .join("real")
            .join("pkg")
            .join("src")
            .join("lib.rs"),
        &with_checkout,
    );
}

#[cfg(any(unix, windows))]
#[test]
fn own_roots_are_the_spellings_that_resolve_to_this_compiles_roots() {
    let temp = tempfile::tempdir().unwrap();
    let (real, link) = linked_tree(temp.path());
    let package = real.join("pkg");
    let elsewhere = real.parent().unwrap().join("outside");
    let mut normalizer = PathNormalizer::new(vec![
        ("$WORKSPACE".into(), package.clone()),
        ("$WORKSPACE".into(), link.join("pkg")),
        // Recorded as a spelling, but it leads somewhere else.
        (
            "$WORKSPACE".into(),
            PathBuf::from(ordinary_spelling(&elsewhere)),
        ),
        ("$CHECKOUT".into(), link.clone()),
        ("$CHECKOUT".into(), real.clone()),
    ]);
    let roots = own_roots(&package, Some(&real), &normalizer);
    for root in [&package, &link.join("pkg"), &real, &link] {
        assert!(roots.contains(root), "{root:?} in {roots:?}");
    }
    assert!(
        !roots.iter().any(|root| root.ends_with("outside")),
        "{roots:?}"
    );

    // A restore spells each root through its link, as rustc would.
    assert_eq!(
        normalizer.localize("$WORKSPACE"),
        ordinary_spelling(&package)
    );
    let mut root_normalizer = normalizer.clone();
    localize_through_links(
        [&mut normalizer, &mut root_normalizer],
        &package,
        Some(&real),
    );
    for normalizer in [&normalizer, &root_normalizer] {
        assert_eq!(
            normalizer.localize("$WORKSPACE"),
            link.join("pkg").to_string_lossy()
        );
        assert_eq!(normalizer.localize("$CHECKOUT"), link.to_string_lossy());
    }
    // A root reached plainly has no such spelling.
    let plain = PathNormalizer::new(vec![("$WORKSPACE".into(), package.clone())]);
    assert_eq!(link_spelling(&plain, "$WORKSPACE", &package), None);
    assert_eq!(own_roots(&package, None, &plain).len(), 2);
}

#[test]
fn a_pin_covers_every_spelling_that_reaches_its_root() {
    let (canonical, link, other) = if cfg!(windows) {
        (
            r"\\?\C:\work\checkout",
            r"C:\link\checkout",
            r"C:\other\checkout",
        )
    } else {
        ("/work/checkout", "/link/checkout", "/other/checkout")
    };
    let spellings = |alias: Option<&str>| {
        let mut bases = vec![("$WORKSPACE".to_owned(), PathBuf::from(canonical))];
        bases.extend(alias.map(|alias| ("$WORKSPACE".to_owned(), PathBuf::from(alias))));
        PathNormalizer::new(bases).spellings("$WORKSPACE")
    };
    // Reached plainly: the canonical path alone, as before, so pinned
    // candidates stored by earlier versions still match.
    assert_eq!(pin_value(canonical, &spellings(None)), canonical);
    // Reached through a link: only by a build that spells it the same.
    let linked = pin_value(canonical, &spellings(Some(link)));
    assert_ne!(linked, canonical);
    assert_eq!(linked.lines().next(), Some(canonical));
    assert!(linked.contains(link), "{linked}");
    assert_ne!(linked, pin_value(canonical, &spellings(Some(other))));
    assert_eq!(linked, pin_value(canonical, &spellings(Some(link))));
    // A shell that writes the drive letter in lower case reaches the
    // same root the same way: its pinned results are not set apart.
    if cfg!(windows) {
        assert_eq!(
            pin_value(canonical, &spellings(Some(r"c:\work\checkout"))),
            canonical
        );
    }
}

#[test]
fn checkout_pins_and_normalized_environment_validate_per_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let first = temp.path().join("first");
    let second = temp.path().join("second");
    let identity = test_identity(&first);
    let mut candidate = empty_candidate(&identity, PROTOCOL_VERSION);
    let pin = format!("{PIN_PREFIX}$WORKSPACE");
    candidate.env = vec![EnvInput::capture(&pin, identity.pin_value(&pin))];
    candidate.action_key = compiler_action_key(&candidate.static_key, &[], &[], &candidate.env);
    assert!(validate_candidate(&candidate, &identity).is_ok());
    let other = test_identity(&second);
    let reason = validate_candidate(&candidate, &other).unwrap_err();
    assert!(reason.contains("another checkout's path"), "{reason}");

    // A normalized env-dep matches the same relative location anywhere.
    let name = "BELLOWS_TEST_NORMALIZED_DIR";
    // SAFETY: only this test reads or writes this variable.
    unsafe { env::set_var(name, second.join("out")) };
    let mut normalized = empty_candidate(&other, PROTOCOL_VERSION);
    normalized.env = vec![EnvInput::capture_normalized(
        name,
        &format!("$WORKSPACE{}out", std::path::MAIN_SEPARATOR),
    )];
    normalized.action_key = compiler_action_key(&normalized.static_key, &[], &[], &normalized.env);
    assert!(validate_candidate(&normalized, &other).is_ok());
    unsafe { env::set_var(name, second.join("elsewhere")) };
    assert!(validate_candidate(&normalized, &other).is_err());
    unsafe { env::remove_var(name) };
}

fn ar_archive(members: &[&str]) -> Vec<u8> {
    let mut out = b"!<arch>\n".to_vec();
    for name in members {
        let header = format!(
            "{:<16}{:<12}{:<6}{:<6}{:<8}{:<10}`\n",
            format!("{name}/"),
            0,
            0,
            0,
            644,
            2
        );
        out.extend_from_slice(header.as_bytes());
        out.extend_from_slice(b"xx");
    }
    out
}

#[test]
fn response_files_expand_into_the_identity_and_feed_the_compile() {
    let temp = tempfile::tempdir().unwrap();
    let file = temp.path().join("cargo-args");
    fs::write(
        &file,
        "--crate-name\nfixture\n--edition=2024\r\nsrc/lib.rs\n",
    )
    .unwrap();
    let args = vec![
        "-C".into(),
        "opt-level=3".into(),
        format!("@{}", file.display()),
    ];
    assert_eq!(
        expand_response_files(args).unwrap(),
        [
            "-C",
            "opt-level=3",
            "--crate-name",
            "fixture",
            "--edition=2024",
            "src/lib.rs"
        ]
    );
    assert!(expand_response_files(vec!["@shell:x".into()]).is_err());
    assert!(
        expand_response_files(vec![format!("@{}", temp.path().join("gone").display())]).is_err()
    );

    let mut invocation = test_invocation(temp.path(), &[], vec![]);
    let args = ["--crate-name", "fixture", "src/lib.rs"].map(str::to_owned);
    let (command, file) = rustc_command(&invocation, &args).unwrap();
    assert!(file.is_none());
    assert_eq!(command.get_args().count(), 3);
    invocation.response_file = true;
    let (command, file) = rustc_command(&invocation, &args).unwrap();
    let file = file.expect("response file");
    let passed = command
        .get_args()
        .map(|arg| arg.to_string_lossy().into_owned())
        .collect::<Vec<_>>();
    assert_eq!(passed, [format!("@{}", file.display())]);
    assert_eq!(fs::read_to_string(&file).unwrap(), args.join("\n"));
}

#[test]
fn raw_dylib_import_members_are_stored_unless_a_searched_archive_supplies_them() {
    let temp = tempfile::tempdir().unwrap();
    let mut invocation = test_invocation(temp.path(), &[], vec![]);
    let rlib = ar_archive(&["lib.rmeta", "x.rcgu.o", "kernel32.dll"]);
    assert!(check_bundled_members(&invocation, &rlib, temp.path()).is_ok());

    let unknown = ar_archive(&["lib.rmeta", "vendored.o"]);
    assert!(check_bundled_members(&invocation, &unknown, temp.path()).is_err());

    // An import library in a searched directory could be the bundled
    // source of the same member: that stays unmodeled.
    let search = temp.path().join("native");
    fs::create_dir_all(&search).unwrap();
    fs::write(search.join("kernel32.lib"), ar_archive(&["KERNEL32.dll"])).unwrap();
    invocation.native_search = vec![search];
    let error = check_bundled_members(&invocation, &rlib, temp.path()).unwrap_err();
    assert!(error.to_string().contains("kernel32.dll"), "{error}");
}

#[test]
fn diagnostic_width_is_checked_only_for_candidates_with_diagnostics() {
    let temp = tempfile::tempdir().unwrap();
    let narrow = Identity {
        diagnostic_width: Some("80".into()),
        ..test_identity(temp.path())
    };
    let wide = Identity {
        diagnostic_width: Some("200".into()),
        ..test_identity(temp.path())
    };
    let unset = test_identity(temp.path());
    let with_width = |value: &str| {
        let mut candidate = empty_candidate(&unset, PROTOCOL_VERSION);
        candidate.env = vec![EnvInput::capture(DIAGNOSTIC_WIDTH_INPUT, Some(value))];
        candidate.action_key = compiler_action_key(&candidate.static_key, &[], &[], &candidate.env);
        candidate
    };
    let silent = with_width(ANY_DIAGNOSTIC_WIDTH);
    for identity in [&narrow, &wide, &unset] {
        assert!(validate_candidate(&silent, identity).is_ok());
    }
    let rendered = with_width("80");
    assert!(validate_candidate(&rendered, &narrow).is_ok());
    let reason = validate_candidate(&rendered, &wide).unwrap_err();
    assert!(reason.contains("diagnostic width"), "{reason}");
    assert!(validate_candidate(&rendered, &unset).is_err());
    let rendered_unset = with_width("absent");
    assert!(validate_candidate(&rendered_unset, &unset).is_ok());
    assert!(validate_candidate(&rendered_unset, &narrow).is_err());
    // Candidates from before the width input were compiled without one.
    let legacy = empty_candidate(&unset, PROTOCOL_VERSION);
    assert!(validate_candidate(&legacy, &unset).is_ok());
    assert!(validate_candidate(&legacy, &narrow).is_err());

    let args = [
        "--crate-name",
        "x",
        "--diagnostic-width=120",
        "--diagnostic-width",
        "90",
    ]
    .map(str::to_owned);
    assert_eq!(diagnostic_width(&args).as_deref(), Some("120"));
    let mut invocation = test_invocation(temp.path(), &[], vec![]);
    invocation.args = args.to_vec();
    let normalizer = PathNormalizer::new(vec![]);
    assert_eq!(
        normalized_compiler_arguments(&invocation, &normalizer),
        ["--crate-name", "x"]
    );
    assert!(!has_rendered_diagnostics(
        b"{\"$message_type\":\"artifact\",\"artifact\":\"/t/libx.rmeta\",\"emit\":\"metadata\"}\n"
    ));
    assert!(has_rendered_diagnostics(
        b"{\"$message_type\":\"diagnostic\",\"message\":\"unused variable\"}\n"
    ));
    assert!(!has_rendered_diagnostics(b"\n"));
}

#[test]
fn prior_protocol_candidates_are_cleanly_rejected() {
    let workspace = std::env::temp_dir().join(format!("bellows-protocol-test-{}", now_ms()));
    let identity = test_identity(&workspace);
    let candidate = empty_candidate(&identity, PROTOCOL_VERSION - 1);
    assert_eq!(
        validate_candidate(&candidate, &identity).unwrap_err(),
        format!("unsupported candidate protocol {}", PROTOCOL_VERSION - 1)
    );
}

#[test]
fn captured_stream_lengths_describe_normalized_bytes() {
    let temp = tempfile::tempdir().unwrap();
    let workspace = temp
        .path()
        .canonicalize()
        .unwrap()
        .join("a-very-long-workspace-name");
    let out_dir = workspace.join("target/debug/deps");
    fs::create_dir_all(&out_dir).unwrap();
    let source = workspace.join("src/lib.rs");
    fs::create_dir_all(source.parent().unwrap()).unwrap();
    fs::write(&source, "pub fn answer() -> u8 { 42 }").unwrap();
    let dep_name = "fixture-abc.d";
    let rmeta_name = "libfixture-abc.rmeta";
    fs::write(out_dir.join(rmeta_name), b"metadata").unwrap();
    fs::write(
        out_dir.join(dep_name),
        format!(
            "{rmeta_name}: {}\n",
            source.to_string_lossy().replace(' ', "\\ ")
        ),
    )
    .unwrap();
    let invocation = test_invocation(&out_dir, &[dep_name, rmeta_name], vec![source]);
    let identity = test_identity(&workspace);
    let stdout = format!("compiled {}", workspace.display()).into_bytes();
    let stderr = format!("warning in {}", workspace.display()).into_bytes();
    let captured = capture_outputs(
        &invocation,
        &identity,
        stdout.clone(),
        stderr.clone(),
        // The compile started after the source was written.
        std::time::SystemTime::now() + Duration::from_secs(10),
        None,
    )
    .unwrap();
    assert!(!captured.pinned);
    assert_eq!(
        captured.candidate.files[0].path,
        format!("$WORKSPACE{0}src{0}lib.rs", std::path::MAIN_SEPARATOR)
    );
    assert_eq!(
        captured.candidate.stdout.len,
        identity.normalizer.normalize_bytes(&stdout).len() as u64
    );
    assert_eq!(
        captured.candidate.stderr.len,
        identity.normalizer.normalize_bytes(&stderr).len() as u64
    );
    assert_ne!(captured.candidate.stdout.len, stdout.len() as u64);
}

#[test]
fn recognizes_rustc_and_clippy_wrapper_invocations() {
    for compiler in ["rustc", "rustc-1.92.0", "clippy-driver"] {
        assert!(is_wrapper_invocation(&[
            OsString::from("bellows"),
            OsString::from(compiler),
            OsString::from("-vV"),
        ]));
    }
    assert!(!is_wrapper_invocation(&[
        OsString::from("bellows"),
        OsString::from("doctor"),
    ]));
}

#[test]
fn cargo_shorthand_accepts_ordinary_cargo_flags() {
    let cli =
        Cli::try_parse_from(["bellows", "cargo", "run", "--release", "-p", "flagship"]).unwrap();
    let Some(Commands::Cargo { arguments }) = cli.command else {
        panic!("cargo shorthand parsed as the wrong command");
    };
    assert_eq!(
        arguments,
        ["run", "--release", "-p", "flagship"].map(OsString::from)
    );
}

#[test]
fn parses_cacheable_library_invocation() {
    let dir = std::env::temp_dir().join(format!("bellows-cli-test-{}", now_ms()));
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("lib.rs"), "pub fn answer() -> u8 { 42 }").unwrap();
    let raw = vec![
        OsString::from("rustc"),
        OsString::from("--crate-name"),
        OsString::from("demo"),
        dir.join("lib.rs").into_os_string(),
        OsString::from("--crate-type"),
        OsString::from("lib"),
        OsString::from("--emit=dep-info,metadata,link"),
        OsString::from("-C"),
        OsString::from("extra-filename=-abc"),
        OsString::from("--out-dir"),
        dir.join("out").into_os_string(),
    ];
    let invocation = Invocation::analyze(&raw).unwrap();
    assert!(invocation.expected_names.contains("demo-abc.d"));
    assert!(invocation.expected_names.contains("libdemo-abc.rlib"));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn rejects_all_unmodeled_emit_and_custom_output_forms() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("lib.rs");
    fs::write(&source, "pub fn value() {}").unwrap();
    for extra in [
        vec!["--emit=dep-info,metadata,asm"],
        vec!["--emit=dep-info,metadata=custom.rmeta"],
        vec!["--emit=dep-info,metadata", "-ocustom"],
        vec!["--emit=dep-info,metadata", "-o", "custom"],
        vec!["--emit=dep-info,metadata", "--emit=link"],
    ] {
        let mut raw = [
            "rustc",
            "--crate-name=fixture",
            "--crate-type=rlib",
            "-Cextra-filename=-fixture",
            "--out-dir=out",
        ]
        .map(OsString::from)
        .to_vec();
        raw.push(source.clone().into_os_string());
        raw.extend(extra.iter().map(OsString::from));
        assert!(
            Invocation::analyze(&raw)
                .unwrap_err()
                .contains("unsupported emit")
        );
    }
}

#[test]
fn accepts_inert_library_link_arguments() {
    let dir = std::env::temp_dir().join(format!("bellows-cli-link-arg-{}", now_ms()));
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("lib.rs"), "pub fn answer() -> u8 { 42 }").unwrap();
    let base = vec![
        OsString::from("rustc"),
        OsString::from("--crate-name"),
        OsString::from("demo"),
        dir.join("lib.rs").into_os_string(),
        OsString::from("--crate-type=rlib"),
        OsString::from("--emit=dep-info,metadata,link"),
        OsString::from("-Cextra-filename=-abc"),
        OsString::from("--out-dir"),
        dir.join("out").into_os_string(),
    ];

    for link_args in [
        vec![
            OsString::from("-C"),
            OsString::from("link-arg=-fuse-ld=lld"),
        ],
        vec![OsString::from("-Clink-arg=-fuse-ld=lld")],
        vec![OsString::from("-Clink-args=-fuse-ld=lld")],
        vec![
            OsString::from("-C"),
            OsString::from("link-arg=-Wl,-rpath,/x"),
        ],
    ] {
        let mut raw = base.clone();
        raw.extend(link_args);
        Invocation::analyze(&raw).unwrap();
    }
    let _ = fs::remove_dir_all(dir);
}

fn analyze_with(dir: &Path, extra: &[&str]) -> std::result::Result<Invocation, String> {
    fs::create_dir_all(dir.join("out")).unwrap();
    fs::write(dir.join("lib.rs"), "pub fn answer() -> u8 { 42 }").unwrap();
    let mut raw = vec![
        OsString::from("rustc"),
        OsString::from("--crate-name=demo"),
        dir.join("lib.rs").into_os_string(),
        OsString::from("-Cextra-filename=-abc"),
        OsString::from("--out-dir"),
        dir.join("out").into_os_string(),
    ];
    raw.extend(extra.iter().map(OsString::from));
    Invocation::analyze(&raw)
}

#[test]
fn linked_crate_types_and_test_harnesses_are_modeled() {
    let temp = tempfile::tempdir().unwrap();
    let exe = std::env::consts::EXE_SUFFIX;
    let linked = |extra: &[&str]| analyze_with(temp.path(), extra).unwrap();

    let test = linked(&["--emit=dep-info,link", "--test"]);
    assert_eq!(test.kind, OutputKind::Linked);
    assert!(test.expected_names.contains(&format!("demo-abc{exe}")));
    assert!(test.owns("demo-abc.pdb") && test.owns("demo-abc") && test.owns("demo-abc.d"));
    assert!(!test.owns("demo-abcd") && !test.owns("demo-abc2.pdb"));

    let bin = linked(&[
        "--crate-type=bin",
        "--emit=dep-info,link",
        "-Clink-arg=-fuse-ld=lld",
    ]);
    assert_eq!(bin.kind, OutputKind::Linked);

    let cdylib = linked(&["--crate-type=rlib,cdylib", "--emit=dep-info,metadata,link"]);
    assert_eq!(cdylib.kind, OutputKind::Linked);
    assert!(cdylib.expected_names.contains("libdemo-abc.rlib"));
    let dll = Naming::for_target(None);
    assert!(
        cdylib
            .expected_names
            .contains(&format!("{}demo-abc{}", dll.dll_prefix, dll.dll_suffix))
    );

    // Checking a test target writes metadata only: no linker runs.
    let check = linked(&["--emit=dep-info,metadata", "--test"]);
    assert_eq!(check.kind, OutputKind::Library);
    assert!(check.expected_names.contains("libdemo-abc.rmeta"));

    let staticlib = analyze_with(
        temp.path(),
        &["--crate-type=staticlib", "--emit=dep-info,link"],
    );
    assert!(staticlib.unwrap_err().contains("staticlib"));
}

#[test]
fn target_naming_follows_the_triple() {
    let windows = Naming::for_target(Some("x86_64-pc-windows-msvc"));
    assert_eq!(
        (windows.exe_suffix, windows.dll_suffix, windows.msvc),
        (".exe", ".dll", true)
    );
    let wasm = Naming::for_target(Some("wasm32-unknown-unknown"));
    assert_eq!(
        (wasm.exe_suffix, wasm.dll_prefix, wasm.dll_suffix),
        (".wasm", "", ".wasm")
    );
    let linux = Naming::for_target(Some("x86_64-unknown-linux-gnu"));
    assert_eq!(
        (linux.exe_suffix, linux.dll_prefix, linux.dll_suffix),
        ("", "lib", ".so")
    );
}

#[test]
fn incremental_invocations_share_one_identity_apart_from_non_incremental_ones() {
    // The session path is scratch state, so every incremental compile of
    // a crate shares one identity; whether a compile is incremental is
    // not, so an incremental result never stands in for a
    // non-incremental one (a gate that builds like CI restored results a
    // fast-tier incremental probe had published, 2026-10-25).
    let temp = tempfile::tempdir().unwrap();
    let emit = ["--crate-type=rlib", "--emit=dep-info,link"];
    let plain = analyze_with(temp.path(), &emit).unwrap();
    let spaced = analyze_with(
        temp.path(),
        &[emit[0], emit[1], "-C", "incremental=/x/incr"],
    )
    .unwrap();
    let joined = analyze_with(temp.path(), &[emit[0], emit[1], "-Cincremental=/y/incr"]).unwrap();
    assert_eq!(spaced.incremental, Some(PathBuf::from("/x/incr")));
    let normalizer = PathNormalizer::new(vec![]);
    let incremental = normalized_compiler_arguments(&spaced, &normalizer);
    assert_eq!(
        normalized_compiler_arguments(&joined, &normalizer),
        incremental
    );
    assert_ne!(
        normalized_compiler_arguments(&plain, &normalizer),
        incremental
    );
    assert!(
        !incremental
            .iter()
            .any(|arg| arg.contains("incr=") || arg.contains("/incr"))
    );
}

#[test]
fn proc_macro_consumers_record_macro_names() {
    let temp = tempfile::tempdir().unwrap();
    let so = temp.path().join("libderive-abc.so");
    fs::write(&so, b"dylib").unwrap();
    let external = format!("derive={}", so.display());
    let invocation = analyze_with(
        temp.path(),
        &[
            "--crate-type=rlib",
            "--emit=dep-info,metadata,link",
            "--extern",
            &external,
            "--extern",
            "proc_macro",
        ],
    )
    .unwrap();
    assert_eq!(invocation.proc_macros, ["derive"]);
    assert!(invocation.explicit_inputs.contains(&so));
}

#[test]
fn bypasses_host_dependent_and_unmodeled_toolchain_inputs() {
    for extra in [
        vec!["-Ctarget-cpu=native"],
        vec!["-C", "target-cpu=native"],
        vec!["--sysroot", "/custom/toolchain"],
        vec!["--target=custom.json"],
        vec!["-Csave-temps"],
    ] {
        let mut raw = vec![OsString::from("rustc")];
        raw.extend(extra.into_iter().map(OsString::from));
        let reason = Invocation::analyze(&raw).unwrap_err();
        assert!(reason.contains("not modeled"), "{reason}");
    }
}

#[test]
fn native_search_paths_that_can_supply_crates_stay_unmodeled() {
    let parse =
        |args: &[&str]| native_inputs(&args.iter().map(|a| a.to_string()).collect::<Vec<_>>());
    for search in ["/native", "all=/native", "crate=/native"] {
        assert!(parse(&["-L", search]).unwrap_err().contains("not modeled"));
        assert!(
            parse(&[&format!("-L{search}")])
                .unwrap_err()
                .contains("not modeled")
        );
    }
    let (dirs, libs) = parse(&[
        "-L",
        "dependency=/deps",
        "-Lnative=/opt/sdk",
        "-L",
        "framework=/f",
        "-l",
        "static=zstd",
        "-lstatic:+verbatim=libq.a",
        "-l",
        "asound",
        "-ldylib=z",
        "-lstatic:-bundle=nb",
    ])
    .unwrap();
    assert_eq!(dirs, [PathBuf::from("/opt/sdk"), PathBuf::from("/f")]);
    assert_eq!(
        libs.iter()
            .map(|l| (l.name.as_str(), l.verbatim))
            .collect::<Vec<_>>(),
        [("zstd", false), ("libq.a", true)]
    );
    assert!(parse(&["-l", "link-arg=-foo"]).is_err());
    assert!(has_unmodeled_codegen_inputs(&[
        "-C".into(),
        "profile-use=/p.profdata".into()
    ]));
    assert!(has_unmodeled_codegen_inputs(&[
        "-Cllvm-plugins=/opt/plugin".into()
    ]));
    assert!(has_unmodeled_codegen_inputs(&[
        "-C".into(),
        "linker-plugin-lto=/opt/p".into()
    ]));
    assert!(!has_unmodeled_codegen_inputs(&["-Clinker=mold".into()]));
    assert!(!has_unmodeled_codegen_inputs(&[
        "-C".into(),
        "link-arg=-fuse-ld=lld".into()
    ]));
}

#[test]
fn only_descriptive_unstable_flags_are_modeled() {
    let args = |values: &[&str]| values.iter().map(|v| v.to_string()).collect::<Vec<_>>();
    assert_eq!(
        unmodeled_unstable_flag(&args(&[
            "-Zunstable-options",
            "-Z",
            "force-unstable-if-unmarked",
            "-Zthreads=8"
        ])),
        None
    );
    assert_eq!(
        unmodeled_unstable_flag(&args(&["-Z", "self-profile"])).as_deref(),
        Some("self-profile")
    );
    assert_eq!(
        unmodeled_unstable_flag(&args(&["-Zdump-mir=all"])).as_deref(),
        Some("dump-mir")
    );
    let temp = tempfile::tempdir().unwrap();
    let std = temp.path().join("libstd-abc.rlib");
    fs::write(&std, b"rlib").unwrap();
    let external = format!("noprelude:std={}", std.display());
    let invocation = analyze_with(
        temp.path(),
        &[
            "--crate-type=rlib",
            "--emit=dep-info,metadata,link",
            "-Zunstable-options",
            "--extern",
            &external,
        ],
    )
    .unwrap();
    assert!(invocation.explicit_inputs.contains(&std));
}

#[test]
fn checkouts_come_from_git_roots_not_launch_directories() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // A worktree has a `.git` file; a clone has a `.git` directory.
    let worktree = root.join("worktree");
    fs::create_dir_all(worktree.join("crates/macros/src")).unwrap();
    fs::write(worktree.join(".git"), "gitdir: /elsewhere\n").unwrap();
    let clone = root.join("clone");
    fs::create_dir_all(clone.join(".git")).unwrap();
    fs::create_dir_all(clone.join("crates/x")).unwrap();
    assert_eq!(
        checkout_root(&worktree.join("crates/macros")),
        Some(worktree.clone())
    );
    assert_eq!(checkout_root(&clone.join("crates/x")), Some(clone.clone()));
    assert_eq!(git_root(&root), None);

    // A record whose input lives in another checkout (a poisoned record
    // from before this check) never validates here.
    let foreign = clone.join("crates/x/value.wit");
    fs::write(&foreign, "old").unwrap();
    let mut identity = test_identity(&worktree);
    identity.checkout = Some(worktree.clone());
    let mut candidate = empty_candidate(&identity, PROTOCOL_VERSION);
    candidate.host_files = vec![FileInput {
        path: foreign.to_string_lossy().into_owned(),
        digest: digest_bytes(b"old"),
    }];
    candidate.action_key =
        compiler_action_key(&candidate.static_key, &[], &candidate.host_files, &[]);
    let reason = validate_candidate(&candidate, &identity).unwrap_err();
    assert!(reason.contains("another checkout"), "{reason}");
    // The same input is valid in its own checkout.
    identity.checkout = Some(clone.clone());
    assert!(validate_candidate(&candidate, &identity).is_ok());
    assert!(!foreign_checkout(&foreign, Some(&clone)));
    assert!(outside_checkout_roots("$HOME/Documents/other/x.wit"));
    assert!(!outside_checkout_roots("$CHECKOUT/crates/x.wit"));
}

#[test]
fn doctor_flags_target_outputs_that_name_another_checkout() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().canonicalize().unwrap();
    // A main clone with two linked worktrees.
    let main = root.join("main");
    fs::create_dir_all(main.join(".git/worktrees/a")).unwrap();
    fs::create_dir_all(main.join(".git/worktrees/b")).unwrap();
    fs::create_dir_all(main.join(".git/refs/heads")).unwrap();
    for name in ["a", "b"] {
        let tree = root.join(name);
        fs::create_dir_all(tree.join("src")).unwrap();
        fs::write(
            tree.join(".git"),
            format!(
                "gitdir: {}\n",
                main.join(".git/worktrees").join(name).display()
            ),
        )
        .unwrap();
        fs::write(main.join(".git/worktrees").join(name).join("HEAD"), "ref").unwrap();
        fs::write(tree.join("src/data.wit"), "wit").unwrap();
    }
    let a = root.join("a");
    let target = a.join("target");
    let unit = |name: &str| target.join("debug/build").join(name);
    fs::create_dir_all(unit("own-0123456789abcdef")).unwrap();
    fs::write(
        unit("own-0123456789abcdef").join("output"),
        format!(
            "cargo:rerun-if-changed={}\ncargo:rerun-if-changed={}\n",
            main.join(".git/worktrees/a/HEAD").display(),
            main.join(".git/refs/heads/main").display()
        ),
    )
    .unwrap();
    fs::create_dir_all(unit("stale-host-0123456789abcdef")).unwrap();
    fs::write(
        unit("stale-host-0123456789abcdef").join("output"),
        format!(
            "cargo:rerun-if-changed={}\n",
            main.join(".git/worktrees/b/HEAD").display()
        ),
    )
    .unwrap();
    fs::create_dir_all(target.join("debug/deps")).unwrap();
    fs::write(
        target.join("debug/deps/wasm_abi-0123456789abcdef.d"),
        format!(
            "x.rlib: {}\n# env-dep:OUT_DIR=/elsewhere\n",
            root.join("b/src/data.wit").display()
        ),
    )
    .unwrap();
    fs::write(
        target.join("debug/deps/fine-0123456789abcdef.d"),
        format!("x.rlib: {}\n", a.join("src/data.wit").display()),
    )
    .unwrap();
    assert_eq!(
        foreign_target_outputs(&target, &a),
        BTreeSet::from(["stale-host".to_owned(), "wasm-abi".to_owned()])
    );
}

#[test]
fn restored_dep_info_names_this_checkouts_env_values() {
    let temp = tempfile::tempdir().unwrap();
    let identity = test_identity(temp.path());
    let name = "BELLOWS_TEST_ENV_DEP_LOCALIZED";
    // SAFETY: only this test reads or writes this variable.
    unsafe { env::set_var(name, "C:\\here\\out") };
    let mut candidate = empty_candidate(&identity, PROTOCOL_VERSION);
    candidate.env = vec![EnvInput::capture_normalized(name, "$TARGET/out")];
    let dep_info = format!("a: b\n# env-dep:{name}=/producer/out\n# env-dep:KEEP=1\r\n");
    let localized = String::from_utf8(localize_env_deps(
        dep_info.as_bytes(),
        &candidate,
        &identity,
    ))
    .unwrap();
    assert_eq!(
        localized,
        format!("a: b\n# env-dep:{name}=C:\\\\here\\\\out\n# env-dep:KEEP=1\r\n")
    );
    unsafe { env::remove_var(name) };
}

#[test]
fn diagnostics_name_this_checkouts_real_paths() {
    let roots = vec![
        (
            "/bellows/workspace".to_owned(),
            "/home/dev/checkout a".to_owned(),
        ),
        (
            "/bellows/target".to_owned(),
            "/home/dev/checkout a/target".to_owned(),
        ),
    ];
    assert_eq!(
        devirtualize_line(
            b"error: --> /bellows/workspace/tests/ui/fail.rs:3:5\n",
            &roots
        ),
        b"error: --> /home/dev/checkout a/tests/ui/fail.rs:3:5\n"
    );
    let json = br#"{"rendered":"--> /bellows/workspace/src/lib.rs","spans":[{"file_name":"/bellows/target/out/gen.rs"}]}"#;
    let mut line = json.to_vec();
    line.extend_from_slice(b"\r\n");
    let converted = devirtualize_line(&line, &roots);
    assert!(converted.ends_with(b"\r\n"));
    let value: serde_json::Value =
        serde_json::from_slice(&converted[..converted.len() - 2]).unwrap();
    assert_eq!(value["rendered"], "--> /home/dev/checkout a/src/lib.rs");
    assert_eq!(
        value["spans"][0]["file_name"],
        "/home/dev/checkout a/target/out/gen.rs"
    );
    assert_eq!(devirtualize_line(b"unrelated\n", &roots), b"unrelated\n");
}

#[test]
fn library_compiles_accept_a_linker_they_never_run() {
    let temp = tempfile::tempdir().unwrap();
    let invocation = analyze_with(
        temp.path(),
        &[
            "--crate-type=rlib",
            "--emit=dep-info,metadata,link",
            "-Clinker=/opt/mold/cc",
            "-Lnative=/usr/lib",
        ],
    )
    .unwrap();
    assert_eq!(invocation.kind, OutputKind::Library);
}

#[test]
fn rustc_library_link_arguments_are_byte_inert() {
    let dir = std::env::temp_dir().join(format!("bellows-cli-link-inert-{}", now_ms()));
    let plain = dir.join("plain");
    let linked = dir.join("linked");
    fs::create_dir_all(&plain).unwrap();
    fs::create_dir_all(&linked).unwrap();
    let source = dir.join("lib.rs");
    fs::write(&source, "pub fn answer() -> u8 { 42 }").unwrap();

    let compile = |out_dir: &Path, with_link_arg: bool| {
        let mut command = Command::new("rustc");
        command
            .arg("--crate-name=demo")
            .arg(&source)
            .arg("--crate-type=rlib")
            .arg("--emit=link,metadata")
            .arg("--out-dir")
            .arg(out_dir);
        if with_link_arg {
            command.arg("-Clink-arg=-fuse-ld=lld");
        }
        assert!(command.status().unwrap().success());
    };
    compile(&plain, false);
    compile(&linked, true);
    for output in ["libdemo.rlib", "libdemo.rmeta"] {
        assert_eq!(
            fs::read(plain.join(output)).unwrap(),
            fs::read(linked.join(output)).unwrap()
        );
    }
    let _ = fs::remove_dir_all(dir);
}

fn analyzed(crate_type: &str, extra: &[&str]) -> Invocation {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir_all(temp.path().join("out")).unwrap();
    fs::write(temp.path().join("main.rs"), "fn main() {}").unwrap();
    let mut raw = vec![
        OsString::from("rustc"),
        OsString::from("--crate-name"),
        OsString::from("demo"),
        temp.path().join("main.rs").into_os_string(),
        OsString::from("--crate-type"),
        OsString::from(crate_type),
        OsString::from("--emit=dep-info,link"),
        OsString::from("-C"),
        OsString::from("extra-filename=-abc"),
        OsString::from("--out-dir"),
        temp.path().join("out").into_os_string(),
    ];
    raw.extend(extra.iter().map(OsString::from));
    Invocation::analyze(&raw).unwrap()
}

const WINDOWS_HOST: Option<&str> = Some("x86_64-pc-windows-msvc");
const LINUX_HOST: Option<&str> = Some("x86_64-unknown-linux-gnu");

#[test]
fn path_reaches_a_key_only_where_it_can_choose_the_linker() {
    let path = |crate_type: &str, extra: &[&str], host, vc_environment| {
        path_use_with(&analyzed(crate_type, extra), host, vc_environment)
    };
    assert_eq!(path("lib", &[], WINDOWS_HOST, false), PathUse::None);
    assert_eq!(
        path("lib", &["-Clinker-flavor=lld-link"], LINUX_HOST, false),
        PathUse::None
    );
    let msvc = ["--target", "x86_64-pc-windows-msvc"];
    assert_eq!(path("bin", &msvc, WINDOWS_HOST, false), PathUse::None);
    assert_eq!(
        path(
            "bin",
            &[msvc[0], msvc[1], "-C", "linker-flavor=lld-link"],
            WINDOWS_HOST,
            false
        ),
        PathUse::Linker("lld-link")
    );
    assert_eq!(
        path(
            "cdylib",
            &["--target", "wasm32-unknown-unknown"],
            LINUX_HOST,
            false
        ),
        PathUse::None
    );
    assert_eq!(
        path(
            "bin",
            &["--target", "x86_64-unknown-linux-gnu"],
            LINUX_HOST,
            false
        ),
        PathUse::Whole
    );
    assert_eq!(
        path(
            "bin",
            &[
                "--target",
                "x86_64-unknown-linux-gnu",
                "-Clinker-flavor=gcc"
            ],
            LINUX_HOST,
            false
        ),
        PathUse::Whole
    );
}

#[test]
fn emscripten_links_with_the_emcc_on_path() {
    // The other wasm targets link with the sysroot's rust-lld.
    for target in ["wasm32-unknown-emscripten", "asmjs-unknown-emscripten"] {
        assert_eq!(
            path_use_with(&analyzed("bin", &["--target", target]), WINDOWS_HOST, false),
            PathUse::Whole,
            "{target}"
        );
    }
    for target in ["wasm32-unknown-unknown", "wasm32-wasip1", "wasm32v1-none"] {
        assert_eq!(
            path_use_with(&analyzed("bin", &["--target", target]), LINUX_HOST, false),
            PathUse::None,
            "{target}"
        );
    }
}

#[test]
fn a_host_build_follows_the_hosts_linker_not_the_bellows_binary() {
    // No `--target`: rustc links for its own host, whatever Bellows was
    // built for. A gcc-linked windows-gnu host keeps PATH in the key.
    let host_build = analyzed("bin", &[]);
    assert_eq!(
        path_use_with(&host_build, Some("x86_64-pc-windows-gnu"), false),
        PathUse::Whole
    );
    assert_eq!(
        path_use_with(&host_build, LINUX_HOST, false),
        PathUse::Whole
    );
    assert_eq!(
        path_use_with(&host_build, WINDOWS_HOST, false),
        PathUse::None
    );
    // An unknown host assumes nothing.
    assert_eq!(path_use_with(&host_build, None, false), PathUse::Whole);
}

#[test]
fn msvc_links_with_the_link_exe_on_path_when_visual_studio_is_not_asked() {
    let msvc = analyzed("bin", &["--target", "x86_64-pc-windows-msvc"]);
    // A loaded Visual Studio environment puts its link.exe first on PATH.
    assert_eq!(
        path_use_with(&msvc, WINDOWS_HOST, true),
        PathUse::Linker("link.exe")
    );
    // A cross build from another system has no Visual Studio to ask.
    assert_eq!(
        path_use_with(&msvc, LINUX_HOST, false),
        PathUse::Linker("link.exe")
    );
    assert_eq!(path_use_with(&msvc, WINDOWS_HOST, false), PathUse::None);
}

#[test]
fn the_host_is_read_from_the_compiler_version() {
    let version = b"rustc 1.92.0 (abc 2026-01-01)
binary: rustc
host: x86_64-pc-windows-gnu
release: 1.92.0
";
    assert_eq!(
        host_triple(version).as_deref(),
        Some("x86_64-pc-windows-gnu")
    );
    assert_eq!(
        host_triple(
            b"rustc 1.92.0
"
        ),
        None
    );
}

#[test]
fn compile_keys_leave_out_the_shell_but_build_scripts_keep_it() {
    // Build-script runs use the full relevant environment.
    for name in ["PATH", "HOME", "LANG", "LC_ALL", "TZ"] {
        assert!(is_relevant_environment_name(name), "{name}");
    }
    assert!(!is_relevant_environment_name("RUSTUP_AUTO_INSTALL"));
    let normalizer = PathNormalizer::new(Vec::new());
    // The test process has PATH; the others may be unset, so only check
    // that none of them survives.
    for path_use in [PathUse::None, PathUse::Linker("lld-link")] {
        let environment = compile_environment(&normalizer, &path_use);
        for name in ["PATH", "HOME", "LANG", "LC_ALL", "TZ"] {
            assert!(!environment.contains_key(name), "{name} in {path_use:?}");
        }
    }
    assert!(compile_environment(&normalizer, &PathUse::Whole).contains_key("PATH"));
}

#[test]
fn cargos_incremental_switches_never_reach_a_key() {
    // CARGO_INCREMENTAL and CARGO_BUILD_INCREMENTAL (build.incremental) reach
    // rustc only as `-C incremental=`, which Cargo passes for its local units
    // alone and the key holds as `-Cincremental`. Keyed by name as well, an
    // incremental build missed every dependency and build-script run another
    // build had stored (Manifold's build host, run_incremental, 2026-11-28).
    for name in [
        "CARGO_INCREMENTAL",
        "CARGO_BUILD_INCREMENTAL",
        "CARGO_PROFILE_RELEASE_INCREMENTAL",
        "CARGO_PROFILE_TEST_FAST_INCREMENTAL",
    ] {
        assert!(!is_relevant_environment_name(name), "{name}");
    }
    // Only the profile switch itself: a profile's other settings stay keyed
    // where they were, and a name that names no profile is not a switch.
    assert!(is_relevant_environment_name("CARGO_PROFILE_RELEASE_DEBUG"));
    assert!(!is_profile_incremental_switch("CARGO_PROFILE__INCREMENTAL"));
    assert!(!is_profile_incremental_switch("CARGO_PROFILE_INCREMENTAL"));
    let normalizer = PathNormalizer::new(Vec::new());
    let vars = |incremental: &[(&str, &str)]| {
        let mut vars = vec![("RUSTFLAGS".to_string(), "-Dwarnings".to_string())];
        vars.extend(
            incremental
                .iter()
                .map(|(name, value)| (name.to_string(), value.to_string())),
        );
        vars
    };
    let plain = relevant_environment_of(vars(&[]), &normalizer, false);
    for incremental in [
        &[("CARGO_BUILD_INCREMENTAL", "true")][..],
        &[("CARGO_INCREMENTAL", "1")],
        &[("CARGO_PROFILE_RELEASE_INCREMENTAL", "true")],
        &[
            ("CARGO_INCREMENTAL", "0"),
            ("CARGO_BUILD_INCREMENTAL", "false"),
        ],
    ] {
        // A build-script run's environment and a compile's are the same.
        let set = relevant_environment_of(vars(incremental), &normalizer, false);
        assert_eq!(set, plain, "{incremental:?}");
        assert_eq!(
            without_shell(set, &PathUse::None),
            without_shell(plain.clone(), &PathUse::None),
            "{incremental:?}"
        );
    }
}

#[test]
fn windows_keys_each_variable_in_one_spelling() {
    let normalizer = PathNormalizer::new(Vec::new());
    let vars = || {
        [
            ("Path", r"C:\bin"),
            ("Home", r"C:\Users\me"),
            ("ucrtversion", "10.0"),
            ("Cargo_Pkg_Name", "demo"),
            ("RUSTFLAGS", "-Dwarnings"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
    };
    let windows = relevant_environment_of(vars(), &normalizer, true);
    assert_eq!(
        windows.keys().map(String::as_str).collect::<Vec<_>>(),
        ["CARGO_PKG_NAME", "HOME", "PATH", "RUSTFLAGS", "UCRTVersion"]
    );
    // On other systems `Path` is a different variable from `PATH`.
    let posix = relevant_environment_of(vars(), &normalizer, false);
    assert_eq!(
        posix.keys().map(String::as_str).collect::<Vec<_>>(),
        ["RUSTFLAGS"]
    );
    // So the shell's variables leave a compile key however they are spelled.
    let compile = without_shell(windows.clone(), &PathUse::None);
    assert_eq!(
        compile.keys().map(String::as_str).collect::<Vec<_>>(),
        ["CARGO_PKG_NAME", "RUSTFLAGS", "UCRTVersion"]
    );
    assert!(without_shell(windows, &PathUse::Whole).contains_key("PATH"));
}

#[test]
fn excludes_per_run_ci_environment_from_static_keys() {
    assert!(!is_relevant_environment_name("GITHUB_RUN_ID"));
    assert!(!is_relevant_environment_name("GITHUB_ENV"));
    assert!(!is_relevant_environment_name("BELLOWS_AUTH_TOKEN"));
    assert!(is_relevant_environment_name("RUSTFLAGS"));
    assert!(is_relevant_environment_name("CARGO_MANIFEST_DIR"));
    assert!(is_relevant_environment_name("CC_x86_64_unknown_linux_gnu"));
    assert!(is_relevant_environment_name("CLIPPY_ARGS"));
    assert!(is_relevant_environment_name("CLIPPY_CONF_DIR"));
}

#[test]
fn cargos_network_and_cache_housekeeping_never_reach_a_key() {
    // Manifold's build host runs every job with CARGO_NET_OFFLINE=true and
    // CARGO_CACHE_AUTO_CLEAN_FREQUENCY=never: Cargo's own download and
    // cache-cleaning settings, which no compile sees. Keyed, a build without
    // them (a developer's, a warmer's) missed every unit a job had stored
    // (zv-quality's lane zvq-boot, job 11294, 2026-12-07).
    for name in [
        "CARGO_NET_OFFLINE",
        "CARGO_NET_RETRY",
        "CARGO_NET_GIT_FETCH_WITH_CLI",
        "CARGO_HTTP_TIMEOUT",
        "CARGO_HTTP_MULTIPLEXING",
        "CARGO_CACHE_AUTO_CLEAN_FREQUENCY",
    ] {
        assert!(!is_relevant_environment_name(name), "{name}");
    }
    let normalizer = PathNormalizer::new(Vec::new());
    let vars = |offline: &str, clean: &str| {
        [
            ("CARGO_NET_OFFLINE", offline),
            ("CARGO_CACHE_AUTO_CLEAN_FREQUENCY", clean),
            ("CARGO_PKG_NAME", "demo"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
    };
    for case_insensitive in [false, true] {
        let host = relevant_environment_of(vars("true", "never"), &normalizer, case_insensitive);
        let other = relevant_environment_of(vars("false", "1 day"), &normalizer, case_insensitive);
        assert_eq!(host, other);
    }
    // Package metadata still reaches the key.
    assert!(is_relevant_environment_name("CARGO_PKG_NAME"));
}

#[test]
fn a_build_schedulers_label_never_reaches_a_key() {
    // cargo-hold marks everything inside a hold with the holder's label:
    // by default the name of the folder Cargo was started in.
    for name in ["CARGO_HOLD_ACTIVE", "CARGO_HOLD_LABEL", "CARGO_HOLD_SKIP"] {
        assert!(!is_relevant_environment_name(name), "{name}");
    }
    let normalizer = PathNormalizer::new(Vec::new());
    let vars = |label: &str| {
        [
            ("CARGO_HOLD_ACTIVE", label),
            ("Cargo_Hold_Label", label),
            ("CARGO_PKG_NAME", "demo"),
        ]
        .map(|(name, value)| (name.to_string(), value.to_string()))
    };
    // Neither a compile's key nor a build-script run's, which keeps the
    // whole relevant environment, differs between two labels.
    for case_insensitive in [false, true] {
        let one = relevant_environment_of(vars("worktree-one"), &normalizer, case_insensitive);
        let two = relevant_environment_of(vars("worktree-two"), &normalizer, case_insensitive);
        assert_eq!(one, two);
        assert_eq!(
            one.keys().map(String::as_str).collect::<Vec<_>>(),
            ["CARGO_PKG_NAME"]
        );
    }
}

#[test]
fn every_compile_key_holds_the_keying_salt() {
    // Results stored before the `-Cincremental` marker hold incremental
    // compiles under plain keys; this salt is what keeps them from being
    // found. It changes only deliberately, with a note in docs/protocol.md.
    assert_eq!(COMPILE_KEYING, b"incremental-marker-v1");
    // And the key itself holds it: the header build_identity hashes equals the
    // fields recomputed here with the salt, so dropping the salt from the key
    // fails this test, not only changing the constant.
    let mut header = blake3::Hasher::new();
    hash_key_header(&mut header, b"rustc 1.2.3", b"dep-info", "lib");
    let mut expected = blake3::Hasher::new();
    let protocol = PROTOCOL_VERSION.to_string();
    for (name, bytes) in [
        ("protocol", protocol.as_bytes()),
        ("compiler", b"rustc 1.2.3".as_slice()),
        ("dep-info-format", b"dep-info".as_slice()),
        ("keying", COMPILE_KEYING),
        ("output-kind", b"lib".as_slice()),
    ] {
        hash_field(&mut expected, name, bytes);
    }
    assert_eq!(header.finalize(), expected.finalize());
}

/// One digest over the compile and build-script keys' shape: the functions
/// that build both keys, run on fixed inputs, and every constant and list they
/// read. A change to any of them changes the digest and fails
/// [`key_schema_matches_history`] until `KEY_SCHEMA` is bumped and a row is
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
fn key_schema_fingerprint() -> String {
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

    let mut invocation = test_invocation(
        Path::new("/work/ws/target/debug/deps"),
        &[],
        vec![PathBuf::from("/work/ws/src/lib.rs")],
    );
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

/// Every key shape that has shipped, oldest first: its `KEY_SCHEMA` and the
/// digest of [`key_schema_fingerprint`] at that schema. A digest never changes
/// under a number already here; a key change appends a row with
/// `KEY_SCHEMA + 1`, and `KEY_SCHEMA` itself moves in the same commit.
const KEY_SCHEMA_HISTORY: &[(u32, &str)] = &[
    (
        2,
        "7ca3c68587516a797df665db0883f5f2015bc61b5772538d26799061d07a53c7",
    ),
    (
        3,
        "7f19fb29266d7c98d9badf99350e467a9c281016fe026e894f5d52a890549b24",
    ),
];

#[test]
fn key_schema_matches_history() {
    let actual = key_schema_fingerprint();
    for pair in KEY_SCHEMA_HISTORY.windows(2) {
        assert!(
            pair[0].0 < pair[1].0,
            "KEY_SCHEMA_HISTORY schemas must strictly increase: {} then {}",
            pair[0].0,
            pair[1].0
        );
    }
    let mut seen = BTreeSet::new();
    for (schema, digest) in KEY_SCHEMA_HISTORY {
        assert!(
            seen.insert(*digest),
            "KEY_SCHEMA_HISTORY holds the digest of schema {schema} twice: a new digest needs a new schema number"
        );
    }
    assert_eq!(
        KEY_SCHEMA_HISTORY.last().copied(),
        Some((KEY_SCHEMA, actual.as_str())),
        "the compile or build-script key's shape changed, or KEY_SCHEMA_HISTORY is not current: bump KEY_SCHEMA to {} and append the row ({}, \"{actual}\") to KEY_SCHEMA_HISTORY in the same commit (a row already there never changes); actual digest: {actual}",
        KEY_SCHEMA + 1,
        KEY_SCHEMA + 1,
    );
}

#[test]
fn key_schema_flag_prints_only_the_number() {
    assert_eq!(key_schema_output(), KEY_SCHEMA.to_string());
    let cli = Cli::try_parse_from(["bellows", "--key-schema"]).unwrap();
    assert!(cli.key_schema);
    assert!(cli.command.is_none());
    // It stands alone, and an ordinary command leaves it off.
    assert!(Cli::try_parse_from(["bellows", "--key-schema", "doctor"]).is_err());
    let cli = Cli::try_parse_from(["bellows", "doctor"]).unwrap();
    assert!(!cli.key_schema);
}

#[test]
fn only_build_script_keys_keep_cargos_network_settings() {
    // A build script may download when Cargo is not offline, so it keeps
    // CARGO_NET_* and CARGO_HTTP_*; a compile never sees them.
    let normalizer = PathNormalizer::new(Vec::new());
    for name in ["CARGO_NET_OFFLINE", "CARGO_HTTP_PROXY", "CARGO_HTTP_CAINFO"] {
        assert!(!is_relevant_environment_name(name), "{name}");
        assert!(is_relevant_build_script_environment_name(name), "{name}");
    }
    // Housekeeping no script can use is out of both.
    assert!(!is_relevant_build_script_environment_name(
        "CARGO_CACHE_AUTO_CLEAN_FREQUENCY"
    ));
    let vars = |offline: &str| {
        [("CARGO_NET_OFFLINE", offline), ("CARGO_PKG_NAME", "demo")]
            .map(|(name, value)| (name.to_string(), value.to_string()))
    };
    let script_key = |offline: &str| {
        let environment = environment_of(
            vars(offline),
            &normalizer,
            false,
            is_relevant_build_script_environment_name,
        );
        build_script::static_key(&build_script::StaticKeyInputs {
            script_digest: "script",
            args: &[],
            cwd: "$WORKSPACE",
            compiler: None,
            tools: &[],
            environment: &environment,
        })
    };
    assert_ne!(script_key("true"), script_key("false"));
    assert_eq!(script_key("true"), script_key("true"));
    for case_insensitive in [false, true] {
        assert_eq!(
            relevant_environment_of(vars("true"), &normalizer, case_insensitive),
            relevant_environment_of(vars("false"), &normalizer, case_insensitive)
        );
    }
}
