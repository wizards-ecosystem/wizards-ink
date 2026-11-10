# ADR-0083: One Runtime Driver, Two Modes

- Status: accepted
- Superseded in part by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (`scope deterministic` and its discipline; the driver and termination precedence stand)
- Extended by: [ADR-0137](0137-call-depth-is-a-declared-execution-budget.md) (typed guest-depth outcome and immutable replay configuration; the driver and termination precedence stand)
- Amended by: [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) (a secret-bytes
  request joins the driver when `std.secrets` lands)
- Amended by: [ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) (the driver gains `submit` and `complete`), [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) (`proc.spawn` becomes the top-level effect `process`)
- Date: 2026-08-27
- Amends: [ADR-0030](0030-deterministic-simulation.md),
  [ADR-0031](0031-liveness.md) §4, and
  [ADR-0062](0062-bootstrap-subset.md)
- Depends on: [ADR-0080](0080-uses-projects-nominal-captures.md) and
  [ADR-0082](0082-linearity-is-structural.md)
- Amended by: [ADR-0088](0088-deterministic-scopes-count-owners-by-task.md) and
  [ADR-0105](0105-entry-errors-are-host-outcomes.md)

## Problem

ADR-0030 requires one scheduler with production and simulation drivers but does not draw
the runtime boundary. ADR-0031 accepts deterministic scopes without a grammar or a
checkable channel discipline. ADR-0062 then adds directory listing, stderr, and process
exit while leaving code bounds, panic cleanup, and exit from a spawned task unsettled.

Adding three host calls directly to the current runtime would make simulation a parallel
implementation. Calling the host's process-exit primitive from a guest task would bypass
resource cleanup, scope quiescence, buffered output, and the caller that owns the exit
status. Neither is an acceptable bootstrap foundation.

## Decision

**The runtime has one operation boundary and two driver modes. Guest termination is data
until that boundary returns it to the frontend.**

### Runtime driver

Every operation that observes or changes the host crosses one `RuntimeDriver` interface:

- stdout, stderr, and stdin;
- arguments and environment;
- filesystem reads, writes, metadata, and directory enumeration;
- time and sleeping;
- entropy;
- process termination requests;
- scheduler choices and the effect-trace clock.

The VM and tree walker call the same interface and contain no direct host I/O. The
production driver delegates to the operating system. The simulation driver owns an
in-memory world, seeded entropy/clock, scripted faults, output buffers, termination
record, and scheduling strategy. Adding a minting primitive requires operations in both
modes in the same change, as ADR-0030 requires.

The scheduler remains one state machine. At each scheduling decision it presents the
ordered runnable set and event counter to a driver strategy. Production uses the shipped
fuel/preemption order. Simulation defaults to seeded PCT and records `(seed, decisions,
effect log)`; replay consumes the recorded decisions and effects and reports the first
divergence. DPOR is another strategy over this interface, not another scheduler.

### Deterministic scopes

The sole spelling is:

```wzi
scope deterministic {
    ...
}
```

`deterministic` is a keyword only in this one scope form and is added to the claimed/spent
word ledger. It does not create another block or function kind.

The body must be schedule-independent under the discipline below:

- its full capture summary has no `nondeterministic`, `terminate`, or unknown fact and
  exercises neither `time` nor `random` authority;
- `Shared`, actors, and `select` are unavailable inside it when those features ship;
- for each channel identity reachable in the scope, send/close operations have one
  lexical task owner and receive operations have one lexical task owner. Helpers forward
  channel roles through parameters, so hiding an operation in a function does not evade
  the check;
- all operations that cross the runtime driver have one lexical task owner for the
  scope. This owner may perform several operations and call helpers; no second task owner
  may interleave a host-observable stream;
- channel reads are blocking and no readiness or queue-length observation exists.

The scope body itself is one task owner; each `spawn` body introduces another. Multiple
sends from one owner and multiple receives by one owner are allowed. Distinct senders or
distinct receivers for the same channel are `nondeterministic-channel`, naming both task
sites. These are the single-writer/single-reader Kahn edges required for message order not
to depend on scheduling.

For every non-panicking execution, the result and observable effect sequence of a
well-checked deterministic scope must be independent of the scheduler strategy. Panics
remain bugs under the ordinary structured-failure semantics; the determinism contract
does not make two racing bugs select the same panic. Its formal evidence is not yet
`specified` under ADR-0085 and no theorem is claimed. The simulation driver tests the
contract by replaying multiple strategies; the static discipline is not weakened merely
because the production strategy is itself deterministic.

### Bootstrap operations

- `fs.list_dir(path) -> Result<List<String>, fs.Error>` returns only immediate basenames,
  excludes `.` and `..`, and sorts by the language's `String` order before returning.
  Production and simulation expose exactly the same ordering.
- `io.eprint(text)` writes exactly `text` to stderr and adds no newline.
- `exit(code) -> Never` carries the nominal `proc` authority effect and the derived
  `terminate` facet. Portable codes are integers in `0..255`; any other value panics with
  `invalid exit code` and does not request termination.
- Bare `proc` means termination only. `proc.spawn` remains a distinct
  full-authority-equivalent effect in manifests and is not granted by `--allow proc`.

`main` may return `()` or `Result<(), E>` where `E: Show`. Under ADR-0105, `Err(error)`
becomes host outcome data with code 1 and rendered entry-error text; it does not write
through the guest stderr driver or request guest `exit`. The production frontend writes
the text to host stderr, and library convenience runners return it as their `Err` value.

### Termination protocol

An exit request from any task becomes the machine's primary termination reason. The
scheduler cancels every other task, every task enters ADR-0082's shielded resource unwind,
and every structured scope reaches quiescence. Only after all cleanup retires does the
runtime return `{ code, stdout, stderr, effect trace }` to its frontend. The production
frontend converts the code to the host exit status; the compiler library never kills its
host process.

The first request wins. Later exits are suppressed termination reasons. A cleanup panic is
reported as a suppressed failure; if the requested code was 0 it becomes 1, while an
already nonzero requested code is preserved. A panic with no exit request produces code 1.
Simulation records the same result instead of ending the test runner.

## Rationale

The driver boundary is the smallest seam that covers both ADR-0030's simulator requirement
and ADR-0062's bootstrap needs. Splitting scheduler, filesystem, and process simulation
into separate host abstractions would permit mixed worlds that cannot be replayed from one
trace.

`scope deterministic` keeps `scope` as the one lifetime construct and reads as a mode of
it. Single consumer alone is insufficient: two producers can race to determine message
order, so the accepted Kahn discipline must be single-writer and single-reader per edge.
Likewise, two external-effect owners can reorder writes even when their channels are
lawful. Capture-role forwarding makes both rules compositional rather than a syntax scan.

Returning termination as data is required for embedding, tests, LSP/MCP frontends, and
cleanup. A portable 8-bit range is the common subset of Unix and Windows and avoids a
program whose reported status changes by host.

## Revisit if

A deterministic program needs a merge whose order is independent by algebra rather than
by a single writer. The replacement is a typed deterministic merge operation with laws and
tests, not permission for arbitrary multi-producer channels. A new host capability must
extend both driver modes; no production-only escape is compatible.

**Amended 2026-09-06.** [ADR-0139](0139-secrets-are-minted-under-their-own-effect.md) adds
one request to the driver when `std.secrets` lands: secret bytes, answered by the host's
secure generator in production and by a seeded independent stream in simulation. The
existing `entropy` request keeps its meaning, the replayable stream behind `std.random`.

**Amended 2026-11-09.** [ADR-0185](0185-a-host-wait-is-a-completion-the-driver-reports.md) adds two operations to the driver, `submit` and `complete`, so a host wait parks a task instead of blocking the thread. [ADR-0186](0186-a-child-process-runs-with-host-authority-and-the-launch-says-so.md) replaces `proc.spawn` above with the top-level effect `process`; bare `proc` keeps meaning termination only.
