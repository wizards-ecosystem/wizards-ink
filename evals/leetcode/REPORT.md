<!-- WZAUDIT: evidence report; current preparation remains incomplete. -->

# Wizzy audit report

The recovered audit is incomplete. It establishes useful algorithm coverage and several
actionable reports, but it does not establish Foundation readiness or a clean
correctness grade. This report separates the historical run from work being completed
against the current compiler. The [research method](RESEARCH.md) defines the evidence
needed for the final assessment.

## Requalified at 80cf76c

The M1 candidate `80cf76c5a08f1883b03ecf58830ef476187fe1a0` was requalified on 2026-10-29:
130 of the 150 catalogue tasks have a qualified comparison, against the
majority of 76 that [G-056](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface)
asks for, and all 150 dispositions were refreshed on a `wzi` built from that revision. The
previous binding, of 2026-10-24, qualified 130. The [qualification record](qualification.json)
binds each entry to its source bytes, its four drivers, the run that executed them and its
review; the [2026-10-22 refresh](#refreshed-qualification-2026-10-22) below describes what a
qualified entry carries.

Host: Windows 11 (10.0.26200), Intel Core i7-13700KF, 24 logical processors, `rustc 1.97.1` (`windows-gnu`),
Python 3.13.7, Go 1.27.0, and a release `wzi` built from the clean tree of the revision
(SHA-256 `ad8b400933af1bf7100106e2110b567b77c9ef91ee447f6981e56e25334751a5`). This is the pinned toolchain `ci.yml` uses; the previous
binding ran under Python 3.14.

Procedure: the harness unit tests; the release `wzi` build with its provenance receipt, taken
on the clean tree; the full catalogue at the 120-second process budget; manifest
reconciliation; then, for each of the ten comparison families, the driver builds and one run on
the five routes (the Wizzy VM, the Wizzy tree walker, Python, Go and Rust) with one warmup and
three timed samples, checked against the family oracle; and `qualify.py` with the 2026-10-24
record as `--previous`, archived as `results/qualification-130-2026-10-24.json`, and
`results/review-batch15-2026-10-23.json` as `--reviews`. No problem, driver or oracle byte
changed since the previous binding (`628f3714`), so the reviews and readability judgments carry
over, and the run refused to start otherwise. The harness labels its timings contended
development observations; qualification does not rest on them.

| Measure | Result |
| --- | --- |
| Full catalogue, 131 present programs | all 131 pass on both backends with 620 test blocks each |
| Comparison families complete | 10 of 10 |
| Qualified tasks | 130 of 150 (130 before) |
| LC271 | passes; not qualified, because its statement is premium-only and no original contract can be bound |

The catalogue run is `results/catalogue-80cf76c5.json` (SHA-256 `09381ebdd2051687f1f550b76ad5573a42e7286a08da144d17e6c55a0d1c6c91`) and the
qualification is `qualification.json` (SHA-256 `4e376b831880ea1e199a0951fb3e234674c4eb5b03fc90d1c0e61ce6716aad0e`), both tracked in this
directory. The receipts (builds, runs, inputs and outputs, in the previous binding about 200 MB)
stay outside the repository at the laptop runner's archive, `~/wzk/archive/leetcode-receipts-80cf76c5/`, bound by the digests in the
JSON's `inputs.comparisonRuns`.

This establishes that the qualified solutions still pass on every route against their
independent oracles at this revision, on one machine. It does not establish a human reading of
any solution: readability scores are source judgments from reviewers who did not write the code,
and complexity is argued from source. The obligations a qualified program does not cover, and
the four library gaps G-056 leaves open (entry APIs, ranges, builders and graph
algorithms), are unchanged from the refresh below.

## Refreshed qualification, 2026-10-22

130 of the 150 catalogue tasks have a qualified comparison, up from 76: an idiomatic,
complexity-appropriate Wizzy solution with equivalent Go, Rust and Python programs, each
measured on lines, readability, allocations and diagnostics. The
[qualification record](qualification.json) binds each one to its source bytes, its four
drivers, the run that executed them and its review. The pin test
`crates/wizc/tests/leetcode.rs` fails when a claimed file changes, stops checking clean, or
no longer answers its recorded example on both backends; the commit tier runs it for any
change under `evals/leetcode/`.

| Category | Catalogue | Present | Qualified before | Qualified after |
| --- | ---: | ---: | ---: | ---: |
| Arrays & Hashing | 9 | 9 | 8 | 8 |
| Two Pointers | 5 | 5 | 5 | 5 |
| Sliding Window | 6 | 6 | 6 | 6 |
| Stack | 7 | 7 | 6 | 7 |
| Binary Search | 7 | 6 | 6 | 6 |
| Linked List | 11 | 9 | 1 | 9 |
| Trees | 15 | 15 | 4 | 15 |
| Tries | 3 | 3 | 0 | 3 |
| Heap | 7 | 4 | 3 | 4 |
| Backtracking | 9 | 7 | 7 | 7 |
| Graphs | 13 | 9 | 2 | 9 |
| Advanced Graphs | 6 | 5 | 1 | 5 |
| 1-D DP | 12 | 12 | 10 | 12 |
| 2-D DP | 11 | 11 | 4 | 11 |
| Greedy | 8 | 6 | 4 | 6 |
| Intervals | 6 | 4 | 2 | 4 |
| Math & Geometry | 8 | 6 | 4 | 6 |
| Bit Manipulation | 7 | 7 | 3 | 7 |
| **Total** | **150** | **131** | **76** | **130** |

**What changed.** Five new comparison families hold 54 programs: 47 new problem files and
the seven earlier programs that had no comparison (LC21, 23, 48, 73, 155, 206, 208). Fifteen
qualified Wizzy solvers were rewritten for the current prelude and `while let` (`to_set`,
`count`, `last`, `reversed`, `inner`, `insert_if_absent`, `pop_back_while` and the bit
operators). An independent reviewer judged every rewrite equivalent or better, with three
small constant-factor costs named (an extra key lookup in LC49, a closure per step in
LC239, a second k-entry list in LC973); readability rose in 13 of 15. LC206's recursive
follow-up now runs at the original 5,000 nodes.

**How it was measured.** Each family ran its whole original-domain population on the
Wizzy VM, the Wizzy tree walker, Python, Go and Rust, and the family oracle checked every
complete output. One warmup and three timed samples per language follow, then allocation
observers. One counting rule (`harness/source_size.py`) measures lines in all four
languages. Readability scores come from reviewers who did not write the code
([review-batch14](results/review-batch14-2026-10-22.json)); they are source judgments, not
a reader study. Diagnostics are the exit status and stderr of every correctness route plus
the authoring friction in [author-batch14](results/author-batch14-2026-10-22.json).

**Requalified after `List.any`, 2026-10-24.** LC73, LC210 and LC211 replaced a search
loop with the prelude's `List.any`
([ADR-0165](../../docs/decisions/0165-list-any-stops-at-the-first-match.md)); in LC210
and LC211 the change is in a test helper, not the solver. A separate reviewer accepted the
three changed files and their drivers
([review-batch15](results/review-batch15-2026-10-23.json)). All ten comparison families
then ran again with the same populations, oracles and sample schedule, and every one of
the 130 programs passed on all five routes. The current record keeps the 130 qualified
programs and takes its earlier judgments from the archived
[2026-10-22 record](results/qualification-130-2026-10-22.json); the table above compares
against the [76-entry record](results/qualification-76-2026-10-11.json) that refresh
replaced.

**Full catalogue.** The [catalogue run](results/catalogue-6dfa832f.json) at clean commit
`6dfa832f` checks every present program at a 120-second process budget: 130 of 131 pass
on both backends with 615 agreeing test blocks each. LC271 times out
([WZA-011](findings/WZA-011-unbounded-generic-list-argument-cost.md)). The catalogue and
all ten comparison runs used the `wzi` binary with SHA-256
`589d7daae35cb74201951c278c6d479c7d53dd2098304b50c244d1d97348631c`, built from the
compiler inputs of that commit. The earlier runs at `62141411`
([catalogue](results/catalogue-62141411.json)) and before it
([catalogue](results/catalogue-2026-10-22.json)) gave the same outcomes.

**Not qualified.** LC271 and the other premium-only statements (LC252, 253, 261, 269, 286,
323) have no verifiable original contract. LC133, 138 and 141 are outside the catalogue's
value model. The other ten absent tasks were not authored in this refresh. Each
disposition and its reason is in `all150Dispositions`.

**Obligations a qualified program does not cover.** LC210's complete 2,000-course
prerequisite graph
([WZA-010](findings/WZA-010-indexed-place-push-copies-inner-list.md)); LC208's
60-million-symbol combined maximum; LC211's dense fan-out on every query; LC19's one-pass
form in Rust; node identity and in-place relinking for the linked-list programs. Each is
recorded beside its disposition.

**Findings.** [WZA-010](findings/WZA-010-indexed-place-push-copies-inner-list.md) and
[WZA-011](findings/WZA-011-unbounded-generic-list-argument-cost.md) are P1 runtime costs;
WZA-012's warning-stream repair is integrated in `62141411`: the
[tooling stream rule](../../docs/design/tooling.md#design-rules-for-all-tooling) sends
compiler diagnostics to stderr except when diagnostics are the command's product.
The audit reported warning blocks before the `R` lines from all 78 comparison drivers;
those drivers also removed redundant aliases. The
[CLI regression](../../crates/wzi/tests/cli.rs),
`warnings_go_to_stderr_unless_the_report_is_the_product`, covers `run`, tree-walk `run`,
`test`, `check` and `check --deny-warnings`. This is the integrated repair and retained
regression, not a new run of the current candidate.
[WZA-013](findings/WZA-013-builtin-call-overhead-in-tight-loops.md),
[WZA-014](findings/WZA-014-tree-walk-concat-reassignment-is-quadratic.md) and
[WZA-015](findings/WZA-015-remaining-library-gaps.md) record smaller costs and the
remaining library gaps.

The sections below are earlier checkpoints.

## Latest source-bound run at 0f3049a

The [crucible run](results/crucible-0f3049a.json) at committed base
`0f3049a8c149f1836d155b65c61dc30cc08022ca` passes all 82 problem files: 390 test rows on
each backend, 328 processes, 120 seconds per subprocess. It records no failure, timeout,
panic or backend disagreement. `run_suite.py --build` built the release compiler from a
clean checkout (executable SHA-256
`d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`). All 1,829 recorded
compiler inputs match that commit's blobs byte for byte; the binary, compiler inputs and
problem sources stayed stable. Unlike the preparation runs below, no source overlay is
involved. Wall time was 7 minutes 32 seconds, including a 110-second build, on a host
shared with other builds, so no timing here is a benchmark.

The [reconciliation](results/reconciliation.md) binds every current pass in the
[manifest](problems/manifest.json) to this run alone. Historical observations grow from
642 to 724. The 150-task catalog has 82 source-matching reviews and passes and 68 absent
implementations. The 40 historical author pass claims credit nothing on their own. All
150 scope reviews are marked `review-inputs-changed` because the law and context files
they recorded have since changed.

The following verdicts describe this historical binary. The
[current findings index](FINDINGS.md) records later repairs and remaining obligations.
The WZA-003 and WZA-004 probes ran with the release binary identified above:
`wzi check evals/leetcode/probes/diag_inout_self_read.wzi` exited 1 with one
`exclusivity` diagnostic at 5:5; `wzi check evals/leetcode/probes/diag_let_bound_closure.wzi`
exited 1 with `escaping-capture` at 5:28. These observations do not describe a later
compiler, and the later two-phase repair does not change the recorded WZA-003 failure.

| Finding | Verdict at `0f3049a` | Evidence |
| --- | --- | --- |
| [WZA-001](findings/WZA-001-vm-internal-panic-at-depth-limit.md) | dissolved | `a9cf638` and `583a4a2`, G-027: the VM reports the typed `guest-call-depth` limit like the tree walker |
| [WZA-002](findings/WZA-002-call-depth-limit-blocks-recursive-solutions.md) | dissolved | `583a4a2`, G-027 and ADR-0137: default budget 65,536; depth 4,100 and a 10,000-node chain pass |
| [WZA-003](FINDINGS.md) | reproduced | `exclusivity` error; G-040 open |
| [WZA-004](findings/WZA-004-let-bound-closure-cannot-mutate-captures.md) | reproduced | `escaping-capture` error |
| [WZA-005](findings/WZA-005-lone-brace-in-string-cascades.md) | reproduced | five diagnostics for repro A; no `unparsed-hole` for repro B |
| [WZA-006](findings/WZA-006-nested-fn-cascade-leaks-error-type.md) | reproduced | six diagnostics, first renders `{error}` |
| [WZA-007](findings/WZA-007-syntax-style-file-does-not-compile.md) | dissolved | `0bdc012`, G-008 and G-110: root file removed and archived |
| [WZA-008](findings/WZA-008-generic-copy-cleanup-cost.md) | dissolved | `1c23e98`, G-028 and G-056: original Min Stack workload passes |
| [WZA-009](findings/WZA-009-place-validation-cow-cost.md) | dissolved | `1c23e98`, G-028 and G-056: original Min Stack workload passes |

No dimension is graded. A grade needs complete evidence rows, and every dimension still
lacks at least one:
- **Coverage:** 68 catalog tasks lack an implementation, and original-task fidelity gaps
  remain open.
- **Correctness:** backend agreement is not an independent oracle. WZA-005 is repaired,
  but its G-023 qualification is open.
- **Diagnostics:** the probes have no reviewed expectations.
- **Tooling, performance and differentiation:** their evidence rows do not exist yet.

## Latest complete preparation run

The [editor/Salsa preparation run](results/editor-salsa-reviewed82-2026-09-05.json)
passes all 82 files and 390 test blocks per backend at 120 seconds per subprocess.
All 328 processes finish successfully. Its 1,555 compiler inputs match the combined
1,526-pass Rust gate on base `f5da982` plus sixteen reviewed editor/dependency files.
The [combined evidence](../../docs/research/artifacts/editor-salsa-combined-f5da982/README.md)
binds source composition, gates, binary provenance and process/reconciliation readback.
The [dated manifest](results/editor-salsa-f5da982-manifest.json) preserves all 560
earlier observations and adds 82, bringing the history to 642. No source drift,
failure, panic, timeout or backend disagreement was recorded. The catalog retains
82 source-matching reviews and passes, with 68 absent implementations.

Atomic editor publication and the dependency migration are described in their
[implementation record](../../docs/research/editor-publication-2026-09-05.md).
Original-task fidelity, comparative grades and the broader Foundation gates remain open.

## Earlier ownership-oracle preparation run

The [ownership-oracle preparation run](results/memory-oracle-reviewed82-2026-09-05.json)
passes all 82 files and 390 test blocks on each backend at 120 seconds per subprocess.
All 328 case processes finish successfully. Its 1,551 compiler inputs match the
1,518-pass Rust gate on base `7ae3565` plus the five reviewed memory-oracle files.
The [composition packet](../../docs/research/artifacts/memory-oracle-combined-7ae3565/README.md)
retains the input maps, source joins, raw logs and independent readback of all process
results and reconciliation history. The
[dated manifest](results/memory-oracle-7ae3565-manifest.json) preserves the earlier
observations and adds this fresh run. No source drift, failure, panic, timeout or backend
disagreement was recorded. The unchanged catalog retains 82 source-matching reviews and
passes, with 68 absent implementations.

The [independent ownership checks](../../docs/research/semantic-oracles-2026-09-05.md#ownership-pass-relational-checks)
compare 24 finite before/after memory-pass cases with expectations computed outside the
compiler. They supply additional compiler-law evidence; original-task fidelity,
comparative grades and the broader Foundation gates remain open.

## Earlier Core/scalar/validator preparation run

The [semantic-oracle preparation run](results/oracles-combined-reviewed82-2026-09-05.json)
passes all 82 files and 390 test blocks on each backend, with a 120-second limit per
subprocess. All 328 case processes finish successfully. Its 1,548 compiler inputs match
the combined 1,515-pass Rust gate on base `493b199` with the reviewed Core/scalar oracles
and bytecode validator. The [readback](results/oracles-combined-readback-2026-09-05.json)
binds that exact source map, stable executable and
[dated manifest](results/oracles-combined-493b199-manifest.json).
No source drift, failure, panic, timeout or backend disagreement was recorded. The
unchanged 150-task catalog has 82 source-matching reviews and passes, with 68 absent
implementations. Earlier observations remain in the reconciliation history.

The [independent semantic checks](../../docs/research/semantic-oracles-2026-09-05.md)
add evidence for selected compiler laws beyond backend agreement. They do not establish
original-task fidelity or comparative grades for this portfolio. Those obligations and
the broader Foundation gates remain open.

## Earlier checker-owner preparation run

The [combined-owner run](results/owners-combined-reviewed82-2026-09-05.json) passes all
82 files and 390 test blocks on each backend at 120 seconds per subprocess. Its 1,540
compiler inputs match the combined 1,503-pass Rust gate. The build uses preparation
base `1294c4d` with the reviewed probe/recovery and pattern-owner changes; the
[readback](results/owners-combined-readback-2026-09-05.json) binds that exact source map,
executable and [dated manifest](results/owners-combined-1294c4d-manifest.json).
No source drift, failure, panic, timeout or backend disagreement was recorded. All 82
source reviews remain current, and 68 catalog implementations remain absent. This
validates the recorded preparation source without closing the original-contract,
comparative or broader Foundation gates.

## Earlier canonical-source preparation run

The [82-file run](results/preparation-0bdc012-reviewed82-2026-09-05.json) passes all 390 test
blocks on each backend with a 120-second limit for each process. No failure, panic or
timeout was recorded; source files, compiler inputs and the executable stayed stable.
All 1,533 compiler input files match committed `0bdc012` bytes, including the CLI
scaffold. The [dated manifest](results/preparation-0bdc012-manifest.json) records 82
source-matching reviews and passes, with 68 absent implementations in the unchanged
150-task catalog. The working tree also contained the ten newly authored audit files
and preparation records; the source identity claim covers the recorded compiler inputs.

The [ten-file independent review](results/review-batch11-2026-09-05.json) covers
27 functions, 39 test blocks, 169 assertion statements and 27,477 principal small-case
comparisons. It checks original bounds, candidate invariants, independent oracle
mechanisms, intermediate numeric bounds and materialization costs. Separate Python
counting verifies the finite-domain cardinalities and selected large-case expectations;
the complete compiler run supplies execution evidence. All ten original maximum-size
workloads pass. The [format record](results/batch10-format-2026-09-05/record.json)
preserves every author source and the layout-only patch before the final source review.

[Batch nine](results/review-batch9-2026-09-05.json) independently reviews six new
implementations, 15 functions, 25 test blocks and 84 assertion statements. Its separate
cardinality checks confirm the exhaustive finite domains. The
[header conservation review](results/review-batch10-2026-09-05.json) preserves the
previous 66 algorithm judgments through comment-only edits; it does not add another
complete review opinion. All old source bytes, reviews and failed runs remain retained.

WZA-008 and WZA-009 are repaired in `1c23e98`: checked generic bounds now inform resource
cleanup, and tree place validation ends its temporary alias before mutation. The
[repair archive](../../docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md)
retains positive ownership/counter tests and the 1,475-pass combined Rust gate. The
original Min Stack, Parentheses and RPN workloads all pass the ordinary 120-second
budget in the new portfolio run. Earlier timeouts are not relabeled, and concurrent
wall times provide no controlled speed comparison.

Original task fidelity, omitted depth assertions, the seven unavailable primary
statements, missing catalog coverage and cross-language comparison evidence remain
separate from file-pass counts. Foundation acceptance and final grades remain open.
The sections below retain earlier checkpoints and their then-current results.

## Historical evidence at takeover

The audit began against a reported `d2e9519` release build on Windows. Its records lack
an executable hash, so that source association is reported provenance rather than a
verified binary identity. The [recovery record](results/recovery-2026-09-05.json)
preserves completed worker returns and identifies incomplete workflow stages.

| Dimension | Retained evidence | Assessment at takeover |
| --- | --- | --- |
| Coverage | 53 problem files; 150-task catalog; 20 manifest entries; 40 completed author returns | Incomplete. File presence and author reports are not independently verified coverage |
| Correctness | [Later algorithm run](results/2026-09-05-004306.json): 34 passing files of 37 attempted, one backend disagreement and two timeouts; [initial probe run](results/2026-09-05-002951.json) and WZA-001 report a VM cleanup failure | Not clean. The old harness omitted some raw output, so the cause of the disagreement cannot be inferred from its outcome label |
| Ergonomics | Per-problem friction and missing-library notes in the recovered author returns | Useful qualitative evidence; incomplete independent review |
| Diagnostics | Seven initial [finding records](FINDINGS.md), diagnostic probes, and one recovered detailed diagnostics review | Specific weaknesses are documented; broad grading awaits reviewed expectations and current results |
| Tooling | Partial formatter, JSON, explanation and protocol artifacts; interrupted review stages | Ungraded. Harness correctness must hold before missing output can be judged as a compiler result |
| Performance | Historical concurrency timings and two timeout rows | Ungraded. These do not constitute the promised equivalent cross-language benchmark comparison |
| Differentiation | Eight recovered comparative judgments, including concrete snippets, plus authors' estimates | Ungraded as a broad claim. Concrete measured comparator programs and independent judgments are still needed |

The 37-file algorithm run reported 171 VM test blocks. `lc0020_valid_parentheses.wzi`
passed on the VM while its tree-walker process exited unsuccessfully without a parsed
test array. The old record did not retain that process's stdout, so it cannot say why.
`lc0155_min_stack.wzi` timed out on both backends;
`lc0295_find_median_from_data_stream.wzi` timed out on the tree walker. A timeout is a
recorded limit outcome, not proof of a wrong algorithm or a backend semantic defect.

## Current integration

The complete catalog and recovered returns are now portable repository artifacts.
[RESEARCH.md](RESEARCH.md) provides the missing synthesis, independent-oracle method,
comparison scorecard, and evidence requirements. The
[Foundation integration record](../../docs/research/audit-suite-integration-2026-09-05.md)
assigns unfinished work to the existing roadmap, with G-056 and G-110 owning the permanent
algorithm crucible.

WZA-001 has an ownership repair in commit `a9cf638a10165aff25e41cc00692e30d01196ba9`.
Static inspection
found that entry cleanup listed borrowed argument slots as owners. The plan now derives
from the installed slots' ownership, preserving reverse parameter cleanup and the
caller's borrowed storage. Focused tests cover ownership combinations and actual slot
consumption. That checkpoint passed formatting, all-target Clippy with warnings denied,
and the complete Rust test gate (1,425 passed, three existing ignored tests). This
evidence verifies the cleanup ownership rule; it does not close G-027's broader
execution-budget work or establish that the entire recovered audit passes.

The reconciled harness passes 30 Python tests and preserves raw process output and
source/binary provenance. The manifest contains all 150 catalog entries and all 51
recovered author, verification and judgment returns. An independent
[eight-solution review](results/review-2026-09-05.json) distinguishes original task
constraints from larger stress workloads and retains the incomplete historical outcomes.
Against the attested checkpoint, six whole files pass, including median-of-stream.
Parentheses still times out on the tree walker at 120 seconds; Min Stack times out on
both backends at that budget. All 20 focused commands for their existing nonstress test
blocks pass. The raw outputs and unchanged executable hash are retained; concurrent
compiler edits mean these runs establish checkpoint observations, not verification of
the changing preparation tree. A file pass also does not establish an omitted original
constraint, such as the recursive tree solution's maximum-depth case.

The [second independent review](results/review-batch2-2026-09-05.json) adds twelve distinct
implementations, bringing the reviewed total to twenty. It found an author-test defect
in Valid Sudoku: 437 of the 3,000 generated boards named the wrong first conflict.
The repaired expectations retain all boards and exact conflict assertions; independent
pairwise and unit-set models agree for all 3,000. Maximum-length and zero-weight edge
assertions also close gaps in Longest Substring and Network Delay Time. These source
hashes had not been executed on Wizzy at review time, so the static review added no
runtime pass credit. Later runs are recorded separately below.

The [150-task scope review](results/scope-review-2026-09-05.json) preserves the original
catalog predictions and separates current expressibility, accepted future design,
adaptations and faithful implementations. Its [primary-source access record](results/scope-primary-access-2026-09-05.json)
contains 143 readable statements and seven subscription-only statements still awaiting
verification. Identity-sensitive tasks require explicit observation, mutation and cost
proofs for a handle representation; a value snapshot does not establish a fresh-node
clone.

Six [new implementations](results/author-batch3-2026-09-05.json) cover Jump Game I/II,
Maximum Subarray, House Robber I/II and Min Cost Climbing Stairs. Their
[independent review](results/review-batch3-2026-09-05.json) checks distinct graph,
interval and subset oracles plus full original bounds. All six complete files pass
formatting, warning-free checking, and both backends, with 30 test blocks per backend.
The source and compiler inputs stayed unchanged, and every run used executable SHA-256
`5a1b7b95f23907c3bc66b291966ac40f6bc5f43fc7af16f5bb4c053b3cdebbf1`.
These are attested preparation-tree results; the build includes the recorded uncommitted
CLI scaffold work and does not claim to be the immutable `4c6a214` source alone.
The [manifest](problems/manifest.json) links all six raw runs and rechecks their hashes.

The [fourth review batch](results/review-batch4-2026-09-05.json) brought the independent
implementation review count to 38. It preserves 34 existing function bodies and 283
assertions while adding nine oracle assertions and correcting contract/complexity notes.
It added no execution credit at review time.

The [fifth batch](results/review-batch5-2026-09-05.json) reviews eight further files. It
repairs the undefined `concat_ramp` helper in an LC0021 expected expression using the
existing `ramp` and `concat` functions, preserving the exact expected sequence and
100,000-node workload. All 46 existing function bodies and 178 original assertion intents
remain, with eight new oracle assertions. Original-depth coverage is still missing for
LC0098 and LC0206; node-identity and alias observations remain incomplete where required.
LC0271 has a reviewed local codec contract, but its subscription-only official statement
does not establish original-task fidelity.

The [sixth batch](results/review-batch6-2026-09-05.json) reviews the remaining thirteen
implementations. It corrects three LC0853 fleet-count expectations to one, three and four,
retaining the same cars, speeds and destinations. An independent all-pairs integer-arrival
oracle and near-equal-ratio cases supplement the unchanged candidate. All 30 existing
function bodies and 278 original assertion statements remain; three expected values are
corrected and three assertion statements are added. String materialization costs,
original-bound extensions and unsupported timing claims are also corrected.

The completed six-batch reconciliation snapshot has source-matching static reviews for
all 59 implementations. Its denominator remains 150: 91 entries lack implementations,
and it recorded six passes and 144 `not-run` entries before the full run. Static review alone grants
no runtime pass, original-contract completion or grade. The all-150 scope record retains
150 matching catalog identities, but all scope observations are marked
`review-inputs-changed` because their recorded `STATUS.md` and `ROADMAP.md` context no longer matches.
The original context hashes and implementation snapshots are preserved.

The [59-file run](results/reviewed59-2026-09-05.json), stamped
`2026-09-05-094407-6c88610f`, finished with 51 passes, three checking failures, two
formatting differences and three timeouts. No process recorded a panic. The compiler
inputs and executable remained stable, using the same attested binary identified above.
These results retain complete raw output and do not constitute a controlled timing
comparison.
The [retained build inputs](results/compiler-preparation-4c6a214/inputs.json) include the
exact source overlay and harness: two CLI scaffold files differ semantically from the
clean commit, and three compiler files differ only in line endings. The recorded source
and executable hashes, rather than the commit label alone, identify this preparation build.

The checking failures were author-source mismatches with the language rules: LC0004
and LC0021 ended value-returning functions with unit-valued loops, LC0004 also had
unescaped braces in a test title, and LC0208's new review fixture used the reserved
identifier `query`. The LC0208 error was introduced by the independent review, not the
recovered implementation. LC0036 and LC0853 passed both backends but differed from
canonical formatting, so they did not receive file-pass credit in that run.

The [follow-up review](results/review-batch8-2026-09-05.json) binds the five repaired
source hashes, original failures and unchanged workloads. LC0004 now finds the first
valid partition before evaluating its median; LC0021 selects the remaining tail before
returning the merged value. The LC0208 repair only renames the fixture binder and its
uses. Canonical formatting completes the changes. All five files then passed complete
120-second-budget runs on both backends; their source, executable and compiler inputs
stayed stable. The raw runs are retained for
[LC0004](results/repaired-lc0004-2026-09-05.json),
[LC0021](results/repaired-lc0021-2026-09-05.json),
[LC0036](results/repaired-lc0036-2026-09-05.json),
[LC0208](results/repaired-lc0208-2026-09-05.json) and
[LC0853](results/repaired-lc0853-2026-09-05.json).
LC0021's node-splicing fidelity gap remains despite its executable pass.

Those follow-ups brought the original 59-file selection to 56 passes and three timeouts
at the 120-second command budget. LC0020 and LC0150 timed out on the tree walker; LC0155
timed out on both backends.

Seven [new author files](results/author-batch7-2026-09-05.json) now have
[independent review](results/review-batch7-2026-09-05.json) and separate complete passing
runs at 120 seconds. The review covers 21 functions, 35 test blocks and 113 assertions,
including independent bounded oracles and original maximum fixtures. Preliminary review
caught LC0202's unit-valued trailing loop before the author record froze. Root later
formatted LC0066 and replaced LC0268's unreachable oracle sentinel with its actual
remaining candidate; every original assertion and workload remains. The final LC0268
hash has a [separate repeated passing run](results/batch7-lc0268-final-2026-09-05.json).

All 66 present implementations therefore have static reviews, with 84 missing catalog
entries and 63 passes at the 120-second budget. The
[LC0020](results/extended600-lc0020-2026-09-05.json) and
[LC0150](results/extended600-lc0150-2026-09-05.json) 600-second runs also pass, with
tree-walker observations of 470.88 and 273.30 seconds respectively. Those observations
include concurrent machine load and do not replace the original 120-second timeouts.
The retained [preparation snapshot](results/preparation-4c6a214-reconciliation.md) has 65 passes, one timeout and 84 `not-run` entries out of
150; LC0155 also
[timed out on both backends at 600 seconds](results/extended600-lc0155-2026-09-05.json).
A larger command budget is
neither a repaired compiler defect nor a controlled benchmark result.

Final-candidate runs, diagnostic expectations, remaining catalog coverage, and
comparative measurements are still being completed. The final
report must bind current results and all finding dispositions to one candidate revision.
No letter grade is assigned where that evidence is absent. No assertion or task
constraint is weakened to turn a historical failure into a pass.


## Current 76-solution comparison evidence

The selected component contains 76 independently reviewed algorithms from the fixed
150-task catalogue, with concrete Wizzy, Go, Rust and Python comparisons. The
[qualification record](qualification.json) binds their domains, source judgments,
complete outputs, allocation observations and diagnostics. It completes a comparison
evidence component; it does not declare G-056, G-110, M1-S6 or M1 held.

| Family | Selected algorithms |
| --- | --- |
| arrays | 8 |
| text-algorithms | 17 |
| matrix-numeric-algorithms | 17 |
| numeric-sequences | 17 |
| structured-algorithms | 17 |

There are 84 present and 66 absent catalogue programs. The eight present exclusions
are LC21, LC23, LC48, LC73, LC155, LC206, LC208 and LC271. The retained catalogue
full-crucible verification field remains `not-run` for all 150; the 76 separately bound
family comparison executions are qualified evidence. This preserves the earlier
82-file run above without making it a current full-catalogue run.

The primary comparison populations contain 139,136 original-domain cases and 5,454
extensions. The separately retained LC347 maximum-cardinality case is one additional
original-domain observation: 144,591 including that supplement, still 76 algorithms.
Source complexity and ownership arguments are `argued`; complete finite outputs and
allocation records are `tested` at their recorded identities. Neither is a universal
input proof, a quiet timing ranking or complete native-body support.

The record retains 304 concrete source judgments and 380 actual correctness-route
diagnostics. Its 35 authoring records report 27 friction items; seven source/readability
judgments and two law/probe classifications are separate. Unreported repair counts stay
`null`. Eleven historical source-review hash mismatches, timeouts, the Windows startup
failure and the LC104 Rust warning refusal remain in their original contexts.

The corrected 42 Go drivers passed 42 builds, composed 252 output-boundary checks and 86
full-population processes. Every complete output was checked: 233,506 frames and
17,808,224 answer integers. Their 116,753 current allocation rows and 42 current source
hash/size mappings are separate from historical wrapper judgments and scorecards.
Closed-stderr diagnostics are intentionally uncaptured; the named failure attribution
uses exact successful twins, source order, exit 2 and captured empty stdout.

The [numeric native refresh](../../docs/research/numeric-native-refresh-2026-10-11.md)
has 17 processes, 34 phase rows and 96 answer integers; combined clone counts changed
from 478 to 280. Every launcher/main remains mixed native/VM fallback. No operation cause
or full-population native cost follows from that bounded run. The
[dated cross-family record](../../docs/research/cross-family76-qualification-2026-10-11.md)
keeps the evidence boundaries and remaining API, reader-study and owner obligations.
