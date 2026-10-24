# Latency-path review of one join, 2026-10-24

G-054 holds at M1 when a latency-path review answers whether control can leave a
program point without changing source. This review asks that question of `task.join()`
in `joins` of
[static_suspension_twins.wzi](../../crates/wizc/tests/fixtures/embedded/programs/runtime_observations/static_suspension_twins.wzi)
and answers it from three tools only: hover, `wzi effects --json`, and the trace and
profiler files `wzi run --observations` writes. The source was not edited.

**Answer.** Control can leave `task.join()`. The static summary of `joins` carries the
`suspend` behavior fact, and on the run below the calling task passed a clear
cancellation checkpoint at that span, parked waiting for the joined task, was woken when
that task finished, and resumed at the same span. Two contrast points in the same
program behave differently: `pure_loop` has no `suspend` fact and produced no event,
and the `print` host call is a synchronous callback, which is not a park.

## Identity

| Input | Value |
| --- | --- |
| Source revision | `091a2357`, which changes only tests and documentation from `main` `fd9b24fa` |
| Binary | `wzi 0.0.1`, debug, from `cargo build -p wzi --locked` at that revision |
| Fixture SHA-256 | `6cd8ed9f0300efd0f3e7e926ce1bfb7a51c0732bed284e095c776d681ee849eb` |
| Host | Windows 11, one run, seed 7 |
| Working directory | `crates/wizc/tests/fixtures/embedded/programs/runtime_observations` |

The program point is line 15 (one-based), byte span 205 to 216:

```wzi
fn joins() -> Int {
    scope {
        let task = spawn work(2)
        task.join()
    }
}
```

## Static facts

`wzi serve`, given this request file (zero-based line 14, column 13 is `join`):

```text
{"id":1,"method":"open","params":{"file":"static_suspension_twins.wzi"}}
{"id":2,"method":"hover","params":{"file":"static_suspension_twins.wzi","line":14,"column":13}}
{"id":3,"method":"hover","params":{"file":"static_suspension_twins.wzi","line":39,"column":60}}
{"id":4,"method":"shutdown"}
```

answered, after its query catalogue and the `open` reply, with the join's `suspend` fact
over exactly the span the trace names below:

```text
{"id":2,"ok":true,"result":{"what":"expression","ty":"Int","callable":{"inferred":[],"declared":null,"behavior":["suspend"],"unknown":false,"origins":[],"reserved":[],"forwards":[],"cleanup_forwards":["T0"]},"docs":"","span":{"file":"static_suspension_twins.wzi","span":{"start":205,"end":216},"start":{"line":14,"column":8},"end":{"line":14,"column":19}}}}
{"id":3,"ok":true,"result":{"what":"fn pure_loop","ty":"fn() -> Int","callable":{"inferred":[],"declared":null,"behavior":[],"unknown":false,"origins":[],"reserved":[],"forwards":[],"cleanup_forwards":[]},"docs":"","span":{"file":"static_suspension_twins.wzi","span":{"start":419,"end":525},"start":{"line":30,"column":0},"end":{"line":36,"column":1}}}}
```

The editor hover (`wzi lsp`, `textDocument/hover` at the same position after
`initialize` and `didOpen`) renders the same fact with the note that bounds what it
means:

```text
expression: Int

Inferred authority: none

Declared ceiling: not declared

Reserved headroom: none

Behavior: suspend

Cleanup forwards: T0

Inferred suspension describes parking, where pending cancellation is also delivered. Fuel checks at call entries and loop back-edges can yield or deliver cancellation without it, and this summary does not bound synchronous host-callback duration.
```

`wzi effects --json static_suspension_twins.wzi` (exit 0, no diagnostics) gives the
function-level rows; these two bear on the review (excerpt, other keys elided):

```text
{ "behavior": ["suspend"], "function": "joins", "inferred": [], "unknown": false, ... }
{ "behavior": [], "function": "pure_loop", "inferred": [], "unknown": false, ... }
```

## Trace

`wzi run --seed 7 --observations <out> static_suspension_twins.wzi` printed `0 3 3 45`
and exited 0. Its `observations.json` (schema version 2, backend `vm`, 54 events
observed, 0 omitted, no refusal) holds these events at the join's span, in order:

```text
{"sequence": 15, ..., "observation": {"task": {"slot": 0, "generation": 0}, "site": {"module": 6, "span": {"start": 205, "end": 216}, "body": 2, "pc": 6}, "kind": {"kind": "cancellationCheckpoint", "outcome": "clear"}}, "absentSource": null, "interval": null}
{"sequence": 17, ..., "observation": {"task": {"slot": 0, "generation": 0}, "site": {"module": 6, "span": {"start": 205, "end": 216}, "body": 2, "pc": 5}, "kind": {"kind": "parked", "wait": {"kind": "join", "task": {"slot": 1, "generation": 1}}, "instance": 2}}, "absentSource": null, "interval": null}
{"sequence": 21, ..., "observation": {"task": {"slot": 0, "generation": 0}, "site": null, "kind": {"kind": "woken", "wait": {"kind": "join", "task": {"slot": 1, "generation": 1}}, "instance": 2}}, "absentSource": "runtimeTransition", "interval": {"steps": 4, "nanoseconds": 22500, "origin": {"module": 6, "span": {"start": 205, "end": 216}, "body": 2, "pc": 5}}}
{"sequence": 24, ..., "observation": {"task": {"slot": 0, "generation": 0}, "site": {"module": 6, "span": {"start": 205, "end": 216}, "body": 2, "pc": 6}, "kind": {"kind": "resumed"}}, "absentSource": null, "interval": {"steps": 2, "nanoseconds": 6800, "origin": null}}
```

Sequence 16 is a clear scope-failure checkpoint at the same span. Between the park and
the wake, events 18 to 20 belong to task slot 1 generation 1 (`work(2)`): it resumed,
passed a cancellation checkpoint, and its result was copied out. The wake pairs with
the park by task generation and wait instance 2, and its `interval.origin` names the
join's span. The wait covered four logical steps, which count events in order rather
than elapsed time, and 22,500 ns on this run.

## Profiler

The `summary.txt` beside the trace groups the same events by task, line and category.
Its rows for line 15:

```text
static_suspension_twins.wzi:15 task Some(Task { slot: 0, generation: 0 }) CancellationCheckpoint { outcome: Clear }: count 2, intervals 0, order steps 0, elapsed ns Some(0), max ns Some(0)
static_suspension_twins.wzi:15 task Some(Task { slot: 0, generation: 0 }) ScopeFailureCheckpoint { outcome: Clear }: count 2, intervals 0, order steps 0, elapsed ns Some(0), max ns Some(0)
static_suspension_twins.wzi:15 task Some(Task { slot: 0, generation: 0 }) Parked { cause: Join }: count 1, intervals 0, order steps 0, elapsed ns Some(0), max ns Some(0)
static_suspension_twins.wzi:15 task Some(Task { slot: 0, generation: 0 }) Resumed: count 1, intervals 1, order steps 2, elapsed ns Some(6800), max ns Some(6800)
static_suspension_twins.wzi:15 task Some(Task { slot: 0, generation: 0 }) CancellationCheckpoint { outcome: Clear }: count 1, intervals 0, order steps 0, elapsed ns Some(0), max ns Some(0)
```

and the wake, which has no source of its own:

```text
<runtime transition> task Some(Task { slot: 0, generation: 0 }) Woken { cause: Join }: count 1, intervals 1, order steps 4, elapsed ns Some(22500), max ns Some(22500)
```

Its header states the collection was complete:

```text
Runtime observations: Vm; Monotonic; complete collection
Retained 54 / observed 54; omitted 0; refusal None
```

## Contrast points

**The loop in `pure_loop`.** Hover and the effects row give no behavior facts, and the
trace has no event whose span lies inside `pure_loop`. The function cannot park. The
hover note still applies: a loop back-edge is a fuel check, so a loop that ran long
enough would yield to the scheduler there and the trace would record a quantum yield.
These ten iterations stayed inside one quantum, so this run shows none. Control can
leave the loop only at a fuel check, by a yield or by a cancellation delivered there.

**The `print` in `main` (line 40).** The profiler shows one `HostBegin { operation:
Stdout }` and one `HostEnd { operation: Stdout, outcome: Returned }` with an interval
of 129,000 ns on this run. The task did not park; the summary's header says host
intervals do not imply guest parking, and the hover note says the `suspend` summary
does not bound a synchronous host callback's duration.

## Limits

- `wzi run` observes the bytecode VM. Parks observed on the native tier are compared
  with the same static facts, and with the VM's parks, by
  `every_park_observed_on_the_native_tier_has_a_static_suspend_fact_on_success_and_failure`
  in `crates/wizc/tests/runtime_observations.rs`. The tree walker refuses programs that
  spawn tasks, so it has no parks to review.
- Nanosecond values come from the monotonic clock of one run and vary between runs;
  sequence numbers, spans, task generations, wait instances and logical steps are what
  the answer rests on. Scheduling is deterministic, so a rerun reproduces every event
  apart from those values.
- Foreign calls and component calls are unsupported by the collector on every backend
  (the summary's `Unsupported` line); their blocking and affinity are G-077 and G-078.
