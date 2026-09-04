# Research Archive

The evidence trail. Nothing here is normative — the spec, the ADRs and the design docs
are. These are the passes that produced them, kept so a conclusion can be traced to what
justified it.

`crates/wizc/tests/law.rs` keeps this index complete, so every file below is listed.

Three kinds of report, in the order they were run: the **audit** of the original draft
brief; the **deep-research pass** over every decided pillar (2026-08-23), run *before*
implementation began — six parallel investigations, each mandated to **break** the
corresponding decision against current CS research, production-language experience and
community evidence rather than confirm it; and the **corpus review** (2026-08-24), which
read the decisions against the code that implements them. Every crack the research pass
found was resolved in [ADR-0017](../decisions/0017-call-syntax-constructors.md) and
[ADR-0018](../decisions/0018-research-pass-refinements.md); the review's five forks became
[ADRs 0038–0042](../decisions/README.md).

| Report | Pillar stress-tested | Biggest findings |
| --- | --- | --- |
| [effects.md](effects.md) | Dial-3 effects, implicit polymorphism, `suspend` | Function types need an effect component at data boundaries; `suspend` must be tracked but never displayed; mocking via capability values, not continuation handlers |
| [memory.md](memory.md) | The RC engine's algorithms and failure modes | Confinement is per *green thread*, not OS thread; drop-guided frame-limited reuse supersedes original Perceus; move-on-unique channel sends; iterative drop |
| [value-semantics.md](value-semantics.md) | Value semantics, slices, closures, generics, traits | inout paths + COW slices solve the view problem annotation-free; escaping closures may not mutate captures (compile error); VM should type-erase, not monomorphize |
| [authority.md](authority.md) | The layered capability model | Convenience functions = ambient authority → modeled as a deniable `ambient` effect; manifests: categories sound, scopes best-effort; approval by diff, never by list |
| [syntax-tooling.md](syntax-tooling.md) | Grammar ambiguities, interpolation, holes, compiler architecture | Struct-literal/if ambiguity (→ call-syntax constructors); leading-dot continuation; Salsa query spine from day one; SARIF as emitter |
| [runtime.md](runtime.md) | Green threads, structured concurrency, VM, backends | Fuel-based preemption (BEAM); Trio cancellation semantics; register VM; insertion-ordered maps; its canonical-NaN proposal was later superseded by finite `Float` |
| [alignment.md](alignment.md) | All 22 ADRs vs 2026 practitioner surveys + 2025-26 academic literature | 5 clusters strongly aligned, 1 scored ahead of the field, 2 contrarian-but-gated; 3 named rejection risks and 3 revision-forcing research threads. Superseded in part by the 2026-09-03 pass |
| [alignment-2026-09-03.md](alignment-2026-09-03.md) | The two position claims in the 2026-08-23 audit, rechecked against the field that formed since | Both retracted: 41 agent-facing languages catalogued by 2026-09-01, several claiming capability security and effect systems. The design assessment stands. Two ROADMAP theorem rows re-scoped against prior art now found |
| [review-2026-08-24.md](review-2026-08-24.md) | The decision corpus against the code implementing it | Five forks reopened and decided (ADRs 0038–0042); six novelty claims rest on one search pass; effects shipped with no spec chapter |
| [audit-2026-08-25.md](audit-2026-08-25.md) | Phases 0–3 of the implementation, four auditors, one phase each | 41 defects, all fixed — four of them wrong answers rather than poor ones, including a closure that could read the uninitialised hole; and the list of what was attacked hard and held |
| [audit-2026-08-26.md](audit-2026-08-26.md) | Phases 0–3 again, aimed where the first audit did not go: feature interactions, unreachable diagnostics, `pub` across modules, format specs, comments | 10 defects — a default argument reading a parameter aborted both backends, and a public signature could hand out a private type; three spec sections written to match rules the compiler was enforcing alone |
| [audit-2026-08-26-shortcuts.md](audit-2026-08-26-shortcuts.md) | The implementation read for hacks, shortcuts and workarounds rather than for defects | 15 removed — a diagnostic code smuggled through a NUL-delimited string, `wzi fix` writing unformattable output silently, nine `let _ =` warning-silencers, the last `#[allow]`, and two layout nodes that were secretly one; plus what was checked and found sound |
| [recovery-ledger-2026-08-29.md](recovery-ledger-2026-08-29.md) | The interrupted syntax-freeze session, read back: reproduced defects, normative contradictions, and the design hypotheses it left behind | Kept for the trail after its queue closed; the foundation audit is the corrected evidence for the same checkpoint |
| [phase-3.5-syntax-freeze.md](phase-3.5-syntax-freeze.md) | The thirty-one syntax and style entries decided in one session on 2026-08-25 | Every entry is recorded in an ADR; retained as evidence for the migration, not as an agenda |
| [audit-2026-08-26-foundations.md](audit-2026-08-26-foundations.md) | The six-commit syntax tranche and interrupted resume handoff, separated into reproducible defects, normative contradictions, unfinished accepted work, and evidence-gated hypotheses | Restored the erased ADR index; found callback escape and recursive trait soundness bugs; exposed the Float law contradiction later resolved by ADR-0069; preserved foundation blockers and the recovered syntax/stdlib queue without treating redesign taste as owner approval |
| [syntax-lock-handoff-2026-08-26.md](syntax-lock-handoff-2026-08-26.md) | Historical consolidation checkpoint and dependency order | Records the handoff that led to naming/rename, variants, ordering keys, opaque types, structural unwind, nominal summaries, driver/determinism, inventory, and the Core gate; the foundation matrix is current |
| [memory-engine-handoff-2026-08-27.md](memory-engine-handoff-2026-08-27.md) | Tested pause at the v0.2 memory gate | Records the WIR-M/raw-heap checkpoint, the failing Go comparison, exact verification, and the ordered performance work before packaging |
| [pre-package-handoff-2026-08-29.md](pre-package-handoff-2026-08-29.md) | Historical pre-package checkpoint | Records general native recursion/aggregate lowering, the mechanically enforced hot-path gate, the reported five-sample Go comparison whose raw record was not retained, full debug/release validation, and the exact next boundary |
| [foundation-law-matrix.md](foundation-law-matrix.md) | Not a report: the gated index of every decision's governing edge, spec, backend status, fixtures and evidence class | Required by ADR-0085 and enforced by `crates/wizc/tests/law.rs`; the tiebreak when a date and a document disagree |
| [pre-bootstrap-readiness-2026-08-29.md](pre-bootstrap-readiness-2026-08-29.md) | The syntax-lock exit audit: what stood between the tree and a v0.4 self-hosted compiler, run as three independent passes against the spec and a full compiler written in Wizzy | Closed 2026-08-29/30, every remaining item and every friction finding this project intended to take |
| [pre-bootstrap-handoff-2026-08-29.md](pre-bootstrap-handoff-2026-08-29.md) | Where the tree stood once that audit closed | Records state and sequence at `0cfff66` rather than reopening decisions |
| [audit-2026-08-30-containers-and-catalogue.md](audit-2026-08-30-containers-and-catalogue.md) | Adversarial pass plus continuation resolution after the pre-bootstrap handoff | `Set.remove` and `Map.first_entry` complexity defects closed by ADR-0097; stale catalogue claims closed by ADR-0098; string-length drift, conditional layout asymmetry, and the suspected deep-key drop were respectively fixed or disproved |
| [linear-channel-endpoints.md](linear-channel-endpoints.md) | Deterministic-scope channel ownership | Linear send endpoints (linear π-calculus, session types, Rust `oneshot`, Pony caps) would let structural linearity enforce one-owner by construction and retire the identity dataflow ADR-0088 patches conservatively; open questions listed for the deciding ADR |
| [ai-era-native-plan.md](ai-era-native-plan.md) | Queued cross-project investigation of trustworthy AI-built and AI-operated software across language, compiler, runtime, library, and ecosystem layers | A research plan only: prototypes and threats route through ADR-0041/0068's existing evidence process before any language decision |
| [brief-audit.md](brief-audit.md) | The original ChatGPT-generated draft brief | Contradictions, semantic holes and sequencing errors in the first brief — every defect resolved, each linking the ADR that closed it |
| [pre-release-language-cleanup-handoff-2026-09-01.md](pre-release-language-cleanup-handoff-2026-09-01.md) | Post-ADR-0117 audit of unreleased migration and dual-spelling surface | Separates removable `opaque`, empty-map, and import-binding migration machinery from durable error recovery and external protocol support; records the import-alias, optional-type, and empty-map decisions required before implementation |
| [batch-6-integration-gate-2026-09-01.md](batch-6-integration-gate-2026-09-01.md) | The final adversarial integration pass over language, runtime, queries, catalogue, rehearsal, performance gate and public docs | Identifies retained measurements by their actual source, since the fixes formed a later tree than the audited commit |
| [module-ergonomics-at-scale-2026-09-02.md](module-ergonomics-at-scale-2026-09-02.md) | ADR-0092/0093 measured against the only compiler-shaped Wizzy program there is, `generated/selfhost/` | The evidence those ADRs were accepted expecting: nine modules, lexer through evaluator, 47 tests |
| [capability-runtime-handoff-2026-09-02.md](capability-runtime-handoff-2026-09-02.md) | What the v0.3 capability runtime may assume from the layers below it | Separates what holds and what pins it from what must not be mistaken for already built |
| [audit-handoff-2026-09-03.md](audit-handoff-2026-09-03.md) | Adversarial read of the 2026-09-02 to 2026-09-03 commits, after the repairs landed | ADR-0120's unrecorded change to ADR-0092's tiers; ADR-0119's untested query law; seven new records without one-paragraph Decisions; the benchmark record restated in seven places with no drift test |
| [self-hosting-readiness-2026-09-01.md](self-hosting-readiness-2026-09-01.md) | Bootstrap primitives, rehearsal modernization, hostile input, and the v0.4 entry judgment | Finds the implementation ready but the one-version stability gate unheld after four post-freeze surface changes; recommends using v0.3 as the proving version and gives the exact proposed ROADMAP status line |

Method note: reports were produced by independent web-research agents with full context
of Wizzy's decisions and an adversarial brief. Citations link to primary sources (papers,
language docs, RFCs, postmortems). Where a report's recommendation was adopted, the spec
or design doc is the normative text; these files are the evidence trail.
