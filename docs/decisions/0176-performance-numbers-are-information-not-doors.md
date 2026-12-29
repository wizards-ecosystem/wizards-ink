# ADR-0176: Performance numbers are information, not doors

- Status: accepted
- Date: 2026-11-02
- Supersedes: [ADR-0086](0086-native-execution-holds-the-performance-gate.md) in its 1.5x Go
  threshold and the sentence naming the churn harness the performance gate
- Amends: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) in calling
  the benchmark gate a measure of the leverage claim,
  [ADR-0010](0010-memory-optimized-rc.md) and [ADR-0163](0163-a-scope-owns-its-childrens-leftover-results.md)
  in the revisit clauses that read a gate's bound,
  [ADR-0155](0155-milestone-evidence-follows-delivery-stages.md) in the sentence that keeps Tier A's
  thresholds and Tier B's Foundation requirement binding,
  [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) and
  [ADR-0172](0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md) in their
  bounds and ratio rule, [docs/design/memory.md](../design/memory.md) in its gate language, and
  [benchmarks/scale/README.md](../../benchmarks/scale/README.md#thresholds) in Tier A and Tier B

## Problem

The project wants speed, memory safety and efficiency, and it had written numbers that decided
things for it. ADR-0086 said packaging does not begin until every workload runs within 1.5 times a
paired Go program. Tier A opened the M1 surface batch, Tier B gated the Foundation Baseline, and the
identity register named "the retained performance gate" as what would falsify value semantics.

The numbers did not behave like doors. At `80cf76c` on the laptop, `cow_unique` measured 2.389 and
2.493 times Go and `green_fanout` 1.515 and 1.509. On the owner's desktop, in the same harness at
the same revision, `cow_unique` measured about 1.62 and `green_fanout` 1.12 to 1.15. At an earlier
revision a CPU pin alone had moved `green_fanout` from 1.023 to 0.757
([results](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
One row sat on the line, one missed on both machines by different amounts, and the language had not
changed. Keeping the door would mean choosing a host, re-basing a bound, or stopping packaging over
an effect of one core's costs. The owner decided on 2026-11-02: "speed, memory safety, efficiency
are wanted but we shouldn't include strict metrics, that makes no sense in terms of language
design." ADR-0086's own revisit trigger, a miss after profiles show dispatch and representation are
no longer dominant, did not fire. This record cites the owner's decision instead.

## Program

The seven workloads in [benchmarks/memory/](../../benchmarks/memory/README.md), with
[their current record](../../benchmarks/memory/RESULTS.md), and the regular 100K workload of
`benchmarks/scale/run.ps1`, which met Tier A on the laptop only
after ADR-0172 scaled one bound for the machine.

## Decision

**A performance number in this repository is information. It opens no door, closes no door, and
promises nothing beyond the run that produced it. Performance is measured and reported, as
comparisons on a named machine.**

1. **Reporting.** A record names its host, revision, toolchain and sample count, keeps its raw
   results, and gives every row, the slower ones included. [docs/launch/claims.md](../launch/claims.md)
   keeps binding what may be said from it.
2. **What retires as a door.** ADR-0086's 1.5x threshold and the sentence that the churn harness is
   the performance gate. The bounds of ADR-0171 and ADR-0172 and ADR-0171's ratio rule, since no bound
   remains to scale. Tier A and Tier B, whose numbers stay published as reference values a reader
   compares a record with. The within-twice pairing bound of the G-031 measurement. The clause of the E-5
   and E-6 criteria at the evidence tag that requires the seven rows to stay within 1.5x: a
   candidate's record is reported beside its baseline on one machine, and the owner reads it at
   the decision point.
3. **What stays a door.** The rest of ADR-0086 stands. Packaging and the outer library ring still
   wait on the ordinary corpus differential and on the committed benchmark corpus running through
   general native lowering with matching checksums. Those are statements about meaning and
   coverage, and they involve no timing. ADR-0171's laptop stays the named machine for quiet-host
   records under its procedure.
4. **What this record does not touch.** A test of what happens, rather than how fast: exact counter
   agreement, the G-024 retained-state plateau, the source-bound compiler memory ceiling, and
   declared compiler limits.
5. **What a declared row keeps.** G-028 was declared held at `80cf76c` under Tier A as it stood that
   day, 7.41 s cold open included, and G-031 under its pairing. Both declarations stand as history:
   those rows stay held, a later measurement neither reopens them nor has to re-earn them, and they
   were never a claim about any other revision or machine. M1 did not rest on the memory bound: no
   M1 row or stage took it as acceptance. Dated records and their `gate-*` file names keep their
   words.
6. **What a claim may rest on.** No page may state a performance promise, or a status or plan that
   depends on a retired bound. A past result is stated as what was measured, on which machine, at
   which revision.
7. **Revisiting the memory model.** A reproducible comparison on a named machine, with profiles
   attributing the cost to value semantics, can still open the question, and the record that reopens
   it judges whether the cost is too much. That record carries what ADR-0086 required: per-row profiles and counters,
   an explanation of the allocation-free unique-COW result, and allocation or reclamation measured as
   the dominant cost. ADR-0010's "wide margin" and ADR-0163's "past its bound" read the same way: a
   measurement to repeat and to read, with no fixed ratio behind it.

## Rejected

- **Keep one bound on the reference machine and move the code.** The fixes the diagnosis ranks are
  still wanted, and they stay ordinary work. Holding them to a ratio against a peer language on one
  laptop makes that core's layout and spill costs a condition of a language milestone. Mytkowicz et
  al. show for one benchmark that "measurement bias on one machine does not predict measurement bias
  on another machine", so a pass there would establish little elsewhere (`cited`).
- **Re-base each missed row by a measured host ratio, as ADR-0172 did.** A ratio of Wizzy to Go on
  one host has already cancelled host speed. Dividing it by another host's ratio gives a number
  about neither machine and neither language, and it moves with the revision it is taken at.
- **Replace the bound with a regression series that blocks.** It is the same door with a moving
  threshold, and it would stop work over noise until a noise rule exists. A series on one machine
  remains a good report, and G-098 may keep one. Go's rule fits a report: "We never report
  performance numbers in isolation, and only relative to some baseline" (`cited`).

## Interactions

- **Memory:** the model and every counter law are unchanged. Costs stay as
  [docs/design/memory.md](../design/memory.md#cost-model) states them, with retained runs as
  evidence and never as guarantees.
- **Effects, authority, concurrency:** none.
- **Tooling:** `benchmarks/memory/run.ps1` loses `-RequireGate` and the record's `gate_1_5x` and
  `gate_held` fields, which bumps its schema to 4. It also loses its refusal of a dirty tree, so a record
  from a dirty tree is now flagged only by `repository.clean`. It still refuses a checksum
  disagreement, and the Wizzy runner still refuses a workload whose hot path is not natively lowered.
  `release.yml`'s `memory-gate` job becomes `memory-record`: a release still produces and retains
  the record, and no ratio can stop one. `benchmarks/scale/run.ps1` compares with no value: its
  schema 3 drops `strict_bounds_ns`, `met`, every timing comparison and the example's within-twice
  field. A regular record at 100K or 1M lines carries `evidence_gaps`, which names what the
  measurement failed to establish and says nothing about how fast it ran.
- **Native and component boundaries:** ADR-0086's agreement between native and VM execution, and
  its exits through the generic VM boundary, stand.
- **Self-hosting:** none.
- **Claims:** [docs/vision.md](../vision.md#identity-register)'s value-semantics falsifier now names
  a reproducible comparison with profiles attributing the cost to value semantics, judged in the
  record that reopens the choice. "Faster than Go" stays forbidden.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning changes.
A schema-3 memory record keeps its gate fields, and a schema-4 record has none. A schema-2 scale
record keeps its bounds and verdict, and a schema-3 record has neither.

## Acceptance

[`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs), `thesis.rs` and `records.rs` pass with G-028 and G-031 still held on
their declaration. No test runs `benchmarks/memory/run.ps1`. Reading it shows that it compares no
ratio with any limit and that a checksum disagreement reaches a `throw`, and the release's
`memory-record` job runs the comparison and retains the record. The next quiet-host memory record is
the first at schema 4.

## Rationale

A language's design is what its programs mean and what its compiler proves. A ratio against one
peer, on one core, on one day, is evidence about an engine at a revision, and the project's own
claims matrix already refused to generalize from it. Are We Fast Yet publishes its cross-language
comparison as results from one stated machine (`cited`). Removing the door keeps every number and
every slower row in view, and it removes the pressure to re-base, pin or re-declare a machine to
keep a sentence true.

Sources read for this record: the [Go performance monitoring page](https://go.dev/wiki/PerformanceMonitoring),
[Marr, Daloze and Mössenböck, Cross-Language Compiler Benchmarking: Are We Fast Yet?](https://stefan-marr.de/papers/dls-marr-et-al-cross-language-compiler-benchmarking-are-we-fast-yet/)
for its benchmark setup only, and
[Mytkowicz et al., Producing Wrong Data Without Doing Anything Obviously Wrong!](https://huang.isis.vanderbilt.edu/cs8395/readings/producing-wrong-data.pdf)
for the quoted sentence. That is not a survey, and this record does not claim that no other project
holds a cross-language bound.

## Revisit if

A user-visible promise needs a number, as a real-time or embedded target might. That promise would
be a contract with its own evidence, and a superseding record would have to say on what machine it
holds and what breaks when it does not.
