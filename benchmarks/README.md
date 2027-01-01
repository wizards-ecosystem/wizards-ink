# Benchmarks

`benchmarks/run.py` is the one entry point. It builds the release `wzi` and the benchmark examples,
runs a suite and writes one JSON record to `<out>/<commit>/<suite>.json`, outside the tree
(`~/wizzy-bench` by default; a dirty tree's commit gets `-dirty`).

```sh
python3 benchmarks/run.py runtime            # counters only
python3 benchmarks/run.py memory --time --go ~/opt/go1.27.0/bin/go
python3 benchmarks/run.py compiler --time
python3 benchmarks/run.py linked --candidate /path/to/toolchain/bin/wzi --time --out /path/to/records
python3 benchmarks/run.py linked --candidate /path/to/new/bin/wzi --reference-wzi /path/to/old/bin/wzi --time --out /path/to/records
python3 benchmarks/run.py compare A.json B.json
python3 benchmarks/run.py results RUN.json   # rewrites that suite's RESULTS.md
```

| Suite | Programs | Counters | Information (`--time`) |
| --- | --- | --- | --- |
| `runtime` | [Are We Fast Yet](are-we-fast-yet/README.md) and [Benchmarks Game](benchmarks-game/README.md) programs at their verified size, each checked against its `.stdout`, and the [runtime workloads](runtime/README.md) | On the VM: instructions dispatched, allocations, retains, releases, copy-on-write clones, image bytes | VM time beside the Rust baseline where one exists (their checksums must agree), peak RSS |
| `memory` | The [memory-engine workloads](memory/README.md) | Native allocations, frees, reuses and peak live objects, and image bytes | Native time beside the [Go reference](memory/reference.go), which must print the same output |
| `compiler` | The Wizzy compiler (`compiler/`) checking its own project and typing the bodies of every example; stage 0 opening the generated [scale](scale/README.md) projects | The Wizzy compiler's VM counters; stage 0's work and storage units for a cold open; `perf stat` user instructions for `wzi check compiler` when `perf` can count them, otherwise the record says why it could not | Cold open and the editor operations at `--lines` (100,000 by default) |
| `linked` | All Are We Fast Yet ports, including Havlak, and all seven memory workloads at their full default size | Each executable must match its committed `.stdout` (Are We Fast Yet) or `.full.stdout` (memory) byte for byte | Builds with the supplied staged `wzi`, pins one allowed Linux CPU, and times each executable as a fresh process. An optional staged reference is built and timed identically. |

## Measured results

The December 29 linked and runtime runs, December 30 memory run and compiler measurements
retained on January 1, 2027, used the same Intel Core i7-10510U machine.

- The [linked native results](LINKED_RESULTS.md) cover 19 standalone executables built by
  the self-hosted compiler from `dc80a5f35`. The workloads and harness came from
  `5929066b1`. Each workload had 14 timed launches with one compiler candidate.
- The [runtime results](runtime/RESULTS.md) compare the bytecode VM with Rust.
  Rust was faster on all eight paired workloads.
- The [compiler results](scale/RESULTS.md) cover three projects of more than a million
  lines each. Cold opens at `5fafeda6b` took 37.338 to 46.980 seconds. Completion and rename exceeded their
  [reference times](scale/README.md#thresholds).

The [native memory comparison](memory/RESULTS.md) times seven workloads against Go.
Go was faster on six workloads. Wizzy was faster on shared copy-on-write.

Counters do not depend on the machine or its load, so they are the regression signal: `compare`
flags any that moved by more than half a percent. A program whose result depends on host network
timing (`http`, `crawl`) is timed but not counted, and one that reads standard input is counted but not timed. Wall time, peak RSS and binary size are information
([ADR-0176](../docs/decisions/0176-performance-numbers-are-information-not-doors.md)): `--time` measures
them only when the one-minute load average is under 0.3, otherwise the record says it skipped them.
`--any-load` times a host that is never quiet, such as a hosted runner, and the record says why it was
not. A published number comes from the quiet-host procedure of
[ADR-0171](../docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md). The runtime suite reports medians and ranges over `--samples`
runs in each of `--processes` processes. Startup times use that many fresh launches.
Memory uses `--samples` fresh processes per implementation, each measuring repeated
iterations after one warmup. Compiler timings come from one session per shape with
eight repeated edits and four concurrent clients. `compare` shows `~` where two ranges overlap. A `RESULTS.md` is generated from a named run and is never
edited by hand. A release measures nothing: it cites the last quiet-host run by commit.

For a retained compiler collector record, pass the original `record.json` to `results` beside
its hashed stdout/stderr files, `retention-identity.json`, `retained-build/` and
`report-method-source.py`. The formatter verifies those retained files and writes
`scale/RESULTS.md` and its sanitized [JSON summary](scale/RESULTS.json), using the original
record's hash. The summary carries every workload, operation outcome, deliberate safety probe,
sample count and table input. It publishes aggregate latencies; raw logs and samples remain
outside the tree. The recorded date identifies retention, and the initial load observation
describes the start of collection.

The `linked` suite requires `--time` and a quiet Linux host. Use `--any-load` only when recording a noisy host explicitly. Each group has `--warmups` untimed launches and `--samples` timed launches; `--processes` sets the number of groups. The external JSON record includes every sample, median, range, standard deviation, coefficient of variation, build and execution commands, compiler and executable SHA-256, source and expected-output SHA-256, machine name and CPU affinity. Every time includes process launch. `results` writes `LINKED_RESULTS.md` from the record, showing every measured row and both gains and losses when a reference was supplied. Do not compare these launch times to the `memory` suite's Go reference, which reports internal iteration time after startup.
