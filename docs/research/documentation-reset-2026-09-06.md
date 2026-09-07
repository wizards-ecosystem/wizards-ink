# Documentation reset, 2026-09-06

A dated evidence record for the documentation-and-research reset run against `main` at
`b7dc9aac3211b50c8c95e1585f6e6ce25f2f20e3` on 2026-09-06, from a clean worktree. It is
evidence, not law: accepted records and the specification govern, [STATUS.md](../../STATUS.md)
owns current state, [ROADMAP.md](../../ROADMAP.md#program-map) owns the plan, and the
[documentation map](../README.md) owns navigation. Nothing here declares a milestone,
raises an evidence class, schedules work, or changes what a program means. Where this
record found a contradiction it corrected the page that was wrong to match its owner,
and where the owner is a compiler diagnostic or a decision the owner must make, it says so
below instead of changing it.

## Baseline

| Fact | Value |
| --- | --- |
| Branch and commit | `main` at `b7dc9aa`, worktree clean, no untracked files |
| Latest owner-approved direction | The [2026-09-06 declaration](milestone-declarations-2026-09-06.md): M0 held; G-020, G-021, G-022, G-027, G-080, G-091 and G-122 held on the local Windows GNU and Linux gates; hosted CI never run; later handoffs are historical |
| Rust gate before any edit | `cargo fmt --all -- --check` clean; `cargo test --locked --no-fail-fast`: 1,960 passed, 0 failed, 3 ignored across 75 result groups (Windows 11, x86_64-pc-windows-gnu, rustc 1.97.1) |
| Site gate before any edit | `pnpm --dir site check` with `SITE_PUBLIC=0`: 236 canonical documents staged, 40 node tests passed, Astro check 0 errors, 0 warnings |
| Environment limitation | Node v22.13.1 is below the site's declared engine floor of 22.20.0 and below the release workflow's 24.20.0; the checks still ran and passed. pnpm 11.25.0 matches |
| Pre-existing failures | None |

## Coverage inventory

906 Markdown and MDX files sit outside `node_modules` and `target`. Coverage is stated per
area with one of four levels: *inventoried* (listed, not opened), *skimmed* (headers or a
representative slice read), *reviewed* (read in full), *verified* (a claim checked against
code, tests, or a primary source). Partial coverage is stated as partial.

| Area | Files | Coverage | Disposition |
| --- | --- | --- | --- |
| Root pages: README, STATUS, ROADMAP, CONTRIBUTING, GOVERNANCE, SECURITY, SUPPORT, AGENTS, CLAUDE | 9 | reviewed; STATUS facts verified against tests and records | keep; README documentation table and CONTRIBUTING gain the map and the change routine; ROADMAP loses three stale or duplicated sentences; AGENTS.md untouched by owner instruction |
| `docs/vision.md`, `docs/os-userland.md` | 2 | reviewed | keep |
| `docs/decisions/` | 137 records and the index | index, ADR-0125 to ADR-0137, ADR-0023, ADR-0029, ADR-0092, ADR-0119 to ADR-0121 reviewed; ADR-0001 to ADR-0124 verified through the matrix, the index, and reference resolution rather than re-read individually | keep; the index row for ADR-0137 loses its stale status clause |
| `docs/spec/` | 15 | chapters 03, 04, 05, 07, 09, 10, 11, 12, 13 reviewed at the passages that carry status or superseded shape; the rest skimmed and verified by `spec_fences.rs` and `vocabulary.rs` | keep; seven chapters revised (status removed or a forward pointer added) |
| `docs/design/` | 10 | reviewed | keep; eight revised |
| `docs/formal/` | 2 | reviewed; the index verified against `core_law.rs` | keep; both revised |
| `docs/launch/` | 11 | README, readiness, claims, positioning reviewed; the seven operations documents skimmed | keep; claims, earned-media, press-kit revised |
| `docs/research/` top level | 52 records and the index | 24 reviewed (the six pillar studies, both alignment audits, brief audit, review of 2026-08-24, audit handoff, godfile structure and header, reconciliation, declaration, foundation matrix, uses-boundary study, self-hosting readiness, capability-runtime handoff, linear channel endpoints, consumer handoff structure, foundation preparation, audit-suite integration, guest-depth runtime tail, semantic oracles and compiler-budget open items); 28 header-scanned | keep every record unchanged except one dated correction note on `alignment.md`; three index rows gain a disposition; this record added |
| `docs/research/artifacts/` and `security-hardening-2026-09-04/` | 3,506 | inventoried by listing; the artifact READMEs were not opened | keep; raw evidence, deliberately not staged |
| `examples/` | 30 programs and 2 READMEs | future sketches reviewed; the gated corpora verified by `corpus.rs` and the site verifier, not re-read | keep; the seven future sketches' provenance lines and two README rows revised |
| `benchmarks/` | 2 READMEs, 2 RESULTS, runners, records | reviewed | keep |
| `evals/` | leetcode README, FINDINGS, REPORT head, agents README reviewed; the rest inventoried | keep; excluded from the site by design |
| `generated/` | README, tasks head, one run, rehearsal listing | skimmed | keep |
| `skills/wizzy-language/` | 7 | reviewed; the generated reference verified by `agent-skill.test.mjs` | keep |
| `site/` | 24 authored pages, 21 scripts, config | authored pages reviewed; staging, routing, link checking, machine docs and tests reviewed | keep; eight files revised, one route added |
| `crates/*/tests` documentation gates | law, thesis, program, records, claims, links, core_law, corpus (future rules), spec_fences (head), vocabulary (head) | reviewed | keep; `law.rs` gains three structural checks and a sensitivity test |
| `.github/workflows/` | 3 | ci reviewed; release and site heads skimmed | keep |

## Contradictions and stale facts

Each row names the exact locations, the governing decision, the observed evidence, and
what was done. "Corrected" means the page was changed to match its owner; nothing in a
dated research record was rewritten.

| ID | Where | Governing decision or owner | Observed | Resolution |
| --- | --- | --- | --- | --- |
| C-01 | `design/concurrency.md`, `design/formal.md` (twice), `design/portable-bytecode.md`, `design/resources.md`, `design/tooling.md`, `design/compiler-architecture.md`, `design/interactions.md`, `formal/core.md`, `formal/core-index.md`, `spec/07`, `spec/11`, `spec/12` | STATUS.md and the declaration own current state | Eleven current pages restated "platform qualification and final integration remain open" for G-027 after the runtime was integrated on 2026-09-06 and held on the local gates | Corrected: each page keeps its normative or design content and points to STATUS.md and the runtime record; the status sentence appears once, in STATUS |
| C-02 | `decisions/README.md` row 0137 | The index describes decisions; status lives elsewhere | "accepted and specified, implementation pending" | Corrected: the status clause is removed |
| C-03 | `research/foundation-law-matrix.md` header and F27 | ADR-0085; the matrix is hand-maintained | Header said "Generated checkpoint: 2026-09-04" though no generator exists and the file was edited on 2026-09-06; F27 called the ADR-0137 conformance pending while F48 called it held | Corrected: header names hand maintenance and the reconciliation date; F27 points at the declaration and the index |
| C-04 | `formal/core-index.md` guest-depth section; `formal/core.md` lines 20 to 27 and 836 to 838 | ADR-0085 (rule-to-fixture traceability); G-120 | The section said final reconciliation "must attach" fixtures to fourteen families and none were attached, while G-027 was already held | Corrected: the five `call_depth_*.rs` fixtures and the reference model are attached to fourteen rule rows; two boundaries with no dedicated fixture are named as a G-023 gap below |
| C-05 | `design/concurrency.md` "Shared state, when you really mean it" | ADR-0135 | "Two explicit constructs, v0.3" with `Shared<T>` beside actors as prelude peers; ADR-0135 moves both to M6 and `Shared<T>` to an expert module | Corrected to the accepted model; the sketch fence is marked `no-parse` like ADR-0135's own |
| C-06 | `design/compiler-architecture.md` "Stage 0 and self-hosting" | ADR-0126, ADR-0127 | "gated on the memory model surviving one full stable version"; ADR-0127 said another edit in its slice brought this page into line, and it had not | Corrected to the declared-baseline gate, the fixed point, and the substrate rule |
| C-07 | `design/compiler-architecture.md` "Generation-time API" | ADR-0023 decision 5, ADR-0029 | "they land with the v0.2 query API" for prefix-typability and inhabitation search; `fits`, `holes`, `contextFor` and between-token `expectedType` exist and are tested; no prefix-typability query exists and no roadmap row carries it | Corrected to what ships; the undelivered half is owner decision D-1 |
| C-08 | `design/authority.md` closing paragraph | ADR-0026 (removed `caps.unsafe`), ADR-0128, ADR-0129 | "`unsafe` blocks require the `caps.unsafe` value"; ADR-0128 said it amends this page's escape-hatch text | Corrected: two boundaries, four evidence classes, `unsafe` and `extern` shut, the three host modes, all M2 |
| C-09 | `spec/10-traits.md` "User-defined traits" | ADR-0133 | The chapter still specified structural in-scope conformance, which ADR-0133 supersedes and said "another record in this slice edits" | Corrected: explicit `interface` and `conform`, coherence per package graph, reserved landing sites, G-046 at M1 |
| C-10 | `spec/03`, `spec/04`, `spec/05`, `spec/09` | ADR-0136 (accepted, unbuilt) | Current rules stated with no pointer to the accepted M1 change | One forward sentence each; the rules are unchanged and still describe what compiles |
| C-11 | `design/effects.md`, `spec/13-effects.md` | ADR-0133 | "Trait method declarations may carry `uses` bounds" | Reworded to interface requirement ceilings, accepted for M1 |
| C-12 | `design/tooling.md` "Testing beyond v0.1" | `design/effects.md` (capability values, not handlers) | "effect-handler mocking" | Reworded |
| C-13 | `ROADMAP.md` v0.1 Step 1 | The foundation matrix is the current index | "current status is tracked in the syntax-lock handoff", a historical checkpoint | Corrected: matrix is current, handoff is historical |
| C-14 | `ROADMAP.md` v0.2 churn paragraph, `site/src/pages/index.astro` proof card, `launch/earned-media.md` benchmark answer | `benchmarks/memory/RESULTS.md`; STATUS keeps one summary; CONTRIBUTING's one-source rule | Ratio range, commit hash and CPU restated in three more places | Corrected: those surfaces link; STATUS and the claims row keep the quoted range with its caveat |
| C-15 | `ROADMAP.md` theorem table, nursery and simulation rows | The table's own provenance paragraph | "has *never* been formalized by anyone" and "no `mechanized` link exists" are stronger than "no treatment was found" | Corrected to the provenance wording; the recheck below found nothing either |
| C-16 | `launch/claims.md` native-compilation row | Foundation matrix | Cited F20 and F34 (derived serialization; bootstrap subset) | Corrected to F01 and F02 |
| C-17 | `design/formal.md` reference bar | Primary sources | "Verona's Reggio (PLDI 2025)"; Reggio is OOPSLA 2023 and the PLDI 2025 Verona-line paper is dynamic region ownership for Python | Corrected; the comparison claim is marked `cited` |
| C-18 | `research/alignment.md` Perceus row | Primary sources | "FIP at PLDI'24": FP² is ICFP 2023; the PLDI 2024 paper is the binary-search-tree one | A dated correction note; the observation is not rewritten |
| C-19 | `site/src/pages/index.astro` checked-corpus card | STATUS.md (hosted CI never ran; macOS never exercised) | "run in the compiler suite across Linux, macOS, and Windows" | Corrected: CI defines the checks; the status page records which platforms ran them |
| C-20 | `site/src/pages/index.astro` self-hosting card | ADR-0126 | "waits on syntax holding still through one full version" | Corrected to the declared baseline and M4 |
| C-21 | `site/README.md` | `route-manifest.mjs` stages STATUS.md | "no canonical STATUS.md ... site-owned snapshot" | Corrected |
| C-22 | `site/src/content/docs/learn/installation.md` | STATUS.md release readiness | "the intended crates.io names remain unreserved" while all four are reserved at `0.0.0` | Corrected with a link to the owner |
| C-23 | `site/scripts/site-metadata.mjs`, `launch/earned-media.md` Show HN title, `launch/press-kit.md` | ADR-0125 and G-001 (readability is a constraint, not the pitch); positioning.md owns vocabulary | "Readable systems programming", "a readable systems language" | Reworded to the positioning vocabulary |
| C-24 | `site/src/content/docs/guides/agents.mdx` | STATUS.md (no release) | "Every release also carries a checksummed skill ZIP" in the present tense | Future tense with the fact |
| C-25 | `examples/future/*.wzi` provenance lines and README rows | ADR-0122 (sketches name what delivers them); ADR-0133, ADR-0135, the program map | Lines named superseded records (ADR-0032 for actors, ADR-0024 for tagged strings) and "ROADMAP v0.3" for M6 items | Corrected to the current records and milestones; the sketches themselves are unchanged |
| C-26 | `research/README.md` rows for the stack repair, the inference transactions, and the guest-depth runtime | The index summarizes; the declaration disposes | Findings columns read as still open | A disposition clause on each row pointing at the declaration |

### Implementation discrepancies routed to their owners

These are compiler outputs. Changing them to make prose consistent is outside this reset,
so the audit changed none of them. The owner's same-day decisions D-2 and D-4 then repaired
I-1 to I-3 and I-5 under the records that govern them; I-4 needs no change.

| ID | Where | Governing decision | Observed | Owner |
| --- | --- | --- | --- | --- |
| I-1 | `crates/wizc/src/syntax/parser.rs` reserved-word text for `actor` | ADR-0135 | The diagnostic says actors arrive with `Shared<T>` in v0.3; ADR-0135 moves both to M6 and says the diagnostics name the record and milestone, pinned by `overloads.rs`; no such pin exists | ADR-0135's tooling interaction; owner decision D-2 |
| I-2 | `parser.rs` `no-unsafe` text and `explain.rs` `no-unsafe` entry | ADR-0128 (its migration status says this slice updates both to name it) | Both name only ADR-0026 and "a component boundary" | ADR-0128 migration status; owner decision D-2 |
| I-3 | `parser.rs` reserved-word text for `extern` and `component` | ADR-0128 | "foreign code is a `component`, not a linked symbol (ADR-0026)" omits the generated native binding | Same |
| I-4 | Hover and queries carry no suspension facet | G-054 | Already recorded by the declaration; no change | G-054 |
| I-5 | `authority::unsoundness` in `crates/wizc/src/authority.rs` | ADR-0119 | The capability manifest of a program with a rejected import carried a "does not check, a call the compiler could not resolve may reach an unlisted effect" caveat, although the import is resolved under its fix-it and the inferred effects are identical to the written program's; found by the new query test `a_rejected_import_answers_every_query_like_the_fixed_one`, which also shows hover, definition, allowed effects and the effect tree agreeing | Repaired the same day under the owner's D-4 decision: the rejected-import mark joins the clause codes that leave the inference complete |

## Fact ownership and migration map

Ownership is written once, in the [documentation map](../README.md). No file moved and no
URL changed; one site route was added (`/project/documentation/`). The facts consolidated:

| Fact | Was restated in | Now owned by | Consumers updated |
| --- | --- | --- | --- |
| G-027 implementation status | eleven design, spec and formal pages | STATUS.md, the declaration, the runtime record | the eleven pages link |
| Benchmark ratio range, commit, machine | ROADMAP, homepage card, earned-media, STATUS, claims | RESULTS.md; STATUS keeps one summary; claims keeps the quoted caveat | ROADMAP, homepage, earned-media link |
| Self-hosting gate | compiler-architecture, homepage card | ADR-0126, ADR-0127, the program map | both pages |
| Shared-state model | design/concurrency.md | ADR-0135 | the design page |
| Foreign-code escape hatch | design/authority.md | ADR-0128, ADR-0129 | the design page |
| User-defined abstraction shape | spec/10, design/effects, spec/13 | ADR-0133 | the three pages |
| Which file owns which fact | nowhere | docs/README.md | README table, CONTRIBUTING, site sidebar, site design index |

Rollback: every change is uncommitted at the time of writing and reverts with
`git checkout -- .` plus removal of the two new files; after commit, one revert.

## Research recheck

Primary sources were fetched on 2026-09-06. Publication and version dates are the pages'
own, not a search engine's. A source not fetched in this pass is marked unverified.
Each record states the claim as the repository uses it, what the source establishes, the
Wizzy decision it bears on, the current evidence class, and what would change the
conclusion. Novelty is classified as *established mechanism*, *distinctive synthesis*,
*Wizzy-specific extension*, or *unresolved hypothesis*.

### Ownership and reuse

> **Correction, 2026-09-07:** the frame-limited reuse paper below is ICFP 2022, not
> OOPSLA 2022, per the publisher's page
> ([frontier integration](frontier-review-integration-2026-09-07.md#source-verification)).

- **Claim (research/memory.md, design/memory.md, ADR-0010, ADR-0018).** Drop-guided
  frame-limited reuse supersedes the 2021 Perceus reuse; the Koka line's later results
  extend it. **Sources.** Perceus (PLDI 2021, distinguished paper); Reference Counting
  with Frame-Limited Reuse (Lorenzen and Leijen, OOPSLA 2022); FP² Fully in-Place
  Functional Programming (ICFP 2023); The Functional Essence of Imperative Binary Search
  Trees (PLDI 2024); First-Order Laziness (ICFP 2025, distinguished paper); Tail Recursion
  Modulo Context extended version (JFP, online 2025-10-24). **Established.** Algorithms and
  proofs for Koka's calculus, `cited`. **Wizzy.** WIR-M duplicate, borrow, transfer and
  release insertion with reuse is `implemented` and `tested` (`memory.rs`, the nightly
  Miri jobs); the seven-workload gate is `tested` at one machine. That Wizzy's engine
  faithfully instantiates the published algorithms is `assumed`, as design/formal.md says.
  **Not established anywhere.** Non-atomic reference counting under green-thread migration;
  the repository will produce the first data at G-093. **Classification.** Established
  mechanism, with a distinctive synthesis in the ownership-threading `inout`, the
  uniquify-chain answer to nested COW updates, and the confinement contract. **Would
  change.** A representative workload where shared substructure defeats reuse without the
  observability tooling catching it, or modes and regions matching the ergonomics at lower
  cost (alignment.md thread 3).

### Effect and capture inference

- **Claim (research/effects.md, design/effects.md, ADR-0008, ADR-0080).** Rank-1 set-based
  effect inference is sound and decidable; the honest annotation boundary is functions
  stored in data. **Sources.** Deciding not to Decide: Sound and Complete Effect Inference
  in the Presence of Higher-Rank Polymorphism (arXiv 2510.20532, submitted 2025-10-23):
  sound and complete inference with set-like effects, all results verified in Rocq and
  implemented in a realistic language, `cited`. Modal Effect Types (OOPSLA 2025) and Rows
  and Capabilities as Modal Effects (PACMPL 2026) confirm the modal thread alignment.md
  names as revision-forcing. **Wizzy.** Rank-1 fixpoint inference is `implemented` and
  `tested` (`effects.rs`); the boundary-explicit alternative was tried and rejected on
  measurement in the [uses-boundary study](uses-boundary-study-2026-09-04.md), a retained
  negative result. The mitigation against the modal thread (a surface abstract enough to
  retarget) is `argued` in design/effects.md and untested. **Classification.** Established
  mechanism; the Dial-3 machine-maintained private clause is a distinctive synthesis
  whose churn cost was measured and found small. **Would change.** A G-046 crucible (HTTP
  middleware, logger sink) that rank-1 plus stored effect rows cannot express, or a modal
  system shipping with lower annotation cost on the same programs.

### Authority and capabilities

- **The three 2026 papers named as leads.** All exist and were read at their arXiv pages.
  - *Tracking Capabilities for Safer Agents* (arXiv 2603.00991; Odersky, Zhao, Xu,
    Bračevac, Pham; v1 2026-03-01, v2 2026-05-07). Scala 3 capture checking as a safety
    harness for agent-generated code; experiments report capability-safe generation with no
    significant task-performance loss and the type system preventing leakage and
    unintended side effects. **Bearing.** Supports the direction of ADR-0125 (AI benefits
    from compiler-visible authority) as `cited` evidence about Scala, not about Wizzy. It
    does not license the forbidden "agents write Wizzy well" claim in
    [claims.md](../launch/claims.md), which still needs the eval set.
  - *System Capybara: Tracking Capabilities for Separation and Freshness* (arXiv
    2607.09383; v1 2026-07-10). A selective alias-control layer (separation, consumption,
    freshness, read-only) over capture checking; a surface and a core calculus extending
    System Capless; semantic soundness in Lean 4 yielding memory safety, immutability and
    data-race freedom; implemented in Scala 3's separation checker. **Bearing.** A
    `mechanized` (`cited`) route to properties Wizzy obtains from value semantics,
    structural linearity (ADR-0082) and `Transfer` (ADR-0132), where T3, T4 and T5 are only
    `specified`. Its "freshness" is the closest published analogue of Wizzy's unique
    last-use move at a send. Not adoptable wholesale: Wizzy has no aliasing to control.
    A candidate proof template for G-121's T3/T4 argument and for the G-051 corpus.
  - *Classifying Capabilities* (arXiv 2607.24504; v1 2026-07-27). A tree-structured,
    user-extensible hierarchy of capability classifiers filtering capture sets by
    inclusion and exclusion, with a kind algebra of intersection, union and subtraction;
    type, effect and handler-coverage safety mechanized in Lean 4; implemented in Scala 3.
    **Bearing.** Wizzy's nominal effect hierarchy (`fs.read` rolls up to `fs`,
    module-owned trees, ADR-0080) and its `--allow` namespaces are classifier-shaped over
    nominal effects rather than over capture variables. The classifier algebra is a
    candidate formal vocabulary for `pub uses` ceilings and launch grants when T2 is
    argued (G-121).
  - **Prior repository coverage.** alignment.md named "Odersky's 2026 capability-tracked-
    agents papers" without citation; none of the three was cited anywhere. **Disposition.**
    Cited leads; no design change; routed to G-121 (argument templates) and G-072 (threat
    model inputs). **Would change.** A Wizzy crucible whose authority argument cannot be
    stated without capture variables, which would reopen the nominal-projection choice of
    ADR-0080 on evidence.
- **System Capless.** The paper alignment.md and design/effects.md call "Scala Capless
  (OOPSLA 2025)" is *What's in the Box: Ergonomic and Expressive Capture Tracking over
  Generic Data Structures* (Xu, Bračevac, Pham, Odersky; OOPSLA 2025), which introduces
  System Capless and reach capabilities, with type soundness and scope safety mechanized
  in Lean. The informal name is acceptable; the title is recorded here for the trail.
- **Deployed-system evidence** (Deno NDSS 2025 study, capslock, Android grant rates) was
  not re-fetched: unverified in this pass, unchanged in the record.

### Structured, colorless concurrency

- **Claim (ROADMAP theorem table, ADR-0031).** Nursery semantics (quiescence, error
  groups, shielded cleanup) has no formalization. **Recheck.** Two web searches on
  2026-09-06 found no calculus with an operational semantics and soundness proof for
  nursery-style structured concurrency; *Structured Concurrency: A Review* (ICPP workshops
  2022) notes the absence of literature on the model. The row now reads "no formalization
  was found", which is what a search can establish. **Classification.** Unresolved
  hypothesis; the T7 statement is `specified`.
- **Reference bar.** Data Race Freedom à la Mode (Georges et al., POPL 2025) is confirmed:
  OCaml modes for contention and portability, capsules and reader-writer locks, in
  production use at Jane Street through OxCaml. The Verona line's region work is Reference
  Capabilities for Flexible Memory Management (OOPSLA 2023, Reggio) and Dynamic Region
  Ownership for Concurrency Safety (PLDI 2025, Python). design/formal.md's venue label was
  corrected. Whether either result is `mechanized` was not verified in this pass, so the
  page now says "proved" and marks the import `cited`.
- **WebAssembly stack switching** remains a proposal with a Wasmtime implementation and no
  general browser availability as of 2026 sources; Iris-WasmFX (PACMPL) reasons about it
  formally. research/memory.md's 2026-08-23 assessment stands.

### Partial programs and compiler queries

- **Claim (ADR-0029, ROADMAP totality row).** The marking recipe is `mechanized` for
  types elsewhere. **Source.** Total Type Error Localization and Recovery with Holes (Zhao,
  Maroof, Dukkipati, Blinn, Pan, Omar; POPL 2024, distinguished paper): the marked lambda
  calculus, total marking, metatheory in Agda, Hazel built on it. Confirmed, `cited`.
  Statically Contextualizing Large Language Models with Typed Holes (Blinn, Li, Kim, Omar;
  OOPSLA 2024) confirms the Hazel-assistant result the design cites: type definitions and
  relevant headers have a multiplicative effect on completion correctness. **Wizzy.** Typed
  holes, non-cascading recovery, `fits`, `holes`, `contextFor` and between-token
  `expectedType` are `implemented` and `tested` (`holes.rs`, `resilience.rs`). Total
  marking of effect rows is open, correctly. **Undelivered.** ADR-0023 decision 5 committed
  prefix-typability; it does not exist and has no roadmap row (owner decision D-1).
  Gradual effects (ICFP 2014, JFP 2016) and Nominal Adapton (OOPSLA 2015) were not
  re-fetched: unverified in this pass.

### Verification

- **Claim (ADR-0036, decisions index).** SMT instability of about 2.6 percent across
  seeds (Mariposa, FMCAD 2023). **Confirmed.** Mariposa measured 17,043 queries from six
  verification projects: the most recent solver version was unstable on 2.6 percent, up
  to 5.0 percent for individual projects, and upgrades often reduced stability. `cited`.
  ADR-0036's solver-free default rests on it unchanged.

### Positioning and absence claims

- **agentlanguages.dev** was fetched on 2026-09-06 and still tracks 41 languages as of
  2026-09-01, with Mog, AILANG, Hale, Thermite and Vow among those claiming capabilities,
  effects or checked contracts. The [2026-09-03 alignment audit](alignment-2026-09-03.md)
  is unchanged; this recheck satisfies its 30-day rule for the absence claim it withdrew.
  The next recheck is due by 2026-10-06 or when a public claim is drafted, whichever is
  first.

### Sources fetched

arXiv 2603.00991, 2607.09383, 2607.24504, 2510.20532 (abstract pages); SPLASH 2025
OOPSLA and ACM DL pages for What's in the Box and Modal Effect Types; POPL 2024 and
hazel.org for the marked lambda calculus; the OOPSLA 2024 Hazel assistant paper page;
POPL 2025 page and ACM DL for Data Race Freedom à la Mode; Project Verona publications and
the PLDI 2025 paper for region ownership; Microsoft Research and IEEE pages for Mariposa;
Cambridge Core for the TRMC extended version and the ICFP 2025 First-Order Laziness paper
page; webassembly.org and wasmfx.dev for stack switching; agentlanguages.dev.

## Frontier-alignment audit

The question was whether the design has drifted toward familiar incumbents. The test
applied to each cluster: what problem it solves, which research mechanism supplies
leverage, what Wizzy does differently, what the compiler carries, which alternatives were
evaluated, what evidence supports it, and whether the implementation preserves the
rationale rather than its spelling. Familiarity appears in the records as prior art, never
as the sole justification: ADR-0136 cites Swift's `inout` rule and Python's chains but
lands on catalogue programs with executable claim checks that turn red at delivery;
ADR-0133 cites Haskell, Rust and Go but decides on coherence; ADR-0128 sorts Rust, Zig and
Go against Java and Swift by where the trust class lives; ADR-0129 rejects prompts on
measured grant rates. No record was found whose stated reason is "X does this", "this is
standard", or "the current compiler makes the alternative difficult" alone.

| Cluster | Problem and mechanism | What the compiler carries | Evidence today | Disposition |
| --- | --- | --- | --- | --- |
| Value semantics with optimized RC (ADR-0003, 0010, 0086, 0107) | Ownership without lifetime syntax; Perceus-line RC and reuse under an MVS surface (Hylo, Swift) | Ownership threading, borrow and last-use inference, reuse, COW uniqueness, iterative drop | `implemented`, `tested`, the seven-row gate at one machine; T3/T4 `specified` | Retain; the rationale is preserved in code (WIR-M) and the observability requirement is met by `explain-memory`. Obtain: RC under migration (G-093) |
| Dial-3 effects and nominal captures (ADR-0008, 0080) | Authority visible in signatures without human bookkeeping; set-based rank-1 inference | Fixpoint inference, both-direction checking, canonical rendering, merge driver | `implemented`, `tested`; boundary-explicit alternative measured and rejected | Retain with the measured rationale; watch the modal thread |
| Layered authority and the root `Caps` (ADR-0009, 0039, 0123, 0129) | Ambient authority made reportable and narrowable; object capabilities, derived manifests (WASI worlds, capslock) | Capture summaries, launch preflight, unforgeable root | Root `implemented`; attenuation, modes, packages M2 | Retain; the distinctive part (manifest as a consequence of the program) is unbuilt above the root, so the claim stays future in claims.md. Obtain: G-072 threat model before attenuation |
| Colorless structured concurrency; tasks, values, moves, actors (ADR-0005, 0083, 0132, 0135) | No coloring; fuel preemption; Trio semantics; one owner per handoff | Suspension inference, level-triggered cancellation, shielded unwind, deterministic scopes | VM `implemented`, `tested`; T5, T6, T7 `specified`; nursery formalization absent everywhere | Retain; propose no redesign. The M6 placement of actors is evidence-gated, not deferral by comfort |
| Partial programs and the queryable compiler (ADR-0029, 0035, 0110) | Every text has a meaning; one engine for CLI, IDE, CI, agents | Marked recovery, typed holes, ranked fits filtered by authority, one dispatch catalogue | `implemented`, `tested`; totality for effects open | Retain. Repair the gap between ADR-0023 decision 5 and delivery (D-1) |
| Systems numerics and `Bytes` (ADR-0134) | Boundary code needs widths, bits, raw floats, contiguous bytes | Checked conversions, explicit overflow families | Accepted, unbuilt; corpus pressure recorded | Retain; nothing to redesign before the M1 grammar validation |
| Two foreign boundaries (ADR-0128) | Reach native libraries without an island; keep the proof boundary honest | Four evidence classes on every authority surface | Accepted, unbuilt | Retain; this is the record where a refused choice was reopened on an owner decision after its own trigger did not fire, and it says so |
| Supervised fault domains (ADR-0130) | A bug kills a domain, not the process; Erlang's discipline in a scope shape | Structured outcome, four policies | Accepted; table `tested` by `program.rs` | Retain |
| Owned graph domains (ADR-0131) | Cyclic identity without a collector; slotmap and generational references | Typed handles, stale-access checks | Accepted, M6 | Retain; the third route beside regions and collectors is a distinctive synthesis and the compiler is its first crucible |
| Explicit interfaces (ADR-0133) | Coherent abstraction without `impl` blocks | Conformance as a nominal fact under UFCS | Accepted, M1 | Retain; the rehearsal showed no pressure and the record says so |
| The six ergonomic changes and the faucet (ADR-0136) | Remove rules readers had to learn; close syntax before the baseline | Two-phase exclusivity, one layout each | Accepted, M1; claim checks pinned | Retain |
| Evidence discipline and governance (ADR-0042, 0125, 0126) | Claims never outrun evidence; staged stability | Per-sentence class check, staged blocks, program tests | `tested` by the documentation gates | Retain; this reset is the discipline applied to the documentation itself |

### Constraints as substitutes for thinking

- "One mechanism per job" removed `Shared<T>` from the prelude beside actors, collapsed
  two channel kinds, rejected typestate and `Weak<T>`; in each case a researched
  alternative and a re-entry condition are retained in the decisions index. No crucible
  demanded the removed expressiveness. Not a substitute.
- The syntax freeze is not a ban on experiments: ADR-0122 separates frozen, reserved and
  unreserved forms, and `examples/future/` is the sketch lane that only has to lex. The
  sketches now name the records that deliver them.
- The accepted corpus is partly shaped around current limitations, and the repository
  says so mechanically: the catalogue records name the workaround (an expression lifted
  because of exclusivity; a middle operand repeated because chains do not exist) and
  ADR-0098's claim checks fail when the feature lands. That is the honest form.
- Deferred frontier items with no remaining experiment or delivery path: partial execution
  around holes (ADR-0029), `query fn` (ADR-0035), the e-graph notch (ADR-0036), the full
  information-flow language (ADR-0084), automatic parallelism (ADR-0031). Each re-enters
  only through a record and a program, and none has a bounded experiment on file. Two are
  proposed below; the rest stay deferred without an experiment, which is a legitimate
  answer for items no program is asking for.

### Novelty and complexity, the opposite challenge

- Positioning wording that reads as novelty theater: ROADMAP's "the cheapest first-mover
  claim in the design" for effect-aware semver was reworded to a candidate contribution,
  which is G-123's rule. The mechanism (declared beside inferred in manifests) stands on
  ADR-0034 and ADR-0080.
- `fip` display (ADR-0032, 0040), `query fn` (ADR-0035) and the verification dial
  (ADR-0036) are accepted and deferred with no crucible pressing on them. They add
  reserved words and a future surface but no machinery today; the cost is the reservation.
  No change proposed; the subtraction gate already holds them out of active milestones.
- The generation-time commitment in ADR-0023 decision 5 promised more than shipped (D-1).

### Workloads and their limits

The evidence corpus is eighteen accepted programs, a 2,298-line compiler-shaped rehearsal,
82 passing audit problems out of a 150-task catalogue, a synthetic scale project, and seven
memory workloads on one machine. It contains no long-running service, no network path, no
package graph and no multi-module application beyond the rehearsal, and the VM-only
concurrency programs are not evidence of a multicore capability. G-110's four crucibles
already name the missing programs; no new crucible is proposed. The bounded step is to
build the backend artifact-store crucible VM-only, as a failure-injection target, before
attenuation lands, so that G-090 and G-072 have a program to attack.

### Bounded experiments proposed

Proposals only; none is scheduled until the owner adds or amends a row.

| ID | Hypothesis | Baseline | Strongest alternative | Program | Measurement or obligation | Interaction risks | Keep, delete, revisit |
| --- | --- | --- | --- | --- | --- | --- | --- |
| E-1 | A prefix-typability query on the Salsa spine answers whether a truncated buffer can still extend to a well-typed program, within twice the latency of between-token `expectedType` at 10K and 100K lines | Today's `expectedType`, `fits`, `holes`, `contextFor` | No such query: agents use the diagnostics loop the syntax-tooling research ranked first | `examples/site/diagnostics/typed_hole.wzi` and the rehearsal with truncated bodies | Latency on the scale runner; agreement with the batch check on the same prefix | Marked recovery and inference transactions (G-021) | Keep if an editor client or the future agent eval uses it; delete if no consumer exists by Gate 2. Requires D-1 first |
| E-2 | A resource-limit refusal inside a `for inout` body performs no writeback and cleans in Core's order on both backends | No fixture | None; this is a missing conformance case | A mutating-loop program under a small `--max-call-depth` | Agreement with the reference model; core-index rows for `R-FOR-INOUT` gain the fixture | Two-phase evaluation at M1 | Keep once written; owner G-023 |
| E-3 | The capability-classifier algebra of Classifying Capabilities can state `pub uses` ceilings and `--allow` namespaces as filters over Wizzy's nominal trees, giving T2 an `argued` template | T2 `specified` | Argue T2 directly on ADR-0080's projection | The authority fixtures and `capabilities.rs` | A retained argument mapping nominal trees to classifier trees | None at the language surface | Keep if G-121 adopts it; revisit otherwise. Owner G-121 |
| E-4 | Non-atomic counts stay sound under forced green-thread migration | One host thread | Atomic promotion or biased RC, both rejected by research/memory.md | `green_fanout` plus a migration-forcing harness | TSan under forced migration; the G-093 acceptance | T5's premise | Already the G-093 gate; listed so its experiment shape is on file |

## Commitments traced to owners

Every major commitment traces goal to research, record, specification or design,
implementation or explicit gap, acceptance and owning row through the
[foundation matrix](foundation-law-matrix.md) and the program map. The findings that the
trace surfaced:

- **Accepted without a delivery path.** ADR-0023 decision 5 (prefix-typability); ADR-0121's
  "better end state" (type interning), which names no phase and has no roadmap row, as the
  [audit handoff](archive/audit-handoff-2026-09-03.md) already recorded; ADR-0119's query law,
  wider than its one test.
- **Roadmap items without a current rationale.** None: every row carries a decision and a
  record or `none yet` with its acceptance.
- **Evidence gaps hidden by completion wording.** The homepage's cross-platform claim and
  the Core index's pending section (both corrected); the local-only nature of the held
  M1 rows is stated in STATUS and the declaration.
- **Dependency errors.** None; `records.rs` proves the ledger acyclic.
- **Research threads never adjudicated.** Linear channel endpoints were adjudicated
  (rejected in the decisions index); the AI-era plan was archived with a re-entry rule;
  the 2026-09-03 audit handoff's template and ADR-0119/ADR-0121 items remain open (D-3,
  D-4).
- **Near-term sequence.** M1's open rows (G-023 to G-026, G-028) are hardening, and the
  distinctive rows (G-046 to G-052) wait behind them by ADR-0133's migration sequence. The
  order is evidence-gated: the checker-ownership repair is what makes the surface batch
  safe to land. The risk is an indefinite hardening stream; D-8 asks the owner to define
  what "hold" means for G-024 to G-026 and G-028 so the surface batch has a dated entry
  condition.

### Owner decisions required

| ID | Decision | Evidence | Options |
| --- | --- | --- | --- |
| D-1 | ADR-0023 decision 5's prefix-typability | Undelivered, no row, decoding-side consumers refused by ADR-0029 | Add a roadmap row (E-1), move it to the subtraction's deferred list by record, or refuse it |
| D-2 | Diagnostic texts for `actor`, `shared`, `extern`, `unsafe` that name superseded records (I-1 to I-3) | ADR-0128 and ADR-0135 said their slices update these texts; they did not | Approve a text-only compiler change with pinning tests now, or route to the M2 and M6 implementing records |
| D-3 | Template conformance of ADR-0118 to ADR-0124 and ADR-0137 (no Program, Rejected, Interactions, Migration or Acceptance sections; 0137 has no Decision heading) | GOVERNANCE forbids editing meaning; restructuring is still an edit to an accepted record | Restructure without changing meaning, or record a dated exemption for pre-template records |
| D-4 | ADR-0119 law wider than its tests; ADR-0121 interning phase | Only `a_rejected_import_answers_and_binds_nothing` pins ADR-0119; no roadmap line for interning | Add query and manifest tests or narrow ADR-0119 by record; add a roadmap line or record deferral for interning |
| D-5 | Whether the retired godfile and the older handoffs stay staged on the site under `design/research` | They are labeled retired or historical and are non-searchable | Keep (recommended) or exclude by manifest with a reason |
| D-6 | The site's Node engine floor versus the machines that run the gates | `engines` says 22.20.0, release CI pins 24.20.0, the local gate ran on 22.13.1 | Align the pin, or record the floor as CI-only |
| D-7 | The two G-027 fixture gaps (E-2 and the strategy differential under a declared limit) | Named in `core-index.md` | Assign to G-023 as written, or accept the pre-extension fixtures as sufficient by record |
| D-8 | The entry condition for the M1 surface batch | ADR-0133 requires G-020 to G-028 to hold; G-024 and G-028 have open thresholds by design | Define "hold" for G-024 to G-026 and G-028 in the rows, or accept a dated review point |

### Resolutions, 2026-09-06

The owner answered the same day. Four forks were asked; the rest had one research-backed
answer and were taken with the owner's standing instruction to decide such items directly.

| Decision | Resolution | Recorded in |
| --- | --- | --- |
| D-1 | Build prefix-typability in M1 | ROADMAP row G-031; a dated status note on ADR-0023 decision 5 |
| D-2 | Correct the four diagnostic texts now | `parser.rs`, `explain.rs`, pinned by `a_reserved_word_names_its_current_record` in `vocabulary.rs` |
| D-3 | Exempt records before ADR-0125; give ADR-0137 the template headings without changing meaning | CONTRIBUTING.md template note; ADR-0137 |
| D-4 | Add the ADR-0119 query tests; fold interning into G-028 | `imports.rs`, whose new test found and now pins the manifest repair I-5; a dated status note on ADR-0119; a dated phase note on ADR-0121; the G-028 row |
| D-5 | Keep retired records staged | no change |
| D-6 | Leave the Node floor; local runs below it are unsupported | site/README.md |
| D-7 | Assign the two fixture gaps to G-023 | the G-023 row |
| D-8 | Hardening rows hold in their minimal forms; G-028 holds at the 100K-line tier; the 1M-line tier gates Gate 1 | the G-023 to G-026 and G-028 rows; `benchmarks/scale/README.md` thresholds; the Gate 1 readiness box |
| Supervision timing | M2: the preview advertises a long-running network service | ROADMAP M2 (G-090 moved from M6); a dated resolution note on ADR-0130; readiness Gate 2; interactions.md |
| OS Wasm output | A core Wasm module is a backend output for the OS driver; the Component Model stays the only foreign boundary | the G-082 row, under ADR-0128 |
| Hidden characters | Six more code points refused | [ADR-0138](../decisions/0138-line-separators-and-fillers-are-hidden-characters.md), the lexer, spec/01 |
| Research layout | A lifecycle label per row, enforced; the owner then asked for the closed records to be cleaned up, so the eight historical handoffs, three retired plans, two preserved studies and eleven finished audits moved into `research/archive/` behind a dated banner, with every link resolved to the new path and the index split into current and archived tables | `research/README.md`, `research/archive/`, `law.rs` (`an_archived_report_lives_in_the_archive_and_says_so`) |
| Secure entropy source | Decided the same day, after the rest: `std.secrets` under the sibling effect `secrets` with the redacted `Secret` holder at M2, `std.crypto` in ordinary Wizzy proven by vectors; the three forks were asked, the rest taken directly | [ADR-0139](../decisions/0139-secrets-are-minted-under-their-own-effect.md); ROADMAP row G-134 and the outer-ring paragraph; spec/13; design/effects.md; the inventory text; dated notes on ADR-0028, ADR-0030 and ADR-0083 |

### Remaining bounded packets

| Packet | Objective | Files | Depends on | Acceptance | Evidence | Risk | Authority |
| --- | --- | --- | --- | --- | --- | --- | --- |
| P-1 | Add the `R-FOR-INOUT` resource-limit fixture (E-2) | `crates/wizc/tests/call_depth_*.rs`, `docs/formal/core-index.md` | none | The index row carries the fixture; both backends agree with the reference model | The test | Low | G-023 owner |
| P-2 | Correct the four diagnostic texts and pin them | `crates/wizc/src/syntax/parser.rs`, `crates/wizc/src/explain.rs`, a test in `crates/wizc/tests` | D-2 | Texts name ADR-0128 and ADR-0135 with the delivering milestone | The pin | Low | Owner (D-2) |
| P-3 | Close the audit-handoff items on ADR-0119 and ADR-0121 | the two records, `imports.rs`, `ROADMAP.md` | D-4 | Tests or a narrowing record; a roadmap line or a deferral | Tests, records | Low | Owner (D-4) |
| P-4 | Decide and land the M1 entry condition | `ROADMAP.md` rows G-024 to G-026, G-028 | D-8 | Each row states what "hold" means | The rows | Medium: it sets the pace of the distinctive work | Owner (D-8) |
| P-5 | Recheck the external absence claims by 2026-10-06 | this record or a successor, `alignment-2026-09-03.md` | none | A dated note with the count and any new capability-claiming entries | The fetch | Low | Any contributor; a claim reviewer before publication |

## Before and after

| Measure | Before | After |
| --- | --- | --- |
| Current pages restating the G-027 integration status | 11 | 0 (dated records keep their own) |
| Surfaces quoting the benchmark ratio range or commit outside RESULTS.md | 5 (STATUS, ROADMAP, claims, earned-media, homepage) | 2 (STATUS summary, claims caveat row) |
| Current pages stating the retired one-version self-hosting gate | 2 | 0 |
| Contradictory current claims found against their owners | 26 | 0 remaining on current surfaces; the 3 routed compiler texts and the manifest caveat repaired the same day under D-2 and D-4 |
| Decision references that resolve to a record | not checked | checked by `law.rs`, all resolve |
| Ledger ids in prose that have a roadmap row | not checked | checked by `law.rs`, all resolve |
| Research index rows whose report exists | not checked | checked by `law.rs`, all exist |
| Unrouted and unexcluded Markdown | 0 | 0, with one route added |
| Hops from the README to the owner of a fact | README to a 137-row index or a 48-row matrix | README to the map to the owner |
| Closed research records listed beside live ones | 24 in one flat table of 57 | 0; `research/archive/` holds them behind a dated banner, the index lists them apart, and `law.rs` enforces the split |

## Maintenance walkthroughs

1. **Superseding a design decision**, for example choosing the copy-with spelling of
   ADR-0136 item 5. Authored: the new record; the decisions index row; the matrix row F47;
   the spec chapter; the ROADMAP row G-044's record cell; the reconciled examples and
   catalogue records. Generated: the site staging and the machine exports. Before this
   reset the same change also had to visit every design page that restated the item's
   status; now those pages link to STATUS and the record.
2. **Updating a research finding**, for example the agent-language catalogue count. Authored:
   a dated correction note on `alignment-2026-09-03.md` or a successor record, its index
   row, and the ROADMAP theorem row if an absence claim changes. Generated: the site. No
   current surface restates the count; ADR-0125 quotes it only as the 2026-09-03 history.
3. **Closing an implementation item**, for example G-024's stress-CI ceiling. Authored:
   STATUS.md, the ROADMAP acceptance cell, the matrix row, the declaration record when the
   owner declares, and the readiness box and claims row if a gate or claim moves. Generated:
   the README status copy (bound by `thesis.rs`) and the site. Closing G-027 before this
   reset also meant editing eleven design and spec pages; closing the next row means none.

## Validation

Run on the same Windows 11 host after every change above, from the working tree, and run
again after the resolutions landed; the results below are from the second run.

| Gate | Command | Result |
| --- | --- | --- |
| Formatting | `cargo fmt --all -- --check` | clean |
| Lints | `cargo clippy --all-targets --locked -- -D warnings` | clean |
| Lints, feature-enabled | `cargo clippy --all-targets --features stack-profile --locked -- -D warnings` | clean |
| Tests | `cargo test --locked --no-fail-fast` | 1,968 passed, 0 failed, 3 ignored across 75 result groups; the four reference scanners in `law.rs`, its lifecycle and archive-split checks, the reserved-word pin in `vocabulary.rs` and the ADR-0119 query comparison in `imports.rs` account for the increase from 1,960 |
| Documentation suites, run alone | `cargo test --no-fail-fast --test law --test thesis --test program --test records --test claims --test links --test core_law --test corpus --test spec_fences --test vocabulary --test imports --test resilience --test overloads` | all pass; `law.rs` 8 tests with the lifecycle check, `vocabulary.rs` 36 with the reserved-word pin, `imports.rs` 9 with the ADR-0119 query comparison |
| Site | `pnpm --dir site check` with `SITE_PUBLIC=0` | 240 canonical documents staged (236 before, plus the map, this record, ADR-0138 and ADR-0139); 40 node tests passed; Astro check 0 errors, 0 warnings |
| Site formatting | `pnpm --dir site format:check` | clean after Prettier rewrapped the edited homepage paragraphs |
| Staging determinism | `node scripts/stage-docs.mjs` twice, every generated file hashed | 239 generated files byte-identical across the two runs, rerun after the resolutions |
| Agent reference | `node scripts/generate_agent_reference.mjs --check` | no drift, rerun after the resolutions |
| Line endings | `git ls-files --eol` over the changed files | all `w/lf`; `alignment.md` was normalized after the edit found it `w/crlf` |

Not run, and why: the hosted CI matrix (never executed on this private repository, as
STATUS records), the macOS and native Linux legs, the nightly Miri and soak jobs, and the
external link probe. Local success qualifies nothing on a hosted platform. The web
sources above were fetched once on 2026-09-06 and are not part of any routine gate.

Coverage that remains partial: the 28 header-scanned research records, the artifact
READMEs, the seven launch operations documents, the ADR bodies before 0125 other than
those named in the inventory, and the crate READMEs were not read in full. Resume point
for a fuller pass: the header-scanned records listed in the inventory, in index order.
