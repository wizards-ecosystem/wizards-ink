<!-- WZAUDIT: text_bench counter rerun for WZA-008 and WZA-009. -->

# Min Stack counter rerun at `0f3049a`

All twelve retained Min Stack counter runs pass at clean
`0f3049a8c149f1836d155b65c61dc30cc08022ca`, with the expected program output on both
backends. Retains grow linearly and no run makes a list clone. Tree-walker retains and
all stated clone counts agree with the `1c23e98` repair evidence. VM retains do not: they
are `72N + 6`, where the
[repair evidence](../../../docs/research/artifacts/runtime-owner-bounds-f31e56c/README.md)
states `77N + 8`.

These are Windows GNU dev-profile operation counts. The raw record retains elapsed fields;
they are not benchmark measurements.

## Build

The driver is the existing `crates/wizc/examples/text_bench.rs`. It was built in the dev
profile in a clean detached checkout at `0f3049a`, with `CARGO_TARGET_DIR` inside that
checkout's ignored `target/` folder:

```sh
cargo +1.97.1 build -p wizc --example text_bench --locked
```

The build exits 0 with rustc 1.97.1 (`8bab26f4f`) and cargo 1.97.1 (`c980f4866`) on
`x86_64-pc-windows-gnu`. The binary SHA-256 is
`ebcecc66ad541827b5ade62b527b804ea89604f26cb2ef038d0ffd91d40793d1`. `git status --porcelain`
in the checkout is empty before and after the build. [text-bench-0f3049a.json](text-bench-0f3049a.json)
records the command, working directory, exit, versions and binary identity.

## Runs

Each workload is read in place from the retained
[`4c6a214` counter investigation](../../../docs/research/artifacts/minstack-cost-4c6a214/report.md).
Before any run, the SHA-256 of each of the six workloads matches the digest that
investigation's `workloads.json`, `controls.json` or `phase.json` records for it. Each
workload then runs once per backend from the repository root, with absolute paths:

```sh
text_bench.exe <workload.wzi> <tree|vm>
```

All twelve runs exit 0 with empty stderr and the program output the retained records
expect. The source and binary digests are unchanged after every run. The JSON retains each
exact command, exit code, stdout SHA-256 and complete counters object.

## Counts

`4c6a214` rows come from the original report and its raw run records. `1c23e98` rows give
the counts the repair evidence states: retains and list clones at 1,000 push/pop pairs,
and the `86N + 16` tree and `77N + 8` VM retain fits at 2,000 and 4,000 pairs. It states no
allocation counts, no clone counts at the larger sizes, and no counts for the concrete or
fill-only controls. Bold cells differ from the repair evidence.

| Workload | Evidence | VM retains | Tree retains | VM COW | Tree COW | VM allocations | Tree allocations |
|---|---|---:|---:|---:|---:|---:|---:|
| `minstack_1000.wzi` | `4c6a214` | 5,080,008 | 5,589,516 | 0 | 1,000 | 18,004 | 19,005 |
| | `1c23e98` repair | 77,008 | 86,016 | 0 | 0 | not stated | not stated |
| | `0f3049a` | **72,006** | 86,016 | 0 | 0 | 18,004 | 18,005 |
| `minstack_2000.wzi` | `4c6a214` | 20,160,008 | 22,179,016 | 0 | 2,000 | 36,004 | 38,005 |
| | `1c23e98` repair | 154,008 | 172,016 | not stated | not stated | not stated | not stated |
| | `0f3049a` | **144,006** | 172,016 | 0 | 0 | 36,004 | 36,005 |
| `minstack_4000.wzi` | `4c6a214` | 80,320,008 | 88,358,016 | 0 | 4,000 | 72,004 | 76,005 |
| | `1c23e98` repair | 308,008 | 344,016 | not stated | not stated | not stated | not stated |
| | `0f3049a` | **288,006** | 344,016 | 0 | 0 | 72,004 | 72,005 |
| `minstack_1000_concrete.wzi` | `4c6a214` | 77,008 | 586,516 | 0 | 1,000 | 18,004 | 19,005 |
| | `1c23e98` repair | not stated | not stated | not stated | not stated | not stated | not stated |
| | `0f3049a` | 72,006 | 86,016 | 0 | 0 | 18,004 | 18,005 |
| `minstack_2000_concrete.wzi` | `4c6a214` | 154,008 | 2,173,016 | 0 | 2,000 | 36,004 | 38,005 |
| | `1c23e98` repair | not stated | not stated | not stated | not stated | not stated | not stated |
| | `0f3049a` | 144,006 | 172,016 | 0 | 0 | 36,004 | 36,005 |
| `minstack_1000_fill_only.wzi` | `4c6a214` | 3,042,004 | 3,048,010 | 0 | 0 | 9,004 | 9,004 |
| | `1c23e98` repair | not stated | not stated | not stated | not stated | not stated | not stated |
| | `0f3049a` | 38,003 | 47,010 | 0 | 0 | 9,004 | 9,004 |

## VM retains differ from the repair evidence

VM retains in the three baseline workloads are the only counts that differ from a stated
repair count:

| Pushes and pops each | `1c23e98` repair VM retains | `0f3049a` VM retains | Difference |
|---:|---:|---:|---:|
| 1,000 | 77,008 | 72,006 | 5,002 fewer |
| 2,000 | 154,008 | 144,006 | 10,002 fewer |
| 4,000 | 308,008 | 288,006 | 20,002 fewer |

Each is `5N + 2` below the repair fit. The later
[VM retain bisect](vm-retain-bisect-0f3049a.md) measures `1c23e98` at `77N + 8` and finds
the change in `cc2b201`, whose parent `ce56921` still records `77N + 8`. Tree retains at all three sizes and the zero tree and
VM clone counts at 1,000 pairs agree with the repair evidence.

## Counts the repair evidence does not state

Both concrete `List<Entry>` controls now record the same retains, clones and allocations as
the generic workload of the same size, on both backends; at `4c6a214` they differed by
`5N² + 3N` retains. The fill-only control makes zero clones on both backends, as it did at
`4c6a214`. Tree allocations in the fill/drain workloads are N below their `4c6a214`
counts, the same number as the clones that no longer occur; VM and fill-only allocations
are unchanged. The `live` counter is zero at the end of all twelve runs.
