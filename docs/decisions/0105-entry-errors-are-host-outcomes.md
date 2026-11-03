# ADR-0105: Entry Errors Are Host Outcomes

- Status: accepted
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (deterministic-scope ownership is no longer a consumer)
- Date: 2026-08-30
- Amends: [ADR-0083](0083-one-runtime-driver.md)

## Problem

ADR-0083 mapped `Err(error)` returned by `main` to a runtime-driver stderr write and an
`exit(1)` request. A function with a bare, authority-free signature could therefore cause
`io` and `proc` operations solely through its return value. Capture summaries, capability
reports, `--deny`, deterministic-scope ownership, and replay all missed those implicit
requests.

Requiring `uses io, proc` on every Result-returning entry would make the source function's
summary false when it is called as an ordinary function: returning an `Err` value does not
write or terminate. The process mapping happens only after the root call has returned.

## Decision

**A Result-returning entry produces a host outcome; it does not perform hidden guest
operations.**

- Root `Ok(())` produces process code 0.
- Root `Err(error)` produces code 1 and a separately identified entry-error text obtained
  through `E: Show`.
- The production frontend writes that text to host stderr and returns status 1. Embedders
  receive it as data. Simulation records it in `RunOutcome`, not in the guest
  runtime-driver stderr or exit-request trace.
- Explicit `io.eprint` and `exit` are unchanged. They cross `RuntimeDriver`, require their
  nominal `uses` authorities, participate in deterministic ownership, and are replayed.

`RunOutcome` keeps entry errors separate from runtime failures. A returned recoverable
error is not a panic, and it has no suppressed cleanup failures. The root call has already
completed ordinary structural cleanup before its value is mapped to the host outcome.

## Rationale

The guest/host boundary is after `main` returns. Turning a value into a platform exit
status is frontend policy in the same way that converting `RunOutcome.code` into Rust's
`ExitCode` is frontend policy. It is not authority exercised by the guest program.

This preserves the ergonomic `Result` entry without adding an exception to the effect
system. A bare signature remains authority-free everywhere it is called, capability
attenuation remains exhaustive over actual driver requests, and replay traces contain only
operations the guest performed.

Keeping the rendered entry error in a distinct field preserves the semantic distinction
between recoverable failure and panic while letting library convenience runners return the
same useful error text as the CLI.

## Revisit if

The language gains a first-class host-entry interface whose process mapping is supplied by
guest code. That adapter is an ordinary authority-bearing function; it does not restore
implicit driver requests to a returned value.
