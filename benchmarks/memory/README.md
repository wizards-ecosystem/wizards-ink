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
alias.

The seven committed workloads cover recursive allocation churn, unique and shared COW,
100k green-thread fan-out, a one-million-node iterative drop, same-frame reuse, and mixed
list/map churn. Every pair must print the same checksum. `cow_clones`, balanced
allocation/free totals, deferred queue peaks and drain batches are evidence from the
untimed run, not benchmark decoration.

Run on Windows PowerShell with Go on `PATH`, or name a portable compiler directly:

```powershell
./benchmarks/memory/run.ps1 -Samples 3
./benchmarks/memory/run.ps1 -GoExe C:/toolchains/go/bin/go.exe -Out result.json
./benchmarks/memory/run.ps1 -Samples 5 -RequireGate
```

`-RequireGate` exits nonzero unless every measured case is at most 1.5× its Go reference.
A failed gate is a result: it blocks the v0.2 exit rather than being normalized away.
The held five-sample result and its historical VM baseline are recorded in
[RESULTS.md](RESULTS.md).
Nim ARC/ORC, Swift ARC, shared-atomic stress, and the executable Wasm smoke remain separate
rows because this Windows host has none of those toolchains and `Shared` is not in the
pre-package language surface.
