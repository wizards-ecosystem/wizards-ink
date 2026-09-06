# Declared compiler limits

Implementation record for [G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
written 2026-09-06 on the Windows GNU host that ran every gate below. It completes the
change set that the interrupted "Prepare Wizzy for public launch" session left in the
`codex/g027-runtime` checkout on top of `03b06b6`, and records what the accounting
found once it ran over the repository's own stress corpus.

This is evidence, not law. [STATUS.md](../../STATUS.md) says what holds today and the
[roadmap](../../ROADMAP.md#program-map) owns G-024's acceptance, which this record does
not declare met.

## What is implemented

Every compiler operation runs under one `CompilerProfile`, a validated `CompilerLimits`
value. The accounting version is 1 and the supported ceiling is `CompilerLimits::V1`:

| Limit | `V1` | Charged by |
| --- | --- | ---: |
| `source_bytes` | 128 MiB | one admitted source |
| `operation_source_bytes` | 256 MiB | every source an operation admits |
| `modules` | 4,096 | module admission |
| `import_edges` | 65,536 | import admission |
| `program_targets` | 128 | program target admission |
| `work` | 2^32 | every metered step, sort, lookup and capacity copy |
| `storage` | 32 GiB | every logical node (64 bytes) and slot (8 bytes) reserved |
| `diagnostics` | 1,024 | every diagnostic rendered |
| `answer_bytes` | 16 MiB | every answer materialized for a caller |

A request above the ceiling is refused before any work with
`compiler-unsupported-limits`. A running operation stops with a typed
`CompilerError`: `compiler-budget-exceeded` names the accounting version and the
limits in force, `compiler-cancelled` answers a `CancellationHandle`,
`compiler-allocation-failed` reports a host allocation the compiler could not obtain,
and `compiler-invalidated` reports an operation whose inputs stopped being coherent.
A stop is sticky: once an operation has stopped, every later charge returns the same
reason, and `try_publish` refuses to publish its partial answer.

Storage is logical and cumulative. A reservation charges the growth of a geometric
capacity, and a capacity growth also charges the copy it implies as work. Nothing is
credited back when a value is dropped; retirement charges work only. A `storage` limit
therefore bounds the total allocation an operation ever performs, which is a stronger
bound than peak residency and the reason the numbers below are larger than the peak
memory of the same operation.

The metered surface is the whole query spine: lexing, parsing, lowering, module
analysis, the world, signatures, constants, bodies, effects, exhaustiveness, the
formatter, the editor `Session` preparation and every `*_with_request` API. Memoized
phases replay their recorded exclusive bill and their dependencies' bills through the
per-operation ledger, so a warm operation is charged what its answer cost, not what
the database happened to recompute. Inside the checker the same code serves both
policies through `Materializer`: `Controlled` charges a budget and `Ordinary` charges
nothing, so the ordinary public API and the metered API cannot diverge in behavior.

Every frontend constructs `CompilerRequest::new(CompilerProfile::default())`. No CLI
flag, LSP option or MCP parameter selects another profile. The language server reads
its frames on a thread of its own, so a `$/cancelRequest` reaches the request being
answered through its `CancellationHandle`, or marks a request the loop has not reached
yet, and a cancelled answer carries the protocol code `-32800`. The CLI and MCP run
every request to completion; those are the open frontend items.

## Completing the interrupted change set

The checkout was mid-way through splitting `check::effect_check` into report, solver,
summary, verify, walk and walker modules, with the slot summary module and four test
modules declared but not written, and it had never reached a clean Clippy run. The
completion added `effect_check::slots` (a budgeted map from a scope body and slot
index to the summary bound there), wrote the four missing unit test modules, fixed the
remaining Clippy findings (dead test-only wrappers removed in favor of the metered
`_for` calls, a boxed session variant, needless range loops, a unit value passed to
`Ok`, an octal-looking escape, a wrong relative doc link), and normalized the working
copy to LF as `.gitattributes` already required.

Two findings were semantic, and the accounting is what found them.

### A parser insertion was linear per postfix operator

`Parser::open_before` wrapped a finished left-hand side by inserting an open event
into the middle of the event vector, which shifted every later event. On a chain of
postfix operators inside nested parentheses the shift covers the whole inner
expression, so the parse is linear in the input times the nesting depth. The
`resilience` test that exercises exactly this shape (200 nested levels of 250 member
accesses, 100 KB of source) had been passing only because nothing measured it.

The repair is the forward-parent link: a wrapper is pushed at the end of the events and
the wrapped node records the distance to it, and the tree builder opens a node's
wrappers, outermost first, when it reaches the node. Nothing moves, and a stale mark is
followed to its outermost wrapper so the old semantics hold.

| Nested levels | Bytes | Work before | Work after |
| ---: | ---: | ---: | ---: |
| 25 | 13,078 | 81,798,370 | 414,597 |
| 50 | 25,628 | over `V1` | 811,204 |
| 100 | 50,728 | over `V1` | 1,591,174 |
| 200 | 100,928 | over `V1` | 3,032,593 |
| flat, 4,000 statements | 110,904 | 2,591,616 | 2,411,620 |

### A trait table was solved for every question

`traits::holds_with` and `blame_with` solved a complete conformance `Table` over every
struct and enum in the world, asked one question of it and dropped it. Asking whether
`Int` is `Copy` in the bootstrap world cost 754 work and 7,880 bytes of logical
storage, and the checker asks that question once per expression when it finalizes a
body and once more per constant. A 20,000-constant module, the shape the
`const_stack` tests use to prove stack safety, exceeded the 1 GiB storage ceiling
during checking.

The repair keeps solved tables on the world. `traits::TableCache` memoizes a table per
requested trait and asking module once the world's nominal shapes are settled, which is
the point `refresh_resource_shapes_with` already marks for the resource tables;
registering a module or lowering its signatures unsettles it again, and while it is
unsettled every question solves afresh, exactly as before. A memo hit charges the
lookup and the question; a miss charges the solve and the entry. Because the memo lives
on the world, a `Checked` result that later operations share answers their questions
from it, so a bill depends on the memo's history and is deterministic for that history.
Tests that mutate declarations directly now refresh the shapes afterwards, which the
world tests already did.

Cost of checking 2,000 items, work and logical storage in bytes, after analysis:

| Program | Work before | Work after | Storage before | Storage after |
| --- | ---: | ---: | ---: | ---: |
| `let c = n` constants | 3,815,234 | 1,001,668 | 37,569,441 | 8,098,057 |
| boolean constant chain | 12,045,710 | 2,385,466 | 124,100,270 | 22,883,302 |
| 2,000-element list of constants | 5,748,521 | 1,562,900 | 56,147,205 | 12,302,293 |
| `fn f() -> Int` functions | 6,993,607 | 4,180,041 | 49,482,861 | 20,011,477 |
| one `main` over the prelude | 208,671 | 135,836 | 2,132,113 | 1,371,841 |

Scaling stayed linear before and after; the memo removes a constant factor of four to
five. The `const_stack` suite at 20,000 constants passes under `V1` after the repair.

### A table was solved per asking module

The first scale measurement ([benchmarks/scale](../../benchmarks/scale/RESULTS.md))
found the function-body phase growing with the number of modules: 6.6 MB of logical
storage per module at 16 modules and 10.9 MB at 48, while every other phase scaled
linearly. The memo above keyed solved tables by the asking module, and a table depends
on the asking module only through the opaque nominals that module owns, so every
module owning none re-solved an identical table over every struct and enum in the
world. The memo now keys a table by the trait and by the asking module only when that
module owns an opaque nominal; the owner set is computed where the shapes settle. With
the change the phase costs 4.3 MB per module at both sizes, and a 48-module project
costs 697 MB of logical storage instead of 1,013 MB.

### The first ceilings refused the scale gate

The original `V1` ceilings were 2^28 work and 1 GiB of storage. Under them the scale
measurement refused the 100K-line and 1M-line projects during the cold open, and a
probe showed the storage ceiling tripping at about 64 modules, roughly 80K lines,
with work at forty percent of its ceiling. After the memo repair a module of 1,260
generated lines costs about 14.5 MB of logical storage and 1.35 million work, so the
roadmap's largest scale target, one million lines in about 800 modules, needs about
12 GB of storage and 1.1 billion work. `V1` is recalibrated to 2^32 work and 32 GiB of
storage: the next powers of two above twice that need. The ceilings remain absolute,
so a pathological input now runs longer before refusal than it did, which is the cost
of admitting the sizes the gate names; a ceiling proportional to the admitted source
would be the principled successor and is not designed here.

## Gate

Recorded on the Windows GNU host from the completed checkout:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`: 1,950 passed, 0 failed, 3 ignored.

The test run compiled the memo with its state held as a tuple; the struct it holds now
was introduced for a Clippy finding after that run, and Clippy and the trait unit tests
were rerun clean on the final bytes. The main checkout at `c9865e1` passed the same
gate before this work was merged, with 1,595 tests passing and three ignored.

## What remains open for G-024

- Frontend controls: no CLI, LSP or MCP surface selects a profile or reports usage,
  and only the language server cancels through the `CancellationHandle`.
- Stress-CI ceilings: no hosted job records a memory ceiling, and hosted jobs are still
  refused by the account's billing settings.
- The fuzzed diagnostic matrix across nesting, generics, candidate sets, imports,
  literals, marks, framing and resolver graphs is not written. The budget is exercised
  by unit metering tests, by the existing stress corpus, and by one property over the
  generated differential corpus (`declared_limits_refuse_exactly_and_deterministically_on_generated_programs`
  in `crates/wizc/tests/differential.rs`): the smallest work limit under which a program
  checks is found by search, one unit below it refuses with the typed outcome and
  nothing else, the answer under it equals the unbounded answer, the limit is the same
  when measured again, and a cancellation from another thread ends in the answer or
  the typed cancellation with nothing published.
- `V1` is a first calibration. Its `work` and `storage` ceilings cannot check a source
  near the `source_bytes` ceiling: analysis charges about one unit of work per byte and
  checking several times that, so the limits refuse a 128 MiB module long before its
  size limit does.
- Retention: the interrupted tree was completed in place. Its state is the difference
  between `03b06b6` and the implementation commit that follows this record; no
  separate archive of the pre-completion bytes was kept.
