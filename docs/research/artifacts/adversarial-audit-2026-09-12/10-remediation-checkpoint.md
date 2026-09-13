# 10. Remediation checkpoint

This checkpoint is the current disposition of every acceptance in packets 01 through 09
against the later 2026-09-12 working tree. The original packets remain the timestamped
audit of the tree at 12:28 MDT. This packet records the repairs and the limits that still
apply; it does not declare G-024, G-025, the Wizard's OS compiler gate, or Foundation Gate
1 held.

## Resolved findings

| Finding | Disposition and evidence |
| --- | --- |
| F1.2 transient failures | The local-update and poll-atomicity regressions remain in the suite. Both pass inside the final 1,528-test `wizc` library run recorded below. |
| F1.3 brittle grand totals | `full_pass_phase_bills_compose_to_the_integrated_total` pins seven named stage bills and their checked sum. The [compiler-budget record](../../compiler-budgets-2026-09-06.md#determinism-pass-phase-accounting-2026-09-12) records the same composition and keeps exact and one-under limits. |
| F2.1 published template token | `STATUS.md`, `ROADMAP.md`, and the compiler-budget record now state that final fuzz qualification has not run. Template values remain only inside the audit quotation and the explicitly unexecuted Wizard's OS handoff plan. |
| F2.2 empty evidence records | The [fuzzing record](../../fuzzing-matrix-2026-09-10.md) distinguishes the implemented harness, an unretained historical seed replay, and the unrun qualification. The [Wizard's OS handoff](../../wizards-os-scalar-handoff-2026-09-10.md) is indexed as a proposal and labels every template field as unexecuted. |
| F2.3 unscheduled handoff gate | The handoff plan records manual operation by the repository owner after the selected commit is reachable at the advertised remote. CI tests the runner; it does not claim to perform the qualification. |
| Later Wizard's OS evidence review | The runner now creates a fresh evidence-local `RUSTUP_HOME`, strictly parses one `[toolchain]` table, and rejects extra fields, a non-release channel, an invalid profile, duplicate or multi-token component and target names, and omission of the bare target. It acquires the complete committed release, profile, components and targets before inspecting the version and routes every Cargo and rustc command through that acquired release. It also retains the checkout environment, host system and machine, Python version, and failed acquisition with `completed: false`. `wizrun` preserves the contract's exact early unsupported-version stderr at the CLI boundary, with an exact exit/stdout/stderr test. |
| Packet 03 duplicated retirement vocabulary | Every remaining audited spelling now has one definition in `compiler_control::materialize`; the obsolete `retire_collection_shell` spelling was removed. The `CompilerRequest` facade uses the distinct names `copy_temporary_text` and `format_temporary_text` and delegates to the canonical owned-text producers instead of redefining `copy_owned_text` or `format_owned_text`. Projection, rename, SARIF, inventory, effect reporting, hole fits, project identity, and source positions use the shared text, aggregate, collection-growth, collection-retirement, and generic finish mechanisms. Retirement polling is decided there: an owning finish polls before the walk, and the shared collection walk polls after its elements. Its tests cover exact, one-under, failure, cancellation, panic, and drop behavior. |
| F4.1 disposable query-spine draft | The draft is now the indexed [compiler-owned query-spine proposal](../../compiler-owned-query-spine-2026-09-12.md). It states that ADR-0018 remains in force unless the owner accepts a superseding ADR. |
| F4.2 nominal Salsa mirror | The application-side Salsa lifecycle mirror and its proxy constants were removed. The real Salsa-owned lifecycle remains open and is stated below. |
| Packet 06 public allocation aborts | The migrated ordinary methods on the audited query surface now use the controlled request-taking implementation and return `CompilerError` instead of unwrapping controlled work or publication. This does not imply a one-for-one public twin name. The migrated surface includes `ProgramView` and `Session` source, position, diagnostic, type, symbol and effect projections; `diagnostics_of`; controlled SARIF text construction; diagnostic rendering and editing; and `explain::explained`. Request-taking forms retain caller-selected limits. `STATUS.md`, the compiler-budget record and the API state the same contract. |
| F7.2 and F9.3 invalid UTF-8 scope | The [fuzz harness README](../../../../fuzz/README.md) records that the source-oriented compiler targets accept `&str`. Invalid file encoding stays at the bounded project-reader boundary, with dedicated reader and CLI tests. |
| F8.1 unexplained lint suppressions | Every suppression introduced by this change carries a narrow reason, including the deliberate large phase-plan variants and the shared checked-graph field walk. |
| F8.3 unsupported platform dispatch | The project directory loader emits an explicit compile error on targets that are neither Unix nor Windows. |
| F9.1 panic during `Drop` | Removing the Salsa mirror removed its `Drop` implementation and underflow panic. No replacement destructor hides an imbalance. |
| F9.2 `unreachable!` on checked-output rejection | Checked-output rejection now returns the sticky `CompilerError` through the transferred-owner helper. Ordinary error, cancellation, and panic are tested. |

Later ownership reviews also found defects outside the first nine packets. The
application-owned whole-checker producer now admits every shell and nested owner before
fallible construction. `Checked::prepare_temporary` returns `PreparedTemporaryChecked`
only after its complete field-by-field drop walk is prepaid; immediate retirement and the
inventory, rename, REPL, and differential consumers use the same mechanism. REPL
compilation similarly holds its `ModuleData` collection in `PreparedReplModules` after
precharging the complete collection-retirement walk and before the last use.
Its source, offset, rename, fresh-name, diagnostic, formatter-fallback, taken-name and
rejection text paths are fallible and explicitly retire or transfer each owner. Public
results still transfer to the application. Source positions now admit and retire one index
aggregate, dynamic collection shells, and one owner per slot. Hole-fit choice transfer
retires each old choice aggregate while preserving its text owner; full discard also
retires the text. Focused exact, one-under, failure, cancellation, panic, and rollback tests
cover these paths.

Formatter output now admits a nonempty returned text owner before rendering; whitespace
copies preserve the zero-owner empty case, and unstable-output diagnostics admit their
collection shell, slot, diagnostic and message before construction. Public convenience
formatting transfers the returned `String` to its caller. Request-scoped `QueryAnswer`
values retire their owned fields after the response callback and before publication.
Production `QueryError::Request` text is constructed only through the controlled formatter
and retires at that boundary in `serve`, both MCP eras and LSP. Callback panic invalidates
the request. While the request remains active, a recoverable
`QueryError::Compiler(CompilerError::Load)` normally retires its admitted aggregate, path and
message at the same query publication boundary. A semantic rename rejection normally retires
its admitted aggregate and message while `rename_query_error` converts it to controlled
request text. A stop on either path uses prepaid abnormal destruction. Other
`QueryError::Compiler` variants preserve their sticky stopped reason instead of running a
normal retirement walk. Focused formatter and query tests cover exact, one-under, empty,
nonempty, partial
cancellation, response failure and panic behavior on these audited paths.

The CLI request owners used by session opening, analysis, `check`, `fix`, and `fmt` now
route pre-publication failures through one borrowed human, JSON, or SARIF preparer. It
retires an active controlled message or recoverable `CompilerError::Load` aggregate, path,
and message before sealing once, while a stopped compiler error remains sticky. Missing-
path discovery stays recoverable until that publication boundary. Focused tests cover the
exact and one-under work, storage, and answer limits plus cancellation with unchanged
usage.

LSP notification failures prepare one `window/showMessage` while borrowing the active
`QueryError`, retire request text or a recoverable load failure, and call `try_publish`
once. Sticky compiler stops win, and their fallback display streams without allocating a
second formatted `String`. Controlled preparation and publication also cover initialize
warnings and replies, `initialized`, the four document notifications, and diagnostic
publication failures. Temporary reply carriers explicitly own hover, location,
workspace-change, formatting, completion-symbol and completion-fit values. Code actions
retire their source diagnostics recursively; hole-fit conversion transfers fits while
retiring discarded fields; every diagnostic and per-file vector retires; and staged
document-map shells are prepaid temporaries. Focused exact, one-under, cancellation, panic,
UTF-16, rename-file, and unchanged-state tests cover those boundaries.

## Open findings and retained limits

| Finding or limit | Disposition |
| --- | --- |
| F1.1 original metering delta | The audit did not retain the exact transient source or a phase breakdown, so the old `-104` work and `-1024` storage delta cannot be assigned honestly. The final implementation replaces that evidence with named stage bills; it does not invent an attribution for the historical executable. |
| F5 module structure | Physical lines on the frozen source, counted with `(Get-Content -LiteralPath <file>).Count`, are 3,474 for `api/projection.rs`, 8,623 for `lsp.rs`, and 3,874 for `determinism/storage.rs`; the latter contains a 3,118-line `Workspace` implementation. Against packet 05, projection shrank by 215 lines, while LSP grew by 1,034 and determinism storage by 1,141. The literal acceptance that no module grow was not met. The indexed [module-structure plan](../../module-structure-plan-2026-09-12.md) records ordered LSP and determinism-storage splits; neither split landed. |
| F7.1 corpus qualification | The seven targets now have 41 tracked seeds totaling 10,887 bytes. An unretained local readiness check reported that each seed reached its then-current ordinary target once; this is not checkpoint evidence. The 27-test Linux runner suite covers two-pass replay, source-bound Cargo configuration, and proves that each `cmin` suggestion receives only the target's tracked corpus while `tmin` is suggested only per retained finding, including when the AFL process exits nonzero. Regression reproducers remain in the combined replay and fuzz input but cannot be removed by corpus minimization. The compiler-budget target now includes canonical retirement of its Arc phase results, ModuleData, complete checked-module collection, Checked graph, formatted text or diagnostics, and retains its one metered answer through publication; it performs no separate analysis-diagnostic allocation or unmetered outcome formatting. On the frozen bytes, three retirement tests and four fuzz-workspace tests passed, strict fuzz Clippy passed, and its six seeds completed two deterministic direct replays each. A real `cargo afl cmin` run remains due for every target. No retained regression finding is present, so no `cargo afl tmin` result is due yet; any finding from the future AFL run requires one. The final source-bound AFL run and hosted nightly qualification remain unrun. |
| F7.3 repeated cargo-afl installation | The scheduled matrix still installs cargo-afl independently in each leg. The audit marked this optional; no performance claim depends on it. |
| F8.2 three-platform evidence | Local Windows checks and target compilation do not establish the Ubuntu, Windows, and macOS hosted matrix for this checkpoint. That evidence requires a committed revision and remains open. |
| Salsa lifecycle | Salsa still owns inputs, memos, revisions, and final database destruction outside a complete compiler-controlled retirement interface. The proposal is not an implementation, and G-024 remains open. |
| Wizard's OS qualification | The repaired handoff runner has not run against a reachable pinned remote revision. Its exact revision, trees, toolchain acquisition, dependency fetch, two independent builds, artifact and executable hashes, version rejections and report digest remain `PENDING_*` template fields and are not evidence for WZ-001 through WZ-004, G-082, the Wizard's OS compiler gate or Foundation Gate 1. |

Note added 2026-09-13, correcting nothing above: the owner accepted
[ADR-0143](../../../decisions/0143-the-compiler-owns-its-incremental-state.md), which
supersedes ADR-0018's Salsa clause and decides that the compiler owns its incremental
state. F4.1 is closed: the record is filed at a tracked path rather than under `target/`,
and ADR-0018's clause is no longer merely standing. The Salsa lifecycle row remains open
as written, because a decision is not an implementation and G-024 is still open.

## Checkpoint validation

The final source-bound commands below ran after the source freeze. The workflow and
scalar-oracle inputs did not change after their recorded checks. The complete local
checkpoint evidence is:

| Check | Final result |
| --- | --- |
| `cargo fmt --all -- --check` | pass |
| `cargo clippy --all-targets --locked -- -D warnings` | pass |
| `cargo test --all-targets --locked` | pass: 1,528/1,528 `wizc` library tests and every integration target, including 191 `wzi` tests, 70 overload tests, and the 252-second retained-state plateau |
| `cargo test --doc --locked` | pass |
| `python3 -m unittest discover -s scripts -p "test_*.py"` under WSL | pass: 208/208 |
| `cargo fmt --manifest-path fuzz/Cargo.toml --all -- --check` | pass |
| `cargo clippy --manifest-path fuzz/Cargo.toml --all-targets --locked -- -D warnings` | pass |
| `cargo build --manifest-path fuzz/Cargo.toml --bin compiler_budgets --locked`, followed by two raw-standard-input replays of each of its six tracked seeds | pass: 12/12, exit 0 with empty stdout and stderr |
| `actionlint` | pass |
| Scalar-oracle vector check under Python 3.12 | pass: 828 vectors across 20 operations |
| `cargo test -p wizc --test docs --test thesis --locked` | pass: 11/11 documentation tests and 8/8 thesis/status tests |
| `node scripts/generate_agent_reference.mjs --check` | pass |
| `pnpm --dir site check` | pass: 40/40 Node tests and 45 Astro files with no errors, warnings, or hints; pnpm separately warned that host Node 22.13.1 is below the declared 22.20.0 minimum |

The frozen-source Linux memory command was:

```text
python3 scripts/compiler_memory_gate.py --output target/compiler-memory-checkpoint --address-space-mib 1024 --timeout-seconds 60 --build-timeout-seconds 900
exit 0
```

Its report status is `pass`, its provenance status is `stable`, and its SHA-256 is
`4b15ea79f91f1503b89869cd770adb2872b4b8020659afeca704ffeca58caf81`.
The logical source digest is
`3b896316285937dc7ad15713ad3a0db3d779b7849e0ceff9198d49e175da622c`
before the build, after the build, and after the run. The three manifest files are
byte-identical with SHA-256
`88a48dedd89d00abb3bae80ff39d4b609991a15c7c9e55e9c7bcde91f8d13ac0`.
Peak RSS was 68,924/69,232 KiB for the wide import and call graph,
42,608/42,496 KiB for bounded inferred-type growth, and 17,508/17,508 KiB for the
declared work-budget refusal. Each case passed twice with stable inputs and deterministic
output. The complete fields are retained in the
[compiler-budget record](../../compiler-budgets-2026-09-06.md).

These results validate the local checkpoint. They do not supply the failed packet-05
no-growth acceptance, Salsa lifecycle control, real AFL corpus minimization and final
qualification, hosted three-platform evidence, or the remote two-clean-fetch Wizard's OS
handoff. G-024, G-025, the Wizard's OS compiler gate, G-082, and Foundation Gate 1 remain
open.
