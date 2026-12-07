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
the compile and build-script keys. A changed key means every lane's cache goes
cold, so a deploy must know when that happens. It is never hashed into a key.

- Bump it whenever any compile or build-script key changes: what is hashed, the
  keyed or excluded environment names and prefixes, the dep-info format, the remap
  version, `COMPILE_KEYING`, `PROTOCOL_VERSION`.
- The test `key_schema_matches_golden` hashes the pure inputs of the key's shape
  into one digest and compares it, with `KEY_SCHEMA`, to a golden value. A key
  edit without a bump fails it and prints the new digest; update both in the same
  commit.
- Deploys compare `KEY_SCHEMA` between the live and the new source and refuse a
  difference without `--rekey`.
- 1 is the schema of origin/main with `incremental-marker-v1`; 2 moves Cargo's
  network and cache housekeeping variables out of the keyed environment.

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
