# ADR-0001: Stage-0 Implementation in Rust

- Status: accepted
- Date: 2026-08-23
- Amended by: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (the closure is the compiler and first-party tools; a small
  foreign substrate may remain until replacing it creates value)

## Problem
The first Wizzy implementation needs a host language.

## Decision
Stage 0 (lexer → parser → typed AST → tree-walking interpreter, later the bytecode VM) is
written in **Rust**. Rust is an implementation tool, not Wizzy's conceptual foundation.
The low-level runtime (green-thread scheduler, RC primitives) may remain Rust
indefinitely; self-hosting means the compiler, not zero Rust.

## Rationale
Memory-safe systems language with excellent enum/pattern-matching ergonomics for compiler
work, first-class Wasm story, and mature parsing/IR crates. Alternatives (OCaml — great
for compilers but weaker runtime/Wasm path; Zig/C++ — safety tax) don't beat it for this
team and target set.

## Revisit if
Never for stage 0. The self-hosting milestone supersedes it naturally (ADR-0016 gates).
