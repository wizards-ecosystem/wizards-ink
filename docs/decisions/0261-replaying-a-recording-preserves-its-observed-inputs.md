# ADR-0261: Replaying a recording preserves its observed inputs

- Status: accepted
- Date: 2026-12-29
- Amends: [ADR-0260](0260-direct-host-observations-replay-at-their-effect-index.md)

## Problem

Recording a successful replay loses the file and clock answers it used. A second replay
therefore reads the simulated world. An ordinary random draw also makes an otherwise
replayable production run unavailable. The two drivers initialize their random streams
differently, so the seed alone cannot supply that answer.

## Program

[The capability example](../../examples/v0.3/narrowed_ambient.wzi) reads the clock and
draws a number with `random.int`. A caller investigating a recorded run can take
another recording during replay.

## Decision

A recording made during production replay keeps the private answers it has consumed,
at their original event indices. It carries no future answers. Ordinary random draws
use the same typed record as clock readings. A missing or misplaced draw diverges
and returns zero. Secret bytes remain outside production recording.

## Rejected

Reconstructing a draw from the seed would make an existing recording depend on the
generator used by the replay driver. Copying all pending answers would turn a valid
prefix into a recording that cannot finish.

## Interactions

The authority checks precede the driver. Task selection keeps its own decisions and
clock observations keep their own event indices. Both engines share the recording
code. The existing opt-in retains one additional word of input per ordinary draw
plus its record. The visible trace and the compiler interfaces stay unchanged.

## Migration status

The private in-memory record has no serialized form. No source migration is needed.

## Acceptance

The production replay test makes a second recording after a file disappears, checks
a prefix independently, and compares the completed recording with the original,
including the draw. A draw in place of a clock reading must diverge.

## Rationale

The effect log in [ADR-0030](0030-deterministic-simulation.md) lets a caller replay
a run as far as its effects agree. The observed inputs are part of that history.

## Revisit if

A recorded input requires a durable representation or a new confidentiality boundary.
