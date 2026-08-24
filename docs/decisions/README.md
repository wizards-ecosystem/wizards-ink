# Decision Records

Every design fork in Wizzy is decided and recorded here. Format and rules:
[CONTRIBUTING.md](../../CONTRIBUTING.md). A decision is revisited only by a superseding
ADR citing new evidence.

| ADR | Decision |
| --- | --- |
| [0001](0001-rust-stage0.md) | Stage-0 implementation in Rust |
| [0002](0002-let-var-bindings.md) | `let`/`var` keywords always required |
| [0003](0003-value-semantics-inout.md) | Value semantics + explicit `inout` |
| [0004](0004-try-prefix-errors.md) | `try` prefix error propagation |
| [0005](0005-colorless-concurrency.md) | Colorless Go-style concurrency |
| [0006](0006-string-interpolation.md) | Always-on `{}` interpolation + tagged strings |
| [0007](0007-comments-doc-comments.md) | `//` comments + `///` doc comments |
| [0008](0008-effects-dial-3.md) | Effects always visible, machine-maintained |
| [0009](0009-layered-authority.md) | One-job-per-layer authority model |
| [0010](0010-memory-optimized-rc.md) | Compiler-optimized RC + reuse analysis |
| [0011](0011-interpreter-before-vm.md) | Tree-walking interpreter before bytecode VM |
| [0012](0012-generics-in-v01.md) | Restricted generics in v0.1 |
| [0013](0013-numeric-semantics.md) | `Int` 64-bit trap-on-overflow; `Float` f64 |
| [0014](0014-newline-termination.md) | Newline-terminated statements, no semicolons |
| [0015](0015-object-model.md) | Structs + traits + ADTs; `resource` as contract |
| [0016](0016-corpus-split-and-gates.md) | Example corpus split; evidence-gated roadmap |
| [0017](0017-call-syntax-constructors.md) | Call-syntax constructors `Point(x: 1)` |
| [0018](0018-research-pass-refinements.md) | Research-pass refinements (batch amendment) |
| [0019](0019-one-loop.md) | One loop: unified `for`; plain break/continue; no while/do-while |
| [0020](0020-simplicity-triple.md) | No string `+`; UFCS (`a.f(b)` ≡ `f(a, b)`); tuples stay minimal |
| [0021](0021-calls-and-constants.md) | No operator overloading; optional labels; constant defaults; top-level `let` |
| [0022](0022-shortcuts.md) | `??` and `?.` Option sugar; tuple assignment; no `++`; `List` confirmed |
| [0023](0023-theory-first.md) | Theory-first stance: capture-set effect core; mechanized theory track; mode-framed memory |
| [0024](0024-derived-traits.md) | Traits derived structurally (`Show`/`Eq`/`Ord`/`Hash`); bounds are the only trait syntax |
| [0025](0025-resource-cleanup.md) | What "must be consumed" means at a non-local exit |
