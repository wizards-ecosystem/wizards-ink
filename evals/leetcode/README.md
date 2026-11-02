<!-- WZAUDIT: audit suite index; not language law. Everything under evals/leetcode/ is test material. -->

# Wizzy audit suite (WZAUDIT)

This directory is an **independent test-and-report suite** for Wizzy. It puts the language,
compiler, VM, tree walker, formatter, diagnostics, and tooling under load with LeetCode
problems and targeted probes, and it grades what it finds. It fixes nothing. Every defect,
gap, or friction point it discovers is written up as a finding and left for the owners.

Everything in this tree is tagged `WZAUDIT` in its header or JSON metadata so it can be found
with one search and never mistaken for an accepted example, a spec fixture, or a design
decision. Nothing here is law: `docs/decisions/` and `docs/spec/` remain authoritative, and
an audit program that disagrees with them is evidence, not a proposal.

## Layout

| Path | What it holds |
| --- | --- |
| `README.md` | This file: purpose, layout, rubric, how to run |
| `AUTHORING.md` | How a problem file is written, verified idioms, verified gotchas |
| `RESEARCH.md` | External test systems and patterns, with sources, and the solution rubric |
| `REPORT.md` | Interim evidence report; grades remain unassigned until their evidence is complete |
| `qualification.json` | The qualified comparison solutions with their sizes, readability, allocations, diagnostics, pinned examples and run bindings, plus all 150 dispositions; `crates/wizc/tests/leetcode.rs` pins it to the files |
| `FINDINGS.md` | Current dispositions for every finding ID, with canonical repair references |
| `findings/WZA-NNN-slug.md` | Detailed findings with live obligations or evidence; resolved stale narratives are removed after their canonical references are recorded |
| `problems/lcNNNN_slug.wzi` | One LeetCode problem per file with inline `test` blocks |
| `problems/manifest.json` | All 150 catalog entries, actual files, recovered reviews, and separate current verification |
| `problems/catalog.json` | All 150 selected task identities and original scope predictions, including unattempted entries |
| `probes/*.wzi` | Targeted non-LeetCode programs: crash repros, diagnostics, limits, perf |
| `harness/run_suite.py` | Runs selected algorithm cases through fmt, check, VM test, and tree-walk test; probes require reviewed expectations |
| `harness/bench.py` | Wall-clock comparisons against Python, Node, and Go |
| `comparisons/arrays/` | Eight original-domain array contracts with concrete Wizzy/Python/Go/Rust drivers and separate correctness, cost and readability evidence |
| `comparisons/numeric-sequences/` | Seventeen original-domain search, scan and dynamic-programming contracts using the same concrete comparison runner; required VM/tree/reference evidence and separate bounded native diagnostics |
| `comparisons/text-algorithms/` | Seventeen original-domain text contracts with counted scalar input/output, independent complete-output relations, required VM/tree/reference evidence and separately bounded native diagnostics |
| `comparisons/matrix-numeric-algorithms/` | Seventeen original-domain matrix, interval, scalar and tuple contracts with compact recipes, complete counted outputs, required VM/tree/reference evidence and 17 separate native diagnostics |
| `comparisons/structured-algorithms/` | Seventeen generation, tree, graph and state contracts, including two new catalog programs; complete original-domain VM/tree/reference evidence and separately bounded native diagnostics |
| `comparisons/lists-and-tries/` | Twelve linked-list, trie and stack-design contracts |
| `comparisons/trees/` | Eleven binary-tree contracts |
| `comparisons/graphs/` | Eleven grid, graph and shortest-path contracts |
| `comparisons/dynamic-tables/` | Nine two-dimensional and one-dimensional table contracts |
| `comparisons/intervals-bits-matrices/` | Eleven interval, fixed-width bit and in-place matrix contracts |
| `results/` | Immutable historical records, new checkpointed runs, and reconciliation evidence; old `latest` files are retained historical artifacts |
| `results/recovery-2026-09-05.json` | Historical worker returns, interruption counts, and artifact hashes recovered at takeover |

## Rules of the suite

1. **Test, do not fix.** Nothing outside `evals/leetcode/` is edited by this suite. A
   compiler bug is a finding, never a patch.
2. **Every claim has a repro.** A finding without a program that shows it is a note, not
   a finding.
3. **Law is cited, not guessed.** Each finding names the spec chapter or ADR it measured
   against, and says whether the behavior is a defect (law says otherwise), a limitation
   (law says so), or a gap (law is silent).
4. **Author error is not a finding.** Suspected problems are verified against the spec by
   a second reader before they are recorded. A wrong spelling that the spec answers is
   fixed in the problem file and forgotten.
5. **No duplicates.** One finding per root cause. A problem file that hits a known finding
   links to it in its header instead of describing it again.

## How to run

```sh
py -3 -m unittest discover -s evals/leetcode/harness -p "test_*.py"
py -3 evals/leetcode/harness/run_suite.py --build --filter lc0001
py -3 evals/leetcode/harness/run_suite.py --build
py -3 evals/leetcode/harness/build_manifest.py --run evals/leetcode/results/RUN.json
```

The default selection is `problems`. Passing cases must format canonically, check with
warnings denied, and pass nonempty, agreeing test results on both backends. The harness
preserves complete output, commands, timeouts, source hashes and executable identity.
`--build` also attests the compiler inputs; an existing binary supplied with `--wzi`
does not establish a relationship to the current source. Interrupted runs retain a
checkpoint after each case and can resume only matching successful cases. See the
[runner contracts](harness/README.md) for reviewed probe expectations, resume rules,
benchmark modes, and source-bound manifest reconciliation.

The [array comparison set](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/arrays/README.md) adds full original
constraint maxima and independent result validators for eight named algorithms.
Its scorecards retain the 150-task denominator and separate original contracts
from tested extensions, process timings from solver intervals, and reviewer
judgments from human-study evidence. It preserves the recovered suite's original
programs and historical verification records.

The [numeric sequence family](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/numeric-sequences/README.md) applies
the same source-bound machinery to seventeen further named original contracts.
Its required full-domain VM/tree/reference population remains distinct from
bounded native diagnostics. The denominator stays 150, and these comparison
stages do not by themselves establish 76 completed solutions or human-study
acceptance.

## Status vocabulary

| Status | Meaning |
| --- | --- |
| `pass` | Formats canonically, checks with warnings denied, every test passes on both backends |
| `partial` | An implementation exists, but original constraints, assertions, or verification remain incomplete and are explicitly recorded |
| `blocked` | Cannot be expressed or cannot run because of a recorded finding |
| `out-of-scope` | A reviewed task contract lies outside the selected implemented language surface; accepted future features and adapted models are recorded separately |
| `todo` | Not attempted yet |

## Grading rubric

The report grades seven dimensions A to F. A grade without evidence rows is not given.

| Dimension | Question | Evidence |
| --- | --- | --- |
| Coverage | What share of the curated LeetCode set reaches verified `pass`? | `problems/manifest.json`, explicitly identified current run and review records |
| Correctness | Does anything crash, diverge between backends, or compute a wrong answer? | findings tagged `defect` |
| Ergonomics | How much friction does an idiomatic solution meet, and is it decided or accidental? | findings tagged `limitation` or `gap`, friction counts per problem |
| Diagnostics | Do errors name the real mistake once, at the right place, with a usable fix? | `probes/diag_*.wzi` and their judged output |
| Tooling | Do `fmt`, `check --json`, `test --json`, `explain`, `serve`, `mcp` behave as documented under this load? | tooling findings |
| Performance | How does the VM compare to Python, Node, and Go on LeetCode-shaped work? | `harness/bench.py` results |
| Differentiation | Where is the Wizzy solution cleaner than Python, Rust, or Go, and why? | rubric scores in the manifest |

## Finding severities

| Severity | Meaning |
| --- | --- |
| P0 | Crash, wrong answer, or backend divergence on a lawful program |
| P1 | A lawful, common program cannot be written, or a documented tool contract is broken |
| P2 | Friction with a workaround, a misleading diagnostic, or a documentation gap |
| P3 | Polish |

## Retained checkpoints

The current evidence is the requalification at `80cf76c` ([REPORT](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/REPORT.md#requalified-at-80cf76c)),
which reran the 2026-10-22 refresh on a `wzi` built from that revision. The
full-catalogue run `results/catalogue-80cf76c5.json` at clean commit `80cf76c5` checks all
131 present programs at a 120-second process budget: all 131 pass on both backends with
620 test blocks each, and LC271 passes but stays unqualified, because its statement is premium-only
([WZA-011](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/findings/WZA-011-unbounded-generic-list-argument-cost.md)). The
[qualification record](qualification.json) qualifies 130 of the 150 tasks, up from 76 before the 2026-10-22 refresh:
every comparison family ran its full original-domain population on the VM, the tree
walker, Python, Go and Rust against an independent oracle, with allocation observers and
one warmup and three timed samples. The [REPORT](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/REPORT.md) gives the counts per category
and the findings. The sections below are history.

Started 2026-09-05 against commit `d2e9519` on Windows 11 with the release `wzi` binary.

The interrupted session is now part of the owner's active Foundation preparation.
The [integration record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/audit-suite-integration-2026-09-05.md)
maps unfinished coverage, reviews, reports, and findings to the existing roadmap.
Recovered author claims are historical evidence; the run harness and independent
review establish current results. The suite retains its reporting role while the
implementation program repairs accepted defects through ordinary compiler changes.

The latest source-bound result is the [crucible run](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/crucible-0f3049a.json) at
committed base `0f3049a`. It passes all 82 files, with 390 test blocks per backend at a
120-second subprocess budget, and its 1,829 compiler inputs match that commit's bytes
with no overlay. The [reconciliation](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/reconciliation.md) binds every current
pass to it. The [historical probe table](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/REPORT.md#latest-source-bound-run-at-0f3049a)
records which findings reproduced against that binary; the [findings index](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md)
separately records current dispositions.
The runs below remain history.

An earlier complete [portfolio run](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/memory-oracle-reviewed82-2026-09-05.json)
passes all **82 files**, with 390 test blocks per backend at a 120-second subprocess
budget. Its [dated reconciliation](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/memory-oracle-7ae3565-reconciliation.md)
retains 82 source-matching reviews and 82 passes across the unchanged 150-task catalog;
68 tasks had no implementation at that checkpoint. The 1,551 recorded compiler inputs
match the 1,518-pass Rust gate on preparation base `7ae3565` with the independent
ownership oracle. The [composition packet](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/artifacts/memory-oracle-combined-7ae3565/README.md)
retains the source joins and independent raw-output readback; this is a preparation-tree
result. The prior [Core/scalar/validator run](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/oracles-combined-reviewed82-2026-09-05.json),
[checker-owner run](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/owners-combined-reviewed82-2026-09-05.json),
[canonical-source run](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/preparation-0bdc012-reviewed82-2026-09-05.json) and its
committed `0bdc012` input proof remain unchanged. The remaining Foundation gates apply.

The [ten new implementations](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/author-batch10-2026-09-05.json) have a separate
[independent review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/review-batch11-2026-09-05.json) covering their original
constraints, 27 functions, 39 test blocks and 169 assertion statements. Independent
finite-domain counting checks cover 27,477 principal small cases. Their original
maximum-size workloads pass in the complete run. The retained
[format record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/batch10-format-2026-09-05/record.json) preserves the author's
pre-format bytes and the reviewed layout-only transformation.

The [scope review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/scope-review-2026-09-05.json) covers all 150 catalog entries:
143 official statements were readable and seven remain unverified behind subscription
access. Its recorded `STATUS.md` and `ROADMAP.md` context has since changed; the original
snapshot stays intact and the manifest exposes that staleness. A passing local test
file does not establish omitted original-depth coverage, node-splicing or identity
requirements, or LC0271's unavailable original contract.

The earlier [six-file batch](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/author-batch9-2026-09-05.json) has a separate
[independent review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/review-batch9-2026-09-05.json), including original bounds,
oracle mechanisms, finite-domain counts and materialization costs. The
[header cleanup](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/source-header-cleanup-2026-09-05/transform.json) archives every
pre-edit file and preserves all 222,776 declaration/body bytes. A
[conservation review](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/review-batch10-2026-09-05.json) binds the previous 66
algorithm reviews to the new comment-only hashes; it is not another complete algorithm
opinion and grants no runtime credit. Verification state belongs in the
[manifest](problems/manifest.json) and retained results, not source comments.

The earlier [preparation snapshot](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/preparation-4c6a214-reconciliation.md), failed
runs, reviewed author repairs and longer-budget observations remain unchanged.
WZA-008/009's [runtime repair evidence](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md)
explains the generic cleanup and place-alias costs that the new compiler removes.
The [counter rerun](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/results/text-bench-0f3049a.md) at clean `0f3049a` compares its counts
with that evidence.
The original Min Stack workload now passes; its earlier 600-second timeouts remain
historical evidence. Concurrent elapsed times are not controlled benchmarks.

The [report](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/REPORT.md) retains the checkpoint history and remaining gaps. Final
correctness, readability and cross-language cost grades remain unassigned until their
required evidence is complete. Later compiler or problem changes invalidate current
verification automatically; dated snapshots remain available.
