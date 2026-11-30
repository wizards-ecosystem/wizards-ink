# Runtime benchmarks

Workloads a Wizzy program reaches in M2, run on the bytecode VM that `wzi run` uses, beside a Rust
program doing the same work where one exists. The numbers are information: no ratio is a pass mark
([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)), and a record
describes the machine, revision and run that produced it.

| workload | what it does | Rust baseline |
| --- | --- | --- |
| `json` | builds a 1,500-record document, parses it into typed records, writes it back | `serde_json` |
| `strings` | trim, lowercase, split, contains, replace and join over 30,000 lines | `std` |
| `maps` | `Map<Int, Int>` and `Map<String, Int>` inserts, lookups and iteration | `HashMap` |
| `interfaces` | bound generic calls through `conform` over three types | trait generics |
| `channels` | four tasks send 80,000 values through a 64-slot channel to one receiver | threads and `sync_channel` |
| `graph` | a compiler-like module graph: interned names, dependency edges, topological order, depths | `HashMap`, `Vec` |
| `http` | a loopback `std.http` server task answers 300 sequential `http.get` requests from the client in the same program | none |
| `crawl` | the server serves a 120-page link graph; the client crawls it breadth-first from `/page/0`, up to 8 concurrent fetch tasks, with a visited set | none |
| `zstd_binding` | compresses and restores 200 KB through the `libzstd` native binding | none |
| `zstd_pure` | the same bytes through a greedy LZ compressor written in Wizzy | the same algorithm in Rust |
| `zstd_control` | only the data generation and checksum the two `zstd` workloads share | the same in Rust |

`zstd_binding` and `zstd_pure` do different compressors, so their checksum is that of the restored
bytes, which must equal the input's; the compressed sizes are printed as `detail` lines. Subtract
`zstd_control` from both to compare the compression itself. No Rust zstd is in the workspace, so
`zstd_binding` has no Rust baseline.

`http` and `crawl` bind an ephemeral port on `127.0.0.1`, so a run needs no free fixed port. Each
ends the program with `exit(0)` once the client is done, because `http.serve` runs until accepting
fails. They have no Rust baseline, so their rows carry the VM column and the checksum agreement
between processes only. The `http` checksum sums every response body's value and length; the `crawl`
checksum folds the pages in discovery order (each level is fetched concurrently and joined in spawn
order, so the order is deterministic) and adds the body bytes, and the program refuses to print unless it
reached all 120 pages.

Latency is the `http` workload's per-request wall time from `std.time`'s monotonic clock around each
`http.get`, printed as `latency min_ms=.. median_ms=.. p99_ms=..`. The runner keeps `latency` lines out
of the checksum comparison (they differ by run) and records one object per sample under
`rows[].vm.latency_ms`. The clock reads whole milliseconds, so a loopback request that takes less than a
millisecond reads 0 and the figures are coarse; a microsecond figure needs a finer clock than `std.time`
has.

Startup is `wzi run examples/v0.1/hello.wzi` by wall clock. Binary size is the release `wzi` and
`runtime_bench`. Peak RSS is the process's `ru_maxrss` after the samples, with the figure before the
samples beside it, so the cost of parsing, checking and compiling is visible.

## Discipline

- Warm-ups are run and discarded (`--warmups`, default 2), then `--samples` timed runs (default 7).
- Every workload prints `checksum N` and the VM and Rust checksums must be equal; `run.py` exits
  nonzero on a disagreement and marks the row.
- Each row is measured in at least two separate processes, alternating which implementation goes
  first. The noise floor is the relative difference between those processes' medians, reported per row
  and as the largest over the record. A difference between two numbers smaller than the noise floor is
  not a difference.
- A row where Wizzy loses is published with its cause, never dropped or normalised. The VM is the
  product column. A VM sample is one `wzi run` launch minus parse and check: it includes compiling the
  program to bytecode (`setup.compile`, in nanoseconds in the record), and the Rust sample has no such step.
- The record holds host, load average at start and end of every row, revision and whether the tree was
  clean, toolchain, parameters and the hashes of both binaries. A record taken while the machine is busy
  says so; its numbers are noisy and are compared only within that record.
- Raw records are retained outside the tree on the evidence tag of the declaration that cites them.
  `run.py` refuses an output path inside the repository. Nothing here is a test and nothing asserts a
  timing.

## Not measured yet

- `http` and `crawl` are written and wired but no record includes them yet.
- Actors wait on M6.
- macOS: unexecuted. Windows: the `zstd_binding` row is skipped, because the native binding fixtures
  build on Linux only, and peak RSS is empty.

## Run

On the machine to be recorded:

```sh
cargo build --release -p wzi
cargo build --release -p wizc --example runtime_bench
python3 benchmarks/runtime/run.py --out /path/outside/the/tree/record.json
```

`--only <workload>` repeats a subset, and `--samples`, `--warmups` and `--processes` change the run.
`zstd_binding` builds `libzstd` from the vendored sources in
`crates/wizc/tests/fixtures/native/zstd` with `cc`.

## Counts

`runtime_bench count <main.wzi> [<module.wzi>...]` runs a program once on the VM and prints its
output with the runtime counters: allocations, retains and releases, and the instructions the VM
dispatched, in total and by kind. Counts do not depend on the machine or its load, so they compare
across hosts and revisions where times cannot.
