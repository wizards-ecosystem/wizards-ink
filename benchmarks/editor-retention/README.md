# Editor retention measurement

This directory measures what a long-lived compiler session still owns after many
editor operations, the retained-state half of
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).

It is not a byte ceiling. A session is allowed to hold whatever a project of its size
costs; what it may not do is hold more because more edits have gone by. The rule is a
**plateau**: with the live project size fixed, retained live bytes, retained owner counts
and the arenas' logical capacity stop growing.

## What runs

`crates/wizc/tests/retention.rs` is both the gate and the soak. It generates synthetic
projects in a scratch directory and drives them through the public `Session` API, the
same path `wzi`, the language server and the MCP service use. It installs a counting
global allocator, because live allocated bytes is the quantity the plateau is about;
resident set size answers a different question and answers it with the operating
system's noise in it.

| Workload | Operation, repeated |
| --- | --- |
| `alternating-edits` | two sources committed in turn to one file |
| `prepared-and-discarded` | a candidate prepared, its diagnostics read, then dropped uncommitted |
| `budget-failures` | an edit under a profile one unit of work short of the cheapest source it edits, refused partway through checking |
| `cancelled-edits` | an edit whose request a withdrawer cancels after a swept delay measured from the edit's start, so the sweep covers withdrawal before, during and after the check; every outcome is classified as completed, withdrawn during the check, or withdrawn before publication, and any other result fails the workload |
| `file-cycling` | edits rotating through 100 modules while the live project size stays fixed |
| `buffer-open-close` | editor buffers opened and closed as the language service handles them: a buffer over a project file is committed as an edit when it opens, and closing it reloads the project from disk and refreshes the session with that, replacing its graph; a buffer over a file outside the project gets a session of its own, which closing drops |
| `session-cycles` | a whole session opened, edited and dropped |

Each workload discards a warmup, then samples live bytes and the session's retained
owner counts at thirty-two intervals plus the end. The warmup is an eighth of the run or
twice the workload's working set, whichever is larger: a session's first check of each
file it touches populates caches that exist to be populated, and `file-cycling` touches
a hundred of them, so sampling that fill-up would read it as growth. The sample storage
is allocated in full before the first sample, and the harness asserts it did not grow
inside the window, so the measurement's own allocations are not in what it measures.
The withdrawer in `cancelled-edits` holds one request at a time over a rendezvous
channel and reports each outcome before the sample is taken, so it holds no backlog of
handles at sample time.

## The rule

The rule compares floors. Retained bytes are bimodal in the workloads whose operations
sometimes leave a warm candidate behind and sometimes refuse before making one: in
`cancelled-edits` the two modes are about 270 KiB apart, so any single sample says as
much about which kind of operation preceded it as about retention. A leak raises the
floor of that distribution; a warm candidate does not.

So for each workload, the smallest live-bytes sample over the second half of the window
may not exceed the smallest over the first half by more than `first / 64 + 64 KiB`.
Doubling the operations behind a sample is the comparison the plateau claim needs, and
it requires no absolute ceiling. `the_plateau_rule_rejects_linear_growth` pins that the
rule can fail.

That allowance is also the rule's sensitivity. A floor that rises by exactly the
allowance passes and one byte more fails
(`the_byte_rule_detects_growth_past_its_allowance_and_nothing_below_it`), so what a
passing run establishes is that sustained growth over the window stayed under the
allowance, not that there was none. Per operation, the smallest growth the rule can
detect is the allowance divided by the operations in the second half: about 100 bytes
per operation for the fast gate's 2,000 alternating edits, about 2 bytes per operation
for a 100,000-operation soak workload and about 8 for a 25,000-operation one. A leak
below that rate is invisible to this gate, and a failure message states the rate.

The same rule covers each of the thirty-eight owner dimensions the session reports, the arenas'
logical capacity among them, with no allowance: the smallest value over the second half
may not exceed the smallest over the first, so one record more on the floor is growth.
`an_owner_count_that_rises_inside_its_bound_fails_the_floor_rule` pins a count that rises
from one version to two, which the bounds below allow.

A leak that stops growing before the first sample leaves both floors equal, so the owner
counts are also checked absolutely against the first sample after the warmup: the
module-input count and the trait-table count never change, and the database's arenas hold
only what the session's active and spare versions own. That is two roots and two
programs, the active version of every input and the spare's one other, each input's three
names, the four phase cells of every version and each program's check cell, one
fingerprint bucket per live text or program, no roles, and a logical capacity that never
changes. Those bounds are what caught a reviewer's control in which a freed program kept
its modules: the leaked versions are keyed by content, so the leak saturated during the
warmup and every floor stayed flat
(`a_leak_that_stopped_before_the_first_sample_is_caught_by_a_bound`).
`every_retained_owner_dimension_is_gated` pins that growth in each of the thirty-eight
dimensions fails and names the owner.

The twenty-six semantic dimensions count owned occurrences reachable from the active and
spare compiler roots: archives, stored inference bodies, frozen body results, stored
linearity, effect, reach and determinism results, stored shape results, assembly inputs,
coordinate data, identity bindings, projection records, assembly World weak anchors and
namespace weak anchors, each projection's World and coordinate weak anchors, retained
initial catalogs, their immutable facts and initial version-vector handles, and their
World and coordinate weak anchors. Initial version handles count the actual vector's
owned entries; evaluated request replacements are outside retained initial facts.
Each frozen inference body also owns one admitted scalar retirement bill. Its count
equals the inference-body and frozen-body counts, including nested diagnostic handles.
Each stored linearity, effect, reach and determinism record also owns an admitted scalar
retirement bill, counted once per occurrence and equal to that phase's result count.
A shared payload counts once for every owned occurrence; these
are not counts of unique allocations. Determinism records also own stored inference
bodies, whose frozen results, projections and namespace anchors count again along that
path. Caller-held result snapshots are outside the compiler-root count.

`retained_counts_with_request` admits the existing active and spare result handles under
the database's state locks, then walks their immutable archives after releasing the locks.
The walk charges and polls every counted occurrence and checks arithmetic. Its failure,
limit refusal, cancellation or panic cannot publish or remove a version. Semantic bounds
allow the occurrences of two versions of the first warmed project; archive roots also
have an explicit bound of two. Every new dimension participates in the zero-allowance
floor check, the bounds and raw JSON. The original module, trait-table and arena counters
keep their meanings.

The current generated libraries use canonical `step0`, `step1`, and subsequent function
names. Each library also declares a `StepValue` record with its module index and constructs
it to read the input value in every function. This preserves the arithmetic behavior
while exercising stored shape results. A diagnostic-free program and nonzero stored
linearity, effect, reach, determinism and shape counts are required by the workload
control. The earlier generator used names such as `step0_0`, which now produce
`noncanonical-name` errors and suppress stored global phases; its historical observations
therefore do not establish retention of those later phase owners.

These observations cover the current semantic owners. The October 3 soak records twelve
older dimensions and remains evidence for that named revision; the expanded ordinary
gate does not refresh its soak qualification or measure total process residency.

## Running it

The fast gate is the default and runs with every `cargo test`: 2,000 alternating edits,
500 prepared and discarded, 1,000 budget failures, 300 cancelled edits, 600 file-cycling
edits, 200 buffer open-and-close cycles and 200 session cycles.

```sh
cargo test -p wizc --test retention
```

The soak runs the full counts (100,000 alternating edits, 100,000 prepared and
discarded, 25,000 budget failures, 25,000 cancelled edits, 50,000 file-cycling edits,
25,000 buffer open-and-close cycles, 50,000 session cycles) and prints one JSON record:

```sh
cargo test --release -p wizc --test retention -- --nocapture
```

with `WIZZY_RETENTION_SOAK=1` in the environment. Retain its JSON as
`soak-<date>.json` beside this file and name the machine and commit in
[RESULTS.md](RESULTS.md).

The service half of the same question — that a client's buffers and programs return to
nothing — is `repeated_buffer_cycles_leave_no_program_or_buffer_behind` in
`crates/wzi/src/queries.rs`, because the shared service's buffer list is internal to the
`wzi` binary.
