# ADR-0182: `scope deterministic` leaves the language

- Status: accepted
- Date: 2026-11-02
- Supersedes: [ADR-0088](0088-deterministic-scopes-count-owners-by-task.md), and in part
  [ADR-0031](0031-liveness.md) §4 and
  [ADR-0083](0083-one-runtime-driver.md) (the scope form and its discipline; the runtime
  driver stands)
- Amends: [ADR-0030](0030-deterministic-simulation.md),
  [ADR-0056](0056-reserved-ledger.md), and every record that names the form as a place a
  feature is refused

## Problem

`scope deterministic { ... }` promised that a scope's result and observable effect sequence
are the same under every schedule. The owner asked whether the long-term language needs it.
It needs the guarantee, not this construct, and the guarantee has no reader yet.

Today's scheduler runs one task at a time from a first-in, first-out queue, so a plain
`scope` already repeats given the same external events. The promise only matters once tasks
run in parallel, which is multicore scheduling (G-093, M6). What the form cost in the
meantime, counted at the removal's base commit:

- The analysis was 14,596 lines of checker, 19,831 with its unit tests, larger than the
  linearity and effect checkers together. `Channel` is one freely copied handle, so proving
  one sender and one receiver meant tracing channel identity through locals, parameters,
  returns, loops, recursion and aggregates.
- No program in the acceptance corpus, the LeetCode solutions, the self-hosted sources or
  the benchmarks wrote it. Its users were 147 compiler fixtures and 3 audit probes.
- Programs that never wrote it paid for it. With the walk turned off, 7 sampled programs
  checked with 11 to 14 percent less work and 19 to 21 percent less storage, measured on the
  laptop runner on 2026-11-02. A program with errors skipped the walk, so it paid nothing.
- Its limits leaked into the specification: eight loop turns, eight recursive walks, 16,384
  walks in a scope and 4,096 steps through a type were all rules a programmer could hit.
- Its contract was `specified` by a Core proposition, never `argued` or `mechanized`, and it
  covered only successful runs.

## Program

The two senders below printed `1` under a plain `scope` on today's scheduler, and were
refused `nondeterministic-channel` under the removed form. That refusal is the form's whole
effect on a program with no time or randomness in it: the same program, on the same
scheduler, repeats either way. No program in the corpus needed the refusal.

```wzi
fn produce(ch: Channel<Int>, n: Int) {
    ch.send(n)
}

fn main() uses io {
    let ch: Channel<Int> = channel(2)
    scope {
        let first = spawn produce(ch, 1)
        let second = spawn produce(ch, 2)
        first.join()
        second.join()
    }
    print("{ch.receive() ?? 0}")
}
```

## Decision

`scope deterministic` is removed, and `deterministic` stops being a keyword: it is an
ordinary name. A program that wrote the form now gets a parse error at the name after
`scope`. The ten `deterministic-*` and `nondeterministic-*` diagnostics and their
explanations go with it, as do the checker, its per-definition reuse results, its counters
and the inventory column.

These stay, untouched:

- Simulation and replay: [ADR-0030](0030-deterministic-simulation.md), `SimulationDriver`,
  `wzi test --seed`, `--simulation` and the fault matrix.
- The seeded test scheduler and every scheduler strategy behind the one driver.
- The effect system's behavior facets, including `nondeterministic` on `random`. `wzi`
  hover, `wzi effects`, the generated inventory and rename's equivalence check read them,
  and query eligibility is designed to.
- Race freedom, T5, which rests on value semantics and task ownership, not on this form. It
  stays `specified`.

Today's promise is restated in [spec/11](../spec/11-concurrency.md#preemption): the current
scheduler repeats given the same external events, this is not a language guarantee, and a
program has no way to ask for the same result under a different schedule.

### What M6 decides

ROADMAP row G-093 carries a decision point: whether a program can ask for schedule
independence under multicore, and how. A sketch of what M6 could start from, unbuilt and
unproved: tasks that use no channels and no nondeterministic effect should already be
independent of the schedule, by value semantics and effects, and a pipeline could get Kahn's
one-sender, one-receiver rule from channel ends owned as resources, which needs no
whole-program identity tracing. Neither is decided here.

## Rejected

- **Keep the form and skip the walk when no scope uses it.** This removes the cost for
  programs that never write it, and keeps the rest: the lines, the leaked limits, a surface
  no program uses, and a contract that every later concurrency feature must extend.
- **Freeze it where it is.** A guarantee nothing exercises rots, and it would still block the
  simpler designs above by being the documented answer.

## Interactions

- **Effects.** Behavior facets are unchanged. `nondeterministic` remains on `random`, and
  `terminate` on `exit`. Their readers are hover, `wzi effects`, the generated inventory and
  rename's equivalence check, and query eligibility is designed to read them.
- **Simulation and replay.** Unchanged. They never depended on the form.
- **Actors and `Shared<T>`.** [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)
  named this form as where an order-dependent program asks for its order at M6. Until G-093's
  decision point closes, such a program has no such request, and that change of output
  ordering stands as ADR-0135 states it.
- **Secrets.** [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) loses one refusal.
  Its simulation and replay rules stand.
- **Tooling.** The inventory loses its column, `wzi explain` loses ten entries, and the
  retention report loses five owner dimensions.
- **Channels.** A later accepted row for a fresh channel kept in an outer list, with its spec
  sentence, is cancelled. It never landed.

## Migration status

A deliberate behavior change. A program using the form stops parsing, and a program with
`let deterministic = 1` now compiles. No corpus program is affected and nothing has shipped,
so no migration epoch applies
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

`let deterministic = 1` parses and checks, `scope deterministic { }` does not parse, and no
diagnostic, explanation, inventory column or specification section names the form. The
simulation, replay and seeded schedule tests in `crates/wizc/tests/determinism.rs` pass
unchanged in purpose.

## Rationale

The analysis existed because `Channel` is one freely copied handle. Removing the handle's
freedom, if M6 needs it, is a simpler route than tracing it, and re-adding a form is
additive, so the cheap time to remove this one is before anyone writes it. Public work on
the question:

- Kahn's 1974 process networks: blocking reads over FIFO channels with one reader and one
  writer give one result whatever the timing. Kahn, "The semantics of a simple language for
  parallel programming", IFIP 1974, as surveyed in
  [Kahn process networks](https://en.wikipedia.org/wiki/Kahn_process_networks).
- [TigerBeetle's VOPR](https://docs.tigerbeetle.com/about/vopr): a seed and a commit replay
  a whole simulated failure. The value comes from owning the schedule from outside the
  program, as ADR-0030 does.
- [Go's `testing/synctest`](https://pkg.go.dev/testing/synctest): a bubble with a fake clock
  that advances when every goroutine is durably blocked. It is a test facility, and it does
  not claim a deterministic schedule.
- [AWS Shuttle](https://github.com/awslabs/shuttle): a library takes over scheduling and
  explores schedules at random. It says itself that it is not sound: a passing test does not
  prove the code correct. Testing finds schedule bugs with no language construct.
- [LVish](https://hackage.haskell.org/package/lvish-1.0) and
  [Freeze after writing](https://www.cl.cam.ac.uk/~nk480/lvish-popl.pdf) (POPL 2014):
  determinism as a property of the shared data's operations, which stays on the shelf for a
  future `Shared` or merge-variant design.

## Revisit if

A program in the M6 evaluation needs one result under every schedule and cannot get it from
the mechanisms G-093's decision point settles. Re-adding a form is additive.
