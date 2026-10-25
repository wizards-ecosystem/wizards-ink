# Memory-engine benchmark gate

This corpus measures the Cranelift tier after parsing, checking, and WIR-M compilation.
Operations not yet lowered natively cross the generic VM boundary described by ADR-0086;
the package gate additionally requires every committed workload's hot path to be natively
lowered. The Wizzy runner verifies that requirement over reachable control-flow and
recursive call cycles before it warms the workload. Each runner then repeats it until at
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
100k green-thread fan-out, a one-million-node iterative drop, same-frame reuse, and mixed
list/map churn. Every pair must print the same checksum. `cow_clones`, balanced
allocation/free totals, deferred queue peaks and drain batches are evidence from the
untimed run, not benchmark decoration.

Run under PowerShell 7 on Windows or Linux, with Go on `PATH` or named by `-GoExe`, or name a
portable compiler directly:

```powershell
./benchmarks/memory/run.ps1 -Samples 3
./benchmarks/memory/run.ps1 -GoExe C:/toolchains/go/bin/go.exe -Out result.json
./benchmarks/memory/run.ps1 -Samples 5 -RequireGate -Out result.json
```

When a Go compiler is unavailable, an existing reference executable may be used only when
its identity and toolchain are explicit:

```powershell
./benchmarks/memory/run.ps1 -PrebuiltGoRunner C:/artifacts/go-reference.exe `
    -PrebuiltGoSha256 <expected-sha256> `
    -PrebuiltGoVersion "go version go1.26.4 windows/amd64" -Out result.json
```

The script verifies the supplied SHA-256 before execution. Schema-3 output, which is what
the runner emits, retains every raw runner response, the computed medians, toolchain
versions, executable hashes, and the hashes of `reference.go`, this script, and every
workload. It adds what schema 2 lacked: the commit and tree the measurement was taken
from, and whether that source was clean. That binding is the whole point of the schema
bump, because a number nobody can trace to reachable source is not evidence. Counter sets
may grow within a schema; a removed or renamed field bumps it.
`-RequireGate` requires `-Out` and exits nonzero unless every measured case is at most
1.5× its Go reference. Preserve that JSON with any gate claim; a failed gate is a result
rather than something to normalize away. [RESULTS.md](RESULTS.md) records each retained
run, newest first, and states for each what it does and does not establish.

Nim ARC/ORC, Swift ARC, shared-atomic stress, and the executable Wasm smoke remain separate
rows because this Windows host has none of those toolchains and `Shared` is not in the
pre-package language surface.
