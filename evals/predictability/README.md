# Predictability study materials

This directory holds the materials for the semantic-predictability study: sixteen short
Wizzy programs, the questions readers answer about them, the fixed answer keys, and the
protocol that runs the sessions. Roadmap row G-030 holds on the keys agreeing with every
admitting backend; the six-reader sessions are row G-136, a public-preview gate
([ADR-0166](../../docs/decisions/0166-the-reader-study-gates-the-public-preview.md)). The
sessions have not run; no result is recorded here. Nothing here is language law: `docs/decisions/` and `docs/spec/`
remain authoritative, and a snippet that disagrees with them is evidence for the owner.

| Path | What it holds |
| --- | --- |
| `snippets/sNN_name.wzi` | The sixteen programs readers see, without comments |
| `expected/sNN_name.txt` | Each program's retained run: exit status, stdout, stderr, and its `wzi effects --json` facts |
| `reader-sheet.md` | What readers get: instructions, primer, confidence scale, tools, questions |
| `answer-key.md` | Each question's answer with its evidence in `expected/`; never shown to readers |
| `protocol.md` | Recruitment, independence, timing, scoring, the repair rule and the analysis |

## Checking the keys

From the repository root, after `cargo build -p wzi`:

```sh
cargo test -p wzi --test cli every_predictability_snippet_runs_as_its_answer_key_says
cargo test -p wizc --test determinism predictability_keys_hold_on_every_backend
cargo test -p wizc --test determinism predictability_keys_hold_under_every_seeded_schedule -- --ignored
```

The first runs every snippet through `wzi run` and `wzi effects --json` from `snippets/`
and compares each `expected/` file byte for byte. The second runs every snippet on the
bytecode VM, on the native tier (which must enter native code) and on the tree walker,
and compares exit status, stdout, stderr and the effect rows with the key. The tree
walker refuses the seven snippets that spawn tasks (S07 to S11, S14, S15) with its
`structured concurrency needs the bytecode VM` panic, and the test requires that refusal
for exactly those seven. The third is a soak that runs every snippet under eight seeded
schedules and requires the same stdout, exit status and first failure line. A failing
comparison means the compiler or a snippet changed: decide which is right before touching
a key, and after the first counted session a key never changes
(see [Materials are fixed](protocol.md#materials-are-fixed)).

To run one snippet the way a reader does in phase 2, work in `snippets/`:

```sh
wzi run s09_backlog.wzi
wzi effects --json s09_backlog.wzi
```

## Leftover results close in spawn order

[ADR-0163](../../docs/decisions/0163-a-scope-owns-its-childrens-leftover-results.md) and
[spec chapter 11](../../docs/spec/11-concurrency.md#taskt) say a scope closes the results
no `join` took "in spawn order", and the VM does: a scope that spawns `render("a")`,
`render("b")` and `render("c")`, joins none and prints in each result's `close`, prints
`discard a`, `discard b`, `discard c`. `a_scope_closes_its_leftover_results_in_spawn_order`
in `crates/wizc/tests/concurrency.rs` pins that order at a normal end, around joined
results, and on a child's failure, a panic, a cancellation and `exit`. Earlier revisions
closed them newest first, so S14 leaves at most one result unjoined per scope and no
question asks for the order of several; adding one is a materials change for before the
first counted session.
