# ADR-0222: A bound requirement call indexes its conformance

- Status: accepted
- Date: 2026-11-21
- Amends: [ADR-0153](0153-dictionary-calls-declare-their-erased-ownership-abi.md) (a requirement
  call in generic code is one `Callee::Bound` call that selects one of its declarations at run time,
  not a chain of tests over every conformance)

## Problem

A call of an interface requirement through a bound compiled to a test of the dictionary's
conformance against every conformance of the interface in the program, each followed by its own
`Callee::Dictionary` call. The k-th conformance paid three dispatches per earlier one, and code size
grew as call sites times conformances. The `interfaces` benchmark spent 3,000,000 of 16,500,682
instructions there with three conformances; a compiler written in Wizzy, with dozens of conformances
of `Eq` and `Display`, would pay tens of dispatches per generic call and be written to avoid
generics.

## Decision

`Callee::Bound(dictionary, index)` names the dictionary register and an entry of
`Program.bound_calls`: the erased parameters every implementation takes (ADR-0153's classification,
unchanged) and, for each conformance of the interface in declaration order, the
`Program.dictionary_calls` entry ADR-0153 already declares for it. `Program.conformance_slots` gives
each conformance its position among its interface's conformances. At run time the VM reads the
dictionary's conformance, takes that position's declaration, copies the conformance's own
dictionaries into the registers after the arguments, and makes that declaration's call: one
instruction, as a vtable or a Swift witness table gives.

The validator checks the erased parameters against the window as before, each arm's declaration as
ADR-0153 does, that every arm takes the erased parameters followed by counted by-value dictionaries,
that the widest arm's window fits the frame, and the writeback order. Selection stays a trusted typed
producer fact. The native tier does not lower `Callee::Bound`; a body that makes one runs on the VM.
Portable v1 refuses it as it refuses `Callee::Dictionary`.

## Rejected

- Monomorphizing generic code in the VM: it removes dispatch entirely, but multiplies code size and
  compile time and is the larger decision ADR-0012 reserves; this one is a call-level change only.
- A jump table instruction over the existing arms: every control-flow analysis would gain a
  many-successor instruction for no gain over one call.

## Interactions

The dispatched instruction count of a bound call is one plus its argument set-up, whatever the
number of conformances, and the bytecode is O(call sites). Reference counts are unchanged: the
dictionary's own dictionaries are copied as the per-arm loads copied them. When WIR-M's image
(ADR-0214) carries bytecode, it encodes the new callee and both tables under its version rule.
