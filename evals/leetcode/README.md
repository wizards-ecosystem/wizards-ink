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
go rs`, `--runs N` (default 5). Add `wzi-native` to `--languages` to build and time a
standalone executable with the supplied `--wzi` toolchain, alongside the default `wzi run`
baseline. A native build needs the staged target linker and runtime archives; a failed build is
reported as a failure, never replaced by a VM run. Use `--output PATH` and `--build-dir DIR`
to retain results outside the checkout. It prints one table, writes JSON to `results/compare.json`
by default, and exits nonzero on a build failure, an output mismatch or a missing tool. An entry marked
`unordered` (permutations, subsets) compares its rows in any order.

`crates/wizc/tests/corpus.rs` checks every problem and runs every Wizzy driver against its pin.

## What the numbers mean

- Lines: nonblank, non-comment lines of the solver's top-level declarations plus every
  declaration they name, transitively (methods come with their type). Input decoding, output
  formatting and `main` are not counted.
- Milliseconds: median wall time of N runs of the whole process, including startup, input
  parsing and, for `wzi run`, the frontend. The `wzi-native`, Go and Rust times exclude their
  builds; the native Wizzy result records build time and compiler path separately in JSON. These
  are observations from one machine; Go uses `go build -trimpath`, Rust uses `rustc -O`, and
  Wizzy uses its staged standalone target. Compiler settings and runtime environments differ.
  There is no pass mark beyond equal output
  ([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)).

The earlier full qualification (oracles over random inputs, allocation observers, micro-benchmarks,
probe programs, readability reviews and the disposition of all 150 catalogue problems) is at
[the evidence tag](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/evals/leetcode/README.md).
