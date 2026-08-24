# Design: Compiler Architecture — IRs, Backends, and the AI-Facing Compiler

Decision: [ADR-0011](../decisions/0011-interpreter-before-vm.md),
[ADR-0001](../decisions/0001-rust-stage0.md).

## Pipeline and IR levels

```text
.wzi source
   ↓ lexer / parser (error-tolerant)
AST (concrete enough for wzi fmt; loses nothing)
   ↓ name resolution, type + effect checking
WIR-H   high-level typed IR: generics, effects, capabilities, ownership facts,
        pattern matches, structured concurrency — nothing semantic erased
   ↓ lowering: monomorphization, match compilation, RC insertion + elision + reuse,
     explicit suspension points
WIR-M   mid-level: explicit control flow, resolved memory decisions
   ↓
WIR-L   low-level: bytecode / Wasm / Cranelift input
```

MLIR's lesson, applied: **don't erase semantic information prematurely** — diagnostics,
security audits (`wzi effects`, `wzi capabilities`), `wzi explain-memory`, and AI tooling
all read WIR-H. Backend order: tree-walking interpreter over typed AST (v0.1) → bytecode
VM (v0.2) → WebAssembly (v0.3) → Cranelift native (v0.4+; LLVM not planned). **Semantics
never depend on the backend** — the spec plus decided designs define one meaning;
backends only change speed.

## The compiler is a queryable service

Traditional compilers serve one client (a human running a batch build). Wizzy's compiler
assumes five: human, IDE, CI, static analyzers, and AI agents. It runs as a persistent
service with a structured API (JSON over stdio; same engine the CLI uses):

```text
parse(source)                    diagnostics(partial_program)
expected_type(position)          infer_type(expression)
allowed_effects(position)        explain_error(error_id)
symbols(scope)                   possible_tokens(position)
```

An agent asks *"what can legally appear here?"* instead of guessing:

```json
{
  "expected_type": "Result<User, net.Error>",
  "allowed_effects": ["net"],
  "visible_symbols": ["user_id", "client", "retry_count"]
}
```

## Partial programs and typed holes

Editors and agents live in broken intermediate states, so the frontend must degrade
gracefully: parse errors produce a best-effort AST with error nodes, and checking
continues around them. `???` is a first-class **typed hole** (v0.3):

```wzi
fn get_user(id: Int) -> User {
    ???
}
```

```text
hole: expected User
in scope: id: Int, client: HttpClient
candidates: client.fetch_user(id)
```

## Diagnostics are data

Every diagnostic is a structured object (code, spans, expected/actual, fix-its) rendered
secondarily as friendly text. One diagnostic serves terminal, IDE, CI, and agents —
including Dial-3 effect fix-its (`add uses net`) and review-facing capability summaries
("this change adds `process.spawn`"). Message style: state the fact, show the code, list
concrete fixes. Never bare codes.

## Stage 0 and self-hosting

Stage 0 is **Rust** (implementation tool, not conceptual foundation), optimized for
correctness, simplicity, debuggability, and speed of semantic experimentation — in that
order. Self-hosting (lexer → parser → full compiler in Wizzy; A builds B builds C with
B ≡ C) is **gated on the memory model surviving one full stable version**, not on a date.
The low-level runtime (scheduler, RC primitives) may stay Rust indefinitely —
self-hosting means the compiler, not zero Rust.
