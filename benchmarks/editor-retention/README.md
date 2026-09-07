# Editor retention measurement

This directory measures what a long-lived compiler session still owns after many
editor operations, the retained-state half of
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).

It is not a byte ceiling. A session is allowed to hold whatever a project of its size
costs; what it may not do is hold more because more edits have gone by. The rule is a
**plateau**: with the live project size fixed, retained live bytes and retained owner
counts stop growing.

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
| `cancelled-edits` | an edit whose request is withdrawn after a swept delay, so the sweep covers withdrawal before, during and after the work |
| `file-cycling` | edits rotating through 100 modules while the live project size stays fixed |
| `session-cycles` | a whole session opened, edited and dropped |

Each workload discards a warmup, then samples live bytes and the session's retained
owner counts at thirty-two intervals plus the end. The warmup is an eighth of the run or
twice the workload's working set, whichever is larger: a session's first check of each
file it touches populates caches that exist to be populated, and `file-cycling` touches
a hundred of them, so sampling that fill-up would read it as growth.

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

The retained owner counts are checked separately and absolutely: the source-input count
never changes, spare source inputs never exceed the active ones, and there is never more
than one spare program input. Those are the owners that would grow first if a discarded
candidate stopped being reclaimed.

## Running it

The fast gate is the default and runs with every `cargo test`: 2,000 alternating edits,
500 prepared and discarded, 1,000 budget failures, 300 cancelled edits, 600 file-cycling
edits and 200 session cycles. It takes about two minutes in a debug build, most of it
checking rather than retention, because a one-token edit still re-checks the whole
program.

```sh
cargo test -p wizc --test retention
```

The soak runs the full counts (100,000 alternating edits, 100,000 prepared and
discarded, 25,000 budget failures, 25,000 cancelled edits, 50,000 file-cycling edits,
50,000 session cycles) and prints one JSON record:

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
