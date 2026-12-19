# ADR-0210: Neither borrowing across helper calls nor closure-set dispatch joins the pass set

- Status: accepted
- Date: 2026-11-15
- Extends: [ADR-0010](0010-memory-optimized-rc.md), [ADR-0086](0086-native-execution-holds-the-performance-gate.md)
  and [ADR-0107](0107-native-optimization-follows-pointwise-proofs-and-ownership.md) (the pass they
  describe stays as it is; no sentence in them changes)
- Amended by: [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (where its evidence is retained, and what its population adds)
- Closes: the [decision point](../../ROADMAP.md#decision-points) on whether inferred borrowing across
  helper calls and closure-set specialization join the WIR-M pass set

## Problem

WIR-M is the bytecode the VM runs and the native tier lowers. Its ownership pass, `memory::optimize`,
turns a last use into a move, lends a stable local to a callee's by-value parameter when a
straight-line scan from the load reaches that call, borrows projection bases and places releases on
control-flow edges; where it cannot prove a shape, the program keeps an explicit duplicate and a
reference count ([design/memory.md](../design/memory.md)). The roadmap deferred two possible
additions behind two bounded experiments:

- **E-5, inferred borrowing across helper calls.** A named call whose argument is a whole local or
  parameter that stays live after the call, whose callee has no `state`, `suspend` or `terminate`
  facet and is not `unknown`, and for which today's pass leaves a copy. The candidate would lend it.
- **E-6, closure-set specialization.** A call through a closure-typed parameter or stored callable,
  in a loop or a recursive body, whose reaching closure set is closed with one to four forms. The
  candidate would replace the generic value call with a dispatch over those forms.

Both ran under the [revised evaluation criteria of 2026-09-07](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/frontier-review-integration-2026-09-07.md#revision-of-the-evaluation-criteria-2026-09-07),
with the 1.5x clause retired by [ADR-0176](0176-performance-numbers-are-information-not-doors.md).
Three parts of those criteria needed a dated reading before any candidate was measured, and each is
recorded here as it was fixed.

**Units, fixed by the overseer on 2026-11-15, before any candidate was measured.** The criteria cap
"compile work" and "logical storage" at 1.10 times the baseline's declared units, and nothing in the
VM compile path declared either. The units are:

- Compile work: the median wall time of the compile call, and the instruction count the pass pipeline
  processes. The baseline count is the instructions entering `memory::optimize`; a candidate's count is
  that plus the instructions its analysis visits.
- Logical storage: emitted bytecode bytes (instructions times the size of an `Op`, plus the path,
  capture, writeback and cleanup tables and the candidate's own tables) plus native machine-code bytes
  summed over every Cranelift body.

**Semantic requirement, narrowed.** The criteria's first immutable requirement asks for the oracle
record's Core, scalar and ownership expectations, extended to each new rewrite. Those oracle tests were
retired on 2026-11-14 and are not in the tree. The requirement was held to what the tree has: the
corpus on both engines, the generated-program differential and the metamorphic relations. That is
narrower than the original, and a candidate that had passed would have owed the broader check before it
merged.

**Population, fixed before any candidate.** 184 programs, 183 of which compile: `examples/v0.1`,
`v0.2` and `v0.3`, the self-hosting rehearsal, the 130 LeetCode drivers under `evals/leetcode`, the
backend artifact store, and the seven memory and twelve runtime benchmarks. The criteria stop an
experiment whose opportunity population is below three programs.

## Program

E-5 found two programs with the shape. In
[`lc0098_validate_binary_search_tree`](../../evals/leetcode/comparisons/structured-algorithms/lc0098_validate_binary_search_tree/main.wzi),
`low` and `high` are passed to `Option.map` and read again afterwards, so today's pass copies each into
the call window:

```wzi
fn within(tree: Node?, low: Int?, high: Int?) -> Bool {
    let n = tree ?? return true
    let above_low = low.map(fn(b) { b < n.val }) ?? true
    let below_high = high.map(fn(b) { n.val < b }) ?? true
    above_low && below_high && within(n.left, low, Some(n.val))
        && within(n.right, Some(n.val), high)
}
```

The other is [`lc0213_house_robber_ii`](../../evals/leetcode/comparisons/numeric-sequences/lc0213_house_robber_ii/main.wzi),
where `houses` is seated before the builtin `len` call in `rob_interval(houses, 0, houses.len() - 1)`.
The four other sites with a live owner fail the facet test: three in
[`narrowed_ambient.wzi`](../../examples/v0.3/narrowed_ambient.wzi) and one in
[`zstd_binding.wzi`](../../benchmarks/runtime/host/zstd_binding.wzi). The self-hosting rehearsal
[`generated/selfhost`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/generated/selfhost/wzi.toml) has none: all 269 of its seated helper
arguments are already lent or moved.

E-6 found 40 qualifying sites in 37 programs, almost all the prelude's `map` and `filter` called with
one closure form. The prelude's `map` is

```wzi
pub fn map<T, resource U>(xs: List<T>, f: fn(T) -> U) -> List<U> {
    var out: List<U> = []
    for x in xs {
        out.push(f(x))
    }
    out
}
```

reached from [`collections.wzi`](../../examples/v0.1/collections.wzi) (`scores.map(...)`,
`scores.filter(...)`), [`effects.wzi`](../../examples/v0.2/effects.wzi) (`retry`), and drivers such as
[`lc0074_search_a_two_d_matrix`](../../evals/leetcode/comparisons/matrix-numeric-algorithms/lc0074_search_a_two_d_matrix/main.wzi)
and
[`lc1584_min_cost_to_connect_all_points`](../../evals/leetcode/comparisons/graphs/lc1584_min_cost_to_connect_all_points/main.wzi).
The prelude source is [`prelude.wzi`](../../crates/wizc/src/prelude.wzi). The controls include
[`router.wzi`](../../examples/v0.3/router.wzi), whose stored `route.handle` is read from a field and so
stays open, and the self-hosting rehearsal's `map`, which receives nine forms from open callers.

## Decision

Neither experiment joins the WIR-M pass set. The current liveness pass with its reference-counting
fallback, and the type-erased VM, stay as they are. E-5 stopped for lack of population before a
candidate was written: of 1,863 counted locals seated into helper-call windows across the 183
programs that compile, today's call-boundary borrowing already lends 1,752 and moves 55, 49 are copied
with the owner dead after the call, and 7 are copied with the owner live, of which 3 pass the facet
test, in 2 programs against the 3 the criteria require. E-6 failed its compile-work ceiling: its
analysis cost 5.9 to 13.4 times the baseline's instruction units against a cap of 1.10, and its
runtime benefit is a no-result. Neither prototype is merged, and neither is kept as a switch; the
measuring code and its logs live outside the tree. A separate change that resolves a closure's body
once at compile time, in place of hashing on every call, was measured on its own and showed no
measurable gain, so it is not merged either.

## Rejected

- **Adopt E-6 behind a size threshold.** The cost sits in the analysis, which iterates over the whole
  optimized program (4 to 9 rounds) to learn whether any site qualifies, so a limit on how many sites
  are rewritten does not reduce it; a limit on program size only chooses which programs pay for a
  dispatch that no timing here could see. Wall time alone, a reading the unit finding below makes
  kinder to the candidate, was above 1.10 times on 71 of 182 programs.
- **Keep both experiments open for a larger corpus, such as the self-hosted compiler.** The criteria
  stop an experiment for lack of population "rather than adding synthetic programs", and bar changing a
  population or threshold after a result is seen. The self-hosted compiler does not exist yet, so
  there is nothing to classify, and E-6's failure was measured on 37 programs: a larger corpus makes
  the whole-program analysis cost more, not less. A compiler that exists and shows the shapes is a new
  experiment under "Revisit if", not a continuation of these.
- **Restate the compile-work unit and measure E-6 again.** The unit was fixed before measurement, and
  a candidate whose ceiling is restated after it failed has not passed it. Wall time failed on its own,
  and the benefit would still be a no-result.
- **Merge the closure-site tables as a tidy-up.** It changes how the program, the REPL and the verifier
  look up a closure body, for no measured gain. A change with no evidence for it waits for the profile
  that would give it some.

## Interactions

- **Memory:** the pass contract in
  [compiler-architecture.md](../design/compiler-architecture.md#pass-contracts) and
  the cost-model row "Passing an argument" in [design/memory.md](../design/memory.md) are unchanged. An
  unprovable shape keeps its explicit duplicate. The E-6 prototype left every operation counter equal
  (retains, releases, reuses, allocations, frees, COW clones, bytes copied, crossing moves and copies)
  across two identical runs; E-5 never reached a candidate.
- **Effects, authority, concurrency:** none. E-6 treated builtin forms as open, so a scheduling
  builtin was never specialized, and kept `CallAdmission::Guest`, fuel and the stack entry name of the
  generic path.
- **Native:** E-6's `Known` call form was never lowered, so eligibility did not move, and logical
  storage including native code bytes stayed within 1.0003 times per program. A non-scalar borrow added
  to a recursive helper would have narrowed native direct bodies, which E-5's design had to guard
  against.
- **Tooling:** none. No flag, environment variable or feature was added and no public annotation was
  needed.
- **Self-hosting:** the M4 compiler is written against the pass as it is. Its own profile is the
  evidence that would reopen the question.

## Migration status

None. No language, tool or pinned-project behavior changes; the compiler tree has no new code from
these experiments.

## Acceptance

The pass that stays is the one the corpus, differential and metamorphic tests already run:
`crates/wizc/tests/corpus.rs` (both engines), `crates/wizc/tests/differential.rs` and
`crates/wizc/tests/metamorphic.rs`. Semantic preservation of the E-6 prototype was shown with those
three, each with the prototype off and forced on, and each passed; over the 182 programs measured on both
tiers the prototype gave equal standard output, standard error and exit code on the VM and the
native-enabled VM, and equal operation counters on each tier against its own baseline. That is the narrower requirement above, not the
oracle record's. The classifier census, both experiments' logs and the prototype commits stay
outside the tree, as [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)
requires of evidence.

## Rationale

**Measured on one machine.** The laptop reference machine, Debian 12, 8 cores, 31 GB, in
a release build, each sample repeating its region for at least 250 ms, five samples per program, the
median reported with its range. Other jobs shared the machine throughout (load average 7 to 40), so
spreads are wide, and each baseline was timed before and after its candidate to calibrate a tolerance.
These numbers are information under [ADR-0176](0176-performance-numbers-are-information-not-doors.md);
the decision rests on the stop and failure criteria the roadmap row named, which these numbers reach.

**E-5.** A population of two is below the stop line, and today's pass already carries the idea: the
VM's borrowed slot materializes a clone on any owned use, so any by-value parameter is already
borrow-compatible at run time, and the caller-side scan lends the shapes it can reach. What remained
was the reach past an intervening call, which the census found at seven seats of 1,863. A second
borrowing mechanism, with its own interaction with moves and native direct bodies, is not worth seven
seats.

**E-6.** Over the 182 programs measured on both tiers the prototype held every immutable requirement:
bytecode identical on every control and different only by `Value` to `Known` at the classified sites on
the opportunity programs, instruction counts equal (1.00 per program and in total), and live bytes at
most the baseline's (the one exception, `benchmarks/memory/green_fanout.wzi`, is a control with
identical bytecode whose peak varies from run to run). It failed the ceiling that mattered. Compile
work in the declared instruction units was 5.9 to 13.4 times the baseline, median 6.8; the median
compile wall time was 1.09 times, above 1.10 on 71 of 182. The benefit over the 37 opportunity
programs was a median gain of 1.05 percent, from -24.3 to +10.8 percent. Two programs cleared the 5
percent the criteria ask of every opportunity program (`lc0074`, +10.8 against a 4.4 percent
tolerance; `lc1584`, +7.5 against 3.2), and the same load produced -24.3, -8.6, -6.9, -5.5 and -5.5
on others, so no per-program gain is distinguishable from it. The callbacks are a small part of these
runs: the drivers parse input and print, over lists of about six elements. A benefit below the bar is a
no-result, and a ceiling exceeded is a failure, so the candidate is a failure with a no-result benefit.

**The compile-work unit cannot be met by any whole-program pass.** Under the unit fixed above, a single
visit of the optimized program is already 1.22 to 1.46 times the lowered instruction count that
`memory::optimize` processes, because the optimized program is larger than its input. Any analysis
that visits the whole of it once exceeds 1.10 by construction. The verdict does not depend on this,
since wall time also exceeds 1.10 on 39 percent of programs, but a candidate that is a whole-program
pass cannot be measured against this unit. A future candidate must restate the unit before it is
measured, for example as instruction visits by every pass, including the liveness rounds of the pass
it joins.

**Closure calls.** A call through a closure hashed its module and closure id into a table and built a
stack-entry name; the change measured separately resolved both at load through dense tables. On a
program of 560,000 calls through a closure, a function value and `List.map`, three runs of five
samples gave medians of 1.891, 1.863 and 1.825 s before and 1.892, 1.743 and 1.879 s after, within
noise; at about 3.3 microseconds a call, a hash of a 12-byte key is tens of nanoseconds. The lookup is
not where the time goes. With it in place, E-6's dispatch would save one table index per call, which
no timing here could see.

**Where the idea stays alive.** Lambda-set specialization needs monomorphized bodies to turn dispatch
into a direct call. That belongs to G-109's ahead-of-time executable
([ADR-0180](0180-two-engines-with-separate-jobs.md)), which is not built; the type-erased VM stays the
default and the fallback.

## Revisit if

The self-hosted compiler of M4 exists and its profile shows duplicates of arguments passed to helper
calls, or callback dispatch, as a measured cost. Reopen then as a new bounded experiment, with the
compile-work unit restated before any candidate is measured, the population classified from that
compiler's programs, and the semantic requirement stated at that time. G-109's monomorphized executable
is the place to look first for lambda-set specialization.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** The classifier census, both experiments' logs and the prototype commits are retained at the M3 evidence tag named in `docs/declarations/m3.md`, which is where this record's numbers are read. The population's backend artifact store and twelve runtime benchmarks are additions to the corpus of the 2026-09-07 criteria, and the 130 LeetCode drivers stand where its reviewed audit programs stood; both are part of the population's dated reading above.
