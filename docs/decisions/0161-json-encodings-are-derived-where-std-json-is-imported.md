# ADR-0161: JSON encodings are derived where `std.json` is imported

- Status: accepted; implemented with ADR-0159
- Date: 2026-10-17
- Amends: [ADR-0027](0027-serialization.md), its rule that derivation is structural and
  automatic, and [ADR-0159](0159-json-preserves-optional-states.md), its private codec
  derivation
- Amended by: [ADR-0229](0229-generated-wrappers-are-trees-with-names-no-program-can-write.md) (a codec is built as tree nodes, never as text)

## Problem

ADR-0027 says a type has `Json` exactly when everything it is built from has it, and
ADR-0159 makes the codecs private derivations through checked ordinary calls. Deriving a
codec means lowering generated Wizzy source for every struct and enum, in a text region
after the module's own text so every derived node keeps a unique span. Done for every type
in every program, that work is paid by programs that never mention JSON: on a module with
one struct and one enum and no import, analysis work was 62,444 units and storage 701,018
bytes before the rule below, and 8,115 and 84,677 after it, with the whole check falling
from 952,417 to 843,550 units of work. The scale gate measures programs that never import
`std.json`, so an unconditional derivation would move Tier A for nothing.

## Program

[examples/v0.3/config_loader.wzi](../../examples/v0.3/config_loader.wzi) imports `std.json`
and reads a configuration into its own structs; the crucible fixture
`a_program_without_std_json_derives_nothing` in
[`crates/wizc/tests/traits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/traits.rs) is the same shapes
without the import and pins the bill above.

## Decision

A struct or enum has a JSON encoding exactly when every part it is built from has one
and it is declared in a module that imports `std.json`. Lowering records the import and
generates the module's codec blocks only then; a module without the import lowers no codec
source and pays nothing beyond the import comparison. A type from a module without the
import has no encoding, and `missing-bound` names that module and the rule, so a program
that needs a library type encoded imports `std.json` in the module that declares the type.
Everything else ADR-0027 and ADR-0159 say stands: the structural rule over parts, one
encoding per type, external names, unknown fields ignored, missing optional fields read as
`None`.

## Rejected

- **Deriving everywhere, unconditionally.** Every program pays the cost of a feature it
  does not use, and the scale gate measures the wrong thing.
- **Deriving on demand when a `Json` bound reaches a type.** Obligations are known in the
  whole-program check, after every module has lowered; deriving then would need a second
  lowering phase that adds items to a published module record, which the compiler-owned
  spine ([ADR-0143](0143-the-compiler-owns-its-incremental-state.md)) does not permit.
- **A program-level rule, deriving everywhere once any module imports `std.json`.**
  Lowering is per module and runs before the import graph is complete, so the rule would
  need the loader to pre-scan every source; it may still come later through the loader if
  a real program needs it, and would widen this rule rather than contradict it.

## Interactions

- **Memory, effects, authority, concurrency:** none; codecs are ordinary checked calls.
- **Tooling:** `missing-bound` names the declaring module; `wzi effects`,
  `explain-memory`, docgen and the API views hide derived functions as they hide the
  prelude; rename and the position index skip derived spans.
- **Native and component boundaries:** none.
- **Self-hosting:** the rehearsal's declarations import `std.json` where they need codecs.

## Migration status

M1, pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No shipped
program encoded JSON before this rule, so nothing migrates.

## Acceptance

`a_program_without_std_json_derives_nothing` pins the no-import bill and the two derived
codecs of the importing variant; the refusal fixtures `-15` and `-16` of the crucible
test name the module without the import; `lower::derive::tests` covers the flag. All in
[`crates/wizc/tests/traits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/traits.rs) and the lowering unit
tests.

## Rationale

The declaring module is the one place that can say a type participates in JSON, and an
import is the ordinary way a module says what it uses. The rule costs one line in the
module that owns the type and keeps every other program's bill unchanged.

## Revisit if

An accepted program needs a type encoded that is declared in a module it cannot change.
The remedy is the program-level rule through the loader, recorded as an amendment with
its measured cost, not a return to unconditional derivation.
