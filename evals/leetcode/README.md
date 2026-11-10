<!-- WZAUDIT: audit suite index; not language law. Everything under evals/leetcode/ is test material. -->

# Wizzy audit suite (WZAUDIT)

This directory is an **independent test-and-report suite** for Wizzy. It puts the language,
compiler, VM, formatter, diagnostics, and tooling under load with LeetCode
problems and targeted probes, and it grades what it finds. It fixes nothing. Every defect,
gap, or friction point it discovers is recorded as a finding and left for the owners.

Everything in this tree is tagged `WZAUDIT` in its header or JSON metadata so it can be found
with one search and never mistaken for an accepted example, a spec fixture, or a design
decision. Nothing here is law: `docs/decisions/` and `docs/spec/` remain authoritative, and
an audit program that disagrees with them is evidence, not a proposal.

## Layout

| Path | What it holds |
| --- | --- |
| `README.md` | This file: purpose, layout, rubric, how to run |
| `AUTHORING.md` | How a problem file is written, verified idioms, verified gotchas |
| `qualification.json` | The qualified comparison solutions with their sizes, readability, allocations, diagnostics, pinned examples and run bindings, plus all 150 dispositions; `crates/wizc/tests/leetcode.rs` pins it to the files |
| `problems/lcNNNN_slug.wzi` | One LeetCode problem per file with inline `test` blocks |
| `problems/manifest.json` | All 150 catalog entries, actual files, recovered reviews, and separate current verification |
| `problems/catalog.json` | All 150 selected task identities and original scope predictions, including unattempted entries |
| `probes/*.wzi` | Targeted non-LeetCode programs: crash repros, diagnostics, limits, perf |
| `harness/run_suite.py` | Runs selected algorithm cases through fmt, check and the VM test; probes require reviewed expectations |
| `harness/bench.py` | Wall-clock comparisons against Python, Node, and Go |
| `comparisons/arrays/` | Eight original-domain array contracts with concrete Wizzy, Python, Go and Rust drivers |
| `comparisons/numeric-sequences/` | Seventeen original-domain search, scan and dynamic-programming contracts using the same comparison runner |
| `comparisons/text-algorithms/` | Seventeen original-domain text contracts with counted scalar input and output |
| `comparisons/matrix-numeric-algorithms/` | Seventeen original-domain matrix, interval, scalar and tuple contracts with compact recipes and counted outputs |
| `comparisons/structured-algorithms/` | Seventeen generation, tree, graph and state contracts, including two new catalog programs |
| `comparisons/lists-and-tries/` | Twelve linked-list, trie and stack-design contracts |
| `comparisons/trees/` | Eleven binary-tree contracts |
| `comparisons/graphs/` | Eleven grid, graph and shortest-path contracts |
| `comparisons/dynamic-tables/` | Nine two-dimensional and one-dimensional table contracts |
| `comparisons/intervals-bits-matrices/` | Eleven interval, fixed-width bit and in-place matrix contracts |
| `results/` | Ignored output of the runners, and the retained JSON once [restored](#retained-evidence) |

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
warnings denied, and pass nonempty test results on the VM. The harness
preserves complete output, commands, timeouts, source hashes and executable identity.
`--build` also attests the compiler inputs; an existing binary supplied with `--wzi`
does not establish a relationship to the current source. Interrupted runs retain a
checkpoint after each case and can resume only matching successful cases. See the
[runner contracts](harness/README.md) for reviewed probe expectations, resume rules,
benchmark modes, and source-bound manifest reconciliation.

The comparison families under `comparisons/` hold the programs. Their inputs and contracts
are retained evidence, so `compare_arrays.py`, `build_manifest.py`, `bind_contract.py` and
`qualify.py` need them [restored](#retained-evidence) first.

## Status vocabulary

| Status | Meaning |
| --- | --- |
| `pass` | Formats canonically, checks with warnings denied, every test passes on the VM |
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

## Retained evidence

The current result is the requalification at `adc0c92f`: all 131 present programs pass on the VM,
and [qualification.json](qualification.json) qualifies 128 of the 150 tasks, having dropped LC10 and LC238 until their changed sources are requalified. LC271 passes but
stays unqualified, because its statement is premium-only. Every comparison family ran its full
original-domain population on the VM, Python, Go and Rust against an independent oracle, with
allocation observers and one warmup and three timed samples, on one Linux machine. Since
[ADR-0180](../../docs/decisions/0180-two-engines-with-separate-jobs.md) the harness runs the VM
only, so the tree walker has no route. No grade is assigned yet.

Run results, reviews, reconciliations and comparison inputs live at the tag
[`evidence-2026-11-08`](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-08/evals/leetcode), not in this tree
([ADR-0174](../../docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)).
That tag holds JSON only, so the report and the findings stay at the earlier tag `evidence-2026-11`.
The [report](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/REPORT.md) and the
[findings index](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md) are the entry points. To run the
comparison tools or the harness tests that read them, restore the JSON from the repository root:

```sh
python scripts/restore_evidence.py
```

The restored paths are ignored, so the tree stays clean. CI and the merge tier run it before the
harness tests and fail if the tag cannot be fetched. Without the data on a developer's machine, the
tests that read it skip and name this command, and `crates/wizc/tests/leetcode.rs` passes.
