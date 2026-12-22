# ADR-0225: The fixed point is held with the checks it cannot replace, and the frozen seed keeps running

- Status: accepted
- Date: 2026-11-22
- Amended on 2026-12-22: one difference between the two compilers is recorded and is a defect in neither.
  When another release becomes the one before a release that `wzi publish` has already compared, stage 0
  refuses with `registry-changed` and the Wizzy compiler compares again and goes on. Both hold a release
  to the one before it ([chapter 14](../spec/14-packages.md#a-release-is-held-to-the-one-before-it)), and
  stage 0 does not gain the retry because it is frozen for features
- Amends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) in what the fixed point
  compares, what the seed is, what "not a maintained sibling" means and which part of diverse double
  compilation follows the preview; [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md)
  and [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) item 8 in what forces a bootstrap
  hop; [ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md) in when
  typed register verification is required; rows G-113 and G-114, G-109's acceptance and the M4 text of
  [ROADMAP.md](../../ROADMAP.md)

## Problem

ADR-0127 makes B and C byte-identical the proof of self-hosting, but B equal to C shows only that A and
B compute the same output on one input, the compiler's own source, through code generation they share.
A, B and C link one Rust substrate: the image codec, the WIR-M verifier, the Cranelift lowering and the
runtime. A defect there is lowered into all three alike and passes. So does a miscompilation in A that
the compiler's source never exercises, and so does a defect the Wizzy compiler copies from stage 0, which
it is written to match byte for byte on diagnostics, formatter output and dumps
([ADR-0220](0220-the-wizzy-compiler-is-a-package-measured-against-stage-0-by-dump.md)). A compiler that
re-inserts its own change reproduces itself by construction.

The records also leave four edges open. ADR-0127 makes stage 0 "a frozen seed with a documented
toolchain, not a maintained sibling" and does not say whether a frozen seed still runs; once it stops,
nothing can rebuild the chain or compare the compiler of record with an independent implementation.
ADR-0207 and ADR-0213 item 8 add a hop only when the compiler adopts a language feature the seed lacks,
while ADR-0214 makes the image "version 1, and only the toolchain that wrote it reads it" and the
substrate keeps changing after the freeze. ADR-0214 trusts an image "as far as types go" and requires
typed register verification only for an image from a stranger, but after the freeze every image comes
from the Wizzy compiler and nothing independent checks the types it writes. And the frozen stage-0
source is `crates/wizc`, which also holds the substrate: `vm::image`, `vm::verify` and `native`.

## Program

The package [`compiler/`](../../compiler) and the chain it enters:

```text
seed      stage-0 source, pinned Rust toolchain, vendored crates
stage 0   builds A;  A builds B;  B builds C      executables, B == C, empty normalization list
replay    seed -> stage 0 -> hop 1 -> ... -> compiler of record, byte-compared with the retained one
```

## Decision

**B equal to C shows that the compiler reproduces itself and nothing more; the guarantees come from the
machine-run checks held with it as G-113's gate. Stage 0 is frozen for features and never retired from
running, and the seed is source.**

1. **What the fixed point shows.** B and C equal shows the compiler reproduces itself. It does not show
   that the shared substrate (image codec, verifier, Cranelift lowering, runtime) is right, nor that a
   defect copied from stage 0 is absent. G-113 is held when every check below runs green at one revision,
   with no human step. "The corpus" is the corpus runner's whole corpus with the compiler's own source.
   1. Images B and C are byte-identical with an empty normalization list.
   2. Executables B and C are byte-identical with an empty normalization list, built in two directories
      and under two schedule seeds.
   3. Two stage-0 builds of A are byte-identical.
   4. A, B and C each run the whole corpus with equal stdout, stderr, exit codes, diagnostics, formatter
      output and run results, equal to stage 0's wherever G-112 compares with stage 0.
   5. The compiler's image on the VM and the native compiler give byte-equal output over the corpus,
      the images they emit included.
   6. Every image A and B write passes the WIR-M verifier with the checks of item 7.
   7. The verifier's mutate-then-run test passes on images the Wizzy compiler wrote: a mutant the
      verifier accepts runs on both engines with no fault the language does not define.
   8. The hardening sweeps (the engine-settings and PCT schedule sweeps, the fuzz matrix and the soak) run
      with B as the compiler that produces their programs, not only stage 0.
   9. The 130 LeetCode pins, the Are We Fast Yet self-checks and the Core oracle's covered fragment pass
      when compiled by B.
   10. The ASan job runs over the corpus compiled by native B.
   11. A clean machine, from the seed's tag with vendored crates offline and the toolchain checked by
       hash, reproduces the hashes of A, B and C and of the substrate archive B and C link.
2. **Where it is held.** The fixed point is held on executables, on the Linux reference host of
   [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md), with an empty normalization list.
   A non-empty list is a recorded exception: a record names each entry, the tool outside the compiler
   that writes it, and why it cannot be removed. A field the compiler writes is never on the list.
3. **Stage 0 after the seed.** Stage 0 is frozen for features and never retired from running. Two
   scheduled jobs keep it alive, nightly and at every merge to `main`:
   - the seed replay rebuilds from the seed through every hop to the compiler of record and compares its
     bytes with the retained copy, which is diverse double compilation with stage 0 as the trusted
     compiler;
   - the two-frontend differential runs stage 0 and the compiler of record over the corpus and compares
     their observable output; after a language change it runs on the part of the corpus valid at stage
     0's level.

   ADR-0127's "not a maintained sibling", and G-114's "two feature-complete production compilers are
   never maintained indefinitely", mean that no new language feature lands in stage 0. When the language
   changes after the freeze, the change is a new hop: the previous compiler of record builds the next,
   and the chain from the seed grows by one recorded step. A difference the differential reports is a
   defect in one of the two until a record names the program and which compiler was wrong.
4. **The seed is source.** The seed is the stage-0 source, the pinned Rust toolchain with the SHA-256 of
   its archives, and the vendored crate sources, built `--locked --offline`; no image is committed. Rust
   stays a trusted dependency either way, because the substrate is Rust. An image seed adds an artifact
   no one can read and removes no trust. Retained hop compilers are caches the replay re-derives, never a
   root. Diversity against rustc itself, through mrustc or another Rust implementation, stays after the
   preview, as the roadmap's decision point says.
5. **G-114's acceptance gains** that the compiler of record rebuilt from the seed on a clean machine is
   byte-identical to the retained one.
6. **What forces a hop.** Each hop records the substrate revision it links. A change to the image format
   version or to the native helper ABI forces a hop, as a language feature does: the compiler of record
   before the change is retained with its substrate revision, and it builds the compiler after it.
7. **Typed register verification before the compiler of record.** Before the Wizzy compiler becomes the
   compiler of record, the WIR-M verifier checks everything the VM and the native lowering rely on about
   an image, register types included, because its images then have no independent type check. This is a
   requirement on G-113. How far native code relies on register types has not been traced; tracing it is
   part of meeting the requirement.
8. **The frozen crate holds no substrate.** Before the seed is frozen, the image codec, the verifier,
   the native lowering and the runtime live outside the crate that is frozen, so the substrate keeps
   changing while the frontend does not. This is part of G-109's separable runtime, the runtime that runs
   a compiled program without the compiler ([ADR-0214](0214-wir-m-has-one-image-and-the-substrate-reads-it-through-the-verifier.md)'s
   Revisit-if); G-109 owns it in its acceptance in [ROADMAP.md](../../ROADMAP.md), and G-114 does not
   hold until it is done.

## Rejected

- **The fixed point as the guarantee.** A compiler that re-inserts its own change passes it, and so does
  every defect in the substrate all three stages link.
- **Retiring stage 0 once frozen.** The chain could no longer be rebuilt, the only independent frontend
  would stop being compared, and the seed would rot the way GHC's bootstrap chain did.
- **An image seed, as Zig's `zig1.wasm` or OCaml's `boot/ocamlc`.** It suits a toolchain that removed
  its host language. Wizzy keeps Rust in its substrate, so the image is one more unreadable artifact on
  top of the same trust, and it would pin a substrate revision anyway.
- **A "named, minimal" normalization list.** Every entry is a place where a compiler-written difference
  can hide. Go normalizes only the code signatures macOS adds after linking.
- **Freezing `crates/wizc` whole.** The frozen seed would either freeze the verifier and native lowering
  with it or change while called frozen.
- **Diversity against rustc before the preview.** mrustc reaches rustc 1.90, and the pin is 1.97.1, so
  the route is about seven rustc builds; the seed replay already covers a subverted Wizzy binary.

## Interactions

- **Memory:** item 7 closes the route by which a typing defect in the Wizzy compiler would become memory
  unsafety in native code.
- **Effects, authority:** none.
- **Concurrency:** the executables are compared across two schedule seeds, as ADR-0127 requires of a
  build whose bytes must not depend on scheduling.
- **Tooling:** two scheduled jobs, the seed replay and the two-frontend differential; the fixed-point log
  records the substrate archive's hash.
- **Native and component boundaries:** the helper ABI is versioned with the hop (item 6), and the
  substrate leaves the frozen crate (item 8).
- **Self-hosting:** this record.

## Migration status

M4, compiler-internal, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program
changes meaning, and no pinned project experiences anything.

## Acceptance

Research gate G-113 at M4: the eleven checks of item 1 green at one revision on the reference host,
with the typed register verification of item 7. Research gate G-114 at M4: the replay of item 5 on a
clean machine, both jobs of item 3 scheduled and green, and the crate split of item 8.

## Rationale

Ken Thompson's "Reflections on Trusting Trust" shows a compiler whose binary carries a change its source
does not, and that compiler reproduces itself. David A. Wheeler's diverse double-compiling answers it
with a trusted compiler the defender chooses, a deterministic parent and a bit-for-bit comparison, and
states that it does not by itself show the compiler free of defects. Stage 0 built by the pinned rustc is
that trusted compiler for every Wizzy binary, so the replay is diverse double compilation at the cost of
a scheduled job. The defects it cannot see are seen by the checks of item 1: two lowerings of the
compiler compared over the corpus, two engines compared on the compiler, the verifier tested by mutation
and oracles independent of both compilers.

The practice that holds up keeps its seed running. Every Rust build starts from its stage 0, and it
builds stage 2 because stage 1's ABI may differ from the compiler that built it. Go rebuilds its toolchains on two hosts and compares
them before a release, and runs its bootstrap chain so that it stays runnable. Reproducible Builds
defines reproducibility as bit-for-bit identical artifacts, which an empty list states directly.

Sources: Thompson, "Reflections on Trusting Trust" (1984), and Russ Cox's
[reconstruction](https://research.swtch.com/nih); Wheeler,
[Fully Countering Trusting Trust through Diverse Double-Compiling](https://dwheeler.com/trusting-trust/);
the [rustc-dev-guide on bootstrapping](https://rustc-dev-guide.rust-lang.org/building/bootstrapping/what-bootstrapping-does.html);
[Perfectly Reproducible, Verified Go Toolchains](https://go.dev/blog/rebuild) and
[golang/go#54265](https://github.com/golang/go/issues/54265);
[Goodbye to the C++ implementation of Zig](https://ziglang.org/news/goodbye-cpp/); OCaml's
[BOOTSTRAP.adoc](https://github.com/ocaml/ocaml/blob/trunk/BOOTSTRAP.adoc); the
[mrustc README](https://github.com/thepowersgang/mrustc); and the Reproducible Builds
[definition](https://reproducible-builds.org/docs/definition/).

## Revisit if

- The seed replay or the clean-machine run differs for a reason outside the compiler, such as the
  pinned rustc's own output; the superseding record names what the comparison becomes.
- A platform the fixed point is held on cannot reach an empty list.
- Typed register verification cannot be met without rejecting images the engines run correctly.
- A Rust implementation independent of rustc can build stage 0 at the pin, which brings diversity
  against rustc within reach before the preview.

**Amended 2026-12-21.** The two schedule seeds of item 1.2 vary the images, not the linked files. An
executable is a function of its image, the runtime archive and the target, so a seeded build whose image
has the same bytes would link the same executable. [Reproducing the compiler](../design/compiler-architecture.md#reproducing-the-compiler)
gives the reading of the code behind this.

**Amended 2026-12-21 for [ADR-0235](0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md).**
Builds do not run at every merge, so the two jobs of item 3 run each night and not at every merge to
`main`: `seed` in `verify.py night` is the replay while the chain has no hop, and `bootstrap` there is
the two-frontend differential. The first hop has to join the `seed` job, with its retained inputs and
reference. A night that fails either job blocks holding a milestone, not a merge.

**Amended 2026-12-22.** Item 1.11 compares A, B, C, their images, `libwizbin.a` and every input of the
build. `libwizbin_component.a` is not among them: Wasmtime's helper in it is built by the host's musl C
compiler, which no archive of the seed holds, and the compiler does not link it. A difference in it is
reported with both compilers and does not fail the check. The receipt of the other machine is not
authenticated, so it is taken from the workflow run that made it.

**Amended 2026-12-22 (item 1.8).** B is a program that writes images, not a library, so it produces the
programs only where a check runs an image it is given. Those are the executable comparison, the programs with
unreached statements deleted, the slow benchmarks, the generated programs of every party, the native regions
and the rewritten programs, whose native code comes from B's images while the VM they are compared with
runs stage 0's, and the seeds of the `wirm_image` fuzz target. The generation comparison runs B's images
over the whole corpus under the engine settings and the PCT schedules. The other sweeps, soaks and fuzz
targets call the compiler as a library and stay on stage 0.
