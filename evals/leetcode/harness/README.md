<!-- WZAUDIT: audit runner contracts. -->

# Running and reconciling the recovered suite

The comparison tools read JSON kept at the evidence tag; [restore it](../README.md#retained-evidence)
before running them.

A comparison family's `contract.json`, `cases.json`, scorecards and README are evidence, not tree
content: `.gitignore` keeps every `comparisons/<family>/*.json` and `*.md` out, and only the programs
are tracked. To add or change a family, generate those files in place, add the bundle to a new
annotated `evidence-*` tag on a commit outside `main`
([ADR-0174](../../../docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)),
and point `TAG` in `scripts/restore_evidence.py` at it in the same change, so CI restores what the
family's tests read.

The [eight-array comparisons](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/arrays/README.md) and
[seventeen numeric sequence comparisons](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/numeric-sequences/README.md)
and [seventeen text comparisons](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/text-algorithms/README.md), plus
[seventeen matrix/numeric comparisons](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/comparisons/matrix-numeric-algorithms/README.md),
use the same concrete `compare_arrays.py` runner. Its consumed `--family`
selection chooses `arrays` (the default), `numeric-sequences`, `text-algorithms` or
`matrix-numeric-algorithms`, with shared
strict input recipes and a separate oracle for each family. Source-bound
inventories, complete output validators, actual allocation observers and
contended process receipts remain separate from the recovered runner and its
historical reports. No comparison family rewrites `problems/manifest.json`.
Numeric, text, matrix and structured native observations are bounded diagnostics; arrays keep their
required full native population.

The 2026-10-22 families `lists-and-tries`, `trees`, `graphs`, `dynamic-tables` and
`intervals-bits-matrices` use the same runner through the family table in
`compare_arrays.py`. Their oracles share the transports and the admission, expectation
and inventory functions at the end of `comparison_inputs.py`, and each binds struct and
enum declarations as well as functions.

These tools prepare and qualify a comparison:

```sh
py -3 evals/leetcode/harness/build_manifest.py
py -3 evals/leetcode/harness/bind_contract.py FAMILY --review evals/leetcode/results/REVIEW.json
py -3 evals/leetcode/harness/compare_arrays.py --family FAMILY --build-drivers --output BUILD.json
py -3 evals/leetcode/harness/compare_arrays.py --family FAMILY --run --build-receipt BUILD.json --wzi-receipt WZI.json --output RUN.json
py -3 evals/leetcode/harness/qualify.py --run FAMILY=RUN.json ... --previous PREVIOUS.json --catalogue CATALOGUE.json
```

After editing a corpus source, regenerate its live inventory first. Without a new run,
`build_manifest.py` refreshes source identity and retains earlier observations; it grants
no current pass to changed inputs. The family validator refuses a stale source inventory.

`bind_contract.py` recomputes every source, region and historical-manifest binding of a
family contract from the current files and prints what it rebound. `qualify.py` accepts
only completed runs for every family; it counts lines with `source_size.py`, one rule for
all four languages: the solver's declarations and everything they name, transitively,
nonblank and not comments.

Qualification keeps the receipt's measurement date and compiler identity. Reusing a
comparison requires unchanged driver bytes, execution harness, oracle and input
population. Every retained input and output is checked against its recorded hash;
correctness, sample and allocation summaries must agree with those outputs. A new
source hash alone cannot make an old comparison applicable. A refused bounded native
diagnostic remains a refusal, separate from the required portable routes.

The catalogue receipt must cover every current corpus file, use a compiler built from
the current recorded inputs, and retain the 120-second process budget. Failed catalogue
outcomes remain failures. Its date supplies the qualification date; historical comparison
compiler differences remain visible beside their measurements.

Use `--reviews REVIEW.json` for a new source review. Each review row binds the current
problem through `file` and `source_sha256`, and the four compared drivers through
`drivers`: keys `wzi`, `py`, `go` and `rs`, each containing a repository-relative `path`
and `sha256`. The existing readability judgments and `verdict: "accept"` accompany those
bindings. Previous schema 1 or schema 2 qualifications can supply a judgment only for a
driver whose recorded bytes are unchanged. Keep the previous qualification as a separate
immutable evidence input; the output cannot overwrite any consumed receipt, retained
artifact, or bound data/source input.

Text uses counted Unicode scalar integers for input strings and complete output
strings/groups. LC3 follows scalar String semantics without an ASCII restriction;
the other text tasks retain their original ASCII alphabets. Its closed selected
family binds full original function and enum regions, its oracle and all recipes to
build/run/continuation receipts. Required VM/tree/reference correctness remains
separate from the 18 fixed native diagnostic inputs and full native nonqualification.

Matrix/numeric uses counted integer vectors, row/column matrices and parallel-coordinate
pairs. LC4 keeps its Float solver and emits an exact doubled median. Family admission
checks primary semantic promises before dispatch; wrappers enforce canonical spelling
and structural counts. Its 17 frozen native diagnostic examples remain separate from
required VM/tree/reference maxima, full outputs and VM/reference cost populations.

Structured generation/tree/graph/state inputs use counted vectors, ordered null-aware
trees and complete command streams. Its actual recursive LC98/104 primaries retain
the original 10,000-node depth obligation. Two newly implemented corpus programs
(LC100 and LC1046) have separate source reviews and portable run records before live
manifest reconciliation; driver results never substitute for a corpus-file pass.

Comparison contracts require their exact content-addressed historical manifest archive.
The current catalog/file/source inventory is independently validated and review/run
applicability recomputed against current inputs. Historical serialized statuses remain
observations, not freshness equality gates or transferred pass credit. Referenced review,
run and law/context files participate in exact before/after input-map guards, including
newly created artifacts. Missing or changed baseline archives are refused without a
fallback; current source changes still require honest live inventory reconciliation.

The recovered-suite runners preserve complete command arguments, exit codes, stdout,
stderr, timeouts,
test rows, diagnostics, source hashes and binary hashes. Each invocation writes a new
JSON record and Markdown summary. Existing historical records and `latest` files are
preserved. A checkpoint is saved after each case; `complete: false` means interrupted.

```sh
py -3 -m unittest discover -s evals/leetcode/harness -p "test_*.py"
py -3 evals/leetcode/harness/build_manifest.py
py -3 evals/leetcode/harness/run_suite.py --build --filter lc0001
py -3 evals/leetcode/harness/run_suite.py --build --resume evals/leetcode/results/RUN.json
```

`run_suite.py` defaults to `problems`. `--filter` matches filenames. `--timeout` applies
to each command. `--build` records the release build and its compiler inputs; `--wzi`
records an existing binary whose relationship to the current source is explicitly
unattested. Resume reuses successful cases only when the binary, harness, timeout,
case source and expectation match. Failed cases run again. A changed input or a
nonpassing outcome gives a nonzero process exit status.

Test names are an ordered list, so duplicate names remain visible. Both backends must
agree on test results, output and failure reports. Empty test arrays do not establish a
pass. Check failures retain diagnostics and stop before runtime execution.

Probes without declared expectations are recorded as `manual-review` and do not run.
`--dir probes --expectations PATH` accepts a JSON object with a `cases` mapping. A
diagnostic case can declare `{"kind":"check-rejected","codes":["unknown-name"],
"fmt":"observe"}`; the checker must reject it with exactly those error codes and the
program is never executed. Successful program cases declare `{"kind":"tests-pass",
"fmt":"canonical"}`. Crash and vulnerability reproduction records remain historical
evidence for manual review.

```sh
py -3 evals/leetcode/harness/bench.py --build --filter hello --runs 5 --warmups 1
py -3 evals/leetcode/harness/bench.py --build --mode concurrency --filter chunked_sum
```

The default benchmark mode runs the existing Wizzy, Python, Node and Go algorithm
drivers. It records Go compilation separately, checks output agreement, preserves every
warmup and measured attempt, and reports process timing distributions. These timings
include startup, frontend work and execution; matching output does not prove identical
algorithmic work. Missing runtimes, failed samples or changing output invalidate a
comparison. Concurrency mode retains the six existing measurement programs and uses
paired per-attempt ratios. Their `SystemTime` millisecond readings and fixed order are
reported as limitations; zero-duration denominators cannot establish an overhead.

To reconcile a completed run after compiler edits finish:

```sh
py -3 evals/leetcode/harness/build_manifest.py --run evals/leetcode/results/RUN.json
```

The manifest includes the full recovered catalog, actual file inventory, every recovered
stage return and separate current verification. Historical author `pass` claims never
become measured passes. A run can establish current verification only when its build
record matches current compiler inputs and its file hashes match current cases. The
current result also names its per-process time budget, which is read back from the
retained run. A pass at 600 seconds does not establish a pass at 120 seconds. Earlier
outcomes remain in the observations. The original manifest is archived by content hash
before its first reconciliation.
