<!-- WZAUDIT: eight original-domain array comparisons. -->

# Eight array algorithm comparisons

This set compares the existing Wizzy solutions for LC1, LC11, LC15, LC128,
LC167, LC217, LC238 and LC347 with concrete Python, Go and Rust solutions.
The [scorecards](scorecards.md) separate correctness, storage costs, process
observations and independent reviewer judgments. The catalog denominator stays
150; evidence for these eight tasks does not qualify the remaining 142.

Each `main.wzi` contains the original solver unchanged and a file-based wrapper.
The other three languages implement the same algorithm and result contract.
Drivers accept one file whose lines contain an integer parameter followed by
the input array, all separated by spaces. Unused parameters must be zero.
Each output line starts with `R`, followed by the complete flattened integer
result. `R` alone is an empty result; `R none` means no pair exists.

## Correctness boundary

[contract.json](contract.json) binds the original sources, solver spans, catalog,
manifest and prior reviews. [cases.json](cases.json) contains bounded exhaustive
small domains, explicit edges and every original maximum input length. Each
case is identified as original or extension. LC11's two maximum families have
checked shape-based expectations. Other outputs are checked by independent
position enumeration, multiplicity analysis, sorted runs, exact products or
frequency ranking; matching output between languages alone does not pass.
LC347 also includes `n = 100000` with `u = k = 20001`, covering every value
in the inclusive -10000 through 10000 domain and the complete answer set.

LC1 permits either index order. LC167 requires ascending one-based indices.
LC15 checks all distinct triplets, including their multiplicities in the input.
LC347 compares unordered sets in its original unique-answer domain; the separate
tied extension uses first appearance. Missing, repeated, malformed or wrong
results invalidate a run. Full results, including the dense LC15 output, are
retained rather than replaced by unchecked checksums.

## Running a comparison

Run from the repository root with Python, Go, the pinned Rust toolchain and a
source-attested release Wizzy binary available. Use a new path for every receipt;
existing receipts are never overwritten.

The same runner also consumes `--family numeric-sequences` for the separate
[seventeen-task family](../numeric-sequences/README.md). Omitting `--family`
continues to select arrays, whose full native population remains required.
Build continuation additionally binds the selected family, shared input helper
and selected oracle. Historical array measurements keep their original runner,
case and compiler identities; they are not relabeled as new measurements.

```sh
python -c "import os, sys; sys.path.insert(0, 'evals/leetcode/harness'); from evidence import DEFAULT_WZI, provenance, write_json; os.environ['CARGO_BUILD_JOBS']='1'; write_json('target/wzi-build.json', provenance(DEFAULT_WZI, build=True))"
python evals/leetcode/harness/compare_arrays.py --inventory
python evals/leetcode/harness/compare_arrays.py --build-drivers --output target/arrays-build.json
python evals/leetcode/harness/compare_arrays.py --run --build-receipt target/arrays-build.json --wzi-receipt target/wzi-build.json --output target/arrays-run.json
```

The Wizzy receipt uses the existing `harness/evidence.py` `provenance` operation
with `build=True`, then `write_json`. It records the actual release build,
compiler inputs and executable hash. An unattested existing binary is refused.
The build operation records actual tool paths and executable hashes, Go target
settings, all build commands and a separately locked observer dependency graph.
It compiles with one Rust job into this checkout's own `target` directory.
`--resume-builds PRIOR.json` continues an interrupted build using only passing
builds with unchanged commands, tools, sources and executable bytes. Original
failed attempts remain in the referenced receipt.

`--run` defaults to three measured repetitions and one unmeasured warmup per
language, with a 1,800-second limit per process. The order rotates between
repetitions. Every correctness run, warmup and repetition checks complete results.
An explicit `--timeout` must be finite and positive; invalid values are refused
before builds or execution begin.
Wizzy's VM and tree walker independently run the same input inventory. Raw stdout,
stderr and materialized input files accompany a checkpointed JSON record.
Timeouts, execution failures and wrong answers retain their evidence and stop
qualification. A receipt with `complete: false` is incomplete.

## Measurement boundaries

Go drivers check result and allocation-row writes and fail on delivery errors.
The solver, result framing and counter interval stay unchanged. The retained
[scorecards](scorecards.json) own the original driver source hashes, wrapper sizes,
allocation values and process samples. Those records describe their measured
drivers; checking writes does not turn them into measurements of a corrected binary.
Solver size and readability judgments remain bound to the unchanged solver code.

Across all three comparison families, the separate Windows output-delivery
qualification passed 42 builds, 252 boundary checks and 86 complete Go populations.
In the tested closed-pipe cases, historical drivers exited successfully while
checked drivers failed with the observed Windows panic/exit 2. The closed-stderr
diagnostic is deliberately unobserved: its attribution uses the exact successful
twin, source order and captured empty stdout. The populations retain the original
input order and labels, with the LC347 maximum-cardinality supplement counted
separately. New typed allocation rows and whole-process observations keep their
own source and binary identities; they do not replace the retained scorecards
or establish a quiet timing ranking.

Process timings include startup, file input, parsing, solver execution, output
formatting and output delivery; Wizzy also includes frontend work. Development
samples gathered alongside other work do not establish quiet-host latency,
execution-only speed or a universal language ranking.

Python's `tracemalloc`, Go's `runtime.MemStats` and the shared Rust allocator
observer each establish a real interval after input construction, around the
solver after one unmeasured warmup. Python reports current and peak traced bytes.
Go reports allocation/free events, total allocated bytes and heap bytes before
and after; collection can affect these values. Rust reports actual allocation,
deallocation and reallocation events, requested bytes and bytes deallocated.
Successful reallocation requests count their full new size. Rust does not infer
live bytes by subtracting those counters. Normal Rust timing executables contain
no allocator observer.

Wizzy's public counters cannot isolate an ordinary source-level solver call with
constructed guest arguments. Its concrete observer therefore measures the whole
guest wrapper and guest teardown, including reading, parsing, input construction,
solver and output formatting. Compiler and VM construction occur before the
interval. Fresh-process and after-one-prior-wrapper records preserve pool state
as the public counter API specifies. Native observations include per-body
admission and actual transition/fallback counters; an admitted region or a
fallback is not a claim that a whole user function executed natively.

These populations and intervals are different. The scorecards report them
separately and never subtract guessed input costs or rank incomparable counts.
The original 1,073-case batch and the added LC347 maximum-cardinality case have
separate receipts and timing populations. Their full inputs and outputs remain
retained. Adding the explicit case shifts generated small-case labels; the
original labels and batches stay preserved, with semantic/order continuity
recorded separately.

Cost qualification covers the canonical source algorithms and checked VM/reference
paths. The retained native observations show correct outputs, but a separate small
list-to-set diagnostic exposed extra native COW/full-list materialization. They do
not qualify equivalent native asymptotic cost. Whole native observer time also
includes compiler/JIT work and two wrapper executions; the counter interval has
the narrower boundary described above. The native repair is a separate stage.

Readability scores are independent Sol reviewer judgments about cited sources;
they are not findings from a human study or M1 signoff.
