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

`zstd_binding` (with its `zstd_errors` module) is in `host/`: it needs a real native library, so it
runs only under the benchmark driver, not in the corpus. It can join it once a corpus case can lock a
real native library. `http` and `crawl` connect to their own listener, which the simulated host
connects as a loopback network does, so the corpus runs them.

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
`http.get`, printed as `latency min_ms=.. median_ms=.. p99_ms=..` when the program is given the
argument `latency`, which `run.py` passes when it times it. It keeps the `latency` lines
of every sample under `rows[].time.vm.latency`. The clock reads whole milliseconds, so a loopback request that takes less than a
millisecond reads 0 and the figures are coarse; a microsecond figure needs a finer clock than `std.time`
has.

Startup is `wzi run examples/v0.1/hello.wzi` by wall clock. Binary size is the release `wzi` and
`runtime_bench` in every record. Peak RSS is the process's `ru_maxrss` after the samples, with the figure before the
samples beside it, so the cost of parsing, checking and compiling is visible.

## Run

`python3 benchmarks/run.py runtime [--time] [--only <workload>]` runs these with the rest of the runtime
suite ([benchmarks/README.md](../README.md)). A row where Wizzy loses is published with its cause. A VM
sample is one run minus parse and check: it includes compiling the program to bytecode, and the Rust
sample has no such step. `zstd_binding` builds `libzstd` from the vendored sources in
`crates/wizc/tests/fixtures/native/zstd` with `cc`, or with MinGW's `gcc` on Windows. Actors wait on M6.

Each workload outside `host/` takes its size as an optional argument and runs the full workload
without one. The corpus runs each once at the small size its `// args:` line names,
on the VM, as native code and as a linked executable, against the `.stdout` beside it.

`runtime_bench count <main.wzi> [<module.wzi>...]|<project> [-- <argument>...]` runs one program once
on the VM and prints its output, its image size and the runtime counters, the instructions dispatched
in total and by kind among them.
