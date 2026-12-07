# Protocol compatibility policy

`PROTOCOL_VERSION` covers manifest meaning, key construction, normalization,
and restore safety. Bellows increments it whenever either side could interpret
the same bytes differently.

- Client and server releases are deployed as one unit.
- Mixed protocol versions are unsupported.
- Health/doctor reports a protocol mismatch explicitly.
- Compiler candidates, declared actions, and archives with another protocol
  are rejected before any artifact is restored.
- An on-disk protocol change requires a fresh cache directory. Cache contents
  are reproducible and are never migrated by weakening validation.
- Unknown or malformed records are quarantined or treated as misses; they do
  not become hits.

Backward compatibility can be added later through explicit decoders and
migration tests. It must never be inferred from similar JSON shapes.

## Key schema (`KEY_SCHEMA`)

`KEY_SCHEMA` (a `const` in `crates/bellows-cli/src/main.rs`) numbers the shape of
the compile and build-script keys. When a key changes, every key that carried the
change misses once in each store and its unit is rebuilt; keys that did not
change keep their results. `bellows --key-schema` prints two fields on one line,
`<schema> <digest>`: the number, and the digest the binary computes over the key
shape (the same fingerprint the history test checks, in
`crates/bellows-cli/src/key_schema.rs`). A deploy compares both of the live
binary's against the new build's, and refuses a digest change under the same
number. Neither is hashed into a key.

- Bump it whenever any compile or build-script key changes: what is hashed, the
  keyed or excluded environment names and prefixes, the dep-info format, the remap
  version, `COMPILE_KEYING`, `PROTOCOL_VERSION`.
- The test `key_schema_matches_history` runs the key-building functions on fixed
  inputs and hashes them, with the constants and lists they read, into one digest.
  Its `KEY_SCHEMA_HISTORY` table holds one row per schema, and the last row must be
  `(KEY_SCHEMA, the current digest)`, schema numbers must strictly increase and no
  digest may appear twice, so a changed digest cannot be recorded under the old
  number. A key edit fails it and prints the new digest; bump `KEY_SCHEMA` and
  append a row in the same commit.
- The fingerprint covers the compile key's fields and their order, the
  build-script key's fields, literal and driver list, both environment filters,
  the shell and target-directory removals, `compiler_action_key` and the argument
  normalization on several fixed invocations. It does not cover the dependency-info
  environment handling when a result is validated, `remap_plan`, the compiler
  identity and file digests, `path_use`, the Windows-only library-path removal, the
  path normalizer's base selection, or how the two `identity` functions gather their
  inputs; a change there needs a hand bump. The test's doc comment lists it.
- Today the only check outside the test is that comparison of both fields of
  `bellows --key-schema`; the deploy tooling that does it lives outside this
  repository.
- 1 is the schema of origin/main with `incremental-marker-v1`; 2 moves Cargo's
  network and cache housekeeping variables out of the keyed environment; 3 keeps
  `CARGO_NET_*` and `CARGO_HTTP_*` in the build-script key (a script may download
  when it is not offline) and widens the fingerprint.

## Unreleased / protocol 6 (unchanged), compile keying `incremental-marker-v1`

Every compile key now holds a keying salt (`COMPILE_KEYING`). Earlier versions
published an incremental compile under its plain key, so a store they fed can
hold incremental results (more codegen units) where a non-incremental build
looks. The salt leaves every compile result stored before it unreachable instead
of trusting it. Build-script runs and declared actions keep their keys: those
keys are never derived from the compile key. No record format changes and no
directory moves: clients and servers of protocol 6 still interoperate, compile
results published by older clients are simply not found by newer ones, and the
first build of each store after the upgrade is cold. Incremental compiles hold a
bare `-Cincremental` in their key; `CARGO_INCREMENTAL`,
`CARGO_BUILD_INCREMENTAL` and `CARGO_PROFILE_<NAME>_INCREMENTAL` are out of
every key.

Cargo's network settings (`CARGO_NET_*`, `CARGO_HTTP_*`) are out of every compile
key, and `CARGO_CACHE_AUTO_CLEAN_FREQUENCY` is out of every key: the build host
sets them on every job, so keyed they made its stored units unreachable to any
other build. Compiles and build-script runs whose environment carried one of them
miss once in each store and are rebuilt; keys that never carried them are
unchanged. A build-script run's key keeps `CARGO_NET_*` and `CARGO_HTTP_*`, since
a script may download when it is not offline. `bellows --key-schema` prints the
resulting key schema number (3) and the key shape's digest.

## Version 0.3.15 / protocol 6 (unchanged)

The latency work changes no wire format, record or key, so protocol 6 clients
and servers of 0.3.0–0.3.15 interoperate in either order and no data
directory moves. Clients fetch blobs in parallel, skip the empty blob, upload
small blobs without a `HEAD`, and negotiate HTTP/2 over TLS; all of it uses the
existing endpoints. `bellows relay` speaks the same protocol on both sides.
`bellowsd` streams blob bodies instead of buffering them, with identical
responses (`413` above `--max-blob-mb`, `400` on a digest mismatch).

## Version 0.3.0 / protocol 6

Protocol 6 adds linked outputs, build-script runs, checkout pins, normalized
path-valued environment inputs, host inputs, and the `$CHECKOUT` and
`$PROFILE` roots to compiler records. Static keys now include the output kind
and exclude the incremental session directory. Local mode uses `store-v6` and
runner-local L1 uses `l1-v6`; `store-v5`/`l1-v5` are left untouched and are not
read. A `bellowsd` data directory used by protocol 5 must not be reused:
start protocol 6 servers with a fresh directory and update CI's immutable
Bellows pin together. The first build in the new namespace is cold.

## Version 0.2.1 / protocol 5

Protocol 4 invalidated compiler records captured with path-normalized macro
environment values or unresolved symlink dependencies. Declared-action keys now
include the protocol, and their new execution semantics preserve Cargo rustflags.
Protocol 5 also stops normalizing literal compiler flag values and narrows the
eligible toolchain/native-input boundary. Do not reuse older server data
directories: deploy matching client/server
binaries with a fresh directory and update CI's immutable Bellows pin together.

Local mode automatically uses `store-v5`, and runner-local L1 uses `l1-v5`,
beneath the configured state directory. Old `store`/`l1` and version-4 directories remain
untouched and are not read by the new cache. They may be removed after rollback
is no longer needed; new-version local GC only operates on `store-v5`.
The first eligible build in the new namespace is intentionally cold.
