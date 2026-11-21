# ADR-0185: A host wait is a completion the driver reports

- Status: accepted
- Date: 2026-11-09
- Amended by: [ADR-0202](0202-four-records-follow-the-m2-audit.md)
- Amends: [ADR-0083](0083-one-runtime-driver.md) (the driver gains `submit` and `complete`, and the
  scheduler a `Host` wait)
- Extends: [ADR-0005](0005-colorless-concurrency.md) (a parked task stays the same function), and
  [ADR-0030](0030-deterministic-simulation.md) (simulation replays completions as it replays effects)

## Problem

A task that waits on the host has no way to wait. Production `sleep_ms` blocks the host thread
(`crates/wizc/src/runtime.rs` lines 359-362), so one sleeping task stops every task. The scheduler's
`WaitReason` knows only join, scope, scope failure, channel send and channel receive
(`crates/wizc/src/vm/exec/tasks.rs` lines 80-92), and `park` reports a deadlock whenever no task is
ready (`crates/wizc/src/vm/exec/scheduler.rs` lines 288-291), so a program whose only live task waits
on a pipe is misreported as stuck. [ROADMAP.md](../../ROADMAP.md) names this as a decision point,
"How a parked task waits on a socket, and how the target driver reports readiness or completion while
the simulation driver still replays it", owed to the M2-S4 record "before the first listener".
M2-S2's owned process and pipe primitives "that preserve scheduler progress" need the answer first,
which satisfies the "before the first listener" clause.

ADR-0083's driver is synchronous: every operation returns. A read from a child's stdout cannot return
until the child writes, so the driver contract has to change, and it has to change so that simulation
still replays the result.

## Program

[`examples/v0.3/job_queue.wzi`](../../examples/v0.3/job_queue.wzi) shows tasks and channels that make
progress together. The program this record admits adds a child process whose output two tasks read
while a third task keeps working:

```wzi no-parse
fn drain(source: process.Pipe, label: String, out: Channel<String>) {
    var p = source
    loop {
        let chunk = process.read(&p, 4096).unwrap()
        if chunk.is_empty() { break }
        out.send("{label}: {chunk.len()} bytes")
    }
    close(p)
}

fn tick(out: Channel<String>) {
    for n in 0..3 { out.send("tick {n}") }
}

fn main(caps: Caps) uses io, process {
    let runner = process.runner(caps)
    let cmd = process.Command(exe: "./emit", argv: ["emit", "3"], stdout: Piped, stderr: Piped)
    var child = process.spawn(runner, cmd).unwrap()
    let out: Channel<String> = channel(8)
    scope {
        spawn drain(process.take_stdout(&child).unwrap(), "out", out)
        spawn drain(process.take_stderr(&child).unwrap(), "err", out)
        spawn tick(out)
        // Both reads are parked on the host, and the third task still runs.
    }
    print("child: {process.wait(child).unwrap()}")
}
```

## Decision

**A task that issues a parking host operation parks with `WaitReason::Host(OpId)`, and the driver
reports the operation's completion.** The driver contract gains two calls: `submit(op: HostOp) ->
OpId` and `complete(block: bool) -> Vec<Completion>`. The scheduler drains `complete(false)` once per
turn when its ready queue is not empty, and calls `complete(true)` when the ready queue is empty and a
host operation is outstanding; this replaces the deadlock verdict in `park` for that case only, and a
program with no host operation outstanding and no ready task is a deadlock as before. Timers use the
same contract, so production `sleep_ms` parks the task and stops blocking the thread. **Abandon rule:**
a cancelled or retiring task's outstanding operation is abandoned: structural cleanup closes its handle,
the driver discards the completion when it arrives, and the buffer is driver-owned until then, so the
guest sees `Bytes` only on completion and nothing of the guest is in flight. Partial I/O is the
contract: a read returns at most `max` bytes and an empty `Bytes` is end of file, and a write returns
the count the host accepted. Readiness is a per-platform detail behind one contract: on Unix the driver
drives completions with `poll(2)`; on Windows with overlapped named pipes and
`WaitForMultipleObjects` or completion ports, because anonymous pipes are not waitable. The simulation
driver scripts completions per operation id from its world, records each as a trace event, replays
them, and a scripted fault can shorten, fail or delay a completion, so partial I/O and cancellation at
every point are testable without a real race. The formal core's `[P-DRIVER]` gains `submit` and
`complete`, and `[P-HOST]` states the partial-read and partial-write mapping.

## Rejected

- **Block the host thread per operation and run each parking call on a helper thread.** It keeps the
  driver synchronous and gives up the single deterministic scheduler: completion order becomes thread
  timing, which simulation cannot replay, and cancellation has no point at which a read stops.
- **Readiness polling in guest code (`poll`, `select` on descriptors).** It leaks a platform
  vocabulary into the language and pairs asynchronous and blocking names, which
  [ADR-0005](0005-colorless-concurrency.md) refuses. The guest calls `read`, and the scheduler waits.
- **Async functions or futures for host operations.** They split every function into two colours, the
  exact cost ADR-0005 decided against, for a wait the scheduler already knows how to park.
- **Cancel by dropping the buffer.** A late completion would then write into memory the guest has
  reused. The abandon rule keeps the buffer driver-owned.

## Interactions

- **Memory:** the buffer for a parked read belongs to the driver until completion, so a cancelled task
  never has a buffer in flight. Handles close through structural cleanup, once.
- **Effects:** none. A parking operation carries the effect of the module that issues it
  (`fs`, `process`, `net`, `time`).
- **Authority:** none. Admission is decided when the operation is submitted, in the same scheduler turn
  ([ADR-0184](0184-a-capability-is-a-value-its-minting-module-narrows.md)); a completion carries no
  authority.
- **Concurrency:** this is the change. A parked task is parked like one waiting on a channel, the
  scheduler keeps running the others, and cancellation reaches a parked task at its park point.
- **Tooling:** `--seed` replay includes completions; the trace gains submit and complete events with
  redaction rules unchanged.
- **Native and component boundaries:** native code reaches parking operations through VM fallback, and a
  component's host call maps to one `submit` and one completion.
- **Self-hosting:** none.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program's meaning changes
except that a program which slept now lets other tasks run during the sleep, which no accepted program
depends on. There is no epoch ([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)).

## Acceptance

Task A2 of the M2 plan. `crates/wizc/tests/host_process.rs` covers two tasks reading a child's stdout
and stderr while a third sends on a channel and the scheduler advances; partial chunks no larger than
`max` and an empty read at end of file; cancellation during a parked read abandoning the completion,
closing the pipe and leaking no handle; scripted children replaying under `--seed`, with the fault
matrix injecting short reads, a start failure and a delayed exit. [`crates/wizc/tests/concurrency.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/concurrency.rs)
covers production `sleep_ms` parking the task and a program with no outstanding host operation still
reporting a deadlock. The research gate is G-082's "ring I/O with cancel or abandon" shape, which this
record's contract is the same as.

## Rationale

Pipes need the answer before sockets, and a completion model answers both. Reporting completions to a
scheduler that owns the task state keeps one state machine, which is what
[ADR-0083](0083-one-runtime-driver.md) required of the scheduler, and a completion is an event a
simulation can script, record and replay, which a readiness bit is not: after readiness the guest still
performs the call whose result must be replayed. The abandon rule is the same shape as ring I/O with
cancellation, which G-082's row names, so a later ring-based driver changes the platform backend and
nothing above it. Unix `poll(2)` and Windows overlapped pipes are the lowest mechanisms that make a
parked read wakeable on each platform without threads.

## Revisit if

A workload needs more parked operations than `poll` and `WaitForMultipleObjects` handle without
measurable cost, which would move the production backends to `epoll`, `kqueue` or completion ports
under the same contract and need no new record. A program needs to wait on several operations at once
by name, which is `select` and its own record.
