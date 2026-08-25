# Decided, and Deliberately Not Taken

This file used to hold sixteen open design forks. On 2026-08-24 all sixteen were
decided, each in a decision record ([decisions/](decisions/)). What remains here is the
other half of the work: the ideas that were researched and **not** taken, each with the
reason and the condition that would reopen it.

Five forks opened again on 2026-08-24, in a review of the corpus against the code that
implements it. They are recorded below under **Being decided**, which is what this page
is for between a fork appearing and its ADR landing. Everything after that section is
the set-aside record.

## Being decided

Each fork names the milestone it must be decided before. None is a "we'll see": a fork
sits here only while its ADR is being written.

### A. Signature rendering and disclosure

Four machine-maintained clauses now attach to one signature: `uses`
([ADR-0008](decisions/0008-effects-dial-3.md)), `fip`
([ADR-0032](decisions/0032-shared-acyclic.md)), flow labels
([ADR-0033](decisions/0033-information-flow.md)) and refinements
([ADR-0036](decisions/0036-verification-dial.md)), plus effect rows inside function types
([ADR-0037](decisions/0037-surface-forks.md) §4). ADR-0033 and ADR-0036 each say in as
many words that rendering now needs a deliberate design rather than accretion, and
neither decides it.

The question is **disclosure, not formatting**: which clauses are written into source,
which live only on hover and in `wzi effects`, and what rule decides. The precedent
exists and is one line — [ADR-0018](decisions/0018-research-pass-refinements.md) decided
`suspend` is tracked internally and never displayed. Generalizing that rule is the work.
Four generated clauses on a signature is not the simple source
[ADR-0020](decisions/0020-simplicity-triple.md) promises, however good the generator.

**Decide before** flow-label inference lands in v0.3 — it is the third clause, and the
one that makes the problem concrete.

### B. Whether `ambient` is denied across a package boundary

[design/authority.md](design/authority.md) makes convenience functions sugar over an
implicit capability carried by the `ambient` effect, and cap-strict mode "`ambient` is
denied at this package/program boundary." What is not decided is the *default*.

Every program in `examples/v0.1/` and `examples/v0.2/` is written in the ambient style;
`fn main(caps: Caps)` appears only in `examples/future/`. If the pleasant way to write
Wizzy stays the ambient way, `ambient` appears in most manifests, and a flag that appears
everywhere carries no information — the `--allow-all` failure mode
[research/alignment.md](research/alignment.md) names as rejection risk #2, reached from
inside the language rather than through user impatience.

The candidate answer is an asymmetric default: ambient authority is fine in an
application's own `main` and denied across a package boundary, so a library that wants
the world has to say so in its manifest. That is a rule about defaults, not a new
mechanism.

**Decide before** the capability runtime ships in v0.3, because the default is what the
first packages will be written against.

### C. `fip` compatibility and backend independence

[ADR-0032](decisions/0032-shared-acyclic.md) makes `fip` inferred, rendered and
assertable, by analogy with `uses`. Two differences the analogy hides:

- An effect is a fact about the program; `fip` is a fact about how well the reuse
  analysis did. That analysis is unbuilt — RC insertion, elision, drop-guided reuse and
  deferred frees are all ahead — so improving the compiler silently changes which
  functions are `fip`.
- ADR-0032 enforces it "on the bytecode VM and Cranelift — never on the tree-walker."
  The v0.2 gate is a differential test demanding byte-identical behaviour on both
  backends, so an asserted `fip` that is checked on one and not the other is a program
  that passes under `--tree-walk` and fails without it.

Two things to settle: that `fip` checking is a compile-time property reported identically
whichever backend runs (or that the assertion form goes away and `fip` stays hover-only),
and whether [ADR-0034](decisions/0034-effect-versioning.md)'s compatibility rule covers
the other three machine-maintained clauses or only capture sets — today it says only
capture sets, and does not say that is deliberate.

**Decide before** `fip` ships in v0.3.

### D. What stands in for real programs

[ADR-0016](decisions/0016-corpus-split-and-gates.md) gates every decision on evidence: *a
program that should work and does not*. It is what defers `query fn`, regions,
priority-annotated channels, cycle collection and open flow lattices, and nearly every
"Revisit if" on this page is a variant of it.

There is currently no population of programs that could produce that evidence. The corpus
is seventeen files written by the language's own designers as design tests, and adoption
is deliberately not the success metric ([ADR-0023](decisions/0023-theory-first.md) §1) —
a coherent stance that also removes the only mechanism these conditions could fire from.
As written, "revisit if a real program needs it" means "never."

Candidates, none free: an adversarial corpus written by someone who did not make the
decisions; porting a substantial real program as a v0.3 exercise; or generating programs
at volume, which the AI-first thesis makes uniquely available here. A second, smaller
piece belongs in the same ADR — ADR-0016's rule is stated universally and applied in two
modes, evidence-gated for *additions* and cheap-now-expensive-later for *restrictions*
(ADR-0031's endpoint linearity, ADR-0032's acyclicity, ADR-0033's label model). The
second mode is right and unwritten.

**Decide before** the v0.2 exit gate is interpreted, since the gate is the rule.

### E. Theory-track sequencing

[design/formal.md](design/formal.md) schedules machine-checked data-race freedom
**before structured concurrency ships**. Structured concurrency shipped in v0.2 — green
threads, fuel preemption, `spawn`/`scope`, channels, Trio failure semantics, all under
test. No mechanization exists, and Wizzy Core is referenced in five documents and written
down in none.

[ADR-0023](decisions/0023-theory-first.md)'s own revisit condition anticipated this —
"if mechanization effort measurably starves implementation progress, the theory track's
*sequencing* (not its existence) gets rebalanced" — and the rebalancing happened in fact
without being recorded, which is what [CONTRIBUTING.md](../CONTRIBUTING.md) forbids:
supersede a decision, never contradict it.

Two honest answers. Demote DRF from a gate to a track item, which
[ADR-0029](decisions/0029-marked-core.md) already did for its own two theorems and gave
the reason for. Or hold the gate and start the track, accepting what that costs the
memory engine. What is not available is leaving formal.md asserting a gate a shipped
feature walked through.

**Decide now.** It is the only fork here that is already late.

## The set-aside record

## Where each fork went

| Was | Decided as |
| --- | --- |
| §1 Interop and ecosystem bootstrap | [ADR-0026](decisions/0026-interop-components.md) — the foreign boundary is a capability boundary |
| §2 Serialization and derivation | [ADR-0027](decisions/0027-serialization.md) — `Json` is the fifth derived trait |
| §3 Standard library scope | [ADR-0028](decisions/0028-stdlib-scope.md) — a large library over a small trusted core |
| §4 Total semantics for partial programs | [ADR-0029](decisions/0029-marked-core.md) — Wizzy Core is a marked calculus |
| §5 Deterministic simulation testing | [ADR-0030](decisions/0030-deterministic-simulation.md) — a capability ships with its simulator |
| §6 Deadlock and leak freedom | [ADR-0031](decisions/0031-liveness.md) — channel endpoints are resources |
| §6b Channel effects | [ADR-0037](decisions/0037-surface-forks.md) §1 — `uses` is ambient authority, nothing else |
| §6c First-parameter overloading | [ADR-0037](decisions/0037-surface-forks.md) §2 — the spec was right; implement it |
| §6d Tagged string payloads | [ADR-0037](decisions/0037-surface-forks.md) §3 — an enum, not a variadic |
| §6e Effect rows and subtyping | [ADR-0037](decisions/0037-surface-forks.md) §4 — subeffecting, and nothing else |
| §6f The cursor-as-hole probe | Not a fork — a task, on the [ROADMAP](../ROADMAP.md) |
| §7 Memory theorems and `Shared` cycles | [ADR-0032](decisions/0032-shared-acyclic.md) — acyclic by type; `fip` inferred |
| §8 Information flow | [ADR-0033](decisions/0033-information-flow.md) — capture sets are flow labels |
| §9 Effect-aware versioning | [ADR-0034](decisions/0034-effect-versioning.md) — a widened capture set is a major version |
| §10 Purity-guaranteed incrementality | [ADR-0035](decisions/0035-query-fn.md) — `query fn` |
| §11 The verification dial | [ADR-0036](decisions/0036-verification-dial.md) — solver-free by default |

## Researched and set aside

Each names its kill reason and its revisit condition. Several were rejected *by* the
decisions above rather than before them; those cite the ADR that closed them.

### Rejected by a decision

- **Linked foreign code — C ABI or Rust crates.** A linked call is the hole: foreign code
  enters the address space and is trusted with everything in it, and three separate
  guarantees stop there ([ADR-0026](decisions/0026-interop-components.md)). The cost of
  refusing it is a smaller reachable ecosystem, knowingly accepted. **Revisit if**
  component-model overhead proves fatal for a case that genuinely matters and cannot be
  restructured — with the measurement, not the assumption.
- **Shared channels with runtime leak detection.** Go's answer, because Go has no
  linearity to work with; its GC-based detector found 252 leaks in one production service
  *after the fact*. Under [ADR-0031](decisions/0031-liveness.md) an endpoint is a
  resource, so the leak is a compile error instead. **Revisit if** a real topology needs
  cyclic connectivity — priority-annotated channels (APCP, LMCS 2024; FORTE 2026) are
  the researched route.
- **Two channel kinds** — a linear `Pipe<T>` beside a shared `Channel<T>`. Two constructs
  that are secretly one, which the design's opening rule refuses. Moot after
  [ADR-0031](decisions/0031-liveness.md).
- **`Weak<T>` and a debug-mode cycle detector.** Weak references exist only to break
  cycles, and [ADR-0032](decisions/0032-shared-acyclic.md) makes cycles unrepresentable.
  A debug-only detector also means two behaviours for one program, which makes the
  guarantee untestable. **Never revisited for a runtime cycle collector**, which is
  refused outright; regions are the growth path if shared graphs become necessary.
- **Verona-style regions.** Genuinely the right answer for shared graphs (OOPSLA 2023;
  Pyrona, PLDI 2025), and a second memory model layered on the first. **Revisit if** a
  real program needs a shared graph that cannot be expressed as indices into a
  `Shared<Map>`.
- **Variadic tag calls and variadic generics.** Each is a whole language mechanism for one
  feature ([ADR-0037](decisions/0037-surface-forks.md) §3). The enum is a closed-world
  existential; **revisit if** a tag needs open user types, at which point existential
  packaging is the researched route and the enum is its degenerate case.
- **User-defined information-flow lattices.** An open lattice is a type system users must
  design ([ADR-0033](decisions/0033-information-flow.md)). Out for v0.x; the fixed 2×2 is
  one they only have to read.
- **Decoding-side queries** — `realizable(prefix, property)`, checkpoint/rollback,
  constrained emission ([ADR-0029](decisions/0029-marked-core.md)). The research is real
  (ChopChop POPL 2026; Hydra; CRANE) and the payoff lands inside an inference server's
  decoding loop, which Wizzy does not own. The verified negative result also matters:
  naive constraint masking measurably degrades model reasoning. **Revisit if** Wizzy
  ships or embeds an inference path of its own — the language-side oracle is already
  built, only the loop is missing.
- **Content-addressed code as the identity and storage model.** Unison 1.0 (Nov 2025)
  verified the adoption wall: abandoning git-native tooling is the cost.
  [ADR-0034](decisions/0034-effect-versioning.md) takes the derived `def_hash` *query*
  instead, which is the useful half without the wall.

### Rejected on the research

- **User-facing session types / MPST.** Twenty years of non-adoption with verified causes:
  endpoint linearity plus protocol IDLs are exactly the ceremony
  [ADR-0020](decisions/0020-simplicity-triple.md) refuses, flagship implementations are
  dormant, and the foundational metatheory itself needed mechanized repair in 2025 (flaws
  in the original subject-reduction proof). [ADR-0031](decisions/0031-liveness.md)'s
  acyclicity route delivers the headline guarantee without any of it. The MPST proof
  techniques stay useful inside the Lean track.
- **A typestate feature.** Subsumed: value semantics already solves aliasing — the hard
  part — so state-per-type plus move plus `Result` *is* typestate
  (`open(self: ClosedFile) -> Result<OpenFile>`). A dedicated mechanism would violate
  one-mechanism-per-job. Documented as a design pattern; consider diagnostics for
  used-moved-state.
- **Choreographic programming.** Deadlock-freedom-by-construction is real and now
  mechanized even with dynamic forking, but the guarantee stops at the choreography
  boundary and the in-process payoff is thin. **Revisit** as a generation-time stdlib
  layer if Wizzy grows a distributed story.
- **Tree-native merge as a headline feature.** Structured merge without semantics produces
  *silent* mis-merges — verified at scale (30–40k real merges, OOPSLA 2017). Safe only as
  a compiler query whose output is re-checked by the incremental spine; second wave. The
  theory endpoint to watch is typed collaborative editing where all edits commute (Grove,
  POPL 2025), gated on structure-editing adoption.
- **Runtime IFC hybrids** — faceted values, secure multi-execution. Verified consensus:
  the runtime and memory overhead is why they never mainstreamed. The static-first stance
  ([ADR-0033](decisions/0033-information-flow.md)) fits an RC runtime; at most a
  debug-interpreter mode later.
- **Full polynomial resource analysis (RaML-class AARA).** LP-heavy, subset-restricted,
  amortized rather than worst-case, and effect-compatible AARA only reached research in
  2026. The `fip`/`fip(n)` tiers ([ADR-0032](decisions/0032-shared-acyclic.md)) deliver
  the valuable fragment first; a linear `alloc O(n)` tier is declared future scope.
- **LVars-style deterministic parallelism.** Sound but premature; the near-term
  determinism story is `deterministic` scopes
  ([ADR-0031](decisions/0031-liveness.md) §4). Keep on the shelf for a future
  `Shared`/merge-variant design.
- **SMT as the default verification path.** Verified unstable: ~2.6% of queries flip
  across seeds, and solver upgrades often make it worse (Mariposa, FMCAD 2023). A build
  that fails on Tuesday and passes on Wednesday is not a build, so SMT is an opt-in notch
  with a pinned version and the deterministic e-graph core is the default
  ([ADR-0036](decisions/0036-verification-dial.md)).

## How this file works now

A new fork is recorded here **only** while it is being decided, and it leaves as an ADR.
The steady state of this page is the set-aside list — the record of what was considered
and refused, so that a good idea rejected for a real reason is not rediscovered as a new
one.
