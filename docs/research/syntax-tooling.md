# Research: Syntax, Grammar Ambiguities, and Queryable-Compiler Tooling

Date: 2026-08-23 · Status: findings adopted via
[ADR-0017](../decisions/0017-call-syntax-constructors.md) and
[ADR-0018](../decisions/0018-research-pass-refinements.md) · Normative text:
[spec/01](../spec/01-lexical.md), [spec/03](../spec/03-types.md),
[spec/08](../spec/08-strings.md),
[design/compiler-architecture.md](../design/compiler-architecture.md)

## A. Findings

### 1. Newline termination & continuation

JavaScript ASI's worst bugs are restricted productions (`return` + newline silently
returns undefined) and lines starting with `(`/`[` gluing backward. Go's purely lexical
rule (insert terminator iff the line's last token is an identifier/literal/closer)
is the proven family Wizzy chose. Kotlin exhibits the trap Wizzy's trailing-operator rule
avoids in one direction but not the other: `val x = a` ⏎ `+ b` = two statements, the
second a silently discarded expression. Swift dodges via whitespace-sensitive operator
lexing (prefix operators must be flush against operands: `a -b` ≠ `a - b`) plus
unused-result warnings. **Struct-literal-in-condition**: `if x {}` where an expression
can end in `{...}` is the classic ambiguity; Rust bans struct literals in
condition/scrutinee positions (RFC 92's parser restriction); Swift never has the problem
because construction is call syntax.

### 2. Interpolation format specs & templates

Python's mini-language: `[[fill]align][sign][#][0][width][,][.prec][type]`. Rust's
`std::fmt` is nearly identical but lacks thousands separators and `%`. Beware: Python's
bare `{x:.2}` means significant digits; Rust's means fixed decimals — must pick one.
**Templates**: PEP 750 (accepted) ships `Template` with `.strings` (N+1 parts) and
`.interpolations` (value, **expression source text**, conversion, format spec) — the
source text is what enables debug printing, SQL parameter naming, and logging tags. JS
tags receive `(strings, ...values)` with the `parts.len == values.len + 1` invariant.
C#'s `InterpolatedStringHandler` is the compile-time gold standard: the compiler
decomposes the literal into append calls — zero-alloc, lazy-capable.

### 3. Typed holes & partial programs

Hazel is the definitive research: holes as membranes, evaluation proceeding *around*
holes with inspectable environments ([Hazelnut Live, POPL'19](https://dl.acm.org/doi/10.1145/3290327));
the marked lambda calculus makes every syntactically well-formed program elaborate
totally — the theoretical basis for `diagnostics(partial_program)`. GHC's holes report
expected type + up to 6 ranked "valid hole fits" (with refinement fits). Error-resilient
parsing: matklad's resilient-LL tutorial + rust-analyzer practice — hand-written
recursive descent + Pratt over a lossless CST; never bail on first error. Tree-sitter is
for editors; the compiler wants its own CST.

### 4. Query-based architecture

Salsa is the extraction of rustc's query system (memoized queries over inputs,
demand-driven invalidation). rust-analyzer layers: VFS → rowan CST (per-file,
error-tolerant) → ID-based HIR via Salsa → IDE features; durability tiers make std deps
cheap. **Kentucky Mule**: split signature/outline computation from body checking —
outline-first typechecking hit 15M LOC/s and makes bodies embarrassingly
parallel/incremental. Roslyn: immutable full-fidelity trees, compiler-as-a-service from
day one.

### 5. AI–compiler interfaces

Grammar-constrained decoding (Outlines/XGrammar/llguidance) works by masking logits
*inside the inference server* — an agent calling a compiler over MCP after sampling
cannot use `possible_tokens`; it only pays for a co-located completion/FIM server. What
agents demonstrably use is the *generate → compile → read structured diagnostics → fix*
loop; MCP wrappers over LSP exist precisely because LSP is editor-shaped. So
`expected_type` + rich `diagnostics(partial)` + fix-its is the real win;
`possible_tokens` is a niche, later feature (but publish the grammar machine-readably so
inference-server integration stays possible).

### 6. Diagnostics

Elm's errors-as-conversations philosophy → adopted by Rust, which then formalized
**machine-applicability**: every suggestion carries
`MachineApplicable`/`MaybeIncorrect`, and `cargo fix` auto-applies only the former —
that field is what makes autofix trustworthy. SARIF 2.1.0 is the OASIS interchange
standard (GitHub code scanning consumes it; MSVC emits it; C++ P3358 proposes it) but is
verbose and lossy for fix-it round-tripping — an emitter format, not an internal model.

### 7. `try` at scale

Swift's Error Handling Rationale chose marked propagation deliberately; crucially,
**one `try` covers the entire expression** (`try a() + b(c())`), so try-noise
concentrates in statement sequences, which the community accepts as signal. `try!` is
heavily used; `try?` swallows error information and is a known footgun.

## B. Cracks found (all resolved)

1. **Struct-literal vs block in condition position** — spec was silent; real defect.
   → Resolved by the user's decision: **construction is call syntax** `Point(x: 1)`
   ([ADR-0017](../decisions/0017-call-syntax-constructors.md)); the ambiguity never
   exists; braces keep exactly one meaning.
2. **Dead-statement hazard** (`let a = b` ⏎ `-c` = two statements, second silently
   dead). → Three layers: whitespace-sensitive prefix operators (Swift rule); **unused
   non-unit expression results are a compile error**; `wzi fmt` canonicalizes to
   trailing operators.
3. **Trailing-`.` continuation collides with idiomatic leading-dot chains.** → Drop `.`
   from the trailing set; add the one leading-token rule: a line whose first token is `.`
   continues the previous statement.
4. **`&` inout marker** → legal only as the first token of a call argument, flush
   against its operand; no conflict with future bitwise-and (argument lists are inside
   parens, where newline rules are suspended anyway).
5. **`try` + newline unspecified** → restricted production: operand must start on the
   same line as `try`.
6. **`{price:.2}` semantics unpinned** → `.N` = fixed N decimal places (Rust semantics).
7. **Future `<` generics ambiguity** (`f(a<b, c>(d))`) noted for the generics design:
   plan type-context disambiguation.

## C. Recommendations (adopted)

- **Continuation rule (final)**: newline terminates unless the line ends with an open
  delimiter, binary operator, `=`, `=>`, or `,` — plus the leading-`.` rule; prefix
  operators whitespace-sensitive; unused non-unit results are errors.
- **Format specs (final)**: `{expr[:[align][sign][0][width][,][.prec][type]]}` with
  `align ∈ {<, >, ^}`, `sign ∈ {+}`, `type ∈ {x, X, b, e, %}` — adds sign, hex/binary,
  thousands `,`, scientific, percent; strict superset of the old set; type letters
  terminal so the grammar is prefix-extensible.
- **StringTemplate shape**: untagged strings compile C#-handler-style (direct appends,
  zero intermediate structure); tags receive
  `StringTemplate { parts: [str], values: [TemplateValue { value, expr: str, format: str? }] }`
  with `parts.len == values.len + 1` guaranteed and the interpolation's **source text**
  included (PEP 750's decisive lesson).
- **Holes**: report = expected type + effect context + ranked valid-hole-fits (exact >
  instantiable > refinement ≤2 args, cap ~6, JSON). Executing `???` traps with structured
  `HoleReached { hole_id, expected_type, bindings }`. Marked-calculus principle from day
  one: the checker produces a typed result for every parseable program (error nodes get
  error-type unifying with everything, preventing cascades). Full Hazel closure-tracking
  is v0.3+ research.
- **Stage-0 architecture**: Salsa spine from day one — crates: `salsa`, `rowan` (lossless
  CST), `line-index`, `la-arena`. Hand-written resilient recursive-descent + Pratt
  parser; never panics. Query graph: `parse(file)` → `item_tree(file)` (outline-first,
  Kentucky Mule) → `type_of(def)` → `check_body(def) -> Vec<Diagnostic>`; the tree-walker
  is just another query (`eval(def)`). One library crate; CLI, persistent JSON-RPC
  service, LSP, and an MCP server are four thin frontends over identical queries.
- **Diagnostics are values**: `Diagnostic { code, severity, spans+labels, message,
  fixits: [{edit, applicability}] }` with the MachineApplicable/MaybeIncorrect
  distinction. **SARIF: yes, as an emitter only** (`--format=sarif`).
- **AI interface priority (reordered)**: (1) `diagnostics(partial)` + fix-its,
  (2) `expected_type` + hole fits, (3) MCP server, (4) `allowed_effects`,
  (5) `possible_tokens` last.
- **`try`**: keep prefix; specify Swift scoping (one `try` marks the whole expression).
  `try!`/`try?` variants deferred — `.unwrap()`/`.unwrap_or()` already cover the need in
  v0.1; revisit with corpus evidence.

## D. Sources

[Gitar — Parsing Kotlin](https://gitar.ai/blog/parsing-kotlin) · [2ality ASI](https://2ality.com/2011/05/semicolon-insertion.html) · [Jond Goodwin — Semicolon Inference](https://pling.jondgoodwin.com/post/semicolon-inference/) · [Rust RFC 92](https://rust-lang.github.io/rfcs/0092-struct-grammar.html) · [NSHipster — Swift Operators](https://nshipster.com/swift-operators/) ·
[PEP 750](https://peps.python.org/pep-0750/) · [Python format mini-language](https://realpython.com/python-format-mini-language/) · [Rust std::fmt](https://doc.rust-lang.org/std/fmt/) · [C# handlers](https://learn.microsoft.com/en-us/dotnet/csharp/advanced-topics/performance/interpolated-string-handler) ·
[Hazelnut Live](https://dl.acm.org/doi/10.1145/3290327) · [hazel.org](https://hazel.org/) · [GHC typed holes](https://downloads.haskell.org/ghc/latest/docs/users_guide/exts/typed_holes.html) · [matklad — Resilient LL](https://matklad.github.io/2023/05/21/resilient-ll-parsing-tutorial.html) ·
[salsa-rs](https://github.com/salsa-rs/salsa) · [rust-analyzer architecture](https://rust-analyzer.github.io/book/contributing/architecture.html) · [Kentucky Mule](https://gkossakowski.medium.com/kentucky-mule-limits-of-scala-typechecking-speed-6a44bd520a2f) ·
[Constrained decoding survey](https://github.com/Saibo-creator/Awesome-LLM-Constrained-Decoding) · [MCP landscape](https://arxiv.org/pdf/2503.23278) ·
[Elm — Compiler Errors for Humans](https://elm-lang.org/news/compiler-errors-for-humans) · [rustc diagnostics guide](https://rustc-dev-guide.rust-lang.org/diagnostics.html) · [SARIF 2.1.0](https://docs.oasis-open.org/sarif/sarif/v2.1.0/sarif-v2.1.0.html) ·
[Swift Error Handling Rationale](https://apple-swift.readthedocs.io/en/latest/ErrorHandlingRationale.html)
