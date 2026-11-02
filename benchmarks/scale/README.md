# Compiler scale measurement

This directory measures compiler latency, query work, process resident memory and
concurrent clients as projects grow, the evidence
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) asks for.
The runner reports each record and judges none: it writes no bound and no verdict, and it does
not declare a roadmap row held. A declaration made that judgment for G-028 from retained
evidence: the owner's, or for M1 the release delegate's under
[ADR-0167](../../docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md).

## Thresholds

These numbers are reference values a reader compares a record with. They open and close no door
([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)).
Two tiers, set by the owner on 2026-09-06. Tier A was G-028's acceptance and opened
the M1 surface batch, and G-028's declaration at `80cf76c` stands as made under it; Tier B's
measurement informs the Foundation Baseline and when finer checker
invalidation and the type interning ADR-0121 names are worth funding. Every number is a value for one sample
on the machine of the retained record: the laptop runner since
[ADR-0171](../../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md),
the owner's desktop in the records before it. A result is stated only from a retained
record, kept outside the tree. G-028's declaration read its laptop cold open against 7.41 s
([ADR-0172](../../docs/decisions/0172-tier-a-cold-open-on-the-laptop-is-scaled-by-the-measured-ratio.md)),
which is history and no reference value.

| Tier | Size | Cold open | No-op edit | One-token edit | Hover | Completion | Rename | Cancellation |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| A | 100K lines | 5 s | 10 ms | 1 s | 10 ms | 5 s | 5 s | answered in 5 ms |
| B | 1M lines | 60 s | 10 ms | 1 s | 10 ms | 2 s | 5 s | answered in 5 ms |

A Tier B record also retains peak resident memory and a concurrent-client measurement; no
reference value is published for either.

## What runs

`crates/wizc/examples/scale_bench.rs` writes a scratch project and opens it through the
public `Session` API. Four shapes keep their outcomes separate:

| Shape | Source |
| --- | --- |
| `regular` | The historical generator: an entry imports every library; each library holds seventy groups of a struct, constructor and two functions, with calls to the preceding group. Requested sizes round up to whole libraries. |
| `irregular` | The regular declarations plus uneven, wide imports of earlier libraries and mutually recursive function pairs. Module imports remain acyclic; recursion belongs to definitions inside the admitted module graph. |
| `holes` | The regular declarations plus one typed `???` function per library. These are checked and queried; guest code never executes. |
| `selfhost` | An unchanged copy of the real `generated/selfhost` rehearsal. Its source determines its size; requested generated line counts do not resize it. |

The record includes actual source lines, bytes and file count. A direct example run removes
its scratch project when it exits; under `--input-checkpoint` the project stays for the
coordinator to hash. The generated edit changes the
first numeric literal in `step0` from `0` to `1`; this is a one-token implementation
change with an unchanged signature. The historical runner inserted `+ 0` at the same
site. The rehearsal changes one string literal in `samples.all` instead.
The exported-type edit changes the first record's `label` field from `String` to
`Bool` and updates its constructor argument, keeping the program well typed so every
semantic phase runs. An earlier `id: Int` to `Float` edit stopped after its type error
and therefore could not supply channel-shape change evidence.

Each run reports the following operations and their outcomes:

| Field | Operation |
| --- | --- |
| `cold_open_ns` | opening and checking the whole project from disk |
| `warm_noop_edit_ns` | an edit that reproduces the same source, then the diagnostics |
| `function_edit_ns` | a one-token edit inside one function body, then the diagnostics |
| `type_at_ns` | the hover query at one expression |
| `fits_ns` | the completion query at one argument position |
| `prefix_pairing` | `expectedType` and `prefixTypability` sampled alternately, each `--repeats` times with a fresh request, at the same between-token argument position in the last function of `lib0` (the rehearsal uses `pipeline.transcript`); raw latencies, nearest-rank distributions, the last answers, and the ratio of the two p50s |
| `format_ns` | formatting one library module |
| `rename_ns` | a project-wide rename of one function |
| `cancellation` | opening the project again on a thread and withdrawing the request 25 ms in: whether the cancellation was signalled, how the open ended, and the time from the signal to its answer |
| `holes` | querying all typed holes, including the expected holes in the `holes` shape |
| `repeated_edits` | distinct implementation sources, raw outcomes and latencies, plus nearest-rank p50/p95/p99; failures remain raw samples and are excluded from successful latency distributions |
| `exported_type`, `semantic_summary`, `recursive_component`, `import_graph` | separate generated edit classes with their diagnostics, revisions, real query deltas and compiler usage; recursive-component edits apply to `irregular` |
| `candidate_cancelled`, `candidate_budget-refused`, `candidate_discarded` | candidates cancelled before work, refused with zero work allowance, or checked and discarded; source and revision preservation remain explicit |
| `concurrent_clients` | actual client threads sending bounded requests to one published session owner; queue, service, submission/backpressure and end-to-end times remain separate |

`*_checks` and per-operation `query_counts` come from `Session::query_counts`: actual
lex, parse, lower, analyze and whole-program check executions in ordinary operations;
these legacy counters exclude speculative candidate work. A program-cache hit can
still consume source validation and retirement work, so each edit also records its
published compiler request's cumulative work/storage usage and revision. At the initial
harness checkpoint, definition-level inference reuse and global-summary identities were
unavailable. The current harness consumes actual cumulative inference, linearity, effect,
reach, contextual determinism and nominal channel-shape execution/reuse counts,
including speculative and discarded preparation work. Effect and channel-shape
iterations and component solves remain distinct actual counters. It
compares opaque immutable result identities around edits, matching each owner at most
once within its module, name and declaration kind; overloaded declarations cannot reuse
one match twice. Optional absent owners are counted separately from changed owners.
Identity snapshots have their own request usage and elapsed
times, outside the edit latency, and are released before resident-memory observations.
Channel-shape snapshots query actual struct and enum result owners separately from
body results, with their own controlled requests. `evidence_gaps` names missing phase
evidence. For each body-analysis phase, the known
implementation edit must execute real work, reuse unchanged
results, retain at least one actual owner and replace at least one body owner. Channel
shapes instead require zero executions and complete owner retention for this numeric
body edit; the separate exported-type edit must execute shape analysis and replace a
real shape owner. Effect component solves must be positive and cannot exceed actual
iterations for the changed function. No synthetic body count
substitutes for actual result ownership. Snapshot collection and comparison finish before
later resident-memory observations; their retained Arcs are released there.

Editor projections retain private source-coordinate and expression/pattern interval
indices. Before reading semantic facts they validate every public module's full source,
metadata and phase identities once for that immutable borrowed projection. Stale public
snapshots return `compiler-invalidated`. This source consistency scan remains part of
the measured cost. Repeated internal immutable input admissions share retained canonical
handles only within their exact request; collision fallback still compares full values.
Completion and rename prepare isolated semantic candidates on the published session's
database, preserving unchanged module handles and its published active/spare state.

Every measured operation now uses an explicit published-default `CompilerRequest` and
its publication gate. The historical convenience methods used internal unbounded
requests for some queries. This changes accounting overhead, so a comparison with the
September record is not an isolated checker-regression measurement. The edit's
`compiler_usage` covers candidate preparation and publication; its timed subsequent
diagnostics query has a separate real request, recorded as `outcome.compiler_usage`.

`Session` is currently not `Sync`. Concurrent clients therefore share one owner through
a bounded channel; compiler queries execute serially on that owner. This measures actual
shared-session queueing and response latency, not parallel compiler analysis. Each
client has its own identifier and response channel; closed channels and worker panics
are explicit outcomes. The submission-completed handshake separates channel backpressure
from the subsequent queue interval. No shared-state lock spans a compiler query.

A refused cold open, diagnostic error, missing answer, process failure or timeout never
becomes a latency. Later operations are absent when opening does not admit the
project. Edit-class diagnostics remain beside their cost. A regular record at 100K or 1M lines
carries `evidence_gaps`, which names any operation without a successful actual answer and a
cancellation that did not return `compiler-cancelled`; it is about the measurement and
compares no latency with any value. At 1M lines it also names a missing resident-memory
sample or an incomplete, duplicated or unsuccessful client response set. The known completion site must return the expected
type and candidates; the known rename target must return actual edits.

## Running

```powershell
./benchmarks/scale/run.ps1
./benchmarks/scale/run.ps1 -Lines 10000,100000 -Out C:/scratch/scale-qualified.json
pwsh ./benchmarks/scale/run.ps1 -Lines 10000,100000 -Out C:/scratch/scale-record.json
./benchmarks/scale/run.ps1 -Lines 1000 -Shapes regular,irregular,holes,selfhost -Repeats 2 -Clients 2 -Out C:/scratch/scale-smoke.json
```

The runner builds release with three jobs by default, runs each requested generated
size for each shape, and runs the fixed rehearsal once. `-TargetDir`, `-Jobs`,
`-TimeoutSeconds`, `-Repeats` and `-Clients` are validated and consumed; unsupported
options are rejected. The Rust example also accepts a historical positional line count
or `--lines`, plus `--shape`, `--repeats`, `--clients`, `--repository` and the flag
`--input-checkpoint`. Repeats must be
1 to 1000 and clients 1 to 64. `--repository` supplies the real rehearsal's source root.

Every record retains the command, release binary hash, compiler-input hashes before and
after, commit, dirty state, declared profile, accounting version, toolchain, host and
raw stdout/stderr hashes. The runner refuses to overwrite a retained report or its
artifact directory. It preserves timeout and process-failure records. A 20 ms process
poll records both the operating system's reported peak working set and the largest
observed current working set; the measurement covers the whole compiler/session/client
process, and polling can miss a short-lived peak. This is resident memory, separate from
the compiler's cumulative logical-storage allowance.

The PowerShell runner always enables `--input-checkpoint`. After generating every input
and computing its totals, the child flushes one readiness tuple to stderr and waits for
the exact `start` acknowledgment followed by LF and stdin EOF. It creates no compiler
request and starts no cold-open timer before accepting that acknowledgment. The tuple
has eight fields in order: `wizzy-scale-input-ready`, version `1`, absolute input root,
shape, requested lines, actual modules, actual lines and actual source bytes.

The coordinator retains raw stdout and stderr through one reader per pipe. A separate
worker inventories every input file, retains a copy, verifies its digest and writes the
before manifest before acknowledgment. Another snapshot must match the exact path,
length and SHA-256 set afterward; both snapshots and the final report must agree with
the readiness totals. Missing, extra or changed inputs, duplicate descriptors, malformed
acknowledgments, I/O failures, worker failures and cleanup failures refuse qualification.
Partial artifacts remain available after refusal. An independent sampler keeps the
20 ms memory observations and one launch deadline active through generation, input
capture, acknowledgment and measurement; worker and pipe cleanup have bounded waits.

Input hashing warms the operating system's file cache before the cold-open measurement.
The compiler session is still newly opened. Matching snapshots establish input identity
at the two observed endpoints; they do not prove that no transient disk mutation happened
between them. The compiler's ordinary source validation remains in force. A direct
example run without `--input-checkpoint` supplies no before-measurement input binding.

## Qualification limits

The runner does not establish a quiet host. Bounded smoke runs while other work compiles
validate the measurement path; their timings do not establish a regression or a comparison
with Tier A. The coordinator retains separate pre-change and final integrated release
artifacts and schedules qualification on a quiet host. Raw samples from one machine do
not establish a general latency distribution. The
[current compiler matrix](RESULTS.md#2026-10-10-current-compiler-matrix)
is inside Tier A's values on the desktop and retains the wider workload, repeat, client and memory observations;
the laptop reference machine is inside them at `80cf76c` ([candidate record](RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)).
A current 1M-line record has yet to be reported; the 2026-10-09 matrix at the evidence tag retains the preceding
edit, completion and rename results above Tier B's values. Semantic reuse counts and
opaque identities come from the integrated checker API; the compiler's independent
semantic and rollback controls are separate evidence from this latency harness.
