# Declared compiler limits

Implementation record for
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface), written
2026-09-06 on the Windows GNU host that ran the original gate recorded below. It completes
the change set that the interrupted "Prepare Wizzy for public launch" session left in the
`codex/g027-runtime` checkout on top of `03b06b6`, and records what the accounting
found once it ran over the repository's own stress corpus.

This is evidence, not law. [STATUS.md](../../STATUS.md) says what holds today and the
[roadmap](../../ROADMAP.md#program-map) owns G-024's acceptance, which this record does
not declare met. The 2026-09-06 gate and its "What remained open" section preserve the
original result; the implementation overview and final sections include the dated
2026-09-10 and 2026-09-12 extensions.

## What is implemented

Every caller-controlled request and frontend-configurable compiler operation runs under
one supported `CompilerProfile`. A caller-selected profile comes from
`CompilerLimits::validate`; an omitted or default profile selects `V1`. On the public
query surface, older ordinary `Result` conveniences use `V1`. Compatibility conveniences
that migrated from infallible signatures invoke the same request-taking implementations
with a private internal unbounded profile; it disables declared-limit refusal and exposes
no cancellation handle to the convenience caller, but allocation failures from covered
fallible paths remain typed. The accounting version is 1 and the supported caller ceiling
is `CompilerLimits::V1`:

| Limit | `V1` | Charged by |
| --- | --- | ---: |
| `source_bytes` | 128 MiB | one admitted source |
| `operation_source_bytes` | 256 MiB | every source an operation admits |
| `modules` | 4,096 | module admission |
| `import_edges` | 65,536 | import admission |
| `program_targets` | 128 | program target admission |
| `work` | 2^32 | every metered step, sort, lookup and capacity copy |
| `storage` | 32 GiB | every covered application-owned logical node (64 bytes) and slot (8 bytes) reserved |
| `diagnostics` | 1,024 | every diagnostic created or admitted |
| `answer_bytes` | 16 MiB | cumulative prepared answer bytes |

A request above the ceiling is refused before any work with
`compiler-unsupported-limits`. A running operation stops with a typed
`CompilerError`: `compiler-budget-exceeded` names the accounting version and the
limits in force, `compiler-cancelled` answers a `CancellationHandle`,
`compiler-allocation-failed` reports a covered fallible host allocation the compiler could
not obtain, and `compiler-invalidated` reports an operation that can no longer produce a
coherent answer.
A stop is sticky: once an operation has stopped, every later charge returns the same
reason, and `try_publish` refuses to publish its partial answer.

Storage is logical and cumulative. A reservation charges the growth of a geometric
capacity, and a capacity growth also charges the copy it implies as work. Nothing is
credited back when a value is dropped; retirement charges work only. A `storage` limit
therefore bounds total accounted logical allocation on the covered application-owned
paths. It is not a bound on total process allocation or residency while Salsa-owned
storage remains outside the lifecycle interface. Within the covered paths, the cumulative
bound is stronger than peak residency and is why the numbers below exceed the same
operation's peak memory.

Request accounting covers the application-owned execution path through lexing, parsing,
lowering, module analysis, the world, signatures, constants, bodies, effects,
exhaustiveness, the formatter, editor `Session` preparation and every `*_with_request`
API. Memoized phases replay their recorded exclusive bill and their dependencies' bills
through the per-operation ledger, so a warm operation is charged what its answer cost,
not what the database happened to recompute. This accounts for query execution, but not
allocation or destruction of Salsa-owned inputs, memos and revisions. Inside the checker,
the same construction logic serves both policies through `Materializer`: `Controlled`
charges a budget and accepts cancellation, while `Ordinary` disables those two refusal
paths.
The formerly infallible convenience methods migrated on the audited query surface run
those shared implementations under an internal unbounded profile and return
`CompilerError`; the migrated surface includes program views, source and position lookup,
diagnostics, type and symbol projections, effects, SARIF construction, diagnostic
rendering and editing, and the explanation catalogue. Errors from their covered fallible
allocation paths remain typed even though declared limits are disabled and the convenience
caller receives no cancellation handle.
Older ordinary `Result` conveniences retain `V1`. Embedders that require caller-selected
resource refusal use the corresponding `*_with_request` forms; the six configurable
frontend paths do so.

Each operation in `check`, `fmt`, `fix`, `serve`, `lsp`, and `mcp` constructs a
`CompilerRequest` from the validated `--compiler-limits` profile; an omitted flag selects
`V1`. Other commands expose no profile control, and their request-aware stages use `V1`.
Older ordinary `Result` conveniences also use `V1`; the migrated formerly infallible
convenience surface uses the internal unbounded profile while preserving typed errors
from covered fallible allocation paths. The language server reads its frames on a thread
of its own, so a `$/cancelRequest` reaches the request being answered through its
`CancellationHandle`, or marks a request the loop has not reached yet, and a cancelled
answer carries the protocol code `-32800`. The CLI and MCP have no request-withdrawal
channel and run every accepted request to completion.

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

## 2026-09-06 gate

Recorded on the Windows GNU host from the completed checkout:

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --all-targets -- -D warnings`: clean.
- `cargo test --no-fail-fast`: 1,950 passed, 0 failed, 3 ignored.

The test run compiled the memo with its state held as a tuple; the struct it holds now
was introduced for a Clippy finding after that run, and Clippy and the trait unit tests
were rerun clean on the final bytes. The main checkout at `c9865e1` passed the same
gate before this work was merged, with 1,595 tests passing and three ignored.

## What remained open on 2026-09-06

This section preserves the state at the original gate. The 2026-09-10 qualification
below supersedes its frontend-control and fuzz-matrix statements without changing what
the earlier run established.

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

## Frontend controls and local qualification, 2026-09-10

The earlier frontend limitation is superseded by `--compiler-limits` on `check`,
`fmt`, `fix`, `serve`, `lsp`, and `mcp`. The
[tooling design](../design/tooling.md#declared-compiler-profile) owns its schema and
operation boundaries. Other commands expose no profile control, and their request-aware
stages use `V1`. Older ordinary `Result` conveniences also use `V1`; the migrated formerly
infallible convenience surface uses the internal unbounded profile and preserves typed
errors from covered fallible allocation paths.

Each configurable frontend operation forwards its validated profile into its compiler
requests.
Exercising the answer limit exposed a publication gap: CLI `fmt` and `fix` prepared edits
before admitting their final reports. Both now prepare stdout and stderr before committing
edits. `check` uses one request through diagnostic projection and report preparation.
Text and JSON preparation share the same cumulative answer budget.

The formatter also used an unbounded `read_to_string` before source admission. It now
shares the project loader's chunked, budgeted UTF-8 reader. An integration fixture places
invalid UTF-8 beyond a one-byte source allowance: the bounded reader reports the source
limit before reaching those bytes; the default allowance reports the encoding error. Both
leave the file unchanged.

Project discovery no longer creates an unmetered `OsString` through
`DirEntry::file_name`. Ambient and confined discovery open retained `cap_std` directory
handles, then visit names from fallibly grown caller-owned buffers. Linux validates and
admits each `getdents64` record before scanning its bytes. Windows parses native UTF-16
records, preserves valid astral names, and retains every ill-formed `.wzi` candidate in
metered storage before choosing one canonically. Both paths scan the complete directory,
so host entry order and native batch packing cannot change a successful result or its
total bill. The macOS `getattrlistbulk` branch has the same caller-owned-buffer and
per-record boundary; other Unix targets return a typed unsupported I/O result.

Linux and Windows exercise the native boundary at runtime, including exact and one-under
limits, malformed names or records, callback failure, cancellation, and retained-root
confinement. The macOS branch is compile-checked with denied-warning Clippy; it has not
been run on a macOS host.

`crates/wzi/tests/compiler_limits.rs` drives the real commands through ordinary success,
malformed configuration, budget refusal, repeated requests, a refused editor update
followed by a successful update, and unchanged files after report refusal. Unit tests
cover every field's supported boundaries, duplicate and non-object rejection, cumulative
UTF-8 answer bytes, and sticky cancellation. This delivers G-024's frontend profile
control.

The Linux memory runner executes three generated cases twice: a wide import and call
graph, bounded inferred-type growth, and a declared work-budget refusal. Each process has
an address-space ceiling, a wall-clock deadline, bounded streamed logs, no core dump, and
owned process-group cleanup. It requires the expected typed result, deterministic output,
stable workloads, an unchanged compiler binary, and an unchanged source manifest. The
frozen-source 2026-09-12 invocation and result are:

```text
python3 scripts/compiler_memory_gate.py --output target/compiler-memory-checkpoint --address-space-mib 1024 --timeout-seconds 60 --build-timeout-seconds 900
exit 0
```

| Field | Result |
| --- | --- |
| Report status / provenance status | `pass` / `stable` |
| Report SHA-256 | `4b15ea79f91f1503b89869cd770adb2872b4b8020659afeca704ffeca58caf81` |
| Harness SHA-256 | `dd496d247d2e0d58783ac030da5a537e2a0c974ecc7d47bbd8169aaa71b9c37b` |
| Compiler SHA-256 | `2f17b17bb4b41640814bd6cd5c478e206bdb98126be21892b4e2ebfe289c2feb` |
| Logical source digest | `3b896316285937dc7ad15713ad3a0db3d779b7849e0ceff9198d49e175da622c` in the before-build, after-build, and after-run manifests |
| Source-manifest file SHA-256 | `88a48dedd89d00abb3bae80ff39d4b609991a15c7c9e55e9c7bcde91f8d13ac0` for all three manifest files |
| Address-space ceiling | 1,073,741,824 bytes through Linux `RLIMIT_AS` |
| Per-case status and peak RSS | Wide import and call graph: `pass`, 68,924/69,232 KiB; bounded inferred-type growth: `pass`, 42,608/42,496 KiB; declared work-budget refusal: `pass`, 17,508/17,508 KiB |

The [permanent fuzzing matrix](fuzzing-matrix-2026-09-10.md) supplies the G-024
compiler-budget fuzz target. It observes lex, parse, lower, analysis, check and formatter
results through their canonical normal-retirement boundaries, retains one metered answer
through publication, and compares the complete deterministic usage. On the frozen
2026-09-12 bytes, its three retirement tests and four fuzz-workspace tests passed, strict
all-target fuzz Clippy passed, and all six tracked seeds completed two deterministic direct
replays. Its final seven-target local AFL qualification and real corpus minimization have
not run.

These are local, source-bound measurements on one Linux host. G-024 remains open because
the CI-equivalent hosted memory and fuzz jobs have not run at the pinned revision, and no
milestone is declared held.

## Lifecycle qualification, 2026-09-12

The 2026-09-10 extension established typed request boundaries and measured the named
process workloads. It did not establish bounded cleanup for every object those requests
create. Later owner-by-owner reviews found gaps in type marking, the application-owned
`Checked` lifecycle, formatted output, active query-error text and Salsa-owned query
storage. Follow-up implementation repaired and tested the first four; the Salsa-owned gap
keeps G-024 open before hosted evidence is considered.

Unifier type marking now stages its encounter-ordered unique free-variable writes in
prepaid scratch storage. Before publication it batch-reserves an open transaction's trail
capacity, admits every scratch, `Ty::Error`, and trail owner, and charges both scratch
retirement and the final write pass. No compiler-control call or allocation occurs after
the final poll: publication writes the bindings and trail, then drops the prepaid plan.
Exact and one-under work and storage tests cover transaction and non-transaction paths;
ordinary failure, cancellation, and panic are injected at every owner-admission and
polling boundary. This repairs the type-mark producer. The complete `Checked`-graph
producer is covered below; Salsa lifecycle coverage remains open.

The whole-program `check_memo` query materializes a module vector and `Arc`-owned checked
result. Producer-side permits now cover the `PartialChecked`, `CheckedProgram`, and
returned `Arc` shells before construction; nested owners transfer into those shells,
recoverable rejection retires partial graphs, and table storage settles before
`ReadyChecked` publication. Focused tests pin exact and one-under work and storage
boundaries and inject ordinary failure, cancellation, and panic at publication and
rejection boundaries. The same field order and formulas back `Checked::prepare_temporary`:
it returns `PreparedTemporaryChecked` only after the complete field-by-field drop walk is
prepaid. A consumer can retain that wrapper through its last use; immediate retirement uses
the same preparation and then drops it. Request-scoped inventory, rename, REPL and
differential consumers use that boundary, while ordinary public results transfer to the
application. REPL compilation also keeps its `ModuleData` collection behind
`PreparedReplModules`, whose complete collection-retirement walk is prepaid before the
last use. Focused cleanup tests pin world and module preparation, every owned field's
formula, combined exact and one-under work and storage boundaries, and error, cancellation
and panic at every poll. This is implemented and tested evidence for the application-owned
whole-checker producer and temporary-retirement boundary.

REPL source rendering, offset calculation, rename and fresh-name work build text through
fallible owned producers. Prepared compiler rejections and source answers either retire or
transfer; temporary diagnostics, rendered source, formatter output or fallback, and a
taken name retire on their request boundary. Exact and one-under normal paths plus
cancellation, panic and rollback tests cover those owners. Runtime `Printed` and `Panicked`
answers and VM-initialization output remain governed by the accepted `ExecutionProfile`.

The formatter now prepays retirement for a nonempty returned `String` before rendering.
Whitespace copies use the shared text producer, so empty output remains a zero-owner case.
An unstable-output diagnostic collection admits its vector shell, slot, `Diagnostic` and
message before construction. Public convenience formatting transfers its returned text to
the application. A request-scoped `QueryAnswer`, including formatted text, instead retires
each owned field after the response callback and before `try_publish`.

Production `QueryError::Request` messages can only be built by the controlled
`request_error` formatter. The service, both MCP eras and LSP borrow an active message to
prepare the response, retire it, and only then seal publication. A callback panic
invalidates the request. While the request remains active, a recoverable
`QueryError::Compiler(CompilerError::Load)` normally retires its admitted aggregate, path and
message on this boundary. A semantic rename rejection normally retires its admitted aggregate
and message while `rename_query_error` converts it to controlled request text. A stop on
either path uses prepaid abnormal destruction. Other `QueryError::Compiler` variants preserve
their sticky stopped reason rather than running a normal retirement walk.
Focused formatter and query tests pin exact and one-under ownership, empty and nonempty
text, partial cancellation, response-preparation failure and panic on these audited paths.

The LSP notification-failure boundary borrows the active `QueryError` while preparing one
`window/showMessage`, then uses `prepare_query_error` to retire request text or a
recoverable load failure before calling `try_publish` exactly once. Sticky compiler stops
win; the fallback streams their display form without allocating a second formatted
`String`. Initialization, document-lifecycle and diagnostic-publication failures use the
same controlled preparation and publication rule.

Temporary LSP replies explicitly own `Hover`, `Location`, `WorkspaceChange`, formatting
output, and completion `Symbol` and `Fit` collections. They prepare the wire reply while
borrowing those values, retire every owner that was not transferred, and then publish.
Code actions borrow or controlled-copy their output fields and recursively retire the real
diagnostics. Hole-fit conversion transfers the fit list while retiring every discarded
field, and `Fit` has the same canonical retirement when a completion discards it. Every
diagnostic and per-file vector retires after preparation, and staged document-map shells
are prepaid temporaries. Focused tests cover exact and one-under limits, cancellation,
panic, UTF-16 payload preservation, rename-file changes and unchanged document state.

The CLI request owners used by session opening, analysis, `check`, `fix`, and `fmt` route
pre-publication failures through one borrowed human, JSON, or SARIF preparer. That boundary
normally retires a controlled message or an active `CompilerError::Load` aggregate, path,
and message before sealing the request once. A stopped compiler error remains sticky.
Missing-path discovery therefore leaves its load failure active until the CLI has prepared
the selected output. Focused tests measure the exact boundary, refuse work, storage, and
answer bytes one unit short, and cover cancellation without changing the stopped request's
usage.

Salsa owns input, memo, revision and output storage whose allocation and final database
destruction do not pass through a complete compiler retirement interface. Flat proxy
charges for creating or dropping a `RootDatabase` were removed because they did not
measure the state Salsa actually owned. The retained Linux `RLIMIT_AS` result remains a
valid measurement of its three workloads, but it is not evidence of an owner-by-owner
cleanup bound or of the retained-state plateau required by G-024.

Application-owned source, module, target, checker-output and answer paths continue to use
their declared request limits. This qualification narrows the earlier phrase "the whole
query spine": query execution enters the profile, while Salsa-lifecycle coverage remains
implementation work.
The [compiler-owned query-spine proposal](compiler-owned-query-spine-2026-09-12.md) records
the proposed replacement boundary. No G-024 or G-025 milestone is declared held.

> **2026-10-02:** the lex, parse, lower and analyze results now live in compiler-owned cells
> of their arena records, admitted before their work and released with their records,
> instead of in Salsa memos ([spine record](compiler-owned-spine-2026-10-02.md)). Salsa
> still owns the inputs, their revisions and the whole-program check memo, so the gap stated
> above is narrower but open.
>
> **2026-10-03:** the whole-program check now lives in a cell of its program record, also
> admitted before its work and released with the record, and a live session owns its active
> and spare versions through two roots whose release frees what only they kept alive, so no
> Salsa memo remains ([spine record](compiler-owned-spine-2026-10-02.md)). Salsa still owns
> the source, module and program inputs and their revisions, so the gap stated above stays
> open until they move to the arenas.
>
> **2026-10-03, stage 3:** the source, module and program inputs are arena records as well,
> owned by the roots of the requests, session versions and one-shot uses that admitted them,
> and Salsa is removed from the workspace and both lockfiles
> ([spine record](compiler-owned-spine-2026-10-02.md)). No incremental compiler state lives
> outside the arenas, so the Salsa-lifecycle gap stated above is closed in the
> implementation. The retained-state plateau over owner counts and logical capacity is the
> evidence still to come, and no G-024 milestone is declared held.
>
> **2026-10-03, stage 4:** the retention gate holds every owner count and the logical
> capacity to the plateau rule beside its structural bounds, and a release soak keeps every
> live-bytes floor, owner count and logical capacity flat across its seven workloads, buffer
> open and close among them ([results](../../benchmarks/editor-retention/RESULTS.md)). That
> is the retained-state evidence G-024's holds clause names; holding the row is the owner's
> decision, and its other conditions stay open.

## Determinism-pass phase accounting, 2026-09-12

The implemented shared text and collection producers admit destruction work before
construction. `compiler_control::materialize::OwnedText` is the canonical append-only text
owner; the `CompilerRequest` facade's temporary-copy and formatting methods delegate to
that implementation. The collection driver charges an admitted shell once, each visited
slot once, and any child callback work, then performs one final poll. An owning finish performs
one leading poll before invoking the driver and adds no other poll. A stop at that leading
poll drops the prepaid owner without starting the retirement walk; abnormal destruction
after a sticky stop relies on the permit. The shared append-only text owner combines its
first nonempty retirement permit with the atomic charge that admits the first materialized
bytes. Empty copies, empty formatting chunks, and empty retirement own no work; later
appends reuse the first permit. These are helper contracts and do not close a compiler-wide
ownership milestone.

The determinism pass has a hard-pinned, success-only composition test over the
[aliased-channel acceptance case](../../crates/wizc/tests/fixtures/embedded/programs/determinism/aliased_channel_arguments_cannot_enter_a_deterministic_helper-01.wzi).
Each top-level stage runs under a separate control, and the test requires every named bill
and their checked sum to match the integrated pass:

| Stage | Work | Logical storage | Diagnostics |
| --- | ---: | ---: | ---: |
| Output construction | 15 | 224 | 0 |
| Workspace construction | 70 | 2,240 | 0 |
| Channel-shape solve | 534 | 7,480 | 0 |
| Deterministic reachability | 599 | 7,232 | 0 |
| Checker scan | 55,932 | 657,748 | 1 |
| Workspace retirement | 10,713 | 7,872 | 0 |
| Output publication | 19 | 32 | 0 |
| **Integrated pass** | **67,882** | **682,828** | **1** |

The earlier [adversarial audit](artifacts/adversarial-audit-2026-09-12/01-gate-failures.md)
recorded a transient executable at 15,949 work and 144,180 storage against an in-progress
assertion of 16,053 work and 145,204 storage. It did not retain that executable's exact
source or a phase and owner breakdown. The later persistent workspace, trie, environment,
return-frame, value-list and callable-list rewrite changed representation and phase
ownership. Neither transient total is a comparable baseline for the final source, and
this record does not assign their difference to a named owner.

The composition test is backed by focused exact and one-under boundaries and abnormal
failure, cancellation and panic injection for environment merge, the traversal's
`Stack<Frame>`, return-frame push and discard, and both typed persistent lists. This is
evidence for those determinism-pass owners. It does not close the Salsa lifecycle gap
above and makes no G-024 or G-025 milestone claim.

## Persistent frontend admission, 2026-10-09

A security review of the completed request-budget work found two lifetime owners outside
one `CompilerRequest`: the LSP reader queue and each shared query `Service`. Individual
64 MiB frames could accumulate as parsed JSON values and queued request IDs while the
serial consumer worked. Successful opens and buffer publications could likewise
accumulate across fresh request budgets.

[ADR-0154](../decisions/0154-persistent-frontends-bound-state-before-publication.md)
closes those gaps at their owners. LSP simultaneously caps its queue at 64 frames and
64 MiB of aggregate message bodies, admits request IDs with their frames, and continues
to recognize valid cancellation notifications after overload. The service recomputes
prospective program, active-and-spare module, input-text and buffer totals before callbacks
or publication. A refused, cancelled, or panicking service edit discards its staged spare,
so an unapproved compiler version cannot survive outside the ledger. Exact and one-over
tests cover both ledgers; successive shrinking edits prove that replacement releases
resident capacity, and close releases the whole document's capacity.

These fixed connection-lifetime ceilings do not alter this record's per-operation
accounting units or the meaning of `--compiler-limits`. A server still creates a fresh
compiler budget for each request. It now has a separate, explicit admission rule for the
state that survives that request.

## G-024 acceptance inventory, 2026-10-09

The Salsa lifecycle gap is closed in the implementation. G-024's qualifications
remain bound to the revisions that ran them; the new semantic assembly owners
and persistent frontend admission do not acquire qualification from an earlier
memory, fuzz or retention run. This inventory records the evidence available at
the reviewed combined base `98b729cb` without declaring the row held.

| Acceptance clause | Implementation and retained evidence | Remaining boundary |
| --- | --- | --- |
| Declared operation budgets, bounded diagnostics and typed refusal or cancellation | Compiler controls, producer admission, normal retirement and publication cover lexing, parsing, lowering, analysis, checking, formatting and editor queries. The preceding lifecycle sections own their exact and one-under limits and abnormal-exit controls. The [spine record](compiler-owned-spine-2026-10-02.md#2026-10-09-retained-coordinate-and-identity-assembly-inputs) records the new retained coordinate and binding owners. | Source controls establish the named boundaries, not a bound on total process residency. New owners require applicable retained qualification. |
| One frontend profile control on CLI, LSP and MCP | The validated `--compiler-limits` profile reaches check, fmt, fix, serve, LSP and both MCP eras; `crates/wzi/tests/compiler_limits.rs` pins these actual command paths. [ADR-0154](../decisions/0154-persistent-frontends-bound-state-before-publication.md) separately bounds connection-lifetime state before publication. | Resident ceilings preserve per-operation accounting; they do not replace it or the retention plateau. |
| Compiler-owned input, result-cell, session-version and database lifetimes | The source, module and program arenas, phase/check cells and active/spare roots replaced Salsa on 2026-10-03. Their admission and owner-by-owner retirement are in the [spine implementation record](compiler-owned-spine-2026-10-02.md). | Salsa removal is implemented. Later semantic archive owners still need their own applicable retained-state evidence. |
| A nightly memory-ceiling job on the approved CI-equivalent runner | The checked-in `compiler-memory` job runs `scripts/compiler_memory_gate.py`, retains `target/compiler-memory-gate/`, and is selected by scheduled or requested nightly runs. The runner executes graph growth, inferred-type growth and declared refusal twice under Linux `RLIMIT_AS`. Local passes are recorded at `e912df1` and `d44141f`; the [September declaration](milestone-declarations-2026-09-22.md#the-gate) records the memory nightly among the Linux gates at `d44141f`. | The declaration names WSL2 Linux with the pinned toolchain as CI-equivalent and excludes hosted runners by the owner's decision. The nightly memory logs are in the private records mirror, not copied into this checkout. Windows checks do not reproduce `RLIMIT_AS`; no new memory run is inferred. |
| G-025's fuzzed deterministic budget-diagnostic matrix | Source qualification ran at `b12c8fe` on 2026-09-13. The [retained nightly manifest](artifacts/fuzz-nightly-d44141f/manifest.json) binds the 2026-09-17 local run to `d44141f7efe9bac60f2845b5a167b047b224cfb5`, its sources, runner and toolchain. `compiler_budgets` passed deterministic seed replay and corpus minimization with 13,150 executions, 198 corpus entries and no saved crash or hang. | Five minutes per target is a finite nightly window. The target is delivered and G-025 is held by the September declaration; those reports do not qualify later source bytes. |
| Retained state plateaus at fixed live project size | The [2026-10-03 retention run](../../benchmarks/editor-retention/RESULTS.md#soak-2026-10-03json) at `82d34b2077ef71f387caa7b672875f2af0bccbb7` covers alternating edits, discarded candidates, budget failures, cancellation, file cycling, buffer open/close and session cycling. All seven first/second-half live-byte floors are equal; twelve owner dimensions and logical capacity hold one value. | The run predates semantic assembly retention and ADR-0154. Byte sensitivity is about 1.9 to 7.5 bytes per operation depending on workload; owner floors have zero allowance. A finite plateau cannot see growth below that sensitivity or growth that stopped before sampling, and live bytes are not RSS. |
| Declaration from retained evidence | The owner, or the release delegate ADR-0167 names for M1, reviews applicability and declares rows in a batch under ADR-0148. | No G-024 declaration is made here. |

The named remaining gaps are retained memory and retained-state applicability for
the integrated semantic archive and persistent frontend changes, followed by
the declaration under [ADR-0167](../decisions/0167-the-integrator-declares-m1-rows-as-release-delegate.md). The historical memory raw logs also remain a private
artifact dependency for that review. This audit identifies no remaining Salsa
migration or missing frontend profile control. Unattended memory, fuzz and soak
jobs supply their own source-bound evidence; ordinary checks are not relabeled
as those qualifications.

The shared base also adds debug-only source inspections. The database's empty
parse dependency bill is therefore 32 work and 1,344 storage in debug, retaining
26 work and 1,088 storage in release. Its lowering dependency bill is 41 work
and 1,536 storage in debug, retaining 34 work and 1,280 storage in release;
exclusive empty lowering is 3 work and 128 storage in debug, 2 and 128 in
release. The consumer formulas include the lexer's EOF visit, the parser's five
inspection work units and three records plus two four-slot vectors, and the
lowerer's root inspection. Existing cold, warm, spare and one-under controls
continue to exercise these bills without changing production limits.


### 2026-10-09 semantic archive owner observations

The first semantic-owner stage, `93ba2770`, added fourteen semantic dimensions from the actual active
and spare compiler roots, in addition to the existing twelve input, trait and arena
dimensions. The [retention reference](../../benchmarks/editor-retention/README.md#the-rule)
defines their owned-occurrence domain. Shared artifacts count per owned occurrence,
including bodies retained inside determinism records; caller-held result snapshots are
excluded. Assembly and namespace weak handles count as owners of their allocation
identity, even when the corresponding payload has expired.

The query snapshots admitted published and spare handles before walking the graph,
releases state locks before traversal, charges and polls counted occurrences and uses
checked increments. The existing bounded result-handle retirement remains unchanged;
this observation does not add another retirement of the compiler payload. Success,
exact and one-under work/storage, ordinary failure, cancellation and panic controls
cover both one-root and two-root queries. Separate edit controls retain active/spare
counts through refused, cancelled and discarded preparations, and exclude external
snapshots. Every new dimension feeds the ordinary gate's bounds, floors and raw JSON.

This closes the source-level observation gap for these semantic owners. Applicable
retained memory and soak evidence for the integrated changes and the owner's weekly
declaration remain outstanding; the October 3 plateau and private historical memory
artifacts keep the revisions and limitations stated above.


The added validity control found that the older retention generator's `step0_0` and
similar names produce `noncanonical-name` errors on the current compiler, suppressing
stored global phases. The generator now uses canonical module-scoped `step0`, `step1`
and subsequent names and requires a diagnostic-free program. Its functions construct
and read a module's `StepValue` record, preserving arithmetic behavior while exercising
stored shape results. A focused workload control requires nonzero stored linearity,
effect, reach, determinism and shape owners. This changes the fixture being measured;
its results are not attributed to the October 3 source or compared as the same workload.

The request-scoped projection stage also counts each retained projection's World and
coordinate weak anchors, bringing the ordinary owner inventory to twenty-eight
dimensions. These handles preserve allocation identity without retaining World or
coordinate payloads. They are admitted before capture, observed per owned projection
occurrence, bounded by the projection count, and included in normal retirement and the
ordinary gate's zero-allowance floors and raw JSON. The source-bound ordinary controls
remain distinct from unattended memory and soak qualification.

The initial-catalog stage separates admitted immutable keys, initial versions, buckets,
initial constant types and weak World identity from each request's evaluated replacements,
evaluation epoch and mapping cache. Reuse compares the complete initial type vector
under exact live World and coordinate allocation guards. Every request replacement is
admitted before insertion and fully retired; sharing facts does not omit their payload
from normal retirement. Constructor, capture, reuse and replacement controls exercise
exact and one-under work/storage and ordinary failure, cancellation and panic at each
admission and poll. A refused or aborted request leaves retained initial versions intact.

Five new initial-catalog owner dimensions bring the ordinary inventory to thirty-three.
They count actual retained initial records, facts payload occurrences, initial vector
version handles and World/coordinate weak anchors, not unique allocations or total
process residency. The complete retained query, floor, bounds, growth and JSON controls
consume them. Expired anchors remain owned occurrences. This extends source observation;
historical nightly, fuzz and soak records keep their original revisions and limitations.

A rebinding map's temporary entry carrier admits its key/pair retirement before it takes
ownership of the rebound key. Its vacant case constructs the independently admitted
value and transfers the pair to the existing map; its occupied case preserves duplicate
refusal. The controlled key lookup, capacity and value bills remain. Direct callback
failure, cancellation and panic controls keep the target unchanged, alongside the
existing all-admission/all-poll rebinding controls and normal payload retirement.

### 2026-10-09 scalar type retirement inspection

Standalone scalar type retirement visits the existing type directly, without creating a
scratch workspace. `Int`, `Float`, `Bool`, `Str`, `Never`, `Error`, `Param` and `Var`
each charge one inspection work unit, poll cancellation and return the complete payload
retirement bill of one. The owning consumer still charges that bill: inspection plus
normal retirement costs two work units and zero inspection storage. Previously the same
payload bill required four inspection work units, 160 storage bytes and two temporary
workspace owners. Construction of the type itself keeps its original admission.

Containers retain the iterative workspace producer, including empty tuples, structs and
enums. The existing exact composite and workspace controls remain; workspace abnormal
controls now use a unit tuple that actually constructs that workspace. Scalar controls
pin all eight variants, one-under inspection and final-retirement refusal, pre-cancel,
charge and poll failure/cancellation/panic, unchanged sources and equality of the scalar
payload weight with the complete composite walk. The source is `implemented` and these
controls are `tested`; the retained ordinary owner graph remains the thirty-three
dimensions observed at the initial-catalog stage, without refreshed unattended evidence.

### 2026-10-09 immutable inference retirement bill

Each frozen `StoredBody` owns one scalar containing its complete normal retirement bill.
Before constructing that record or its `Arc`, its producer walks all six owned fields in
the existing order: identity key, source, frozen tables, projection, dependencies and
optional constant type. The full child walks retain their charges, scratch admission and
cancellation polls. If their record sum is `P`, the producer checked-adds one for the new
scalar's own retirement. That scalar admits an actual eight-byte logical slot and one
abnormal-retirement unit before construction, and charges its derivation. Relative to
the full field walk, capture adds two work units and eight storage bytes. Refusal or an
abnormal exit leaves already admitted pending fields outside publication.

The frozen record exposes its key through a readonly getter and no field can be mutated
after capture. Repeated inspection visits the record and scalar, charges two work units,
polls and returns `P+1`, with zero inspection storage. An owned `Arc` occurrence inspects
its handle too: three work units and the complete `P+3` payload. Normal retirement still
charges that returned payload on every occurrence, including shared and nested diagnostic
body handles. No reference count removes a charge. Source, World, coordinate, constant
version and summary invalidation still govern reuse independently of this scalar.

Complete-field comparisons cover constants, defaults, nominal calls, coordinate fallback,
same-World body reuse and expired anchors. Producer, observer, inspection and actual final
retirement controls cover exact and one-under limits, ordinary failure, cancellation,
panic and checked arithmetic overflow. The added `inference_retirement_bills` field on
the doc-hidden public `RetainedSemanticOwners` is an additive Rust consumer change. It
counts actual slots per owned body occurrence, equals the inference and frozen-body
counts, and participates in all twenty-two semantic and thirty-four ordinary dimensions.
This is `implemented` source with `tested` controls. Applicable unattended qualification
and the coordinated quiet scale matrix remain separate acceptance work.

### 2026-10-09 immutable phase retirement bills

Stored linearity, reach, effect and determinism records now capture their complete normal
retirement bill before freezing. They use the same two plain producer and inspection
functions as the inference body. The canonical ordered fields remain result/projection
for linearity and reach, result/dependencies/projection for effects, and
result/bodies/effects/projection for determinism. The existing treatment of the module
index is unchanged. Nested bodies and every shared payload occurrence remain in that
walk; the bill records no reference-count discount.

For each canonical record sum `P`, capture admits eight logical bytes and one scalar
liability before constructing `P+1`, adds two work units to the full field walk, checks
arithmetic and polls. The private fields expose no mutation after capture. Record
inspection consumes two work and zero storage; each Arc adds an actual charged handle
visit, for three inspection work and the full `P+3` payload. Existing normal retirement
consumers still charge that complete payload on every owned occurrence.

Four additive doc-hidden public counters count these actual slots:
`linearity_retirement_bills`, `effect_retirement_bills`, `reach_retirement_bills` and
`determinism_retirement_bills`. Exhaustive Rust struct literals must supply them. Each
equals its phase result count in the unchanged active/spare compiler-root domain. The
charged, polled observer walks outside state locks. All twenty-six semantic dimensions
feed thirty-eight ordinary dimensions; the retention record owns their current evidence.
The preceding twenty-two/thirty-four observation and unattended results retain their
original source and applicability. Quiet production Tier A and Tier B remain required.

### 2026-10-10 scalar retirement consumer controls

Standalone scalar retirement inspection still returns the full normal payload bill,
which the owning consumer charges. Inspection no longer constructs a traversal
workspace: each scalar root removes three inspection work units, 160 storage bytes and
two scratch-owner admissions. Composite roots retain their workspace and abnormal-exit
controls.

The determinism phase fixture now directly counts thirty-three scalar roots; removing
the prelude cursor leaves thirty-two. Their tested retirement bills are 10,648/3,360 and
10,634/3,136 work/storage, with integrated totals 68,663/690,276 and 68,512/688,380.
Exact and one-under work, storage and diagnostic limits retain their typed refusals.
Cleanup controls pin the actual scalar/container bills and all sixty-nine admissions
in the nested resource fixture. Final-boundary cancellation fires at work 21/storage
352 and remains sticky. Receiver controls pin admission totals 209, 86 and 164 for
viable, mismatched and missing-bound candidates, and continue sweeping every actual
admission and poll for failure, cancellation and panic.

These are source-bound ordinary controls for the repaired consumer tests. The preserved
failed integrated run remains failed; historical measurements retain their revisions.
Final combined qualification, quiet Tier A and Tier B, and unattended applicability
remain separate acceptance work.

### 2026-10-10 final integrated Tier A qualification

The clean compiler at `0476ae39` completed all four release shapes with before/after
input identity and met every regular 100K Tier A limit. The
[current compiler matrix](../../benchmarks/scale/RESULTS.md#2026-10-10-current-compiler-matrix)
owns the measurements and retained external record identities. This qualifies the
coordinated Tier A scale requirement at that revision. It does not refresh the historical
unattended memory, soak, fuzz or hosted-runner evidence. Current Tier B and the
applicability judgment ADR-0143 requires remain due, so G-024 is not declared held.
