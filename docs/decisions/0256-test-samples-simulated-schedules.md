# ADR-0256: Test samples simulated schedules by seed

- Status: accepted
- Date: 2026-12-28
- Extends: [ADR-0030](0030-deterministic-simulation.md) and [ADR-0083](0083-one-runtime-driver.md)

## Problem

The scheduler can run a program under seeded PCT strategies and replay its decisions, but a programmer cannot request those runs with `wzi test`. A concurrency test only sees the production driver's order unless it is placed in the compiler corpus.

## Program

[The two-task test](../../examples/site/concurrency.wzi) joins children inside a scope. Running it under sampled schedules exercises the same assertions when either child runs first.

## Decision

`wzi test --schedules N` runs each selected test against a simulated host under N PCT schedules at depth three. `--seed S` selects the first schedule seed, and subsequent seeds advance by one. A FIFO simulated run at each seed estimates the number of scheduling decisions for that seed. The PCT priorities apply only through that decision horizon. Later decisions use FIFO, so a yielding task cannot prevent a runnable canceller from making FIFO progress after exploration ends. The ordinary seeded simulation uses the same rule with its fixed 10,001-choice horizon. Each sampled run is replayed with its recorded decisions and effects. A failed assertion, runtime failure or divergent replay fails the command and prints its seed. `--simulation FILE` supplies the same JSON world used by the fault matrix. The ordinary test launch still checks the combined authority of its selected tests before execution. The flag excludes coverage and the fault matrix, which produce different reports.

## Rejected

- Repeating the production driver cannot vary the scheduler's decisions reproducibly.
- Calling the compiler corpus's schedule sweep from the CLI would couple a user command to test fixtures, native compilation and the reference oracle.

## Interactions

The existing scheduler and effect trace define the sampled and replayed execution. Simulated capabilities answer host requests from the supplied world. The language's output under different schedules remains unspecified. Test failure is judged per sampled run, without demanding identical output across seeds. Authority admission, memory and call depth apply to every run. Native code and package formats do not change.

## Migration status

This is an additive command option before the Foundation Baseline. Existing `wzi test` output and behavior are unchanged.

## Acceptance

The `wzi` CLI check runs the two-task program with two schedules, verifies a failed scheduled test names its seed, and verifies a replayed seed gives the same result. The focused test command and the compiler and host checks pass.

## Rationale

PCT reaches scheduling choices with a bounded number of runs and already has a compiler corpus implementation. The simulated driver provides one reproducible source of scheduling, time and effects. Reporting a seed makes a failure directly repeatable.

## Revisit if

A failing concurrency program cannot be reproduced from its reported seed and supplied simulation world, or an exhaustive strategy is needed for a small program's full state space.
