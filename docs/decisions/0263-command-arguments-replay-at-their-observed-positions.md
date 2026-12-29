# ADR-0263: Command arguments replay at their observed positions

- Status: accepted
- Date: 2026-12-29
- Amends: [ADR-0261](0261-replaying-a-recording-preserves-its-observed-inputs.md)

## Problem

Recording the word counter returns no recording. Its file read and output can
replay, but it gets the filename from the command line.

## Program

[Word count](../../examples/v0.1/word_count.wzi) and
[the stock example](../../examples/site/stock.wzi) both select a file with
`env.args()`. A replay needs the original arguments even after that file disappears.

## Decision

A production recording keeps one private copy of the argument vector when the
program reads it. Each read has its own position in the effect log. A replay
answers only a matching observation, returns an empty list on divergence and
never consults the simulated command line for that read. The visible production
event continues to show the count.

## Rejected

- Logging the strings would disclose arguments to readers of the trace.
- Recording the command line at launch would retain data the program never read
  and charge a replay prefix for a later observation.

## Interactions

The argument vector is fixed at launch. The opt-in recording pays for its bytes
once and for one observation per read. The environment and secrets remain
outside production recording. Capability checks, scheduling, the compiler,
tooling and foreign boundaries are unchanged.

## Migration status

The private recording stays in memory. Existing source, ordinary tracing and
simulated runs keep their behavior.

## Acceptance

The production read replay check observes arguments twice, replays a prefix that
ends before either observation and verifies that a different operation diverges.
The word counter must replay after the file is removed.

## Rationale

The split between effect order and private input in
[ADR-0255](0255-recorded-host-reads-are-private-typed-answers.md) applies to a
fixed input that multiple calls borrow.

## Revisit if

A host can change the argument vector during execution.
