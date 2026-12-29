# ADR-0264: Direct writes replay without writing again

- Status: accepted
- Date: 2026-12-29
- Amends: [ADR-0255](0255-recorded-host-reads-are-private-typed-answers.md) and
  [ADR-0260](0260-direct-host-observations-replay-at-their-effect-index.md)

## Problem

The production driver returns no recording for a program that saves a file
and reads it back. A byte count cannot distinguish two different writes of
the same length.

## Program

The [effect example](../spec/13-effects.md) reads a file and writes text to
the same path. Reversing the order in a program that prints the number of
bytes it read reproduced the missing recording.

## Decision

For direct text and byte writes, the opt-in recording keeps the operation,
path, exact submitted value and host outcome privately at the effect index.
Replay requires all three request fields to match, then returns the recorded
success or error. A different request diverges. Replay issues no write to the
host or simulated filesystem. A later read consumes its own recorded answer.

## Rejected

Applying the write again risks changing a real file. Treating the simulated
file map as the result assumes a successful write and ignores external changes
before the read.

## Interactions

`ProductionDriver::recording_reads()` retains the submitted bytes in memory
for the lifetime of the recording. The visible trace still shows the path,
size and outcome. Ordinary tracing and scripted fault simulations are unchanged.
The same capability checks precede the call. Handle operations, networks and
secrets remain outside this recording. There is no CLI or on-disk format.

## Migration status

This changes which production runs can return a recording before the Foundation
Baseline. It changes no source, image or package format.

## Acceptance

Replay both writes after removing the directory, including a failed operation.
Reject a different value of equal length. The recorded payload stays out of
debug output and no file is recreated.

## Rationale

The typed answer and request comparison use the same ordering as the direct
reads in ADR-0260. The filesystem at replay time cannot establish what the host
accepted during the original run.

## Revisit if

A replay must support directory handles or resume live execution after a prefix.
