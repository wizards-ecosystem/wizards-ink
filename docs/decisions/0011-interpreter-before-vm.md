# ADR-0011: Tree-Walking Interpreter Before Bytecode VM

- Status: accepted
- Date: 2026-08-23

## Problem
The draft contradicted itself on step one: §7/§36 said "bytecode + basic VM"; §46 said
"do NOT implement the full compiler — build a prototype interpreter for the example
corpus". Both cannot be first.

## Decision
§46 wins. v0.1 is a **tree-walking interpreter** over the typed AST, built to run exactly
the `examples/v0.1/` corpus; the bytecode VM is v0.2, behind the same `Value`/`Heap`
abstraction. The runtime question (stack vs register VM) is decided when the VM is
designed, informed by the interpreter's semantics — not before.

## Rationale
The v0.1 goal is validating *semantics and syntax* against real programs (design from
programs inward); a tree-walker is the cheapest honest executor and keeps the memory
placeholder trivially swappable. Optimizing an executor before the language is validated
is backwards.

## Revisit if
Nothing to revisit — the VM is already scheduled; this ADR only fixes the order.
