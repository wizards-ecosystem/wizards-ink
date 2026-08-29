# ADR-0036: The Verification Dial Is Solver-Free by Default

- Status: accepted; decision 1's `where` refinement syntax superseded by
  [ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md)
- Date: 2026-08-24
- Extends: [ADR-0023](0023-theory-first.md)

## Problem

Types catch "you passed a `String` where an `Int` goes". They do not catch "this returns
a negative index" or "this list is sorted". Nothing decided whether ordinary Wizzy code
can opt into machine-checked *behavioural* properties without Wizzy becoming a proof
assistant. (What follows decides the mechanism; the properties themselves are **not yet
`specified`** — [ADR-0042](0042-theory-sequencing.md).)

One fact, confirmed by five independent lines, decides most of the design: **the alias
freedom Wizzy already has is what makes verification cheap.** Verus verifies up to 61×
faster because linearity replaces heap reasoning. RustHornBelt and Aeneas exist to
*translate* borrows into the first-order world Wizzy natively lives in. The Move Prover's
alias-free memory model is why its framework verifies in minutes, in CI, by non-experts.
Under mutable value semantics the frame problem disappears syntactically — a call
affects its `inout` arguments and nothing else — so Dafny's pleasant fragment is Wizzy's
entire language.

The failure modes are equally verified, and they point somewhere specific. **SMT in CI is
nondeterministic**: ~2.6% of queries are unstable across seeds, and solver upgrades often
make it worse. A build that fails on Tuesday and passes on Wednesday is not a build.

## Decision

**A dial with four notches, and the default notch has no solver in it.**

**1. The surface.** The `where` form below is historical and is superseded by
[ADR-0078](0078-contracts-use-clauses-not-closed-syntax.md): input obligations use
`requires`, results use `ensures`, and v0.x has no refinement-type syntax. `spec`
functions remain the ghost-code form. Explicitly excluded from v0.x: quantifiers, and
Dafny-class proof authoring.

```wzi
fn get(xs: List<Int>, i: Int where i >= 0 and i < xs.len()) -> Int
```

**2. The notches.**

- **Default: a deterministic e-graph entailment core, no SMT.** In every build, on every
  machine, with the same answer every time. This is the contrarian call and it is newly
  practical: refinement entailment by deterministic e-graph, mechanized, in the same
  compiler that hosts capture checking (Bovel, Kunčak & Odersky, 2026 — `cited`).
- **Opt-in: quantifier-free SMT**, with a pinned solver version, a cache, and a hard
  rule — *it never blocks the default build path*. That is the Mariposa rule, adopted
  verbatim.
- **Test-time: bounded checking**, which is where properties too hard to prove get
  exercised instead.
- **The remainder: gradual semantics.** An unproven obligation becomes an optimized
  runtime check (Gradual C0, TOPLAS 2024), and a failed dynamic obligation **panics** —
  it is a broken promise, not a `Result` the caller was invited to handle.

**3. Inference first.** Liquid-style refinement inference runs in the query spine, so
annotations concentrate at API boundaries — which is where the empirical evidence says
they land anyway (Cocoon: one declassify in 397k lines of Servo).

**4. The AI division of labour is fixed by evidence, not taste.** Filling proofs and
annotations against a verifier oracle is near-solved (AutoVerus, 90.7% on Verus-Bench).
*Generating* specifications is weak and reward-hackable (52.3% soundness on VERINA;
compositional tasks collapse). Therefore: **specs stay tiny, canonical and
human-audited; machines fill everything below them.** Obligations are exposed per-hole
through the generation-time queries ([ADR-0029](0029-marked-core.md)), so a failed
obligation is a question the compiler can answer rather than a wall.

**5. Capture-set-aware contracts are the research track.** Refinements that mention
capability values or `uses` sets are a verified white space — nobody combines
capture-set effects with contracts. Nearest published neighbours are refinement types
for algebraic effects (POPL 2024) and relational separation logics for handlers (blaze,
POPL 2026), the latter also load-bearing for the DRF theorem.

**6. `where`, `requires`, `ensures` and `spec` are reserved now.** The grammar stays open
while the surface is still soft; implementation is post-0.1.

## Why solver-free by default

Every comparable system reaches for SMT first, and every one of them inherits its
instability. Making the deterministic core the *default* rather than the fallback means
the dial's lowest notch is something a build can depend on — which is the only way the
feature is usable in CI at all. The SMT notch exists for the properties the e-graph
cannot reach, and it is explicitly a second build.

The industrial ceiling is proven — AWS runs a Dafny-verified authorization engine at
roughly a billion calls per second — with the honest caveat that it took a dedicated
expert team four years. The lower notches exist precisely to avoid that.

## Consequences

- Four reserved words, and a fourth machine-maintained signature layer to render beside
  `uses`, `fip` and flow labels. Signature rendering now needs a deliberate design.
- The e-graph core is a new compiler component with no external dependency, which is what
  keeps the default build hermetic.
- A refinement is a *specification*, which makes [ADR-0034](0034-effect-versioning.md)'s
  headroom rule coherent across the whole signature: a public clause is an upper bound
  the compiler enforces, not a measurement of today's body.

## Revisit if

The e-graph core proves too weak for the properties real programs want, such that the
SMT notch becomes the normal path. That is evidence the default is drawn in the wrong
place, and it is answered by a superseding ADR rather than by quietly promoting SMT.
