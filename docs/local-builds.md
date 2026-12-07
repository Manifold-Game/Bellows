# Local build acceleration

`bellows local` makes Bellows useful without CI infrastructure:

```bash
cargo build --release --manifest-path /path/to/Bellows/Cargo.toml --bins
cd /path/to/manifold
/path/to/Bellows/target/release/bellows cargo run --release -p flagship
```

`bellows cargo …` is the normal local interface. It expands to `bellows
local -- cargo …`; the explicit form remains available for non-Cargo commands
and cache-directory overrides.

The parent command performs store maintenance once, installs itself as Cargo's
`RUSTC_WRAPPER`, and marks the wrapper as local-only. Wrapper processes open
the store through a constant-time hot path and never construct the HTTP client.
Nested Cargo commands inherit the wrapper and local-only environment.

`bellows run` uses a `bellowsd` server instead (default
`http://127.0.0.1:7878`). If the server does not answer, every compile falls
back to plain, uncached rustc; `bellows run` says so before and after the
build. Set `BELLOWS_REQUIRE_SERVER=1` to make an unreachable server an error
instead, for example on a build machine that must never run uncached. On a
machine with no server, use `bellows cargo …`.

Cargo passes rustc its arguments in a response file (`@path`) when the
command line is too long for the platform, as `-Zbuild-std` builds are on
Windows. Bellows reads the file's arguments into the identity (the file's own
path is scratch) and compiles through a response file of its own.

## What gets faster

Bellows complements Cargo rather than replacing its local fingerprints:

- Cargo skips artifacts already present in the selected `target/`.
- Bellows restores rlibs, metadata, and dep-info when Cargo invokes rustc after
  a clean, branch switch, worktree change, or target-dir change. That includes
  crates that load procedural macros, crates that receive Cargo's propagated
  `-L native=` search paths, and crates built with `-C linker=`.
- Final links are restored too: binaries, `--test` harnesses, examples,
  `cdylib`/`dylib`, procedural-macro crates, and build-script executables. Their
  identity includes every file the linker reads (see
  [linked outputs](linked-outputs.md)).
- Build-script runs are restored: their `OUT_DIR` tree and Cargo directives.
- Profiles that pass rustc identical arguments share results, for example
  `release` and a `test-fast` profile that inherits it.
- Exact declared actions restore complete output trees.

A result is shared between worktrees unless its bytes embed a checkout path.
For example, a test that bakes `env!("CARGO_MANIFEST_DIR")` to find fixtures is
restored only in the checkout that produced it. `bellows stats` reports stored
results as *shareable* or *pinned to checkout*. Reading `CARGO_MANIFEST_DIR`
at run time (Cargo and nextest set it for test processes) makes such a test
shareable.

Variables that only schedule or decorate a build are never part of a key:
Cargo's job count and terminal settings, the cache clean frequency
(`CARGO_CACHE_AUTO_CLEAN_FREQUENCY`), and the `CARGO_HOLD_*` marks of
cargo-hold, a scheduler in front of Cargo whose label is by default the name
of the folder a build was started in. Cargo's network settings
(`CARGO_NET_*`, such as `CARGO_NET_OFFLINE`, and `CARGO_HTTP_*`) decide how
Cargo fetches, not what a compile produces, so they are not part of a compile's
key either. A build-script run's key keeps them: a script may download when it
is not offline.

A build or a cache warmer therefore shares build-script runs with the build
host's jobs only when it sets the same network variables: a run keyed under
`CARGO_NET_OFFLINE=true` is a miss for a build without it, and the other way
round (this was part of zv-quality's `zvq-boot` miss). The host's jobs agree
among themselves, so they are unaffected. Warmers and lanes should match the
host's setting. Passing `cargo --offline` (the flag) instead of the variable
`CARGO_NET_OFFLINE=true` gives different keys too: the flag is not in the
environment a build script sees, so the key does not carry it.

A pinned result is dead weight once its checkout is deleted, as a finished
git worktree is. The local store records which checkout each pinned result
belongs to, and every local collection (`bellows gc --local` and a build's
[own](#a-budget-that-enforces-itself)) evicts the results of checkouts that no
longer exist, whatever the budget. A checkout on a volume that is merely
unplugged or unmounted is left alone. See the
[runbook](operations.md#capacity-and-recovery) for the exact rules.

A package reached through a linked folder is cached too: a project that
depends on `../engine/crates/x`, where `engine` is a junction or symlink to
another checkout, restores `x` on a fresh build. The files behind the link
decide, so moving the link to a checkout with different sources is a miss.
A link *inside* a package or checkout still bypasses (`symlink_input`); see
[linked outputs](linked-outputs.md#changes-made-during-implementation).

## Incremental edit loops

`bellows run` no longer forces `CARGO_INCREMENTAL=0`. An incremental rustc
invocation is looked up with its session directory removed from the key, so a
fresh worktree restores workspace members like any other crate. Whether a
compile is incremental stays in the key (as a bare `-Cincremental`): an
incremental result is never restored into a non-incremental build, nor the
other way round. Versions before this marker published incremental compiles
under their plain keys, so every compile key also holds a keying salt, and
compile results stored by those versions are not found again: the first build
after the upgrade is cold once (see docs/protocol.md). On a miss rustc
compiles with incremental enabled, in a per-unit session directory beneath
Cargo's own (`{crate}-bellows{extra}`, still removed by `cargo clean -p`).
Only a compile that started without a session is published. Edit-loop
recompiles that reuse a session stay in their checkout.

## Build-script runs

After a build script is compiled or restored, a Bellows launcher takes its
place and Cargo runs that instead. The launcher restores a verified earlier
run, or runs the real script and records it. Identity follows Cargo's rerun
model: the script binary, `$RUSTC -vV`, the resolved C/C++ drivers, the
relevant environment, and the declared `rerun-if-changed` paths (the whole
package when none are declared) and `rerun-if-env-changed` values. A
directory input counts by its recursive listing as well as its files'
contents, so adding, removing or renaming a file in it is a miss, as it is a
rerun for Cargo. (Before 0.3.8 only the files present when a run was recorded
were checked, so a file added later could restore a stale run; 0.3.8 records
build scripts under a new identity and never reads those runs.) Nested
Cargo target directories inside `OUT_DIR` (marked by `CACHEDIR.TAG`) are
scratch and are not stored. Only runs that began with an empty `OUT_DIR` are
published. Other host tools a script invokes are a trusted boundary, as for
declared actions. Set `BELLOWS_BUILD_SCRIPTS=0` to run scripts directly.
Without a Bellows session, the launcher simply runs the real script.

## Sharing a service with CI

`BELLOWS_READ_ONLY=1` restores verified results but never publishes. A CI job
on a developer's machine can consume the local service this way without
writing results produced by pull-request code into it.

## Storage

The default state directory is:

- `$BELLOWS_STATE_DIR`, when set;
- otherwise `$XDG_CACHE_HOME/bellows`;
- otherwise `~/.cache/bellows` on Unix;
- otherwise `%LOCALAPPDATA%/Bellows` on Windows.

Inspect and bound it with:

```bash
bellows stats --local
bellows stats --local --json
bellows gc --local --max-mb 20000
bellows explain --local --latest --summary
export BELLOWS_MAX_MB=20000   # or let every wrapped build keep the store to a budget
```

This version stores cache objects in `store-v6` below this state directory,
leaving older caches intact. Large file digests are memoized by file identity
in `digests-v1`, and entries unused for 14 days are pruned. Each wrapped build has an ID; `--latest`, `--session ID`,
and `--crate NAME` select relevant diagnostics. Logs rotate at 16 MiB with two
backups. See [diagnosing builds](diagnostics.md) for precise miss reasons and JSON.

Collection is reference-aware. If collection or manual damage leaves a
declared record without all of its blobs, the next local action removes the
stale record and executes normally. Compiler artifacts retain the existing
eight-candidate-per-static-key policy.

### A budget that enforces itself

Without a budget a local store only grows, until someone runs `bellows gc`.
Set one and wrapped builds keep to it themselves:

```bash
export BELLOWS_MAX_MB=100000   # mebibytes, for each local store
```

- When a wrapped build (`bellows cargo`, `bellows local`, `bellows run`)
  finishes and its store holds more than the budget, the build runs the same
  least-recently-used collection as `bellows gc`, down to 80% of the budget,
  so the builds that follow have room before another collection is due. The
  build summary gains one line, for example
  `COLLECTED cache  101.3 GiB → 78.0 GiB of a 97.7 GiB budget · evicted 4120 of 15873 records · 9311 blobs · 6.2s`.
  It also says how many of them were pinned to checkouts that no longer
  exist. A store within its budget is left alone and not mentioned.
- The budget applies to each store on its own: `store-v6` (used by
  `bellows cargo` and `bellows local`) and `l1-v6` beside it (used by
  `bellows run`). A state directory used both ways holds up to twice the
  budget.
- `BELLOWS_MAX_EXECUTABLE_MB` gives final executables their own share of the
  budget, as `bellows gc --max-executable-mb` does (see the
  [runbook](operations.md#capacity-and-recovery)). It is applied whenever a
  build collects, and needs `BELLOWS_MAX_MB`.
- Builds that share a store are safe. Collections take the store's
  collection lock (`.gc.lock`), so a build that finishes while another is
  collecting leaves it to that one and says nothing. A collection never
  deletes a blob written since it started, an unreferenced blob younger than
  the one-hour publication grace, or a record published or reused since it
  started. A store can therefore stay above its budget while builds are
  writing to it; the line says so.
- With `BELLOWS_MAX_MB` unset nothing is collected automatically. A store
  that has reached 20 GiB then says so in one line after every build that
  uses it. `BELLOWS_MAX_MB=0` declares the store unbounded and silences that
  line.
- A value that is not a whole number stops the command before it builds. A
  collection that fails is reported in the summary and never fails the build.
- `bellows stats --local` shows the budget, what the daemonless store holds,
  and what the `bellows run` store in the same state directory holds.
  `--json` carries them in `budget`.

`bellows run` keeps its local store in `BELLOWS_STATE_DIR`, or in
`<workspace>/.bellows` when that is unset, so every checkout then grows a
private store. Set `BELLOWS_STATE_DIR` to one directory for the machine to
share a single store, and one budget, between checkouts.

## Disk space: shared blocks and sweeping

### Shared blocks

A compiler result restored from a local store is cloned out of the store,
and a freshly compiled output is cloned into it, wherever the filesystem
can clone between the two paths: ReFS (including a Windows Dev Drive),
Btrfs, XFS and other Linux filesystems with `FICLONE`. A clone shares the
blob's disk blocks copy-on-write, so a restored library, test binary or
program database takes no space of its own, however many target
directories hold it, until it is rewritten. Keep the state directory
(`BELLOWS_STATE_DIR`) on the same volume as your checkouts to get this:
across volumes, and on NTFS, ext4 or tmpfs, outputs are copied as before.
`BELLOWS_CLONE=0` always copies.

Clones are not hard links. When Cargo or rustc later rewrites an output in
place, the rewritten blocks become the output's own and the blob keeps its
bytes. Every clone is hashed before it is used (a restored output before it
is moved into place, a stored blob before it is committed), so the store's
integrity checks are unchanged. Dep-info files, which Bellows rewrites for
each checkout, and the packed `OUT_DIR` trees of build-script runs are still
written out. Sizes Bellows reports (`bellows stats`, budgets) are the sizes
of the files, not the space they occupy: a store collection frees no space
for blobs a target directory still shares.

Measured on one checkout's `cargo test -p manifold-physics --no-run` (208
crates; 3.0 GiB of target directory, 1.9 GiB of it restorable), with the
store on the same volume. A cold build fills one target directory and the
store; a restore fills a second, empty target directory from the store:

| Volume | Step | Copied (`BELLOWS_CLONE=0`) | Cloned |
|---|---|---|---|
| ReFS Dev Drive (Windows 11) | cold build | 4.4 GiB | 3.1 GiB |
| ReFS Dev Drive (Windows 11) | restore | 1.6 GiB | 0.35 GiB |
| Btrfs, zstd (Linux) | cold build | 4.8 GiB | 2.3 GiB |
| Btrfs, zstd (Linux) | restore | 1.7 GiB | 1.5 MiB |

The ReFS figures are the volume's free space before and after each step
(other builds wrote to it meanwhile, about 0.1 GiB either way); 1.4 of the
restored 1.9 GiB was checked to occupy the store blobs' own clusters. The
Btrfs figures are `btrfs filesystem du` exclusive and shared extents.

### Sweeping target directories

Cargo never deletes a unit it stops using. Every toolchain update,
dependency bump, feature change or `RUSTFLAGS` change builds new copies
beside the old ones, and a long-lived target directory ends up holding
several copies of most crates. `bellows sweep` deletes the superseded ones:

```bash
bellows sweep target                    # one or more target directories
bellows sweep --dry-run --verbose target
bellows sweep --json ~/src/*/target
```

For each profile it reads Cargo's fingerprints. Units that build the same
crate the same way (target kind, source, profile, platform and features)
replace one another; the newest one stays, with everything it depends on,
and so does any unit built no more than `--grace-hours` (default 24) before
its replacement. Everything else goes: the unit's `deps/` and `examples/`
files, its fingerprint, its `build/` directory and its Bellows incremental
session. An incremental directory goes too once its crate has been built
without it for the grace period (Bellows restored the crate, or the profile
stopped compiling incrementally); the rest keep only their newest session.
Losing an incremental session never makes a fresh unit rebuild; the crate's
next edit just compiles it from scratch.

- Cargo writes nothing for a unit it finds fresh, so when a unit was built is
  the only record of its use. Two commands that build a crate two ways (a
  `-p` subset and `--workspace` unify features differently) keep both while
  each is rebuilt within the grace period of the other. Past it the older
  one goes, and that command builds it again: from the Bellows cache, which
  with shared blocks costs a clone.
- A target directory a build is using is skipped: the sweep takes Cargo's
  own locks on every profile first. A fingerprint it cannot read (a Cargo
  version with another format) stops the sweep of that directory before
  anything is removed.
- The sizes it reports are of the files removed; with shared blocks, the
  space freed can be less.

On a long-lived engine target directory, rebuilt across many merges (four
profiles, 7,688 units), a sweep took about 18 seconds and removed 370 units, 951 files and 348 incremental directories: 50.2 GiB of
files, 25.6 GiB of disk (the rest shared blocks with other directories).
Rebuilding with the same commands afterwards compiled nothing. Run it from a
scheduled task or after merging: it is not run after builds, because a build
cannot tell it which fresh units it used.

## Declared local actions

`bellows action run --local` uses the same sandbox and correctness boundary as
remote declared actions. Cargo commands require `--locked --offline`; inputs
and outputs must be workspace-relative, and environment inputs must be named
explicitly with `--env`.

Cargo resolves rustflags normally, including `RUSTFLAGS`, encoded flags, and
declared `.cargo/config.toml` settings; the remapping wrapper appends only its
own path remap. Declared output directories are replaced as complete trees,
so removed outputs cannot linger. Inputs and outputs must not overlap.

Build scripts can run arbitrary host tools. Their identities remain part of the
trusted local toolchain boundary unless explicitly represented by an input or
declared environment value. A safe miss is preferable to broad declarations
that omit relevant files.

## Validation

`./scripts/local-demo.sh` proves:

1. A live sentinel server receives no connection from local mode.
2. A release build restored into a wiped target directory produces local hits.
3. A transitive edit safely misses and changes the resulting binary.
4. Concurrent Cargo processes share one store without corruption or deadlock.
5. Declared actions hit, self-heal after a referenced blob is removed, and
   recover after zero-budget local collection.
