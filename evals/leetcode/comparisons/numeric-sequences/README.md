<!-- WZAUDIT: seventeen original-domain numeric sequence comparisons. -->

# Seventeen numeric sequence comparisons

This family compares the existing Wizzy solutions for LC33, LC42, LC45, LC53,
LC55, LC70, LC121, LC152, LC153, LC198, LC213, LC268, LC300, LC322, LC739,
LC746 and LC875 with concrete Python, Go and Rust solutions. The
[scorecards](scorecards.md) separate required correctness, source costs,
allocator observations, process times and independent source review. The
catalog denominator remains 150; these seventeen and the earlier eight arrays
do not establish 76 qualified solutions, human-reader evidence or M1 signoff.

Each `main.wzi` preserves its original solver body. LC213 also preserves
`rob_interval`; LC875 also preserves `hours_needed`. The contract binds all
nineteen complete function spans, original file hashes and unchanged historical
manifest rows. The three reference languages implement equivalent algorithms
with their ordinary language idioms. Solver code and file/protocol wrappers
have separate source counts and cost descriptions.

## Inputs and complete answers

Drivers accept one file. Each line contains an integer parameter followed by
the numeric input, separated by spaces. LC33 uses the search target, LC322 the
coin amount and LC875 the allowed hours. LC70 uses a scalar stair count and an
empty numeric payload. Every other parameter must be zero.

Each output line begins `R`, followed by the complete integer answer. LC55 is
exactly `R 0` or `R 1`. An absent optional result is `R none`; LC739 returns
every distance, including all 100,000 entries at its original maximum.
Missing, extra, malformed, noncanonical or wrong output stops qualification.

[cases.json](cases.json) declares bounded exhaustive small domains, named edges,
every original maximum and a separate native diagnostic population. Original
constraints stay beside each algorithm in [contract.json](contract.json).
Empty-input, negative-amount and insufficient-hours extensions are identified
separately and never used to relax an original case.

The independent oracle uses index enumeration, explicit jump graphs,
prefix/suffix bounds, combinatorial step counting, interval products,
reachable subset sums, quadratic subsequence tables, coin-total graphs,
temperature positions and weighted stair paths. Its small expectations are
checked against independent exhaustive enumeration. Metamorphic controls check
reversal, scaling, translation and circular rotation where applicable.

LC152's input promise requires every contiguous subarray product to fit signed
32-bit bounds. Validation uses zero-separated segment products and the special
negative endpoint case; controls independently enumerate every interval.
LC875 uses 64-bit sums for up to 10,000 piles of 1,000,000,000 bananas. The
oracle checks both feasibility and minimality of the returned speed, including
the full sum of 10,000,000,000,000.

## Running the family

Run from the repository root with Python, Go, the pinned Rust toolchain and a
source-attested release Wizzy binary. Use a new path for every receipt.

```sh
python -c "import os, sys; sys.path.insert(0, 'evals/leetcode/harness'); from evidence import DEFAULT_WZI, provenance, write_json; os.environ['CARGO_BUILD_JOBS']='1'; write_json('target/numeric-wzi-build.json', provenance(DEFAULT_WZI, build=True))"
python evals/leetcode/harness/compare_arrays.py --family numeric-sequences --inventory
python evals/leetcode/harness/compare_arrays.py --family numeric-sequences --build-drivers --output target/numeric-build.json
python evals/leetcode/harness/compare_arrays.py --family numeric-sequences --run --build-receipt target/numeric-build.json --wzi-receipt target/numeric-wzi-build.json --output target/numeric-run.json
```

The inventory command reports the seventeen selected domains and 4,210 cases
in the current inventory. The family selection is closed and consumed by the
contract, driver directory, oracle, build inventory and receipts. Omitting
`--family` selects the existing arrays family. Unknown families or inert flags
are refused.

The runner reuses the concrete array comparison machinery and its shared Rust
allocator observer. Receipts bind the selected family, shared input helpers,
selected oracle, complete sources, compiler inputs, tools, executable bytes,
materialized inputs and complete output artifacts. `--resume-builds PRIOR.json`
reuses only passing builds with unchanged inputs, tools, target identity, command
arguments and executables. Unknown receipt fields and changed Go targets are
refused before build dispatch. The prior failed attempt remains retained. Stale family, helper
or oracle bindings are refused before algorithm execution.

## Required and diagnostic populations

Required correctness executes the entire selected original and extension
inventory through the Wizzy VM, independent tree walker and three reference
languages. Process samples use three measured repetitions after one unmeasured
warmup by default, rotating language order. The default 1,800-second timeout
applies to each process and must be finite and positive. Required failures,
panics, timeouts and incomplete results retain raw artifacts and stop the run
with `complete: false`.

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

Required allocation observations cover Python, Go, Rust and the Wizzy VM on
the full inventory. Reference intervals start after input construction and
one solver warmup. Python reports current/peak traced bytes; Go reports actual
allocation events/bytes and heap state; Rust reports actual allocator events
and requested/deallocated bytes. Normal Rust timing binaries omit this
instrumentation. These populations are distinct and their counts are not
interchangeable.

The Wizzy public counter API measures the whole guest wrapper and teardown,
including input construction, solver and output formatting. Compiler/session,
VM and native compilation occur before its two counter intervals. Whole-process
elapsed time includes that setup and both wrapper executions; it cannot be
described as guest-only or solver-only time. Live, pooled and deferred state
after teardown stays explicit.

Native observations use exactly one named original-domain case per algorithm,
with at most 32 input values, from `native_diagnostics` in `cases.json`. Each
has fresh and warmed wrapper records when complete, body admission and actual
native/fallback transitions. A refused diagnostic retains its failure and
partial output with no fabricated counters. These observations do not qualify
full-domain native costs or asymptotic behavior; that M1 obligation remains
pending the separate native materialization repair and affected qualification.
The earlier arrays family retains its required full native population.

Process samples include startup, input, frontend work where applicable,
execution, formatting and I/O. Contended development observations establish no
quiet-host latency or universal performance ranking. Source reviewer judgments
are separate from a human study. Measurements bind the compiler inputs in
their retained receipts; later compiler changes require an explicit applicability
assessment or an affected refresh.
