# Repository Security Scan, 2026-09-04

## Outcome

The repository-wide review found three reportable issues. Two medium-severity MCP
confinement findings were repaired in this working tree. One medium-severity
compiler-service availability finding remains an explicitly unimplemented M1 program
item. No critical or high-severity finding was validated.

This was a source review of the dirty working tree, so there is no immutable target
revision. The Codex Security workbench launcher could not start because its subprocess
resolved the unavailable `python` alias instead of the working `py` launcher; no scan ID
or sealed artifact set exists. TAC was also unavailable. The review therefore used the
standard prompts locally, independent architecture and baseline reviews, a separate
finding investigator, and a separate post-fix bypass review. Those limitations reduce
artifact provenance, not the source evidence below.

## Findings

### SEC-2026-001: Confined project reload could follow a replaced path

- Severity: Medium
- Confidence: High
- State: fixed and verified in the current working tree
- CWE: CWE-59, improper link resolution before file access

An MCP project was admitted only on its initial `open`. `edit`, buffer close, and graph
refresh called `ProgramTarget::load` again without confinement. If a previously opened
project directory was renamed and replaced by a symlink or junction to a directory outside
`--root`, the reload enumerated and read that outside directory. The resulting module was
cached in `Session`, and `format` could return its complete source by module name. No tight
timing race was required.

The repair introduces `ConfinedSourceRoot` in `crates/wizc/src/project.rs`. It retains an
open directory capability and implements the same program loader through relative
enumeration and reads that cannot escape that handle. `Service::load_target` in
`crates/wzi/src/queries.rs` applies it to every confined initial load, refresh, edit-driven
reload, and buffer-driven load. The ambient loader remains the single unconfined path for
CLI, `serve`, and LSP behavior that never promised MCP confinement.

The adversarial regression replaces an already opened project path with an outside link,
triggers a new-module reload, and requires refusal without publishing the sentinel module.
Normal MCP workspace and direct outside-root integration tests remain controls.

### SEC-2026-002: Windows namespaces reached filesystem resolution before rejection

- Severity: Medium
- Confidence: High for I/O and denial of service; Medium for credential exposure
- State: fixed and verified in the current working tree
- CWE: CWE-22, improper limitation of a pathname

`Service::admit` passed an untrusted path to `std::fs::canonicalize` before deciding whether
it was inside the root, and treated every canonicalization error as admission. UNC,
verbatim UNC, device, verbatim device, and drive-relative forms could therefore initiate
SMB/name-resolution or device activity and synchronously block the MCP loop before the
service rejected them. Content return was not established, and Windows credential
emission depends on host policy.

The repair makes admission lexical and non-I/O. Windows namespace and drive-relative
prefixes are rejected before `std::path::absolute` or any filesystem operation. Permitted
paths are converted to root-relative names and all actual filesystem work goes through the
retained directory capability. Pure Windows prefix-policy tests cover every rejected class.

### SEC-2026-003: Compiler services retain attacker-sized aggregate state

- Severity: Medium
- Confidence: High
- State: open; owned by G-024
- CWE: CWE-770, allocation of resources without limits or throttling

ADR-0099 correctly bounds one inbound JSON message to 64 MiB and bounds LSP headers. Modern
MCP also caps open workspace handles at 32. The shared `Service`, however, has no aggregate
limit for source bytes, modules, files, open programs, or compiler query state; the legacy
MCP service has no program-count cap. A local stdio peer can retain successive large edits
or many projects until the process exhausts memory. Hostile parse, inference, candidate,
import, and query work also lacks the deterministic per-input budgets required by the
project's availability property.

This is not safely closed by choosing an isolated byte or file-count constant. The program
of record already assigns the complete invariant to
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface): source
budgets, cancellation, deterministic budget diagnostics, and memory-ceiling stress gates.
The immediate operational mitigation is to treat compiler stdio peers as local and
disposable, restart a service that exceeds an external memory limit, and avoid exposing
the protocols directly to a network tenant before G-024 is held.

## Coverage

The review traced:

- source and project loading, imports, buffers, queries, LSP, both MCP eras, wire framing,
  URI and path identity;
- parser/checker entry points, effect and launch authority, production/simulation drivers,
  termination, concurrency, resources, and the REPL;
- portable-image decoding, verification, budgets, detached execution, and experimental JIT
  ownership and memory transitions;
- transactional edit, documentation, scaffold, merge, and artifact output paths;
- CLI argument and environment handling, subprocess use, repository scripts, generated
  artifacts, dependencies, CI, release, and site build/publishing surfaces.

No reportable vulnerability was validated in portable bytecode, JIT ownership, runtime
authority, transactional writers, the static site, or release workflow source under the
stated attacker model. The external-link checker can fetch repository-authored URLs, but
its pull-request workflow already executes repository code and therefore introduces no
lower trust boundary. Repository secrets and external GitHub protection settings were not
available for inspection.

## Verification record

Completed after the baseline reconciliation and current repairs:

- `cargo fmt --all`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --locked`
- `cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings`
- focused `wizc` Windows namespace-policy test
- all `wzi` query unit tests
- all MCP integration tests
- site format, check, and production build with `SITE_URL=https://docs.example.org`

The repository-wide Rust rerun and the production site build both passed after the
post-fix review.
