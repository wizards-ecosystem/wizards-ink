# Frontier research and current M1 evidence, 2026-10-11

This alignment review examines the clean candidate `0abd98b1`. Its current callable
facts, authority comparisons, execution observations and finite compiler oracles
implement specific parts of the accepted design. The cited papers motivate obligations
and evaluation methods; their proofs and benchmark results do not establish those
properties for Wizzy.

The review read the primary sources below on 2026-10-11. It did not execute their
artifacts, reproduce experiments or conduct a comprehensive prior-art survey. The
[September review](frontier-review-integration-2026-09-07.md#source-verification)
keeps its original inspection levels and historical findings.

## Capture tracking and authority

[System Capless, arXiv 2509.07609v1](https://arxiv.org/html/2509.07609v1), submitted
2025-09-09, motivates hidden generic captures. Its Reacap translation requires
unbounded type parameters (§4.3); §8 leaves mention versus invocation and separation
unresolved. Its Scala compatibility example uses an explicitly unsafe technique
(§7.2.2). The Lean theorem and
[artifact](https://doi.org/10.5281/zenodo.16922930) belong to its calculus, not Wizzy.
Selected paper sections and the artifact reference were inspected; the proof code was
not audited.

Wizzy has bounded interface generics, value semantics, exclusive `inout`, and ordered
linear cleanup. These need their own argument. The current
[callable query facts](../design/tooling.md#callable-facts-in-queries-and-editors)
separate inferred authority, declared ceilings, reserved headroom, forwarding, cleanup
forwarding, behavior and uncertainty. Its
[authority-transition query](../design/tooling.md#comparing-authority-before-an-edit)
compares admitted ground-authority bounds and reports other changed or unknown facts;
it does not establish complete callable-row or package compatibility. Empty ground
authority does not imply unchanged capture, cleanup or suspension.

No reach-capability syntax, unsafe compatibility technique or proof transfer is
admitted by this comparison. Stored callable rows and actual package-update consumers
retain their existing roadmap stages.

## Typed holes and generated edits

[Statically Contextualizing Large Language Models with Typed Holes,
arXiv 2409.00921v1](https://arxiv.org/html/2409.00921v1), submitted 2024-09-02, evaluates
static retrieval and bounded error correction in Hazel. Its five MVU application
sketches, model choices and context construction bound the results (§2.8 to 2.10).
The paper records irrelevant-header sensitivity and latency limits. Those sections
and its artifact declaration were inspected; its password-protected benchmark artifact
was not executed.

Wizzy's `contextFor`, fits, localized diagnostics and source-bound answers provide
useful inputs to an assistant. Their implementation does not reproduce the paper's
completion results or establish human readability. The general prefix-typability query
remains G-031 work with its existing G-028 start prerequisite; decoder-side integration
remains deferred under ADR-0029. No completion model or new grammar follows from this
review.

## Automatic borrowing

The [authors' publication page](https://www.languagesforsyste.ms/publication/fully-automatic-type-inference/)
for *Fully-Automatic Type Inference for Borrows with Lifetimes* names PACMPL 10,
OOPSLA1, April 2026, DOI
[10.1145/3798221](https://doi.org/10.1145/3798221). Its abstract describes a pure
functional language with inferred lifetime borrows and reference-count insertion when
needed. The reported reductions and speedup belong to its Morphic comparison suite.
The primary abstract and [Morphic project page](https://morphic-lang.org/) were read;
the linked ACM paper and artifact could not be accessed in this review. No full-paper
or proof inspection is claimed.

Wizzy's implemented ownership pass borrows stable places and strengthens eligible
copies to last-use moves. Cross-helper borrow inference remains the bounded E-5
experiment in the [memory design](../design/memory.md#implementation-checkpoint).
Its preservation argument must cover `inout`, suspension, cleanup and native exits.
The pure functional result supplies neither that argument nor a Wizzy speedup claim.

## Translation validation

The [Alive2 README at `c5773898`](https://github.com/AliveToolkit/alive2/blob/c5773898e4e40097b377fe9200ccb82447f4289d/README.md)
warns that inter-procedural transformations are unsupported and can produce spurious
counterexamples. The pinned primary README was inspected, without running the tool.
It is a precedent for scoped validation, not a WIR validator.

The [Crocus ASPLOS 2024 paper](https://www.cs.cornell.edu/~avh/veri-isle-preprint.pdf)
verifies annotated instruction-lowering rules against ISA semantics, targeting Wasm
integer operations on AArch64. Its abstract, introduction and verification boundary
were inspected. The [current VeriISLE README](https://github.com/bytecodealliance/wasmtime/blob/main/cranelift/isle/veri/README.md),
read on 2026-10-11, excludes expensive division and vectors by default. That mutable
artifact page is distinct from the September record's pinned version, which could not
be fetched in this review. Neither artifact was executed.

Wizzy's [pass contracts](../design/compiler-architecture.md#pass-contracts) retain
structural invariants, independent finite references and bounded native translation
checks as different evidence classes. Linking Cranelift does not transfer verification
to Wizzy's heap, scheduler, cleanup masks or every emitted operation. A deliberately
wrong transformation caught by an independent expectation establishes sensitivity to
that defect; it is not a proof of arbitrary native correctness.

## Current qualification limits

The regular 100K Tier A matrix measures compiler `0476ae39` on 2026-10-10. Later
callable projection changes require current measured applicability; historical timings
and resident-memory observations remain tied to their source. The accepted Tier A
thresholds and separate Tier B Foundation requirement are unchanged.

The current [algorithm comparison component](cross-family76-qualification-2026-10-11.md)
keeps source review, finite correctness, physical observations and human-study evidence
separate. Its 76 deliveries do not declare the full M1 gate held. No proof, native-body
threshold, study result or new feature gate is inferred from this research comparison.
Owner batch declarations, applicable unattended records and later boundary obligations
remain where the [delivery mapping](../../ROADMAP.md#m1-delivery-stages) places them.
