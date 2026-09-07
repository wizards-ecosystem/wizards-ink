# Frontier review integration, 2026-09-07

A dated evidence record for the reconciliation of the external review "Wizzy at the
research frontier" (research date 2026-09-06, repository snapshot
`4db65eb7578a5625c56ea71c1cb5250173343f6c`, DOCX SHA-256
`dc67f46c2650a8564990d2308b6567fdfbe1e5391c51e3216d8a6e08c4670924`) into the owners that
hold each fact. The review is a fallible static reading: it built nothing, ran nothing,
reproduced no benchmark, and approves nothing. This record maps each of its material
findings to the record, design page, roadmap row, or research home that already owns the
fact, corrects the review where the tree disagrees, verifies the sources it promotes, and
gives its experiments and hypotheses their bounded, nonnormative form. It declares no
milestone, raises no evidence class, adds no roadmap row, writes no decision record, and
changes what no program means. Accepted records and the specification remain law;
[STATUS.md](../../STATUS.md) owns current state; [ROADMAP.md](../../ROADMAP.md) owns the
plan; the [documentation map](../README.md) owns navigation.

## Baseline

| Fact | Value |
| --- | --- |
| Review snapshot | `4db65eb`, authored 2026-09-06 |
| Later check named by the task | `f3f3967`, the change-contract checker's polish |
| This integration | `main` at `0300b36`, the commit after `f3f3967`; the tree was clean apart from the untracked review file |
| Changes since the review | `b67ff71` to `f3f3967`: the read-only change-contract checker, its tests, the duplicate-number law test, the runner's interrupted-read retry, and the contributor text; `0300b36`: the inert `wzi.toml` removed, three locks narrowed, final VM teardown bounded ([ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md)), the editor-retention soak, and the [hardening record](hardening-pass-2026-09-06.md) |
| Consequence for the review | None of its findings is invalidated by those commits; one of its factual claims was stale on the day it was written (C-1 below) |
| Nothing rerun | No benchmark, soak, or gate from a retained record was rerun for this reconciliation; the gates run after the edits are under [Validation](#validation) |

## Corrections to the review

Where the review and the tree disagree, the tree was checked at `0300b36` by reading the
owner and, for implementation claims, the source it names.

| ID | The review says | The tree says | Disposition |
| --- | --- | --- | --- |
| C-1 | A general prefix-typability query "is not built and has no roadmap row" | Row [G-031](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) has carried it since the owner's D-1 decision of 2026-09-06 ([reset record](documentation-reset-2026-09-06.md#resolutions-2026-09-06)), with a dated note on [ADR-0023](../decisions/0023-theory-first.md) decision 5 | The review read a sentence in [design/compiler-architecture.md](../design/compiler-architecture.md) that the resolution had not reached; that sentence is corrected here, and the row keeps its dependencies (G-021, G-028). Deferring decoder-side integration, which [ADR-0029](../decisions/0029-marked-core.md) already does, defers nothing of G-031 |
| C-2 | "Reference Counting with Frame-Limited Reuse" appeared at ICFP, "despite an OOPSLA attribution in Wizzy's memory-design prose" | The publisher's page names ICFP 2022 ([source verification](#source-verification)); [design/memory.md](../design/memory.md), [ADR-0018](../decisions/0018-research-pass-refinements.md), [research/memory.md](memory.md) and the [reset record](documentation-reset-2026-09-06.md) said OOPSLA 2022 | The review is right. The design page is corrected; the three records carry dated correction notes and are not rewritten. The algorithm the repository adopted and the conclusion drawn from it are unchanged |
| C-3 | The priority table names "M1: incremental semantics" and "M1: stored callable precision" as work items | Those are G-028 and G-047, which keep their milestone, dependencies, and thresholds | No new row; the acceptance of the existing rows is sharpened |
| C-4 | The scale record "includes repair overlays on its historical base" and its 32 GiB allowance "is cumulative logical accounting, not measured resident memory" | [benchmarks/scale/RESULTS.md](../../benchmarks/scale/RESULTS.md) says both | Already satisfied; the method page now names the planned measurements that would close the gap, without a threshold |
| C-5 | `Allowance::parse` rejects colon-scoped grants and the root is not attenuated into capability-taking operations | `crates/wizc/src/authority.rs` refuses `path:scope` grants with a message; [design/authority.md](../design/authority.md) and [STATUS.md](../../STATUS.md) state the boundary | Already satisfied; the review's end-to-end program becomes G-070's acceptance |
| C-6 | `Ty::Fn(Vec<Ty>, Box<Ty>)` carries no effect row, "a known precision boundary, not a demonstrated soundness defect" | `crates/wizc/src/check/types.rs` matches; `escaping-effectful-fn` in the effect checker refuses storing or returning an effectful function value, and a facet erased behind a structural annotation becomes unknown ([spec/13](../spec/13-effects.md)) | Confirmed as a precision boundary. The consequence the review does not draw is that today's refusal is what keeps the boundary sound, so G-047 replaces a refusal with a row rather than closing a hole |
| C-7 | `check_memo` "gathers the program's modules and calls `project::check_modules_inner` for the complete program" | `crates/wizc/src/db/queries.rs` matches; the architecture page's per-definition query graph is the destination | Confirmed; the architecture page now says which half is built and what the decomposition is |
| C-8 | WIR-H, WIR-M and WIR-L are "semantic levels, not evidence that three fully separate, mature IR frameworks already exist" | The design names three levels; the tree has the checked arena AST with side tables, the `vm::code` register program after the ownership pass, and the bytecode, image and Cranelift inputs | Confirmed; the architecture page now says so, and points to STATUS for implementation state |
| C-9 | The transfer decision's "next research contribution is making that transition and its cleanup obligations precise and executable" | [ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md) already requires exhaustive state-machine tests under G-092 | The model is named in the G-051 and G-092 rows; no new row |
| C-10 | "Dropping the domain in one step" cannot, without further restrictions, mean constant-time reclamation of arbitrarily many payloads | [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md)'s sentence is about the domain retiring as one owned value; [ADR-0140](../decisions/0140-teardown-retires-through-bounded-synthetic-turns.md) bounds every drain in the runtime | Neither record is rewritten. The M3 design gate must reconcile the two explicitly, and a meaning other than ADR-0131's needs a superseding record ([decision points](../../ROADMAP.md#decision-points)) |
| C-11 | The M4 compiler "cannot depend on an API first implemented at M6" and the text should name the route | ADR-0131 names the compiler as the first consumer and fixes the design at M3 with implementation at M6; [G-112](../../ROADMAP.md#v04-self-hosting-m4) precedes [G-096](../../ROADMAP.md#after-the-preview-m6) | A real sequencing gap. It is now a decision point with three candidate routes and the M3 design document as its deadline; nothing moves and no temporary API is invented |
| C-12 | The Morphic project page is the source for lambda-set specialization | The page names the PLDI 2023 paper and nothing later; the 2026 borrow-inference paper is on the Princeton publication record the review also cites | Both verified below; the review's attributions hold |

## Disposition matrix

Each material recommendation or criticism, its standing in code and law, its
disposition, its owner, the change made, and the evidence class with the uncertainty
that remains. "Refined" means an existing row or page now says what the review asked
for; nothing is scheduled that was not scheduled before.

| ID | Review claim or proposal | Code and law today | Disposition | Owner | Change made | Evidence and uncertainty |
| --- | --- | --- | --- | --- | --- | --- |
| R-01 | Preserve one coherent account across types, effects, captured authority, ownership, suspension, optimization and tooling; never collapse it into one effect set | `FnEffects` keeps ground authority, capture origins with provenance, forwarded and cleanup positions, five behavior facets and an unknown bit apart; `equal_for` compares every component; [ADR-0080](../decisions/0080-uses-projects-nominal-captures.md) makes `uses` one projection | Already implemented; the ownership contract for the facts is refined | [design/effects.md](../design/effects.md) | A "Projections of the summary" section: which consumer reads which projection, and the three rules (one projection's equality proves nothing about the summary, unknown never becomes authority-free or pure, a declared ceiling bounds and never replaces inferred exercise) | `implemented` and `tested` for the summary (`effects.rs`, `authority.rs`); the stored-callable extension is G-047 |
| R-02 | WIR labels are semantic levels, not three mature frameworks | As C-8 | Corrected prose | [design/compiler-architecture.md](../design/compiler-architecture.md) | One paragraph under the pipeline | `implemented` per level as STATUS states |
| R-03 | G-020, G-021, G-022 and G-027 have moved; re-recommending them would be stale | Held on the local gates ([declaration](milestone-declarations-2026-09-06.md)) with the hosted matrix, macOS, and one-machine limitations recorded | Already satisfied; limitations preserved | The declaration and the rows | None | `tested` locally; hosted qualification open |
| R-04 | T1 to T7 are statements, not proofs | [design/formal.md](../design/formal.md): all `specified` | Already satisfied | The formal design and the matrix | None | No class moves |
| R-05 | Morphic-style automatic borrowing is "the strongest optimizer experiment"; start narrow, keep RC as fallback, exclude `inout`, suspension, cleanup and native exits first | The WIR-M pass in `vm/memory.rs` is liveness-based last-use transfer with a conservative local projection-borrow scan; [design/resources.md](../design/resources.md) already forbids the optimization from changing behavior or emitting a diagnostic | Bounded experiment, not a commitment | [design/memory.md](../design/memory.md), the decision point in [ROADMAP.md](../../ROADMAP.md#decision-points), this record's E-5 | The memory page names the current pass and the fallback rule; the decision point names when adoption is decided; E-5 below fixes hypothesis, baseline, programs, subset, measurements and stop criteria | `cited` for the published result; nothing about Wizzy's numbers is established |
| R-06 | Lambda-set specialization as a later, separate experiment with code-size and compile-work budgets | VM generics execute type-erased by design; monomorphization is an AOT concern ([design/compiler-architecture.md](../design/compiler-architecture.md)) | Deferred experiment, separate from E-5 | The same decision point; E-6 below | The VM strategy is not replaced; E-6 states its controls | `cited`; no Wizzy measurement |
| R-07 | Stored functions: keep precision across abstraction; a bounded rank-1 model; paired positive and negative tests through generic storage, an alias, a returned closure and a module boundary | As C-6; [ADR-0037 §4](../decisions/0037-surface-forks.md) fixes inclusion subtyping; G-047 is the row | Refined acceptance | [ROADMAP.md](../../ROADMAP.md) G-047, [design/effects.md](../design/effects.md), [interactions.md](../design/interactions.md) IX-04 | The row lists the obligations the bounded model settles and the paired programs; the design page explains why parameter callbacks and stored bare `fn` types follow different rules and keeps both; IX-04 keeps retained authority and invocation authority distinct | `specified` obligations; effect rows stay outside Core until G-120 extends it |
| R-08 | Capless is relevant for hidden captures at abstraction boundaries; do not adopt Scala's type syntax | Verified in the [reset record](documentation-reset-2026-09-06.md#research-recheck) | Borrowed as obligations only | G-047 row | Named in the row as evidence for obligations, not a system to adopt | `cited` |
| R-09 | A launch allow-list is not scoped least authority; the decisive M2 program is a package with a narrowed capability, a stored callback capturing it, execution in a scope, correct retirement, the grant narrowed through the primitive and any foreign boundary, and no inherited authority | As C-5; [ADR-0123](../decisions/0123-a-root-grant-is-what-was-checked-and-permitted.md), [ADR-0129](../decisions/0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md), [ADR-0039](../decisions/0039-ambient-boundary.md) | Refined acceptance; existing threat-model and package rows own the rest | [ROADMAP.md](../../ROADMAP.md) G-070 and the M2 gate, [design/authority.md](../design/authority.md), [readiness.md](../launch/readiness.md) Gate 1 | G-070's acceptance is the one end-to-end program with its permit, deny, cancellation and cleanup cases in open and restricted mode; the authority page traces the grant from entry to primitive and names which class enforces each stage; the Gate 1 box names the program. (Moved on 2026-09-07 by the [follow-up](#follow-up-corrections-2026-09-07): the program is the M2-S5 integration witness, and G-070 delivers its primitives in stages M2-S2 and M2-S4) | Planned; open mode stays the default and restricted mode is not imposed on it |
| R-10 | Capybara's separation, consumption, freshness and read-only tracking; do not adopt unrestricted reference sharing | Verified in the reset record and routed to G-121 and G-072 | Selective import, recorded incompatibility | The reset record, G-121, G-072 | None beyond this row: Wizzy's ordinary values do not alias by reference, so a user-facing separation annotation has no job; the aliasing obligations that remain, `inout` exclusivity, the engine's internal copy-on-write sharing and the later expert shared-memory module, are already owned elsewhere (corrected 2026-09-07); freshness remains the published analogue of the unique last-use move | `cited` |
| R-11 | Classifying Capabilities' tree-shaped classifiers cannot encode overlapping properties; do not flatten Wizzy's behavioral axes into that tree | `FacetSet` is a set of five independent axes; the nominal effect forest is the only tree | Recorded incompatibility, no design change | The reset record's E-3, G-121 | The effects page states that facets are independent axes and that a classifier tree is a candidate vocabulary for ceilings and grants only | `cited` |
| R-12 | A common summary owner with distinct components and defined projections per client | As R-01 | Refined | [design/effects.md](../design/effects.md) | The projection section | `implemented` |
| R-13 | Incrementality is the highest-priority measured gap; decompose into stable identities, outline queries, immutable body results with dependency summaries, SCC handling; the dependency surface includes capture, cleanup and suspension summaries; gate on query counters and result identity; add irregular, mutually recursive and multi-client workloads | As C-7; Tier A held by measurement, Tier B gates the baseline; `Session::query_counts` exists | Refined acceptance; tiers unchanged | [ROADMAP.md](../../ROADMAP.md) G-028, [design/compiler-architecture.md](../design/compiler-architecture.md), [benchmarks/scale/README.md](../../benchmarks/scale/README.md) | The row's acceptance distinguishes seven edit classes and requires agreement with a fresh batch check; the architecture page states the decomposition; the method page names the planned measurements without thresholds | `tested` for today's routing; the decomposition is planned |
| R-14 | Compiler correctness: strengthen the WIR verifier (initialization, disposition, scope and cleanup balance), widen the independent relation, add bounded native translation checks; negative controls; evidence-carrying passes; Alive2 and VeriISLE as precedents only | The [oracle record](semantic-oracles-2026-09-05.md) holds the validator, the 96-program Core model, the 828-vector scalar model and the 24-input ownership model, with their admitted subsets and two retained sensitivity experiments | Refined acceptance | [ROADMAP.md](../../ROADMAP.md) G-023, [design/compiler-architecture.md](../design/compiler-architecture.md) | The row fixes the three-level ladder, the remaining structural checks, the negative-control rule and the pass-contract table; the architecture page carries the per-pass contract and the observations every runtime transformation must preserve | `tested` in stated scopes; structural checks are not semantic preservation and no class moves |
| R-15 | Runtime transformations must preserve more than values: results and defined failures, effect ordering, cleanup obligations and order, source attribution, logical admission; allocation counts and scheduler traces only where contractual | [ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md), [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md), the [execution contract tests](../../crates/wizc/tests/execution_contract.rs) | Refined | [design/compiler-architecture.md](../design/compiler-architecture.md) pass contracts | The required-observation list; cost and replay measurements are separated from semantic equivalence | `tested` for G-027's transitions; the list governs future passes |
| R-16 | A small model of resource transfer: sender-owned, in flight, receiver-owned, retired; ownership conservation and exactly-once discharge, not eventual delivery | [ADR-0132](../decisions/0132-a-resource-may-move-between-tasks-atomically.md) states the one-owner rule and requires exhaustive state-machine tests | Refined acceptance | [ROADMAP.md](../../ROADMAP.md) G-051 and G-092, [design/concurrency.md](../design/concurrency.md), [interactions.md](../design/interactions.md) IX-02 | The rows name the four states, the transitions and the property; the linear-endpoint surface stays rejected | `specified`; the model is planned M1 work |
| R-17 | Multicore: use DRF-à-la-Mode as a template with explicit proof boundaries; record confinement, promotion, sharing and memory-order obligations; keep scheduling, determinism, deadlock detection and teardown costs distinct | [ADR-0135](../decisions/0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) requires T5 re-argued under migration; [design/memory.md](../design/memory.md) holds the confinement contract | Refined acceptance | [ROADMAP.md](../../ROADMAP.md) G-093, [design/formal.md](../design/formal.md), [design/concurrency.md](../design/concurrency.md) | The row names the four obligations; the formal page states what the template proves and for whom; the concurrency page keeps the four distinct facts distinct | `cited` template; T5 stays `specified` |
| R-18 | Graph domains: settle domain and fork identity, exclusivity during updates, logical teardown versus physical work, generation exhaustion, persistence and cross-domain rejection; name the bootstrap route | As C-10 and C-11 | Design gate sharpened; sequencing made explicit | [ROADMAP.md](../../ROADMAP.md) decision points and G-096, [design/memory.md](../design/memory.md), a dated note on [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) | The decision point lists every law the M3 design must settle with the paired scenarios as its examples; a second decision point names the three bootstrap routes; G-096's acceptance gains the paired scenarios; the memory page's stale regions sentence is corrected to ADR-0131 | Accepted design, unbuilt; concerns about an unimplemented design are not runtime bugs |
| R-19 | Tooling: a revision-bound semantic context packet; prepared edits rechecked against the intended revision and published atomically or refused as stale; evaluate against the compile, diagnose, fix loop | `contextFor` returns the hole, the enclosing signature and related definitions; `HoleAt` carries the expected type, the enclosing allowance, the symbols in scope and ranked fits; sessions carry per-file revision stamps and prepared candidates ([ADR-0102](../decisions/0102-editor-buffers-are-program-inputs.md)); `wzi fix` refuses a stale source | Refined; no field promised that is not built | [design/compiler-architecture.md](../design/compiler-architecture.md), [ROADMAP.md](../../ROADMAP.md) G-031 | The architecture page separates what the context carries today from what G-031 must add (capture, cleanup, ownership and suspension facts with an explicit unknown state, and the revision and scope the answer holds for) and states the stale-refusal rule for machine-prepared edits as planned work | `implemented` and `tested` for today's queries; the extension is planned |
| R-20 | G-031 must not treat a truncated program's rejection as an impossibility proof; keep decoder integration out | [ADR-0029](../decisions/0029-marked-core.md) sets decoder-side queries aside | Refined acceptance | [ROADMAP.md](../../ROADMAP.md) G-031 | Admitted fragment, three-valued answer, budget behavior, independent witnesses, and the revision the answer names | Planned |
| R-21 | Evaluate tooling on semantic task success, incorrect suggestions, repair effort and query cost, not compilation acceptance alone | The [agent rehearsal](../../evals/agents/README.md) grades with format, warning-denied check and tests plus human review; [adoption.md](../launch/adoption.md#agent-facing-adoption) plans the eval set | Recorded as the evaluation shape; no gate added | The rehearsal, the adoption plan, G-030 for humans | This record's [evaluation shape](#evaluation-shape-for-compiler-guided-tooling) | Planned; compiler acceptance is never intent |
| R-22 | Historical timings stay bound to their machines, toolchains, sources and populations | [RESULTS.md](../../benchmarks/memory/RESULTS.md), [scale RESULTS.md](../../benchmarks/scale/RESULTS.md), the claims matrix | Already satisfied | The benchmark owners | None | No result is attributed to `0300b36` |
| R-23 | The seven-workload record is not a general comparison against Go | [claims.md](../launch/claims.md), STATUS, G-098 | Already satisfied | Those owners | None | Unchanged |
| R-24 | MLIR migration, a general e-graph optimizer, arbitrary effect handlers, dependent types, a GPU backend and public lifetimes are not prerequisites | See [Refused, deferred, and already satisfied](#refused-deferred-and-already-satisfied) | Dispositioned individually | The records named there | Two bullets join the roadmap's refused list where the law already refuses them; the rest stay where they are | Law unchanged |
| R-25 | Self-hosting is not a correctness proof; the rehearsal is not a compiler | STATUS and claims say so | Already satisfied | Those owners | None | Unchanged |
| R-26 | Four candidate research questions, not novelty claims | G-123 keeps novelty conservative | Recorded as hypotheses with prior-art checks | This record's [hypotheses](#research-hypotheses) | H-A to H-D | No claim of novelty or publication |

## Source verification

Fetched on 2026-09-07 unless the row says the [reset record](documentation-reset-2026-09-06.md#research-recheck)
verified it on 2026-09-06. A source not fetched in either pass is labeled unverified. The
"Wizzy use" column uses five distinct verbs: *borrow* an idea, *implement* an algorithm,
*satisfy* a paper's assumptions, *reproduce* its evaluation, *establish* its property for
Wizzy. Two of them apply today, and to different rows: the Perceus and frame-limited
reuse families are *implemented* in the engine (`implemented`, `tested`), with faithful
instantiation `assumed` and their published proofs establishing nothing about Wizzy's
implementation; every newly proposed import is *borrowed* as an idea or a precedent only.
(Corrected 2026-09-07; the first wording said only borrowing applied.)

| Source | Inspected | Citation as verified | Result the review relies on | Limitations | Wizzy use |
| --- | --- | --- | --- | --- | --- |
| [Fully-Automatic Type Inference for Borrows with Lifetimes](https://collaborate.princeton.edu/en/publications/fully-automatic-type-inference-for-borrows-with-lifetimes/), Brandon, Driscoll, Dai, Ragan-Kelley, Milano, Aiken | Publication record: metadata and abstract, 2026-09-07 (both passes); paper, artifact and proofs not opened | PACMPL 10, OOPSLA1, 2026-04-10, pp. 597 to 623, [DOI 10.1145/3798221](https://doi.org/10.1145/3798221) as the record states it | 1.48x geomean speedup and 75 to 100 percent fewer reference-count increments on their benchmarks, with no user annotation | A pure functional setting; the numbers belong to their suite and their runtime | Borrow the idea (E-5). Wizzy's `inout`, suspension, linear cleanup and native exits are outside the paper's assumptions, so the algorithm is not implemented as published, its evaluation is not reproduced, and nothing is established for Wizzy |
| [Better Defunctionalization through Lambda Set Specialization](https://www.languagesforsyste.ms/project/morphic/), Brandon, Driscoll, Dai, Berkow, Milano | Project page: metadata, 2026-09-07 (both passes); paper not opened | PACMPL 7, PLDI, 2023; the DOI could not be checked in either pass (ACM and dblp inaccessible, see the follow-up) | Speedups of up to 6.85x under MLton, 3.45x for OCaml and 78.93x for Morphic, theirs | Whole-program specialization; the numbers are theirs | Borrow the idea (E-6) under compile-work and code-size controls; the type-erased VM strategy is not replaced |
| [Reference Counting with Frame-Limited Reuse](https://www.microsoft.com/en-us/research/publication/reference-counting-with-frame-limited-reuse/), Lorenzen, Leijen | Publisher page: metadata, 2026-09-07 (both passes); paper and proofs not opened | ICFP 2022 (ICFP'22, August 2022, ACM); the DOI could not be checked | Drop-guided reuse is frame-limited and finds more reuse than the 2021 analysis | The proof is for Koka's calculus | Implemented as the engine's reuse family (`implemented`, `tested` in `memory.rs`); faithful instantiation stays `assumed` as [design/formal.md](../design/formal.md) says, and the paper's proof establishes nothing about this implementation. Venue corrected from OOPSLA to ICFP in the design page and by dated notes |
| [Perceus: Garbage Free Reference Counting with Reuse](https://www.microsoft.com/en-us/research/publication/perceus-garbage-free-reference-counting-with-reuse-2/), Reinking, Xie, de Moura, Leijen | Publisher page: metadata, 2026-09-07 follow-up; paper not opened | PLDI 2021, June 2021, distinguished paper | The RC insertion and reuse family | As above | Implemented family; the same `assumed` instantiation caveat |
| [What's in the Box: Ergonomic and Expressive Capture Tracking over Generic Data Structures (System Capless), extended version](https://arxiv.org/abs/2509.07609), Xu, Bračevac, Pham, Odersky | arXiv abstract page, 2026-09-07 follow-up; OOPSLA 2025 record 2026-09-06 (reset); paper and Lean proofs not opened | arXiv 2509.07609 v1, 2025-09-09; PACMPL OOPSLA 2025, [DOI 10.1145/3763112](https://doi.org/10.1145/3763112) as the arXiv page lists it | Capture tracking through generic data structures with reach capabilities; soundness mechanized in Lean, theirs | Scala 3's type system and syntax | Borrow the obligations for hidden captures at abstraction boundaries (G-047); adopt neither reach capabilities nor the syntax |
| [System Capybara: Tracking Capabilities for Separation and Freshness, extended version](https://arxiv.org/abs/2607.09383), Xu, Bračevac, Pham, Zhao, Odersky | arXiv abstract page, 2026-09-06 (reset); paper and Lean proofs not opened | arXiv 2607.09383 v1, 2026-07-10 | Separation, consumption, freshness and read-only access over capture checking; Lean metatheory, theirs | Alias control for a language with reference semantics | Borrow as a proof template for T3, T4 and T5 (G-121). Wizzy's ordinary values do not alias by reference, so no user-facing separation annotation is adopted; the aliasing obligations that remain are `inout` exclusivity, the internal copy-on-write sharing the engine already checks, and the later expert shared-memory module of ADR-0135 |
| [Classifying Capabilities, extended version](https://arxiv.org/abs/2607.24504), Pham, Bračevac, Xu, Zhao, Odersky | arXiv abstract page, 2026-09-06 (reset); paper and Lean proofs not opened | arXiv 2607.24504 v1, 2026-07-27 | Tree-structured classifiers with inclusion and exclusion projections; safety mechanized in Lean, theirs | A tree cannot place one capability in two unrelated sibling classes | Borrow as a candidate vocabulary for `pub uses` ceilings and launch grants over the nominal effect forest (E-3 in the reset record); Wizzy's behavior facets stay independent axes and are not flattened into a tree |
| [Data Race Freedom à la Mode](https://plv.mpi-sws.org/drfcaml/), Georges, Peters, Elbeheiry, White, Dolan, Eisenberg, Casinghino, Pottier, Dreyer | Project page: metadata, 2026-09-07 follow-up, with the paper, appendix and [Zenodo artifact 13933463](https://zenodo.org/records/13933463) linked and none opened; POPL 2025 page and ACM record 2026-09-06 (reset) | POPL 2025, PACMPL 9, DOI 10.1145/3704859 per the reset's check; the project page itself names neither venue nor DOI | Race freedom for OCaml's mode-annotated fragment with an Iris model, theirs | Modes, capsules and reader-writer locks are the premises | Borrow as a proof template for T5's re-argument under migration (G-093); Wizzy's premise is scheduler-established confinement without user modes, so the proof is not borrowed |
| [Total Type Error Localization and Recovery with Holes](https://hazel.org/papers/marking-popl24.pdf), Zhao, Maroof, Dukkipati, Blinn, Pan, Omar | hazel.org publication listing, 2026-09-07 follow-up; POPL 2024 record 2026-09-06 (reset); paper and Agda development not opened | POPL 2024, distinguished paper; the DOI could not be checked | Total marking with metatheory in Agda, theirs | Hazel's setting | Implemented for marking (`holes`, `resilience`); totality for effect rows stays open |
| [Statically Contextualizing Large Language Models with Typed Holes](https://arxiv.org/abs/2409.00921), Blinn, Li, Kim, Omar | arXiv abstract page, 2026-09-07 follow-up; paper not opened | arXiv 2409.00921 v1, 2024-09-02; PACMPL 8, OOPSLA2, article 288, pp. 468 to 498, [DOI 10.1145/3689728](https://doi.org/10.1145/3689728) as the arXiv page lists it | Static context measurably improves completions | Hazel's setting | Implemented for context (`contextFor`); the evaluation shape below borrows the measurement idea |
| [Type-Constrained Code Generation with Language Models](https://arxiv.org/abs/2504.09246), Mündler, He, Wang, Sen, Song, Vechev | arXiv abstract page, 2026-09-07; the [PLDI 2025 research-track program](https://pldi25.sigplan.org/track/pldi-2025-papers), 2026-09-07 follow-up; paper not opened | PLDI 2025 research track, confirmed by the program listing; arXiv 2504.09246 v2, 2025-05-08; DOI 10.1145/3729274 as the arXiv page lists it | Prefix automata and inhabitable-type search inside decoding halve compilation errors on their benchmarks | Lives inside an inference server's decoding loop | Not taken, as [ADR-0029](../decisions/0029-marked-core.md) records; G-031 is the language-side oracle such a loop would consume |
| [Alive2 README at commit c5773898](https://github.com/AliveToolkit/alive2/blob/c5773898e4e40097b377fe9200ccb82447f4289d/README.md) | Pinned README, 2026-09-07 follow-up (the unpinned page on the first pass); source not read | AliveToolkit/alive2, master at `c5773898`, 2026-09-04 | Translation validation for LLVM IR transformations | Intra-procedural only; spurious counterexamples for inter-procedural passes | Precedent for the third level of the G-023 ladder; not a WIR or Cranelift validator |
| [VeriISLE README at commit 66801692](https://github.com/bytecodealliance/wasmtime/blob/668016926adfd1b8a79dbce894f1e203d8892599/cranelift/isle/veri/README.md) | Pinned README, 2026-09-07 follow-up (the unpinned page on the first pass); source not read | bytecodealliance/wasmtime, main at `66801692`, 2026-09-05; the README links the OOPSLA 2025 and ASPLOS 2024 papers | SMT verification of ISLE instruction-selection rule chains against ISA semantics | AArch64 primary, x86-64 limited, vector and division operations excluded by default | Precedent only; it proves nothing about Wizzy's frontend, heap, scheduler or foreign boundary |

### Verification follow-up, 2026-09-07

A second pass the same day, under the owner's correction contract, re-inspected the
table's sources and rewrote its rows with clickable primary links and the level at which
each was inspected. Nothing in the first pass's fetches is retracted; the follow-up adds
what it could reach and names what it could not.

- Inspected: publication-record, publisher, project and arXiv metadata and abstract pages,
  the hazel.org listing, the PLDI 2025 research-track program, and the two READMEs at
  pinned revisions. No paper was read in full, and no source, artifact, Agda, Lean, Iris
  or Rocq development was opened; a page saying a proof exists is recorded as that page's
  claim.
- Resolved: the type-constrained generation paper is on the PLDI 2025 research-track
  program, so its venue is no longer taken from the review alone. The Blinn and others
  paper's PACMPL issue, article and DOI come from its arXiv page. Capless's DOI comes from
  its arXiv page. The Alive2 and VeriISLE READMEs are pinned to the commits fetched.
- Inaccessible: the ACM Digital Library returned HTTP 403 for the three DOI pages tried
  (10.1145/3729274, 10.1145/3547634, 10.1145/3591260), and dblp's search API answered
  with its bot-protection page and HTTP 429, so the DOIs of the lambda-set, frame-limited
  reuse and POPL 2024 papers stay unchecked, and the two DOIs named for them in the first
  pass's memory are not written into the table.
- Corrected in the table: the introduction's claim that only borrowing applies today, and
  the Capybara row's "no aliasing to control", which obscured `inout` exclusivity,
  copy-on-write sharing and the expert shared-memory boundary.

## Bounded experiments

The two tables below are the proposals as first written on 2026-09-07 and are kept as
dated evidence. Their Measurements, Success, Failure and Stop fields are superseded by
the [revision of the evaluation criteria](#revision-of-the-evaluation-criteria-2026-09-07)
that follows them, which is the version the roadmap's decision point names; the other
fields stand.

Proposals in the sense of the research index: none is scheduled, and each enters the
plan only through the decision point that names it. Both experiments obey the rule in
[design/resources.md](../design/resources.md): an optimization never changes observable
behavior, never produces a diagnostic, and never asks for a public annotation. Failure to
infer keeps today's explicit duplicate.

### E-5: invisible borrowing across helper calls

| Field | Content |
| --- | --- |
| Hypothesis | On acyclic, read-only list and aggregate computations that call helpers while a shared owner stays live, an internal borrowing analysis that establishes the owner's lifetime across the call removes reference-count operations the current liveness pass leaves in place, with equal observations, equal cleanup traces, no growth in retained memory, and compile work within the declared budgets |
| Baseline | The WIR-M pass in `crates/wizc/src/vm/memory.rs` at the experiment's base commit: explicit duplicates, liveness-solved last-use transfers, the conservative projection-borrow scan, and CFG-edge releases; the retained gate [gate-2026-09-02.json](../../benchmarks/memory/gate-2026-09-02.json) as the reference population, rerun at the experiment's base |
| Programs | The seven memory workloads, in particular `cow_shared.wzi`, `cow_unique.wzi`, `list_map_churn.wzi` and `alloc_churn.wzi`; [examples/v0.1/collections.wzi](../../examples/v0.1/collections.wzi) and [examples/v0.1/word_count.wzi](../../examples/v0.1/word_count.wzi); the checker and evaluator modules of the [self-hosting rehearsal](../../generated/selfhost/); the reviewed audit programs that pass today |
| Admitted subset | Bodies whose candidate borrow is a local or parameter root that is not a closure cell, not unwind-owned, not `inout`, and not redefined between the borrow and its last use; helper calls whose callee summary carries no `state`, `suspend`, `terminate` or unknown facet on the borrowed value's path; acyclic values only |
| Excluded at first | `inout` mutation and exclusivity, owner replacement, captures, suspension, linear cleanup, native and VM transitions, resource limits. Each later extension needs its own independent witness before admission, and the native transition needs the transport or materialization rule of [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md) stated for a borrowed value |
| Independent correctness observations | The ownership-pass relational model of the [oracle record](semantic-oracles-2026-09-05.md) extended to every new rewrite the analysis emits, with expectations fixed before the pass runs; the tree-walker and VM differential over the admitted programs; balanced allocation and free totals; the ordered guest close trace unchanged |
| Measurements | Retain and release counts and reuse events from `wizc::memory::runtime_counters`; allocation totals; retained memory by the counting-allocator method of the [editor-retention benchmark](../../benchmarks/editor-retention/README.md) applied to the runtime; compile work and logical storage from the compiler's declared accounting; native hot-path eligibility refusals and VM fallbacks before and after, by the runner's existing check |
| Success | Fewer retain and release operations on every admitted program, equal observations and traces, retained memory and work budgets not worse, native coverage not narrower, no accepted program rejected |
| Failure | Any observation or trace differs; any admitted program loses native eligibility; retained memory or compile work regresses beyond the noise the retained record already shows |
| Stop | The analysis needs a public annotation, a second ownership model, or a change to accepted semantics; or two of the admitted workloads show no count reduction after the subset is implemented |
| Before adoption | A pass-contract row in [design/compiler-architecture.md](../design/compiler-architecture.md#pass-contracts), the oracle extension retained under G-023, a schema-3 gate record with both passes on one machine, and the decision point in [ROADMAP.md](../../ROADMAP.md#decision-points) resolved by the owner. Morphic's benchmark gains are not transferred to any Wizzy claim |

### E-6: lambda-set specialization

| Field | Content |
| --- | --- |
| Hypothesis | Where the set of closure forms reaching a call is finite and small, specializing the call's dispatch or representation reduces executed work on callback-heavy programs without growing code size or compile work beyond declared budgets |
| Baseline | Type-erased VM execution and the native tier's current closure handling; the same retained gate population |
| Programs | The prelude's `map`, `filter` and `sort_by_key` callers in the accepted corpus, [examples/v0.2/effects.wzi](../../examples/v0.2/effects.wzi), and the audit programs whose hot paths pass callbacks |
| Admitted subset | Calls whose reaching closure set is closed and known after checking; whole-program specialization is not admitted |
| Controls | Compile work and logical storage under the declared budgets; a code-size ceiling relative to the unspecialized program; the VM's generic execution strategy stays the fallback and the default |
| Measurements | Executed instruction counts or timed iterations on the admitted programs; code size; compile work |
| Success, failure, stop | As E-5, with code size added to the failure conditions; stops if specialization requires monomorphizing the VM or changes any accepted program's meaning |
| Sequencing | After E-5 reports; a separate decision, never bundled with borrowing |

### Revision of the evaluation criteria, 2026-09-07

Written the same day under the owner's correction contract, before any candidate for
either experiment exists. This section supersedes the Measurements, Success, Failure and
Stop fields of both tables above; a later change to any number here is itself a dated
revision recorded before a candidate is measured, never after.

**Rules common to both experiments.**

- Immutable requirements, whose failure ends a candidate whatever it gains: equal
  observations on every program (the tree-walker and VM differential, and the Core,
  scalar and ownership expectations of the [oracle record](semantic-oracles-2026-09-05.md)
  extended to every new rewrite before the pass runs); equal ordered guest close traces;
  no accepted program rejected; no public annotation, lifetime or ownership syntax; no
  change to any accepted program's meaning; native hot-path eligibility not narrower on
  any program, with every VM fallback still reported by the runner's existing check; and
  the fallback pass, today's WIR-M pass and the type-erased VM, unchanged and still the
  default for anything the candidate does not admit.
- Engineering tradeoffs, each with a ceiling declared here before any candidate exists:
  compile work per program at most 1.10 times the baseline's declared work units; logical
  storage per program at most 1.10 times the baseline's; runtime live bytes, by the
  counting-allocator method of the [editor-retention benchmark](../../benchmarks/editor-retention/README.md)
  applied to the runtime, at most the baseline's per program; and, for E-6 only, bytecode
  size per program at most 1.20 times the baseline's instruction count and at most 1.10
  times in total over the population. These are design choices, not measurements: no
  noise, variance or existing budget is claimed for them.
- Method. Deterministic quantities (retains, releases, reuses, allocations, live bytes,
  declared work and storage units, instruction counts) are measured once and confirmed by
  a second identical run; a pair that differs discards the run as nondeterministic rather
  than averaging it. Timed quantities use the memory benchmark's existing method only: a
  release build, one machine, at least 250 ms per timed region, five samples, the median
  per program, retained as a schema-3 record bound to the source; nothing is aggregated
  across programs, and a run-to-run tolerance for controls is calibrated from the
  baseline-only samples before the candidate is measured and frozen with the population.
- Population. Before the candidate is implemented, every program in the fixed corpus (the
  seven memory workloads, `examples/v0.1`, `examples/v0.2`, `examples/v0.3`, the
  self-hosting rehearsal and the reviewed audit programs that pass) is classified by the
  experiment's static criterion into the opportunity population or the controls, and the
  list is retained with the base commit. Nothing is added or removed afterwards, and no
  threshold changes after a candidate result is seen.
- Stop, for either experiment: the analysis needs a public annotation, a second ownership
  model or a change to accepted semantics; the opportunity population has fewer than
  three programs after classification, in which case the experiment stops for lack of
  population rather than adding synthetic programs; or an immutable requirement fails and
  the failure is in the approach rather than the implementation.

**E-5.** An opportunity site is recognized statically, before measurement: a call whose
argument register is a stable local or parameter root that stays live after the call,
whose callee summary carries no `state`, `suspend`, `terminate` or unknown facet on that
argument's path, and for which the baseline pass emits a duplicate for the argument; the
count of such sites per program is read from the baseline pass's own instruction stream.
A program with at least one site is an opportunity program; an eligible program with no
site, and every ineligible program (`inout` on the path, suspension, resources), is a
control. Success: on every opportunity program, retains and releases are each fewer than
the baseline's by at least the number of recognized sites executed, and on every control
the instruction stream and every counter are identical; the ceilings above hold, and the
seven-row memory gate, rerun with the candidate by its existing method, still holds every
row within its existing 1.5x bound. Failure: any immutable requirement fails, any
opportunity program shows no reduction, any control changes, or a ceiling is exceeded. A
program with nothing to remove is never asked to remove anything.

**E-6.** An opportunity site is a call in a loop or a recursive hot path whose callee is a
closure-typed parameter or a stored callable and whose reaching closure set, computed
after checking, is closed with at most four forms; a program with at least one site is an
opportunity program, and every other program is a control. The benefit metric is the
median time per iteration of the timed region containing the site, by the method above,
at least 5 percent better than the baseline on every opportunity program; a candidate
below that is a no-result, not a failure of the immutable requirements. Reference-count
counters are not required to fall and must not rise; an executed-dispatch counter, if one
is added under the experiment, is a secondary observation because the VM has none today.
Controls keep identical bytecode and counters and stay within the calibrated timing
tolerance. The type-erased VM stays the default and the fallback, whole-program
specialization is not admitted, and a candidate that needs the VM monomorphized stops
the experiment. Failure: any immutable requirement fails, any control changes, or a
ceiling, code size included, is exceeded. E-6 is decided after E-5 reports and never
bundled with it.

## Evaluation shape for compiler-guided tooling

The measurement a G-031 consumer or any future compiler-guided tool is judged against,
borrowed from the typed-hole research and the [agent rehearsal](../../evals/agents/README.md)
and recorded here so it is not reinvented per tool. It is a shape, not a gate.

- Semantic task success: the finished project passes tests written against the task's
  intent, not only `wzi fmt --check`, `wzi check --deny-warnings` and `wzi test` on
  whatever the tool wrote.
- Incorrect suggestions: the count of accepted completions or fits that compiled and were
  wrong against the task, kept separate from the count that did not compile.
- Repair effort: iterations of the compile, diagnose, fix loop and the number of
  diagnostics read before success.
- Query cost: latency and compiler work of the queries the tool issued, with the scale
  record's caveats.
- Explanation quality for humans: whether the same facts explained why a callback was
  rejected, why a send copied, or which capability escaped.

A tool that raises compiler acceptance while raising incorrect suggestions has not
improved. Compiler acceptance and the programmer's intent stay different questions.

## Research hypotheses

Candidate questions the review raised, kept as hypotheses. A hypothesis is not evidence of
novelty and not a promise of publication; G-123 governs any claim, and each needs the
prior-art check named before it is presented as more than a question.

| ID | Hypothesis | Prior art to check first | What would count as evidence | Home |
| --- | --- | --- | --- | --- |
| H-A | Invisible borrowing stays effective when the borrowed owner's lifetime crosses effects, suspension and resource cleanup, and its obligations can be stated independently of the backend | Morphic's borrow inference and Lean's and Koka's borrow heuristics; Perceus and frame-limited reuse; Swift's ownership conventions | E-5 and its extensions with independent witnesses, compared against the current pass and against the published work | E-5 |
| H-B | Capture and cleanup summaries can be both precise enough for abstraction and cheap enough for incremental invalidation | Capless, Capybara, modal effect types, incremental typing in Hazel, query-based compilers | Summary size, fixed-point work, reuse rate, false restrictions and query latency measured under G-028's decomposition with G-047's rows | G-028, G-047 |
| H-C | A VM-to-native transition can preserve a language-level resource contract compositionally, across several transformations | Alive2, VeriISLE, verified compilation of resource and ownership invariants | A reusable transition model checked independently over G-027's admission, transfer, cleanup and suspension rules, applied to more than one transformation | G-023 |
| H-D | Value-semantic graph domains can have simple handles and predictable costs | Slotmap and generational-arena designs, entity-component systems, Vale's generational references, persistent data structures | The M3 design's laws exercised on real symbol graphs and incremental compiler updates, including retention after snapshots diverge | The design gate, G-096 |

## Refused, deferred, and already satisfied

Each import the review lists as a non-prerequisite, with the record that already
dispositions it. "Not required now" is not turned into "prohibited" where the law does
not say so; every reopen condition is the record's own.

| Import | Disposition | Record and reopen condition |
| --- | --- | --- |
| MLIR migration | Not proposed and not needed; the design applies MLIR's lesson (do not erase semantic facts early) without its framework, and LLVM is not planned | [design/compiler-architecture.md](../design/compiler-architecture.md); enters only through the subtraction gate with a program |
| General equality saturation or superoptimization | Deferred | [ADR-0036](../decisions/0036-verification-dial.md)'s e-graph notch stays deferred in the [roadmap subtraction](../../ROADMAP.md#roadmap-subtraction) |
| Arbitrary user-defined effect handlers | Refused | Multi-shot continuation handlers are permanently out under [ADR-0018](../decisions/0018-research-pass-refinements.md); mocking is capability values ([design/effects.md](../design/effects.md)); now listed in the refused bullets |
| General dependent types | Out | [docs/vision.md](../vision.md) non-goals and [ADR-0036](../decisions/0036-verification-dial.md): a proposal that needs a quantifier needs a superseding record |
| GPU compilation | Not proposed | No record refuses or plans it; it enters only through the subtraction gate with an accepted program |
| Public lifetimes or a second ordinary ownership model | Refused | [ADR-0003](../decisions/0003-value-semantics-inout.md) and [ADR-0010](../decisions/0010-memory-optimized-rc.md): no lifetime, ownership or memory annotation; [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) rejects a second model; now listed in the refused bullets |
| Decoder-side integration or generalized synthesis | Researched and not taken | [ADR-0029](../decisions/0029-marked-core.md); revisit if Wizzy ships or embeds an inference path |
| A new global cycle collector | Refused at identity level | [ADR-0032](../decisions/0032-shared-acyclic.md), [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) |
| Re-doing G-020, G-021, G-022, G-027 | Already satisfied | The [declaration](milestone-declarations-2026-09-06.md); their limitations stand |
| Adding differential testing or independent expectations as if absent | Already satisfied in bounded scope | The [oracle record](semantic-oracles-2026-09-05.md); G-023 widens scope and strength |
| Treating the query architecture as an "AI compiler" | Refused as a parallel system | One engine, thin frontends ([ADR-0110](../decisions/0110-tool-protocol-state-and-query-schemas-are-one-contract.md)); G-031 extends it |

## Contradiction review

Run after the edits, pairwise, with the outcome for each pair.

| Pair | Outcome |
| --- | --- |
| Current law versus design and roadmap | Two stale statements found and corrected: [design/memory.md](../design/memory.md) still named regions as the researched growth path, which [ADR-0131](../decisions/0131-identity-lives-in-an-owned-graph-domain.md) superseded; the stale prefix-typability sentence in the architecture page is corrected to G-031; the site build's own link check then found the foundation matrix's F48 row pointing at a core-index heading the reset had renamed, corrected here |
| Planned versus implemented behavior | The architecture page now separates the built query boundary from the planned decomposition, and the built context fields from G-031's additions; no design page carries a status the tree does not have |
| Existing work versus supposedly new work | No new row; every review item maps to an existing row, record, or this record's experiments |
| Declared versus inferred authority | Kept separate everywhere the review touched (G-053, the projection section) |
| Root permission versus scoped enforcement | STATUS, the authority page and G-070 keep the root grant and the launch allow-list distinct from attenuation and capability-taking primitives |
| Optimization versus accepted-program semantics | E-5 and E-6 keep the fallback and never reject a program; the decision point says so |
| Structural checks versus semantic preservation | The G-023 ladder names structural validation, finite conformance and bounded validation as different claims; no class moves |
| Logical accounting versus actual memory and latency | The scale method page names logical storage as an allowance and lists resident memory and latency distributions as unmeasured |
| Report snapshot versus current implementation | Every implementation claim was rechecked at `0300b36`; the commits since the review are listed in the baseline |
| M1 and M2 hardening versus optional research | The experiments sit behind a decision point and gate nothing; the hardening rows keep their entry conditions from D-8 |
| M3 design versus M4 and M6 availability | Made explicit as a decision point with a deadline; nothing moved |
| Human and compiler query benefits versus unimplemented decoder integration | G-031 serves editors and agents alike; decoder integration stays outside under ADR-0029 |

## Follow-up corrections, 2026-09-07

A second pass the same day, under an owner-fixed contract, closed defects the integration
above left or created. The assessment above is not rewritten; each item names the defect,
where it is corrected, and what the contradiction review above missed.

| ID | Defect | Correction |
| --- | --- | --- |
| F-1 | G-134 depended on the whole of G-070 while G-070 admitted networking only after G-134, a loop through the acceptance column; G-134's acceptance also required the preview service, which needs the network it was a prerequisite for | ROADMAP's M2 section gains the [delivery stages](../../ROADMAP.md#m2-delivery-stages): M2-S1 the threat model (G-072), M2-S2 the capability substrate without networking (G-070), M2-S3 secrets and crypto (G-134), M2-S4 networking (G-070), M2-S5 the joint integration witness. G-134 depends on G-072 and requires stage M2-S2; networking requires M2-S3; the service's session token and the package-level end-to-end program are M2-S5. Secrets still precede networking, no row or stage is declared held, G-090's dependencies stand, and independent M2 rows are not serialized |
| F-2 | G-031's acceptance kept "agrees with the batch check on the same prefix" beside the sentence that the batch checker's rejection is not the oracle | The row is one witness-based contract: immutable prefix, permitted suffix, fixed inputs and revision, admitted fragment, possible with a clean completion witness, impossible with a sound negative argument, unknown otherwise, typed operation failures kept apart from verdicts, and retained cases in all four classes. The row also owns the revision-bound context fields the architecture page had left as a promise |
| F-3 | The pass-contract table promised a tree for "any text" and "a mark, never a stop", listed scheduler turns and exact tracked memory without their governing contracts, and said "exactly one live owner" without separating linear resources from counted references | The source row separates recoverable mistakes from admission and the typed `compiler-*` stops; the native row and the paragraph below it qualify scheduler turns, replay and memory counters by spec/11, ADR-0030 with ADR-0083, and ADR-0086; the ownership row states the linear and the counted obligations separately |
| F-4 | The contradiction review above reported the architecture page consistent while it still said between-token `expectedType` "arrives with typed holes", and the authority page consistent while it said scopes are "recovered today" by constant propagation although no attenuation exists | Both sentences are corrected; the review missed them because it checked the passages the review touched, not every sentence of the pages, and this record does not claim otherwise |
| F-5 | The G-028 decomposition said a recursive component is re-solved "and nothing outside it", which reads as forbidding downstream invalidation | Re-solved together, then propagated to dependents like any changed summary, on the architecture page and in the row |
| F-6 | E-5 required fewer counts on every admitted program, including programs with nothing to remove, and E-6 borrowed E-5's criteria wholesale | The [revision](#revision-of-the-evaluation-criteria-2026-09-07) separates opportunity programs from controls, predeclares the ceilings and the method, and gives E-6 its own benefit metric; the roadmap's decision point names the revision |
| F-7 | The source table said only borrowing applies today, and two rows said Wizzy "has no aliasing to control" | The introduction distinguishes the implemented reuse families from the newly proposed imports; the aliasing sentences name `inout` exclusivity, copy-on-write sharing and the later expert shared-memory boundary; the [verification follow-up](#verification-follow-up-2026-09-07) records what was inspected and what stayed inaccessible |

Regression coverage for F-1 to F-4 lives in `crates/wizc/tests/program.rs`: the stage table
must exist, resolve and stay acyclic with secrets before networking and no service witness
ahead of the primitives; the G-031 row must stay witness-based and must not regain the
same-prefix batch-check phrase; the source pass row must name the typed stops; and the
two stale sentences must not return to their pages. Each check has a negative fixture, so
the tests establish document consistency and nothing about unimplemented features.

## Validation

Run on the same Windows 11 host from the working tree after every edit above; the results
are recorded by the closeout that follows this record, and the section is completed in
the same change. The table between the markers is the first pass's run at `83cc95b` and
`ab59f60`; the follow-up's own run is the table after it.

<!-- validation:start -->
| Gate | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all` | clean; no Rust source changed |
| Lints | `cargo clippy --all-targets --locked -- -D warnings` | clean |
| Lints, feature-enabled | `cargo clippy --all-targets --features stack-profile --locked -- -D warnings` | clean |
| Tests | `cargo test --locked --no-fail-fast` | 1,990 passed, 0 failed, 3 ignored across 76 result groups (Windows 11, x86_64-pc-windows-gnu, rustc 1.97.1 (8bab26f4f 2026-07-14)) |
| Documentation suites, run alone | `cargo test --locked --test law --test thesis --test program --test records --test claims --test links --test core_law --test corpus --test spec_fences --test vocabulary` | all pass: law 11, thesis 8, program 3, records 5, claims 1, links 2, core_law 4, corpus 12, spec_fences 8, vocabulary 3 |
| Site | `pnpm --dir site check` with `SITE_PUBLIC=0`, and CI's `pnpm format:check`, `pnpm build` and `pnpm links:internal` with `BASE_PATH=/` and `SITE_URL=https://wizzylang.org`, on a clean worktree of the candidate | 246 canonical documents staged, 40 node tests passed, Astro check 0 errors and 0 warnings; Prettier clean; 271 pages built and 802 static files checked; internal links clean. Two gaps that predate this task were closed on the owner's instruction: `benchmarks/editor-retention/README.md` and `RESULTS.md`, added in `0300b36`, had no route, and the foundation matrix's F48 row linked to a core-index heading the documentation reset had renamed. In the shared working tree the check still stops before staging on an untracked root file that is not part of this change |
| Agent reference | `node scripts/generate_agent_reference.mjs --check` | no drift |
| Whitespace | `git diff --check` | clean |
| Change contract | `scripts/check_change_contract.py` against the retained contract, run on the committed candidate from a clean worktree by the previously accepted checker copy | run after each commit, because a record cannot name the commit it is part of; the reports are retained in the task record outside the tree and their outcome is stated in the change receipt, never as owner approval |
<!-- validation:end -->

### Validation of the follow-up, 2026-09-07

Run in a clean worktree at the fixed base `ab59f60` on the same host, with the follow-up's
changes applied; hosted CI did not run. The table is filled by the follow-up's closeout.

<!-- followup-validation:start -->
| Gate | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all`, then `cargo fmt --all -- --check` | clean |
| Lints | `cargo clippy --all-targets --locked -- -D warnings` | clean |
| Lints, feature-enabled | `cargo clippy --all-targets --features stack-profile --locked -- -D warnings` | clean |
| Tests | `cargo test --locked --no-fail-fast` | 1,995 passed, 0 failed, 3 ignored across 76 result groups (Windows 11, x86_64-pc-windows-gnu, rustc 1.97.1); the five new tests in `program.rs` are the increase from the first pass's count |
| Documentation suites, run alone | `cargo test --locked --test program --test law --test thesis --test records --test claims --test links --test core_law --test corpus --test spec_fences --test vocabulary` | all pass: program 8, law 11, thesis 8, records 5, claims 1, links 2, core_law 4, corpus 12, spec_fences 8, vocabulary 3 |
| Site | `node scripts/check.mjs` with `SITE_PUBLIC=0`, then `pnpm format:check`, `pnpm build` and `pnpm links:internal` with `BASE_PATH=/` and `SITE_URL=https://wizzylang.org`, from PowerShell | 246 canonical documents staged, 40 node tests passed, Astro check 0 errors and 0 warnings; Prettier clean; 271 pages built and 802 static files checked; internal links clean |
| Agent reference | `node scripts/generate_agent_reference.mjs --check` | no drift |
| Whitespace | `git diff --check` | clean |
| Change contract | the previously accepted checker copy against the owner's contract, run from outside the worktree on the committed candidate | run after this record's commit; the report is retained in the task record outside the tree and its outcome is stated in the closeout, as a path-scope result only |
<!-- followup-validation:end -->

## Limitations

- The review's DOCX metadata names no author; it is treated as an anonymous external
  static review, and nothing in it is owner approval.
- No benchmark, soak or proof artifact was rerun or produced; every number quoted belongs
  to its retained record.
- The web verification fetched publisher, project and repository pages once on
  2026-09-07; it did not read the papers in full, and the type-constrained-generation
  venue label rests on the review and the DOI series rather than a fetched venue page.
- Hosted CI has never run on this repository, and macOS has never been exercised; the
  validation above is local.
- The task contract for this change was written by the agent as an interpretation of the
  explicit request and retained outside the tree; a path-scope pass against it is not
  owner approval, not semantic acceptance, and not a completed milestone. The follow-up
  of 2026-09-07 ran under a contract the owner fixed in the request, which authorizes
  that pass and nothing retroactive about this one.
- The follow-up's source pass could not reach the ACM Digital Library or dblp, so three
  DOIs remain unchecked, and it opened no paper, artifact or proof development.
