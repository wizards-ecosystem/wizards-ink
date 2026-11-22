# The Computer Language Benchmarks Game, in Wizzy

These are fresh Wizzy programs for eight of the
[Benchmarks Game](https://benchmarksgame-team.pages.debian.net/benchmarksgame/) problems. Each one
is checked against the reference output the site publishes for its small input. The `.stdout` beside
each program is that file, byte for byte; for `mandelbrot` it is a binary PBM. The site's
descriptions fix the algorithm and the output; no program text is taken from it. The site credits
its programs to their authors under the Revised BSD licence.

| Program | Input | What it exercises |
| --- | --- | --- |
| `nbody.wzi` | 1000 steps | `Float` arithmetic, `sqrt`, `{:.9}` formatting |
| `fannkuchredux.wzi` | n = 7 | permutation indexing and swaps |
| `fasta.wzi` | n = 1000 | a linear congruential generator, cumulative tables, 60-column text |
| `knucleotide.wzi` | `fasta` output on stdin | `Map` counting, sorting by key, `{:.3}` percentages |
| `revcomp.wzi` | `fasta` output on stdin | reading lines, reversing and complementing |
| `soak/spectralnorm.wzi` | n = 100 | nested `Float` loops |
| `soak/mandelbrot.wzi` | 200 × 200 | bit packing and `io.write_bytes` |
| `soak/binarytrees.wzi` | depth 10 | recursive value trees and their release |

The corpus runner runs the five top-level programs on the VM and on native code at those inputs. The
stdin programs read the site's input from the `// stdin:` lines at the top of the file. The three
programs under `soak/` take too long for a debug-build run, so the ignored corpus test
`every_slow_benchmark_behaves_as_recorded` runs them instead.

Run one from the repository root, optionally with a size:
`wzi run benchmarks/benchmarks-game/nbody.wzi -- 50000000`. `knucleotide` and `revcomp` read
FASTA from stdin.

Two problems are left out: `regex-redux` because Wizzy has no regular expressions, and `pidigits`
because it has no arbitrary-precision integers (`Int128` is the widest).
