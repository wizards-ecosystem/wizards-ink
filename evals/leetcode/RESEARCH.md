<!-- WZAUDIT: research synthesis and evaluation method; not language law. -->

# Testing methods for the Wizzy audit

The useful outcome is a repeatable judgment with an explicit oracle, coverage, and
failure evidence. A large count of generated programs or agreeing backends alone cannot
establish correctness. This synthesis completes the missing research document from the
interrupted audit. Six historical research returns are retained in
[research-returns-2026-09-05.json](results/research-returns-2026-09-05.json); their larger
lists are leads, not adopted dependencies or verified claims. The primary sources cited
below were checked on 2026-09-05.

## Methods to use

| Method and primary source | Application to Wizzy | Existing owner |
| --- | --- | --- |
| LLVM distinguishes small regression tests from whole-program output and timing tests in its [testing guide](https://llvm.org/docs/TestingGuide.html) | Keep focused compiler regressions in `crates/wizc/tests/` and algorithm experience in this suite. Link them by finding ID instead of copying whole solutions into compiler tests | G-023, G-110 |
| Rust's [compiletest](https://rustc-dev-guide.rust-lang.org/tests/compiletest.html) separates compilation, execution, diagnostics, and configurations | Describe the expected check/run outcome for each case. Invalid-source diagnostics and an unsupported backend are distinct from failed valid programs. An unexpected pass requires reviewing the expectation | G-023, G-025 |
| [Hypothesis state machines](https://hypothesis.readthedocs.io/en/latest/stateful.html) and [Proptest state-machine testing](https://proptest-rs.github.io/proptest/proptest/state-machine.html) compare operation sequences with a model | Exercise ordinary collection updates and inference transaction histories against simple independent models; preserve seeds and compare intermediate state, not only final output | G-021, G-023 |
| Exercism's [problem specifications](https://github.com/exercism/problem-specifications) separate shared test data and exercise metadata from language implementations | Give tasks and cases stable identities, expected values, constraints, and explicit scope dispositions. Keep the catalog denominator when a problem is blocked or outside the language's model | G-056, G-110 |
| [ReBench](https://github.com/smarr/ReBench) provides repeatable benchmark execution and retained measurements | Retain every timed attempt, command, tool identity, source hash, and machine description. Check outputs first and distinguish process startup from workload time | G-029, G-098 |
| [MultiPL-E](https://github.com/nuprl/MultiPL-E) separates benchmark translation, completion generation, and execution across languages | Keep agent task success separate from compiler correctness. A translation must preserve inputs and expected answers before comparing prompt conditions or repair effort | G-030 and the existing `evals/agents/` rehearsal |

These are methodological adaptations. They do not require adopting six frameworks. The
existing Rust tests and Python harness can express the initial contracts with fewer
moving parts. Add a dependency only when a retained experiment shows what it provides.

For independent algorithm correctness, use hand-checked examples, exhaustive small
domains where practical, and a plainly different reference algorithm. For example, a
small quadratic pair search can judge a linear hash-based solution. Properties such as
permutation preservation, snapshot independence, and stable ordering supplement the
answers. A VM/tree-walker comparison then tests their agreement on that judged program.
Both backends can share the same faulty library code, so their agreement cannot replace
the independent answer. These are the G-023 oracle responsibilities.

## Corpus and honest scope

The recovered [catalog](problems/catalog.json) contains the selected 150 task identities.
NeetCode maintains problem numbers, patterns, difficulty, and list membership in its
[source data](https://github.com/neetcode-gh/leetcode/blob/main/.problemSiteData.json).
The checked-in catalog is the audit's fixed selection; future changes are reviewed
changes to its denominator, not an implicit refresh of a web list.

For every task, record the original constraints, the represented input model, the
algorithmic complexity, the tests actually run, and any untested maximum. A recursive
tree solution tested only below the current call budget is partial if the stated task
admits a deeper tree. An iterative solution is valid when it faithfully solves the same
task; changing pointer identity into structural equality changes the task. Handle-based
variants can be useful additional experiments with that difference stated explicitly.

Missing files, unreviewed files, blocked tasks, and scoped-out tasks remain visible.
Report coverage against all 150 and against the explicitly reviewed in-scope subset.
Neither self-reported `pass` nor a successful check establishes correct answers, adequate
complexity, faithful maximum constraints, or independent review.

## Solution scorecard

The comparison unit is one task with equivalent constraints and concrete, idiomatic
implementations. The [Rosetta Code comparative study](https://arxiv.org/abs/1409.0252)
examines several dimensions, including conciseness, performance, and failures. Its
task-based approach is useful here; it does not justify inferring broad language rankings
from this smaller suite.

| Field | Required evidence |
| --- | --- |
| Correctness and scope | Known answers, edges, independent oracle, constraint coverage, backend results and any partial status |
| Complexity | Time and storage complexity with the relevant container operations identified; input scaling where the implementation cost is uncertain |
| Size | Executable nonblank, noncomment lines from the same formatter convention, plus separate test and scaffolding counts; estimates remain labeled estimates |
| Readability | A cited snippet and judgment about control flow, naming, locality, and required context; score 1 means difficult, 3 adequate, 5 unusually clear |
| Mutation and value reasoning | A cited example of copies, updates, alias independence, ownership, or cleanup; assess whether the reader can predict behavior |
| Friction | Exact attempted form, resulting diagnostic, relevant law, author correction or classified finding, and the actual repair iterations |
| Performance | Matching input and checked output, backend attribution, repeated raw samples, tool/build/source identity, startup boundary, and measured memory when claimed |
| Comparative advantage | The competing source and exact metric; an agent's aesthetic preference remains a judgment, not a measured human outcome |

Preserve independent reviewers' disagreements. Do not average an unperformed review into
a neutral score. Do not treat a missing prelude helper as a grammar mandate: G-056 and
the subtraction rubric decide which library gaps a real program supports. Human
predictability and independent install/use experience still require actual participants.

## Reports and progression

A run's numerical coverage can be reported immediately with its denominator. A letter
grade requires the corresponding scorecard evidence and a stated scoring rule; absent
evidence is `ungraded`, not A or F. Correctness findings cannot be averaged away by high
readability scores. Timings collected during concurrent compiler builds are development
observations, not a release comparison. Green-task concurrency on the current single
scheduler measures overhead and responsiveness; it cannot establish multicore speedup.

The report names each finding's observed revision and later disposition. A compiler
repair adds a new validation result and its focused regression. It never rewrites the
old failure into a pass or weakens a problem's assertion to improve the grade. The
[integration record](../../docs/research/audit-suite-integration-2026-09-05.md) owns the
mapping into the Foundation goal and later benchmark work.
