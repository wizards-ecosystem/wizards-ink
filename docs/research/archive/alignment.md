# Alignment Audit: Wizzy's Decisions vs. 2026 Practice and 2025-26 Research

> **Archived 2026-09-06.** A closed audit, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

> **Superseded in part by [alignment-2026-09-03.md](../alignment-2026-09-03.md).** Two claims
> about *position* are withdrawn there: the AI-first compiler being "ahead of the field",
> and the bottom line's "no incumbent competition". A catalogue of 41 agent-facing
> languages was public by 2026-09-01, several claiming capability-based security and
> effect systems. The design assessment below stands; the absence claims do not, which is
> what a keyword pass can never establish. Both are marked inline.

> **Citation correction, 2026-09-06.** The Perceus row's "FIP at PLDI'24" conflates two
> papers: FP² Fully in-Place Functional Programming is ICFP 2023, and the PLDI 2024 paper is
> The Functional Essence of Imperative Binary Search Trees. The ICFP 2025 distinguished
> paper is First-Order Laziness, and the TRMC extended version appeared in JFP in October
> 2025. The row's assessment is unchanged; the recheck is recorded in the
> [documentation reset](../documentation-reset-2026-09-06.md#research-recheck).

Date: 2026-08-23 · Sources: two dedicated research passes — practitioner sentiment
(surveys, adoption data, incident response) and the academic PL landscape
(POPL/PLDI/ICFP/OOPSLA 2024-2026). Full citations in the per-section reports; key ones
inline.

## Scorecard

| Decision cluster (ADRs) | Practitioners 2026 | Academia 2025-26 | Net |
| --- | --- | --- | --- |
| Immutable-default `let`/`var` (0002) | Aligned — every top-admired language (Rust 72%, Gleam 70%, Elixir 66%) is immutable-default; AI-review crisis favors it | No contrary signal | ✅ |
| Value semantics + `inout`, no lifetimes (0003, 0018) | **Strongly aligned** — targets the measured gap: Rust admired at 72% while ~45% of Rust-leavers cite compile times/annotation burden; Zig's 64% admiration built on refusing that complexity | Riding the wave — Hylo/MVS line; empirical studies show *lifetimes specifically* are Rust's hardest concept | ✅✅ |
| `Result` + `try`, no exceptions (0004) | **Strongly aligned** — Result anchors 9 straight years of most-admired; Go's community wishes for sum types; Go's 2025 error-syntax surrender warns only against *retrofitting* | Uncontested | ✅✅ |
| Colorless green threads + structured scope (0005, 0018) | **Strongly aligned** — Java's virtual-thread pivot (Spring's recommended default), structured concurrency finalizing across Java/Kotlin/Swift, async-Rust fatigue an official workstream, BEAM languages topping admiration | Handler research makes colorless respectable; **but** fuel preemption has zero academic analysis, and the 2025 bar is *machine-checked* data-race-freedom (DRF à la Mode POPL 2025, Verona PLDI 2025) — our DRF story is plausible but unproven | ✅ with homework |
| Dial-3 machine-maintained effects (0008, 0018) | Contrarian-but-defensible — no survey demand for effect systems; viable **only** if genuinely invisible in the happy path (else it reads as checked-exceptions-plus) | Riding the wave with a live threat — the field agrees full annotation kills adoption (Modal Effect Types, OOPSLA 2025) and full inference hits walls; our third way has no academic competitor, but modal effect types could dissolve the notation we're automating | ⚠️ watch |
| Capabilities + derived manifests (0009, 0018) | **Strongly aligned — 2026's clearest new demand**: three npm worm waves in nine months, cargo-vet audits ×3.4, Socket orgs ×3.6, Deno shipping permission sets; derived manifests answer the observed `--allow-all` failure mode | Near the crest — Scala Capless (OOPSLA 2025), Odersky's 2026 capability-tracked-agents papers; pressure will come to make manifests *soundness-backed* (capture checking) | ✅✅ |
| Perceus RC + reuse + COW (0010, 0018) | Contrarian-but-defensible — no survey measures it; the systems crowd we court will benchmark skeptically; must be defended with numbers (our benchmark gate exists for exactly this) | Riding the wave — the Koka line delivered 3 strong results 2024-25 (FIP at PLDI'24, TRMC JFP'25, ICFP'25 distinguished paper); **but** the momentum alternative is modes/regions (OxCaml, Verona), and RC-under-green-threads is unstudied — we'll be generating the first data | ⚠️ benchmark-gated |
| Small surface: one loop mechanism with intent-specific spellings, UFCS, no operator overloading, no `++` (0117, 0020-0022) | Aligned — Go's frozen surface sustains 91% satisfaction; Zig's appeal is "no hidden control flow"; Swift's creator warns against its own feature creep. Caveats: no-operator-overloading is a persistent complaint from numeric users; **UFCS has no mainstream validation** (Nim/D only) | No signal | ✅ with two caveats |
| Ergonomic sugar: labels, defaults, `??`/`?.`, `{}` interpolation (0021-0022) | **Strongly aligned** — `?.`/`??` are table stakes in TS/C#/Swift/Kotlin; labels+defaults are a known Go gap | No signal | ✅✅ |
| AI-first queryable compiler + typed holes (0018) | **Strongly aligned** — 84% AI adoption vs 3% high trust *is* the market; 94% of LLM compile failures are type errors; 66% cite "almost right, but not quite" | ~~**Ahead of the field**~~ (retracted 2026-09-03: a field formed, see [successor](../alignment-2026-09-03.md)) — Hazel's typed-holes-for-LLMs (OOPSLA 2024) + incremental typing (OOPSLA 2025) and type-constrained decoding (PLDI 2025) prescribe exactly our architecture; add generation-time queries (below) | ✅✅ |

## The three biggest practitioner-rejection risks

1. **The admiration-adoption chasm, amplified by AI's incumbent bias.** Gleam: 70%
   admired, near-zero used; LLMs perform best on high-corpus languages and Octoverse
   shows AI driving developers *toward* TypeScript. Every frontier model has seen zero
   Wizzy code — the queryable compiler and typed holes must compensate for sparse
   training data or agents will simply be worse at Wizzy, inverting the pitch. This is
   the existential risk, and the reason the AI compiler API is not a nice-to-have.
2. **Effect/capability friction becoming the new `--allow-all`.** Practitioners *say*
   they want capability security and *behave* by disabling it under friction. The whole
   cluster hangs on machine-maintenance being invisible in the happy path.
3. **RC performance skepticism from the exact audience we court.** Without published
   benchmarks vs Go and Rust early, the systems community writes the memory story off.
   The ADR-0010 benchmark gate is the answer; it must produce *public* numbers.

## The three research developments most likely to force a revision

1. **Modal/capability unification of effect systems** (Modal Effect Types OOPSLA 2025;
   Rows-and-Capabilities-as-Modal-Effects 2025; ESOP 2026 inference completeness). If
   modal effect types ship ergonomically in OCaml, machine-maintained effect *rows*
   could become automation of an obsolete notation. Mitigation (adopted): the `uses`
   clause surface stays abstract enough to re-target onto a modal or capture-set
   semantics without breaking source.
2. **Type-constrained generation becoming table stakes** (PLDI 2025; SynCode/IterGen/
   CRANE; Hazel incremental typing). Serious AI-era languages will be judged on
   *generation-time* APIs — incremental prefix-typability and type-inhabitation queries
   — not just fix-it diagnostics. Mitigation (adopted): added to the compiler-service
   API plan ([design/compiler-architecture.md](../../design/compiler-architecture.md)).
3. **Modes/regions with mechanized DRF** (OxCaml ICFP 2024; DRF à la Mode POPL 2025;
   Verona Reggio PLDI 2025). If inferred modes deliver in-place update without RC costs
   and regions deliver proven fearless concurrency, pure Perceus+COW faces both a
   performance and a rigor gap. Hedges: Lorenzen's own work bridges Perceus and modes (a
   hybrid is natural); a mechanized DRF theorem for `inout`+COW+green-threads should
   ride along with the v0.2 memory work.

## Owner's stance on the risks (recorded after this audit — ADR-0023)

Risk #1 (the adoption chasm) is **explicitly not the success metric**: Wizzy is
theory-first and adoption-agnostic — built on the research frontier for human engineers
(AI-using or not), with human- and AI-readable code. The audit's "watch items" were
consequently upgraded to commitments: capture-set effect core, a mechanized theory track
([../design/formal.md](../../design/formal.md)), mode-framed memory analysis, and
generation-time compiler queries. Risks #2 (capability friction) and #3 (RC benchmarks)
remain live engineering obligations regardless of stance.

## Bottom line

Of ten decision clusters: **five strongly aligned** with both practice and research
(value semantics, Result/try, colorless+structured concurrency, capabilities/manifests,
ergonomic sugar), **one scored ahead of the field** (the AI-first compiler, our single
strongest bet; that score is retracted above), **two aligned** (immutability, small
surface), and **two
contrarian-but-defensible** (Dial-3 effects, Perceus RC) — both already protected by
explicit evidence gates in their ADRs. Nothing is contradicted by the data. The
differentiators practitioners are measurably asking for in 2026 are supply-chain
capability auditing and a compiler agents can trust.

> **Retracted 2026-09-03.** This paragraph ended by calling those "the two places Wizzy
> has no incumbent competition". Both have incumbents; see
> [alignment-2026-09-03.md](../alignment-2026-09-03.md). The rest of the bottom line stands.
