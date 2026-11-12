# Package interop

The witness workspace for packages that receive less authority than their caller holds, and the crucible that
puts every M2 boundary under one program.

- `registry/` is a `wizzy.registry-v1` directory holding `reporter`, `zstd_sys`, `sqlite_sys` and `formatter_plugin`. The last three are signed with the repository's public test seeds (`crates/wzi/tests/supply_chain.rs` holds them); `wzi publish --registry registry --key <publisher seed> --registry-key <registry seed>` wrote them from `packages/`.
- `narrowed/` hands the `reporter` package a read-only directory and one host and port, both revocable, and calls a stored callback again after revoking. `expected/` holds its stdout and per-operation enforcers in open and restricted mode; `crates/wzi/tests/cli.rs` runs it against a real listener.
- `notes/` is the crucible: a content-addressed note store. A note is tidied by an untrusted Wasm formatter (`formatter_plugin`, WAT and WIT text assembled to a component at test time, no WASI), keyed by the `std.crypto` sha256 of the result, compressed by zstd (`zstd_sys`, `trusted-native`) and kept in SQLite (`sqlite_sys`, `opaque-native`). Every request runs inside `supervise`. Requests are program arguments after the database path and the output directory: `put:<text>`, `get:<key>`, `export:<key> <file>`.
- `packages/` holds the sources of the three crucible packages. Each native package ships its binding, its error enum and its twin (a stored-block codec for zstd, one file per note for SQLite) so a simulated run never loads native code.
- `notes/wzi.toml` pins the registry key, requires signed releases and denies new native facts; `notes/wzi.lock` holds the digests, trust classes, provenance and one acknowledgment per native fact. The `[[trust]]` and `[[library]]` rows hold this machine's compiler and library digests, so `wzi audit --trust` writes them and they are not committed.

The C sources are the vendored zstd and SQLite amalgamations under `crates/wizc/tests/fixtures/native`; `notes/native/store/notes.c` is the 50-line SQLite shim. To run the crucible by hand, copy `sqlite3.c` and `sqlite3.h` from `fixtures/native/sqlite` to `notes/native/sqlite/` and `fixtures/native/zstd` to `notes/native/zstd/`, then in `notes/`:

```text
wzi audit --trust
wzi run --allow io --allow env --allow fs --allow ambient -- notes.db out 'put:hello' 'get:<key>'
```

`wzi run` cannot yet run a `put`: the lock holds no digest for `formatter.wasm`, so the plugin call refuses (`component-unlocked`). The test supplies the digest of the artifact it assembles.

`crates/wizc/tests/package_interop.rs` (Linux) runs the crucible in a scratch copy:

```text
cargo test -p wizc --test package_interop
```

It covers the full flow under the simulation twins, single faults at every native call, twin file and plugin callback with the other requests still answered, each stop class per operation (language check, host enforcement, component isolation, trusted native, unsupported boundary), the evidence class of each foreign reach, the lock and its acknowledgments, and one production run against real zstd and SQLite whose answers equal the twins'.
