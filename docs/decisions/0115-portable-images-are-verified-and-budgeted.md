# ADR-0115: Portable Images Are Verified and Budgeted

- Status: accepted
- Extended by: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (host guest-depth outcome only; image format, validation and other budgets stand)
- Extended by: [ADR-0145](0145-wir-m-states-every-move.md) (the artifact-version decision: version 1 is unchanged, and the first image needing aggregates, closures, resources or `inout` is major 2)
- Date: 2026-08-30
- Extends: [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)

## Problem

A bytecode decoder can prove indices and lengths while still admitting a program that
reads an uninitialized register, passes a string where an integer is required, returns a
value with the wrong type, or performs console output before reaching one of those faults.
Per-section count limits also do not bound validation expansion, recursive register
storage, or a valid infinite loop.

The first artifact draft also named an effects ABI without carrying a checkable platform
import contract. Treating a nominal effect name as authority would contradict the
capability boundary; omitting requirements entirely would leave a target launcher unable
to inspect the operations an image can request.

## Decision

**A portable image is a canonical, typed, verified value, and every execution has explicit
resource budgets.**

- Each body serializes its monomorphic scalar parameter and result types. Version 1
  refuses generic signatures and synthesized default-argument bodies until they have a
  representation the verifier can check.
- Image construction performs bounded control-flow dataflow over initialization and the
  four version-1 value types. It checks branches, moves, calls, builtin arguments, and
  returns before the image can be encoded or executed. Validation allocation failure is a
  typed refusal.
- Strings are strictly byte-ordered, unique, and used. Body zero is the entry; every body
  is present once in breadth-first call discovery order. Alternate pool order, duplicate
  strings, and unreachable bodies are invalid encodings rather than additional canonical
  forms.
- The field governed by `wizzy.effects-v1` is a closed platform-import bit set. Version 1
  has bits for standard output and diagnostic output. The decoder recomputes the set from
  the image and rejects understatement, overstatement, and unknown bits. Panic remains
  internal. Imports are requirements only: the launcher supplies authority independently.
- Artifact bytes, aggregate instruction storage, image-wide validation state, validation
  transfers, live registers, call frames, platform-output bytes, and executed instructions
  are bounded. The runtime exposes configurable execution limits; the detached runner uses
  the documented default profile. Platform adapters remain responsible for callback
  latency and target-specific backpressure.
- Runtime-owned growth uses fallible allocation. An allocator refusal is reported as a
  decode, validation, or execution error instead of relying on a later allocation abort.

## Rationale

The artifact is the hostile-input boundary of every future target adapter. Proving only
that an opcode can be decoded moves malformed-state discovery into the part of execution
that can already invoke the platform. A small typed verifier closes that gap without
embedding the source checker or compiler.

Canonical graph and pool layout make a byte digest identify one program image. Exact
import metadata is useful for admission and signing while remaining separate from the
adapter capabilities that authorize an operation. Fuel and aggregate memory budgets make
even structurally valid hostile programs return control to their host.

## Rejected

- **Trust artifacts because `wizc` is the sole producer.** Files can be corrupted,
  synthesized, or received from a different trust domain; every adapter decodes bytes.
- **Leave initialization and types as runtime traps.** A prior platform operation would
  make malformed bytecode externally observable before refusal.
- **Serialize nominal `uses` paths as capabilities.** Requirements do not confer
  authority, and nominal categories are not the runtime import ABI.
- **Bound only file size and call depth.** Compact instructions can expand into much more
  validation or frame state, and a one-instruction loop needs neither.

## Revisit if

The portable value set becomes polymorphic, a streaming verifier replaces the retained
image, or a target needs a different default execution profile. Changing type or import
encodings requires an explicit artifact-version decision.
