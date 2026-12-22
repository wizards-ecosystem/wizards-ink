# ADR-0153: Dictionary calls declare their erased ownership ABI

- Status: accepted; implemented and tested at ADR-0145 step 5
- Date: 2026-10-09
- Extends: [ADR-0145](0145-wir-m-states-every-move.md) sections 4 and 5, for interface dispatch across erased parameter types
- Reaffirms: [ADR-0133](0133-an-interface-is-conformed-to-explicitly.md) explicit conformance and ADR-0145's independent transfer and cleanup validation
- Amended on 2026-12-22 by the note at the end: every call takes a linear value that can hold no
  resource where the callee counts

## Problem

A generic caller treats an unknown type without a `Copy` bound as potentially linear.
An interface dictionary can select an implementation whose concrete parameter is an
`Int` or a counted value. Comparing the caller's conservative ownership class directly
with that concrete parameter rejects an accepted program. Downgrading the caller before
the call would conceal its cleanup obligation if dispatch fails.

## Program

The accepted [interface dispatch fixture](https://github.com/wizards-ecosystem/wizards-ink/blob/1ccfc9136/crates/wizc/tests/fixtures/embedded/programs/interfaces/an_interface_bound_dispatches_on_every_backend-01.wzi)
defines `Double` for both `Int` and `String`, then calls it through:

```wzi
fn quadruple<T: Double>(value: T) -> T {
    value.double().double()
}
```

The caller must transfer each potentially linear `T`. The selected implementation
independently declares a scalar or counted parameter. The stage-5 corpus run exposed
this mismatch before and after ownership optimization. The fixture remains an
acceptance input.

## Decision

An interface implementation call uses `Callee::Dictionary(index)`. One
`Program.dictionary_calls` entry owns its concrete function target and ordered erased
parameter declarations. The typed producer substitutes the canonical requirement in
the caller's lexical type context, classifies its parameters there, and appends the
implementation's hidden dictionary parameters as counted by-value parameters. `Call`
transfers the existing argument window. The ownership validator checks its actual
owners against the erased declarations and validates the concrete body separately
against its own declarations. Caller ownership remains unchanged until transfer.
Ordinary `Callee::Fn` compatibility remains unchanged.

Structural validation requires a valid declaration and function target, equal total
parameter arity including hidden witnesses, matching parameter modes, and the exact
ordered `inout` writeback set. The descriptor is the only target channel. Classification
and conformance selection are trusted typed producer facts, as parameter, capture and
result classes already are under ADR-0145. The validator independently derives seating,
moves, copy refusals, holes, cleanup and failed-writeback prefixes; it does not prove
source type substitution or conformance selection.

## Rejected

- Allow linear arguments at every non-linear direct parameter: this would weaken
  unrelated function-call checks.
- Relabel caller slots before dispatch: failure before transfer would lose their
  linear cleanup obligations.
- Reconstruct source types from dictionary tags: bytecode validation would become a
  second source typechecker.
- Derive the declaration from the seated register classes: the call would lack a
  separately declared formal contract against which to check those owners.

## Interactions

Bytecode-size and compiler-cost measurements include the declaration pool and its
parameter vectors. Dispatch adds no payload copy, runtime ownership table or extra
instruction. Effects, authority
and concurrency keep their existing call rules; no lock or suspension boundary changes.
Tooling exposes the explicit callee in bytecode views. Native execution, the VM, the
ownership optimizer and its oracle resolve the same target, retaining native class
checks and fallback ownership. Portable v1 explicitly refuses this callee outside its
closed set. Self-hosting uses the same finite declarations and transfer rules.

## Migration status

This representation correction is `implemented` for ADR-0145 migration step 5 in M1.
Its focused producer, validator and runtime controls are `tested` in the
[WIR-M record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/wirm-plans-2026-09-22.md#2026-10-09-erased-dictionary-call-controls).
Corrected corpus and portable checks, runtime-counter equality and measured
declaration-pool and validator costs are `tested` in
[the final semantic-oracle record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-corrected-stage-5-corpus-and-measured-costs).
The documented revision's integration outcome is retained separately.
Source syntax and accepted interface semantics do not change; pinned source projects
keep their meanings. Bytecode consumers must handle the explicit callee before accepting
it. The earlier stage-4 qualification remains evidence for its original revision.

## Acceptance

- Account for all 1,505 retained corpus contexts, including intended syntax, checking
  and loader refusals. Every source expected to compile must validate before and after
  optimization. An existing-law source-admission correction retains its original source
  as a rejection fixture and records its lawful counterpart separately.
- Preserve the 59 portable artifact bytes and their decode/re-encode identities, and
  the ordinary-call refusal assertions.
- Pair scalar, counted and nominal linear implementations, hidden witnesses, generic
  results and `inout` forwarding with malformed declaration indices, targets, arities,
  modes and classes. Refuse a linear copy, missing active owner and stale delivery prefix.
- Success, panic, cancellation and guest-depth refusal preserve exactly-once cleanup,
  restored writeback prefixes, and primary and suppressed failures across VM and native
  execution.
- Keep ADR-0145's original runtime outcome comparisons and no-increase retain, COW and
  allocation gates on the seven retained workloads. Record instruction, declaration-pool,
  plan, compiler-time and validator-state costs at the actual corrected revision. This
  record creates no exception to those gates or to the full integration checks.

## Rationale

The erased signature describes the boundary the accepted program crosses. Keeping it
beside its single target preserves conservative caller ownership without asking the
independent validator to recover source types. The trusted boundary is explicit;
operational transfer and disposition remain independently checked.

## Revisit if

Dictionary dispatch needs a different runtime calling convention, portable export
admits it, or a future typed bytecode can validate the erased-to-concrete classification
without reconstructing source typing.

**Amended 2026-12-22 by this note.** The first rejected alternative, linear arguments at a parameter
that is not linear, is taken at every call for one class of value. When it was rejected, the linear
class covered every value that might be a resource, so such a call could lose a `close`. The class has
since been split: `Resource` is a value whose type can hold a resource, and `Linear` is one whose type
cannot. A `resource T` value is `Linear` when its instance is a channel, a function value or a type that
holds one ([ADR-0209](0209-observable-cleanup-is-lexical.md)). An instance calls the implementation of a
bound directly, so this accepted program was refused as malformed:

```wzi
interface Report { fn report(value: Self) -> Int }
struct Line { messages: Channel<Int> }
conform Line to Report { fn report(value: Line) -> Int { 1 } }
fn passed<resource T: Report>(value: T) -> Int { value.report() }
```

An argument, a place lent `inout` and a default argument's result may therefore go from `Linear` to
`Counted`. The caller gives its whole value away, so the callee's count is the only one and its release
is the close. A `Resource` value is still refused there, and so is copying a `Linear` one. The class
an image states for a value stays a trusted fact, as above.

Declaring the caller's class beside each such call, as a dictionary call does, was the alternative. It
needs a declaration at bound calls, at `ConvertsTo` conversions and at defaults in both compilers, and
it checks nothing more.
