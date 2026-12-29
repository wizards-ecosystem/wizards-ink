# ADR-0255: Recorded host reads are private typed answers

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0030](0030-deterministic-simulation.md), [ADR-0083](0083-one-runtime-driver.md)

## Problem

The visible effect trace is text. It cannot reliably answer a host read during replay, and rendering a file or environment value into it can disclose private data. A production run currently has no recording that supplies its read results to the simulated driver.

## Program

[The file reader](../../examples/v0.1/read_file.wzi) uses `fs.read_text` and prints the names it read. Replay after the file changes must receive the recorded text, or report a divergence.

## Decision

An explicit `ProductionDriver::recording_reads()` opt-in captures typed direct file text, byte and directory read answers in memory alongside the human effect trace. A recording is available only if all its effects have supported replay semantics: those reads, scheduler decisions and explicit output events. The visible trace reports read status and size, not contents; production environment values and arguments are redacted or counted. A replay consumes an answer only for the same read operation and path at the same effect index, and refuses a missing or mismatched answer. Ordinary `.traced()` runs retain only the human trace. No public serialized format or command line interface is added.

## Rejected

- Parsing the rendered effect text loses answer types and requires sensitive file contents in a user-facing log.
- Capturing answers in every traced production run retains private data and grows memory for diagnostics that do not need replay.

## Interactions

Memory retains answers only for an explicit recording run. Effects and authority still pass through the same runtime driver; the recorded answer never grants a new capability. Concurrency records the chosen runnable task only for recording runs. Tooling exposes no recording command. Native and component calls, generic handle-based file operations, environment, time, process, network, asynchronous completion and secrets make production recording unavailable until each has a safe typed answer. Self-hosting and the language surface do not change.

## Migration status

This runtime addition lands before the Foundation Baseline. Pinned source, images and ordinary traced runs keep their behavior. Human read traces now omit answer contents.

## Acceptance

`recording_tests::production_reads_replay_after_the_host_files_disappear` reads text, bytes and directory names from the production driver, removes the files, replays through the simulated driver, checks the private answer is absent from debug output, and rejects mismatched or unsupported effects.

## Rationale

A private typed record is sufficient to answer supported reads exactly while the human trace remains useful for locating divergence. Refusing unsupported effects prevents an incomplete production recording from claiming replayability.

## Revisit if

A supported read cannot replay after its host source changes, or another host capability needs production replay with a typed private answer and a defined refusal rule.
