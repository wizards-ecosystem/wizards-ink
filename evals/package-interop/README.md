# Package interop

The witness workspace for packages that receive less authority than their caller holds, and the crucible that
puts every M2 boundary under one program.

- `registry/` is a `wizzy.registry-v1` directory holding `reporter`, `zstd_sys`, `sqlite_sys` and `formatter_plugin`. The last three are signed with the repository's public test seeds (`crates/wzi/tests/supply_chain.rs` holds them); `wzi publish --registry registry --key <publisher seed> --registry-key <registry seed>` wrote them from `packages/`. After a change to a package source or to the index format, `WIZZY_BLESS=1 cargo test -p wzi --test supply_chain -- --ignored republish_the_committed_registries` republishes this registry and the one under `crates/wizc/tests/fixtures/packages/registry`; then run `wzi update` in `notes/` to refresh the lock.
- `narrowed/` hands the `reporter` package a read-only directory and one host and port, both revocable, and calls a stored callback again after revoking, then runs one task that holds a delegated directory and a resource until a failing sibling cancels it. `expected/` holds its stdout and per-operation enforcers in open and restricted mode; `crates/wzi/tests/package_interop.rs` runs it in both.
- `notes/` is the crucible: a content-addressed note store. A note is tidied by an untrusted Wasm formatter (`formatter_plugin`, WAT and WIT text assembled to a component at test time, no WASI), keyed by the `std.crypto` sha256 of the result, compressed by zstd (`zstd_sys`, `trusted-native`) and kept in SQLite (`sqlite_sys`, `opaque-native`). Every request runs inside `supervise`. Requests are program arguments after the database path and the output directory: `put:<text>`, `get:<key>`, `export:<key> <file>`.
- `packages/` holds the sources of the three crucible packages. Each native package ships its binding, its error enum and its twin (a stored-block codec for zstd, one file per note for SQLite) so a simulated run never loads native code.
- `notes/wzi.toml` pins the registry key, requires signed releases and denies new native facts; `notes/wzi.lock` holds the digests, trust classes, provenance and one acknowledgment per native fact. The `[[trust]]` and `[[library]]` rows hold this machine's compiler and library digests, so `wzi audit --trust` writes them and they are not committed.

The C sources are the vendored zstd and SQLite amalgamations under `crates/wizc/tests/fixtures/native`; `notes/native/store/notes.c` is the 50-line SQLite shim. To run the crucible by hand, copy `sqlite3.c` and `sqlite3.h` from `fixtures/native/sqlite` to `notes/native/sqlite/` and `fixtures/native/zstd` to `notes/native/zstd/`, then in `notes/`:

```text
wzi audit --trust
wzi run --allow io --allow env --allow fs --allow ambient --allow native:sqlite_sys.sqlite_binding.sqlite --allow native:zstd_sys.zstd_binding.zstd -- notes.db out 'put:hello' 'get:<key>'
```

`wzi run` cannot yet run a `put`: the lock holds no digest for `formatter.wasm`, so the plugin call refuses (`component-unlocked`). `crates/wizc/tests/package_interop.rs` supplies the digest of the artifact it assembles.

`crates/wizc/tests/package_interop.rs` (Linux) runs the crucible in a scratch copy:

```text
cargo test -p wizc --test package_interop
```

It has three tests: each misbehaving request is stopped by the class that owns it under the simulation twins (language check, host enforcement, component isolation, trusted native, unsupported boundary), one production run against real zstd and SQLite gives the twins' answers, and an effect the declaration omits is stopped by the language check. Nothing at the moment runs the single-fault sweep over every native call, twin file and plugin callback, or the lock and acknowledgment checks this page used to list.
