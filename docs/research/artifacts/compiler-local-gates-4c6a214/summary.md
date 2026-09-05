All four remaining local checks passed on immutable `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd`.

| Gate | Toolchain/tool | Exit |
| --- | --- | --- |
| `cargo +1.97.1 clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings` | Rust 1.97.1; Clippy 0.1.97 | 0 |
| `cargo +1.97.1 check -p wizrt --target x86_64-unknown-none --locked` | Rust/Cargo 1.97.1 | 0 |
| `cargo +1.95.0 check --all-targets --locked` | Rust/Cargo 1.95.0; default features | 0 |
| `cargo +1.97.1 audit --deny warnings --db <this-directory>/advisory-db --format json` | cargo-audit 0.22.2 | 0 |

The fresh RustSec database fetch contains 1,239 advisories at commit `5a0ebedfe8bdd2e295b171f4162f8c977bcad9a5` (2026-09-02). All 139 lockfile dependencies were checked: zero vulnerabilities, zero warnings, no ignored advisories.

Both requested targets and Rust 1.95.0 were already installed. HEAD, tracked/untracked source status, Cargo.lock and toolchain pins stayed unchanged. Every Cargo target directory is inside this checkout; the root workspace release binary was not touched.

Per-gate JSON records and stdout/stderr logs retain exact commands, exits, UTC timestamps and source checks. `provenance.json` retains complete tool-version output; `summary.json` includes log hashes and the advisory revision.

These checks ran on Windows GNU. GitHub rejected its matrix before any job step because of account billing/spending; these local results do not replace Linux/macOS or GitHub matrix executions.
