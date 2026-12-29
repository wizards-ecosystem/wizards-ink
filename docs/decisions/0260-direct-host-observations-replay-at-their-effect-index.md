# ADR-0260: Direct host observations replay at their effect index

- Status: accepted
- Date: 2026-12-29
- Amends: [ADR-0255](0255-recorded-host-reads-are-private-typed-answers.md)

## Problem

Adding an existence check to a recorded read makes the whole recording unavailable.
The driver can answer the read after the file disappears but loses the branch that chose it.

## Program

[The cache example](../../examples/site/authority.wzi) branches on `fs.exists`.
[The terminal example](../../crates/wizc/tests/programs/stdio/a_stream_is_a_terminal_only_where_the_host_says_so.wzi)
branches on the stream. [The clock example](../../examples/v0.3/narrowed_ambient.wzi)
reads a monotonic time. All three observations can change between executions.

## Decision

The opt-in production recording holds the existence result with its exact path, terminal
status with its stream, and each wall or monotonic clock reading with its clock kind.
Replay consumes the next typed observation only at its original effect index and for
the same request. A mismatch marks divergence and returns an error, false or zero
according to the result type. No host query supplies a missing answer.

## Rejected

Parsing text would couple replay to the display format. Seeding the simulated world with
one value for each path or clock would lose changes between observations.

## Interactions

Scheduling still has its own recorded decisions. A clock answer reports what the program
read and does not advance simulated timers. The same authority checks precede each operation.
Arguments, environment, secrets, external calls, file handles and asynchronous completions
remain outside this recording. Ordinary tracing stores no private answers. Both engines
share the driver and the compiler and tools keep their interfaces.

## Migration status

The recording is private and in memory. No source, package, bytecode or tool protocol changes.

## Acceptance

The production read replay check removes a file and repeats the existence, content,
directory, terminal and clock observations. Changing the path or clock kind must cause
divergence. An unsupported effect must still prevent recording.

## Rationale

A direct observation returns one owned value at the call site. Its request and position
suffice to reproduce it even when two reads of the same kind return different values.

## Revisit if

A replay needs the ordering of asynchronous completions or the contents of the environment.
