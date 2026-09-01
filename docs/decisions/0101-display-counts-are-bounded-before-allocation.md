# ADR-0101: Display Counts Are Bounded Before Allocation

- Status: accepted
- Date: 2026-08-30
- Amends: [ADR-0006](0006-string-interpolation.md),
  [ADR-0094](0094-the-evidence-gated-collection-surface-lands.md)

## Problem

Two compact source expressions could ask the host allocator for essentially arbitrary
memory. Format widths and precisions parsed through `u32`, so a ten-digit spec reached
infallible padding and float-format allocations. `String.repeat` passed an `Int` count
straight to Rust's `str::repeat`, whose capacity arithmetic panics on overflow. A guest
program could therefore cause a Rust panic or allocation abort instead of a Wizzy panic.

This is distinct from a program gradually exhausting memory by constructing data. These
operations encode the requested output size in one integer and can validate it before doing
any work.

## Decision

**Format `width` and `precision` are bounded at 65,535.** The bound is inclusive and is
checked while lowering the literal format spec. A larger value is `bad-format-spec`; no
backend receives it. `FormatSpec` remains a validated compiler representation, and the
runtime formatter is crate-private.

**String repetition checks byte multiplication and reserves fallibly before copying.** A
negative count keeps its existing Wizzy panic. A positive count that cannot fit the target
or whose result cannot be represented or reserved panics with
`repeat result is too large`. Once reservation succeeds, copying cannot trigger a capacity
growth, and a doubling copy avoids count-proportional control overhead.

The behavior and message are shared by the tree walker, bytecode VM, and native fallback.

## Rationale

Width and precision are presentation metadata. 65,535 is already far beyond a human-facing
field while giving the representation an exact, portable 16-bit ceiling and keeping even a
maximal valid padding request modest. Letting the host's pointer width or available memory
choose the language result would make the same program backend- and machine-dependent.

Using `catch_unwind` was rejected: allocation failure may abort rather than unwind, and a
host panic is not a guest error channel. Reserving after copying was rejected because it is
too late to make capacity overflow harmless. A blanket per-process memory quota is a
separate embedding policy; this record removes size bombs intrinsic to these two operations
without pretending ordinary allocation can never exhaust a host.

## Revisit if

Real formatting evidence needs a field or precision above 65,535. A configurable execution
memory budget may later impose a lower per-embedding ceiling, but it does not raise this
portable language maximum or replace checked repetition arithmetic.
