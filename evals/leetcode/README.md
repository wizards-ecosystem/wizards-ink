# LeetCode comparison suite

130 LeetCode problems solved in Wizzy, Python, Go and Rust. Each driver reads one input file
and prints one line, so the same input gives the same output in every language. The suite
shows how much code each language needs for the same task and how long a whole process takes.
It is test material, not language law.

| Path | What it holds |
| --- | --- |
| `suite.json` | One entry per problem: id, title, family, name, solver names, and the pinned input and output |
| `compare.py` | The runner |
| `problems/<name>.wzi` | The Wizzy solution with inline `test` blocks |
| `comparisons/<family>/<name>/main.{wzi,py,go,rs}` | The four drivers |
| `results/` | Ignored: build outputs and `compare.json` |

## Run

```
python3 evals/leetcode/compare.py --wzi target/release/wzi
```

It needs `wzi`, Python, `go` and `rustc` (edition 2024) on `PATH`. Go and Rust drivers are
built into `results/build/`. Options: `--filter TEXT` (problem id or name), `--languages wzi py
go rs`, `--runs N` (default 5). It prints one table, writes `results/compare.json`, and exits
nonzero if any output differs from its pin or a requested tool is missing. An entry marked
`unordered` (permutations, subsets) compares its rows in any order.

`crates/wizc/tests/corpus.rs` checks every problem and runs every Wizzy driver against its pin.

## What the numbers mean

- Lines: nonblank, non-comment lines of the solver's top-level declarations plus every
  declaration they name, transitively (methods come with their type). Input decoding, output
  formatting and `main` are not counted.
- Milliseconds: median wall time of N runs of the whole process, including startup, input
  parsing and, for Wizzy, the frontend. They are observations from one machine; there is no
  pass mark beyond equal output
  ([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)).

The earlier full qualification (oracles over random inputs, allocation observers, micro-benchmarks,
probe programs, readability reviews and the disposition of all 150 catalogue problems) is at
[the evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/evals/leetcode/README.md).
