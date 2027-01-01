# Compiler scale measurement

This directory measures compiler latency, query work, process resident memory and
concurrent clients as projects grow, the evidence
[G-028](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface) asks for.
The runner reports each record and judges none: it writes no bound and no verdict, and it does
not hold a roadmap row. G-028 was held with M1 by the release delegate under
[ADR-0167](../../docs/decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md); from M3
on, the integrator holds a row or gate from retained evidence
([ADR-0218](../../docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).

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

Every record also carries `peak_rss_bytes` and a `concurrent_clients` measurement; no
reference value is published for either.

## What runs

`crates/wizc/examples/scale_bench.rs` writes a scratch project and opens it through the
public `Session` API. Three shapes keep their outcomes separate:

| Shape | Source |
| --- | --- |
| `regular` | The historical generator: an entry imports every library; each library holds seventy groups of a struct, constructor and two functions, with calls to the preceding group. Requested sizes round up to whole libraries. |
| `irregular` | The regular declarations plus uneven, wide imports of earlier libraries and mutually recursive function pairs. Module imports remain acyclic; recursion belongs to definitions inside the admitted module graph. |
| `holes` | The regular declarations plus one typed `???` function per library. These are checked and queried; guest code never executes. |

The record includes actual source lines, bytes and file count. The example removes
its scratch project when it exits. The generated edit changes the
first numeric literal in `step0` from `0` to `1`; this is a one-token implementation
change with an unchanged signature. The historical runner inserted `+ 0` at the same
site.
The exported-type edit changes the first record's `label` field from `String` to
`Bool` and updates its constructor argument, keeping the program well typed so every
semantic phase runs. An earlier `id: Int` to `Float` edit stopped after its type error.

Each run reports the following operations and their outcomes:

| Field | Operation |
| --- | --- |
| `cold_open_ns` | opening and checking the whole project from disk |
| `warm_noop_edit_ns` | an edit that reproduces the same source, then the diagnostics |
| `function_edit_ns` | a one-token edit inside one function body, then the diagnostics |
| `type_at_ns` | the hover query at one expression |
| `fits_ns` | the completion query at one argument position |
| `prefix_pairing` | `expectedType` and `prefixTypability` sampled alternately, each `--repeats` times with a fresh request, at the same between-token argument position in the last function of `lib0`; raw latencies, nearest-rank distributions, the last answers, and the ratio of the two p50s |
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
unavailable. The current harness consumes actual cumulative inference, linearity and effect
execution/reuse counts,
including speculative and discarded preparation work. Effect
iterations and component solves remain distinct actual counters. It
compares opaque immutable result identities around edits, matching each owner at most
once within its module, name and declaration kind; overloaded declarations cannot reuse
one match twice. Optional absent owners are counted separately from changed owners.
Identity snapshots have their own request usage and elapsed
times, outside the edit latency. Snapshot collection and comparison finish, and their
retained Arcs are released, before the next measured operation.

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

`Session` is not `Sync`, so concurrent clients share one owner through
a bounded channel; compiler queries execute serially on that owner. This measures actual
shared-session queueing and response latency, not parallel compiler analysis. Each
client has its own identifier and response channel; closed channels and worker panics
are explicit outcomes. The submission-completed handshake separates channel backpressure
from the subsequent queue interval. No shared-state lock spans a compiler query.

A refused cold open, diagnostic error, missing answer, process failure or timeout never
becomes a latency: each operation records its own `status`, and the run reports `status`
`measured` only when the project opens with no diagnostic errors; `benchmarks/run.py` stops on any
other status. Later operations are absent when
opening does not admit the project. Edit-class diagnostics remain beside their cost. The
report compares no latency with any value.

`peak_rss_bytes` is the benchmark process's peak resident set size in bytes, read with
`getrusage` after the last operation and after the scratch project is removed. It covers the
whole run, including the generated sources, every session and the client threads, and is `null`
on a host that is not Unix. `benchmarks/run.py` keeps it in each record's `report`, at 10,000
lines and at `--lines` alike.

## Running

`python3 benchmarks/run.py compiler` opens each shape at 10,000 lines once for stage 0's work and
storage counters; with `--time` on a quiet host it opens each at `--lines` (100,000 by default) with
eight repeated edits and four clients and keeps the whole report ([benchmarks/README.md](../README.md)).
The Rust example takes a line count or `--lines`, plus `--shape`, `--repeats` (1 to 1000) and
`--clients` (1 to 64), writes its scratch project under the system temporary directory and removes it
when it exits.

## Qualification limits

The example does not establish a quiet host. A record reports the host and load under which
it ran. Raw samples from one machine do not establish a general latency distribution. The
[October 10 matrix](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
met Tier A on the desktop. On the laptop, [`80cf76c`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/benchmarks/scale/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)
opened in 7.246 s, inside the original laptop allowance of 7.41 s and above the 5 s reference value.

The [record retained on January 1, 2027](RESULTS.md#stage-0-editor-operations) measures three projects of
1,002,500 to 1,053,377 lines on an Intel Core i7-10510U. One cold open per shape at `5fafeda6b`
took 37.338 to 46.980 seconds, within Tier B's 60-second reference. Single no-op edits took 11.978 to
17.701 ms, one-token edits took 3.869 to 13.718 seconds, completions took 14.623 to
25.496 seconds, and renames took 18.301 to 28.766 seconds. Those four operations exceed
Tier B's reference values. Hover took 10.006 to 11.339 ms, above the 10 ms reference on
all three shapes. The benchmark process peaked at 7.243 to 8.713 GiB. All eight repeated edits
and all 32 replies from four clients completed for each shape. Each cold open and named
editor operation is one sample. The repeated-edit and client percentiles use their
recorded samples. The initial one-minute host load was 0.28125. The
retained raw record has SHA-256
`930564ad6e493084b87029ef5ed74eac3e8409a00ba8365dae0507a2d15f2a2e`;
the generated tables and [JSON summary](RESULTS.json) name that original digest. All nine
deliberate cancellation, zero-budget and discard probes preserved the source and revision.
Workload-operation errors and probe outcomes are reported separately. These measurements run
the three editor shapes directly; they do not rerun the VM instruction-counter suite.
Semantic reuse counts and opaque identities come from the integrated checker API. The compiler's independent semantic and rollback controls are separate
evidence from this latency harness.
