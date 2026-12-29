# Memory-engine benchmarks

This corpus compares the Cranelift tier, after parsing, checking, and WIR-M compilation, with
paired Go programs on a named machine. The results are information, and no ratio is a pass mark
([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)).
Every operation is lowered natively; a program the lowering refuses fails the run.
Each runner then repeats the workload until at
least 250 ms has elapsed and reports time per iteration. The Wizzy runner times with
counters disabled, repeats once outside the timed region with counters enabled, and
refuses an instrumentation-dependent output change.
The Go reference is built ahead of measurement, runs with one logical processor, and
implements Wizzy's value semantics explicitly where Go's native slice assignment would
alias. Its `frame_reuse` workload routes every cell through a package-level sink so Go's
escape analysis cannot stack-allocate what the Wizzy side is being measured on. The
`WIZZY_BENCH_SALT` knob salts only the Go side; any value other than its default of 1
fails the checksum comparison by construction, so it is a tamper check, not a parameter.

The seven committed workloads cover recursive allocation churn, unique and shared COW,
100k joined and 100k unjoined green-thread fan-out, a one-million-node iterative drop,
same-frame reuse, and mixed list/map churn. Every pair must print the same checksum. Allocation, free, reuse
and system-allocation totals and the peak are evidence from the untimed run.

Each workload takes its size as an optional argument and runs the full workload without one. The
corpus runs each once at the small size its `// args:` line names, on the VM, as native code and as
a linked executable, against the `.stdout` beside it. The memory and linked suites run without
arguments and check the full result against `.full.stdout`, the checksum from the Go reference.

`python3 benchmarks/run.py memory --time --go <go>` runs them ([benchmarks/README.md](../README.md)):
it counts each workload on native code and checks the full output. On a quiet host it also
times both implementations and checks every sample against that same output. Use
`--only cow_unique` to select one workload. The [M1 results](RESULTS.md) predate
the native engine in [ADR-0236](../../docs/decisions/0236-native-code-holds-machine-values-and-runs-each-task-on-its-own-stack.md).

Nim ARC/ORC, Swift ARC, shared-atomic stress, and the executable Wasm smoke remain separate
rows because this Windows host has none of those toolchains and `Shared` is not in the
pre-package language surface.

The runtime workloads that are not about the memory engine (JSON, strings, maps, interfaces,
channels, a compiler-like graph, `zstd` through a native binding, startup, size and RSS) are in
[benchmarks/runtime/](../runtime/README.md).
