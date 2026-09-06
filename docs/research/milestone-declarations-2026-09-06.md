# Milestone and gate declarations, 2026-09-06

The owner declared milestone M0 and seven M1 rows held on 2026-09-06. This record is the
evidence behind that declaration under the release rule in [GOVERNANCE.md](../../GOVERNANCE.md):
it binds one source revision to the tests the gates require, the retained evidence, the
known limitations, the compatibility promise, the artifacts, and the public wording. It is
evidence, not law. The [roadmap](../../ROADMAP.md) carries the held markers,
[STATUS.md](../../STATUS.md) states the current tree, and accepted records and the spec
remain law over both.

## What the declaration binds

| Binding | Value |
| --- | --- |
| Source revision | `57a1d77`, the commit that carries this record. A gate cannot name the commit it is part of, so that revision's own gate run is retained by the commit that follows it, in `artifacts/` beside this file, and the base revision `d013356` and the acceptance-test revision `4ca7d58` were gated first, as recorded under [the gate](#the-gate). |
| Required tests | The M0 gate as the roadmap states it: `cargo fmt --all -- --check`, Clippy with warnings denied, the acceptance corpus, the site checks, and the program tests in `crates/wizc/tests/program.rs`, `records.rs` and `thesis.rs`; and, because hosted CI does not run, a local runner that executes every `ci.yml` job a Windows GNU host can execute. |
| Compatibility promise | None. The tree is in greenfield incubation under [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md); no baseline exists and nothing before Gate 1 owes anyone a migration. |
| Artifacts | None. There is no toolchain release, deployed site or published crate. |
| Public wording | The status block in STATUS.md, copied into README.md and staged to the site; the two readiness boxes ticked under [synchronization](#synchronization); no claims-matrix row changes. |

## Declared held

### M0, law reconciliation

The M0 gate is the slice green. Three of its rows and one of its records named tests that
did not exist, so those were written first, in `4ca7d58`, and the gate was rerun on them.
The reading of G-008 is the strict one: the facts are pinned individually, not merely held
equal between copies.

| Row | Acceptance in the roadmap | Evidence at this revision |
| --- | --- | --- |
| G-001 | One staged thesis; tests forbid the retired phrases, unqualified novelty and readability-only positioning | `thesis_and_status_have_one_source`, `retired_positioning_is_absent_from_reader_entrypoints` and `forbidden_claims_are_absent_from_public_surfaces` in `crates/wizc/tests/thesis.rs`; the last reads the forbidden list from [claims.md](../launch/claims.md), which includes the first-language claim, and checks every public surface, allowing a paragraph that names a claim only to deny it |
| G-002 | Each identity choice has exactly one class | `every_identity_choice_has_one_class`, seventeen choices |
| G-003 | CONTRIBUTING carries the rubric and the closing question; the v0.3 bucket is replaced by the tables | [CONTRIBUTING.md](../../CONTRIBUTING.md), items 5 and 6 of how decisions get made; the M0 to M3 tables; `every_godfile_change_has_one_acyclic_roadmap_home` in `records.rs` |
| G-004 | Each readiness gate names artifacts, claims, compatibility promises and non-blocking work | [readiness.md](../launch/readiness.md); `readiness_has_three_gates_and_keeps_its_linked_anchors` in `program.rs`, the test ADR-0126 names |
| G-005 | `claims.rs` rejects an unclassed or overstated claim; a release record binds claims to one SHA | `a_guarantee_names_its_evidence` with an empty outstanding list; the release binding is exercised by the first release record at Gate 2, and none exists, which this declaration records rather than claims |
| G-006 | Tests forbid the stale wording and any attenuation or package-approval overclaim | `the_root_capability_fact_is_stated_exactly` pins the three facts in the status row and refuses the stale sentence on every public surface; the forbidden-claims test covers the sandboxing and supply-chain sentences |
| G-007 | GOVERNANCE states the proposal, escalation, supersession, release-ownership and conflict paths | [GOVERNANCE.md](../../GOVERNANCE.md), one section each |
| G-008 | `thesis.rs` holds the status block single-sourced for root capability, self-hosting, packages, Wasm, multicore, graph domains and proofs | `the_status_block_states_every_single_sourced_fact` pins those seven rows plus Program milestone and Release; `the_status_milestone_row_agrees_with_the_program_map` binds the milestone row to the program map; README and STATUS stay byte-equal |

### M1 rows

| Row | What holds | Recorded limitation |
| --- | --- | --- |
| G-020 | Public `wizc` APIs run on the caller's ordinary stack; the maximal-nesting and near-limit suites pass on Windows GNU and Linux; `stack_size` appears only in 128 KiB to 1 MiB regression tests; the CI measurement runner `scripts/stack_profile.py` ran locally to completion on Windows GNU at `4ca7d58` and its retained execution record is part of the declaration revision's artifact | Hosted jobs have never executed the runner; the runner itself did not compile between `32557e8` and `07218f6`, after the [repair record's](compiler-stack-repair-2026-09-05.md) measurements were taken; sampled frame addresses are observations, not bounds |
| G-021 | One transaction owns every speculative checker mutation; the seeded-order, nested-probe and injected-exit comparisons in `infer_tests.rs` and `walk/tests.rs` leave the checker equal to one that never probed ([record](inference-transactions-2026-09-05.md)) | None |
| G-022 | Probing, patterns, exclusivity, marks, hole fits and trait obligations each have one state owner with unit tests; the record's earlier limits sentence is now dated against the section that completed this | None |
| G-027 | ADR-0137's per-task budget, typed outcomes, replay profiles and native continuations are implemented; the fourteen-case plan has independent-reference and transition controls; the 65,536-call portable countdown passes on eight paths; the checkout was integrated in `583a4a2` and `98ac661` ([record](guest-depth-runtime-2026-09-05.md)) | Hosted platform qualification |
| G-080 | Every F-01 to F-17 finding in the [ledger](security-audit-ledger-2026-09-04.md) is Fixed with a named regression gate, Recorded with its governing boundary, or Open pointing at its owning row; `the_prior_security_audit_has_a_complete_ledger` pins the set | SEC-2026-003 stays open under G-024, and F-05's transitive and race surfaces stay review surfaces |
| G-091 | The sixteen-row failure-domain table in [interactions.md](../design/interactions.md) is normative and `failure_domains_have_one_meaning` pins its shape | `supervise` is unbuilt (G-090); FD-02 says so |
| G-122 | All eight interaction cells are classified and `mandatory_interactions_are_total` pins them | The row is also a standing duty: a shipping feature without a cell fails that test |

### The review behind the M1 rows

The owner asked for a pass over the research, the accepted decisions and the frontier
methods that confirms what is implemented and tested and marks that done. The unit of that
pass is the roadmap row, because every accepted decision and research record has a row
there, and the [foundation law matrix](foundation-law-matrix.md) is the per-record status.
What the pass found and did not mark:

- G-023 keeps its wider gate open: bounded Core, scalar and ownership oracles exist, and
  metamorphic relations, per-pass properties and native translation validation do not.
- G-024 keeps its named open items: frontend profile controls, stress-CI ceilings and the
  fuzzed diagnostic matrix.
- G-025, G-026, G-029, G-030 and G-110 have no record; nothing to confirm.
- G-028 has retained measurements and no published thresholds, and its own result funds
  finer checker invalidation.
- G-053 waits for packages, which its four transitions need.
- G-054's suspension facets are not visible in hover today (no query answers suspension),
  and no latency-path review has been recorded.
- G-120 is a standing rule over features that have not shipped; it is applied, not done.
- G-040 to G-052 and G-055 to G-057 are accepted landing sites with no implementation, as
  matrix rows F43 to F47 say.
- The theory track's T1 through T7 stay `specified`, the six open theorems stay open, and
  neither foreign boundary exists.
- Every gate held before this record (the v0.1 and v0.2 exits, the pre-package
  foundation, the Core relation, the differential and memory suites) re-passes inside the
  test suite at this revision. The performance evidence stays the retained 2026-09-02
  record and was not re-measured.

## The gate

### Base revision d013356

Windows 11 (10.0.26200), x86_64-pc-windows-gnu, rustc 1.97.1, a detached worktree with
its own target directory:

| Check | Result |
| --- | --- |
| `cargo fmt --all -- --check` | clean |
| `cargo clippy --all-targets --locked -- -D warnings` | clean |
| `cargo test --locked --no-fail-fast` | 1,955 passed, 0 failed, 3 ignored, 75 result groups |
| `cargo clippy --all-targets --features stack-profile --locked -- -D warnings` | failed to compile: the borrowed cursor at `stack_acceptance.rs:103`, repaired in `07218f6` |
| Python script and harness tests, scalar vectors | pass |
| `wzi check --deny-warnings` on all 18 example files; `wzi fmt --check` on the three example roots | clean |
| Portable artifact built twice in clean directories | identical, `e01edeb7...aef1ce42` |
| `pnpm docs:test`, `pnpm check`, `pnpm format:check` with `SITE_PUBLIC=0` | pass |

Linux, WSL2 Ubuntu on the same machine, kernel 6.18.33.2, rustc 1.97.1, a fresh clone:
format and Clippy clean; `cargo test --locked --no-fail-fast` 1,973 passed, 0 failed,
3 ignored; `scripts/stack_profile.py` failed on the same compile error.

### Acceptance-test revision 4ca7d58

The CI-equivalent runner on Windows GNU, 26 checks in a clean detached worktree: format,
both Clippy variants, `cargo test` (1,960 passed, 0 failed, 3 ignored), the Python
checks, the release build, the corpus check and format, the portable artifact, the bare
`x86_64-unknown-none` runtime check, both Rust 1.95.0 checks, the four `cargo package`
verifications with licence texts compared, `cargo audit --deny warnings`, the three site
checks, and `scripts/stack_profile.py` to completion in 264 seconds. One check failed:
`cargo clippy -p wizc --target wasm32-unknown-unknown` refused an import used only off
wasm, gated in the commit that follows `4ca7d58`. That runner's output is superseded by
the declaration revision's retained run and is not archived separately.

### Declaration revision

The commit that carries this record is `57a1d77`. Its gate is retained in
[`artifacts/milestone-gate-57a1d77/`](artifacts/milestone-gate-57a1d77/README.md), added
by the commit that follows it, with every log, its digest, and the runner itself.

| Run | Result |
| --- | --- |
| Windows GNU, the CI-equivalent runner, 26 checks in a clean detached worktree ([gate.json](artifacts/milestone-gate-57a1d77/windows/gate.json)) | Every check passed. `cargo test --locked --no-fail-fast`: 1,960 passed, 0 failed, 3 ignored across 75 result groups; `scripts/stack_profile.py` completed in 222 seconds with its output retained |
| Linux, WSL2 Ubuntu clone on the same machine, kernel 6.18.33.2-microsoft-standard-WSL2, rustc 1.97.1 ([linux.json](artifacts/milestone-gate-57a1d77/linux/linux.json)) | Format and Clippy clean; `cargo test --locked --no-fail-fast`: 1,978 passed, 0 failed, 3 ignored; `scripts/stack_profile.py` completed with its output retained |

## Limitations

- Hosted CI has never executed a job on this private repository; every refusal so far is
  GitHub's billing preflight. The tidy, test, corpus, package, wasm, portable-runtime and
  security jobs ran locally instead; coverage, Miri and the nightly soak did not run.
- macOS has never been exercised. The Linux evidence is a WSL2 guest, not a native host.
- Every number above comes from one machine.
- The stack-profile feature sat outside every executed gate for a day because the plain
  Clippy gate never builds a `required-features` example; CONTRIBUTING's gate block now
  names the feature-enabled check. AGENTS.md is unchanged by the owner's decision.
- G-005's release binding and G-122's maintenance duty are exercised by later events, not
  by this revision.

## Synchronization

Per [readiness.md](../launch/readiness.md#synchronization), reviewed in the same change:

- Readiness: the Gate 1 boxes "No 256 MiB stack wrapper remains" and "Speculative
  inference has one auditable transaction invariant" are ticked. Fuzzing, the unsafe
  TCB, scale thresholds and semantic-preservation coverage stay unticked.
- [claims.md](../launch/claims.md): no row changes status. Nothing held here alters a
  public claim; the query-compiler caveat about whole-program rechecking stands.
- [news-beats.md](../launch/news-beats.md): no beat depends on M0 or on these rows.
- [outlets.md](../launch/outlets.md): no route's evidence has aged past thirty days.
