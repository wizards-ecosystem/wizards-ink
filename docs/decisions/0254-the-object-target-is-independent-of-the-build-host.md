# ADR-0254: The object target is independent of the build host

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0230](0230-native-code-is-built-ahead-of-time-and-runs-only-what-it-compiled.md) item 6

## Problem

The [macOS Arm run](https://github.com/wizards-ecosystem/wizards-ink/actions/runs/52451811175)
could execute native code but failed all three object tests with "Support for this target is
disabled". Cranelift selected the instruction set of the build host. The two Linux object
targets both need its x86 backend.

## Program

[The object checks](../../crates/wizgen/tests/object.rs) compile a scheduled program, reject
an unbounded conversion and compare two builds of a scalar program for the Linux musl target.

## Decision

The dependency budget for `wizgen` includes a direct edge to the same `cranelift-codegen`
package that `cranelift` uses. Request its `x86` feature explicitly. The host JIT keeps its
native backend.

## Rejected

Skipping object tests on Arm would leave an advertised code generation path broken.
Enabling every backend would compile targets no object writer selects.

## Interactions

The dependency audit checks that the two edges resolve to one package. The executable runtime,
portable runtime, image format and supported archive targets stay as defined in ADR-0230 and
[ADR-0244](0244-the-first-preview-offers-x86-64-linux-only.md).

## Migration status

No source or image migration.

## Acceptance

The three object checks pass on Arm and x86-64 hosts. The dependency gate accepts one copy
of Cranelift's code generator and rejects a separate version.

## Rationale

The umbrella crate exposes the code generator but does not forward its instruction-set
features. Naming the existing package lets Cargo unify those features.

## Revisit if

Cranelift forwards target selection through its umbrella crate or Wizzy adds an object target
with a different instruction set.
