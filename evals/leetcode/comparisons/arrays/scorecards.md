<!-- WZAUDIT: evidence-bound eight-array scorecards. -->

# Eight array scorecards

All eight original domains passed complete checked outputs in Python, Go, Rust, the Wizzy VM and the independent Wizzy tree walker, including every original maximum input length. Explicit extensions passed separately. The denominator remains **150**: this stage qualifies only the named eight domains at these source hashes; prior 82-file static and historical reviews remain unchanged. No roadmap row or M1 is declared held.

Elapsed times and counters bind the arrays-stage compiler/runtime input graph `a3e86e99ee0854c1c5e334a47b97cbbd467c87637d116fc0c04a470cb4b756aa` and exact binaries in the immutable build receipts. They remain retained stage measurements after integration changes those inputs, until an explicit applicability assessment or affected refresh. Unchanged solver fidelity is a separate source fact.

Three checked process repetitions and one warmup per language were gathered during development alongside other work. Their elapsed times include startup, frontend work where applicable, file parsing, solver, formatting and output. They are contended process observations, not execution-only or quiet-host latency or a universal performance ranking.

The original 1,073-case batch is preserved with its original labels and input hashes. A separate one-case LC347 supplement reaches n=100,000 and the absolute u=k=20,001 maximum allowed by the inclusive -10,000..10,000 value range. Both full output sets are independently checked. Appending that explicit case shifts 1,033 generated small-case labels; their semantic payloads/order and original materialized batches remain identical, and original labels are not rewritten.

The [JSON scorecards](scorecards.json) retain source/review/receipt hashes and actual observations. The [method and driver contract](README.md) defines output checks and counter intervals. Original programs, original reviews and historical failures were preserved.

## Original coverage and cost

`u` is the number of distinct input values; `k` is the requested result count; `K` is the number of distinct triplets. Hash-container bounds are expected bounds, not worst-case constant-time promises. Every wrapper additionally retains O(n) parsed input and input/output text; those costs remain in process timing and the wider Wizzy counter interval.

Table counts and representative positions below come from the original measured inventory. LC347 additionally has one original-domain maximum-cardinality case in the separate supplement; its older k=20,000 family is full-output coverage, not the absolute k maximum.

| Problem | Original n maximum | Original / extension cases | Complete max-family result integers | Solver time | Solver storage |
| --- | ---: | ---: | ---: | --- | --- |
| [LC1](https://leetcode.com/problems/two-sum/) | 10000 | 132 / 2 | 2 | Expected O(n) | O(u) map entries, O(1) pair |
| [LC11](https://leetcode.com/problems/container-with-most-water/) | 100000 | 120 / 1 | 1 | O(n) | O(1) auxiliary and output storage |
| [LC15](https://leetcode.com/problems/3sum/) | 3000 | 112 / 1 | 3372750 | O(n log n + n^2 + K) | O(n + K), including sorted copy and complete K triplets |
| [LC128](https://leetcode.com/problems/longest-consecutive-sequence/) | 100000 | 126 / 0 | 1 | Expected O(n) | O(u) set entries, O(1) result |
| [LC167](https://leetcode.com/problems/two-sum-ii-input-array-is-sorted/) | 30000 | 132 / 1 | 2 | O(n) | O(1) auxiliary and output storage |
| [LC217](https://leetcode.com/problems/contains-duplicate/) | 100000 | 121 / 1 | 1 | Expected O(n) | O(u) set entries, O(1) result |
| [LC238](https://leetcode.com/problems/product-of-array-except-self/) | 100000 | 122 / 1 | 100000 | O(n) | O(n) output, O(1) additional scan state |
| [LC347](https://leetcode.com/problems/top-k-frequent-elements/) | 100000 | 198 / 3 | 2 | Expected O(n + u + k) | O(n + u + k): count map, n+1 buckets, u bucket entries and k output values |

## Source size

Columns list Wizzy / Python / Go / Rust. Physical formatting differs between languages; these counts describe the concrete checked sources and do not measure runtime instructions. Wrapper/import/observer branches are counted separately; the shared Rust helper and concrete Wizzy observer are additional tooling, not additional solvers.

| Problem | Solver source lines (W / P / G / R) | Scaffolding source lines (W / P / G / R) |
| --- | --- | --- |
| LC1 | 12 / 8 / 10 / 10 | 33 / 28 / 71 / 58 |
| LC11 | 14 / 9 / 12 / 12 | 25 / 30 / 70 / 51 |
| LC15 | 34 / 24 / 33 / 33 | 29 / 30 / 74 / 51 |
| LC128 | 18 / 11 / 21 / 18 | 25 / 30 / 70 / 53 |
| LC167 | 15 / 11 / 15 / 15 | 33 / 28 / 71 / 57 |
| LC217 | 10 / 7 / 10 / 10 | 25 / 30 / 73 / 53 |
| LC238 | 16 / 11 / 14 / 14 | 27 / 30 / 70 / 52 |
| LC347 | 20 / 14 / 24 / 25 | 26 / 30 / 70 / 53 |

## Contended process observations

Medians in seconds for the complete per-problem case batch. All three underlying samples and every warmup remain in the retained run; each sample independently checked its output. Rust timing binaries exclude the allocator observer. The Wizzy column is the bytecode VM; tree-walker correctness is separate.

| Problem | Wizzy VM | Python | Go | Rust |
| --- | ---: | ---: | ---: | ---: |
| LC1 | 0.083509 | 0.054119 | 0.009733 | 0.007290 |
| LC11 | 1.436721 | 0.082228 | 0.020318 | 0.012469 |
| LC15 | 12.653004 | 0.719781 | 0.171979 | 0.244096 |
| LC128 | 1.406801 | 0.081957 | 0.029399 | 0.019570 |
| LC167 | 0.145335 | 0.046160 | 0.008649 | 0.006482 |
| LC217 | 1.142866 | 0.063058 | 0.021956 | 0.015018 |
| LC238 | 0.615280 | 0.058492 | 0.011794 | 0.012887 |
| LC347 | 1.946527 | 0.076447 | 0.017034 | 0.012553 |

The separate LC347 absolute-cardinality case has the following one-case medians, with all three samples and its warmup retained. They are not pooled with the 201-case LC347 batch above.

| Case | Wizzy VM | Python | Go | Rust |
| --- | ---: | ---: | ---: | ---: |
| n=100,000, u=k=20,001 | 1.611132 | 0.064877 | 0.014281 | 0.010473 |

Its solver allocation rows and whole-wrapper fresh/warmed counters remain separately identified in JSON; none are added to the original batch populations.

## Actual solver allocation intervals

Representative cases are the first original maximum family for each problem; all cases have retained counters. Python current/peak values are tracked bytes. Go reports Mallocs and TotalAlloc byte deltas, with GC-dependent heap/free data retained in JSON. Rust reports allocator calls, reallocations and full requested bytes; result storage remains alive at interval end. The populations differ and are not ranked.

| Case | Python current / peak bytes | Go mallocs / allocated bytes | Rust allocations / reallocations / requested bytes |
| --- | ---: | ---: | ---: |
| LC1: two-sum-full-late-pair | 96 / 605904 | 80 / 591496 | 13 / 0 / 557196 |
| LC11: container-full-equal | 0 / 0 | 0 / 0 | 0 / 0 / 0 |
| LC15: three-sum-full-dense-output | 90306800 / 90330872 | 48 / 137753088 | 2 / 19 / 100687200 |
| LC128: consecutive-full-run | 0 / 6291672 | 530 / 4729336 | 16 / 0 / 2359516 |
| LC167: sorted-pair-full-scan | 0 / 0 | 1 / 16 | 0 / 0 / 0 |
| LC217: duplicate-full-distinct | 0 / 6291672 | 531 / 4729352 | 16 / 0 / 2359516 |
| LC238: products-full-signs | 800000 / 800072 | 1 / 802816 | 1 / 0 / 800000 |
| LC347: top-k-full-unique-cutoff | 4568 / 6396904 | 12 / 2405400 | 7 / 0 / 2400268 |

## Wider Wizzy wrapper intervals

Each row covers the whole case batch, reading/parsing/input construction/output plus guest teardown. Compilation and VM construction occur outside the interval. Counters measure runtime events, not payload bytes. Fresh and warmed rows preserve live/reuse-pool state according to the public API. They cannot be subtracted from guessed input costs or compared numerically with the solver-only populations above.

These expected bounds describe the canonical algorithms and checked VM/reference coverage. A separate source-bound tiny list-to-set diagnostic found extra native COW/full-list materialization: VM zero clones versus native 33/65 for 32/64 elements, with equal answers. Correct native outputs do not qualify equivalent native asymptotic cost. The repair is a separate execution stage; neither the tiny counters nor whole observer times attribute every full-run clone or elapsed second.

Native mode retains complete-body admission separately from regional starts and VM fallbacks. The JSON records every admitted/unsupported body and every transition field. A regional start or fallback does not establish complete native execution of the solver.

| Batch/backend/phase | Allocations / system allocations / reuses | COW clones | Peak live | Regional starts / VM fallbacks |
| --- | ---: | ---: | ---: | ---: |
| LC1 vm fresh-process | 32427 / 10681 / 21746 | 0 | 10132 | 0 / 0 |
| LC1 vm after-one-prior-wrapper | 32427 / 10681 / 21746 | 0 | 10132 | 0 / 0 |
| LC1 native fresh-process | 32829 / 10815 / 22014 | 402 | 10133 | 32349 / 32349 |
| LC1 native after-one-prior-wrapper | 32829 / 10815 / 22014 | 402 | 10133 | 32349 / 32349 |
| LC11 vm fresh-process | 301171 / 100126 / 201045 | 0 | 100127 | 0 / 0 |
| LC11 vm after-one-prior-wrapper | 301171 / 100126 / 201045 | 0 | 100127 | 0 / 0 |
| LC11 native fresh-process | 301292 / 100247 / 201045 | 121 | 100127 | 602026 / 601905 |
| LC11 native after-one-prior-wrapper | 301292 / 100247 / 201045 | 121 | 100127 | 602026 / 601905 |
| LC15 vm fresh-process | 4492585 / 4485703 / 6882 | 113 | 4485138 | 0 / 0 |
| LC15 vm after-one-prior-wrapper | 4492585 / 4485703 / 6882 | 113 | 4485138 | 0 / 0 |
| LC15 native fresh-process | 4492699 / 4485703 / 6996 | 227 | 4485138 | 5628737 / 5628737 |
| LC15 native after-one-prior-wrapper | 4492699 / 4485703 / 6996 | 227 | 4485138 | 5628737 / 5628737 |
| LC128 vm fresh-process | 401455 / 200239 / 201216 | 0 | 200114 | 0 / 0 |
| LC128 vm after-one-prior-wrapper | 401455 / 200239 / 201216 | 0 | 200114 | 0 / 0 |
| LC128 native fresh-process | 602016 / 200365 / 401651 | 200561 | 200114 | 1102991 / 1102991 |
| LC128 native after-one-prior-wrapper | 602016 / 200365 / 401651 | 200561 | 200114 | 1102991 / 1102991 |
| LC167 vm fresh-process | 61887 / 30547 / 31340 | 0 | 30141 | 0 / 0 |
| LC167 vm after-one-prior-wrapper | 61887 / 30547 / 31340 | 0 | 30141 | 0 / 0 |
| LC167 native fresh-process | 62020 / 30547 / 31473 | 133 | 30141 | 31664 / 31664 |
| LC167 native after-one-prior-wrapper | 62020 / 30547 / 31473 | 133 | 30141 | 31664 / 31664 |
| LC217 vm fresh-process | 401410 / 200226 / 201184 | 0 | 200105 | 0 / 0 |
| LC217 vm after-one-prior-wrapper | 401410 / 200226 / 201184 | 0 | 200105 | 0 / 0 |
| LC217 native fresh-process | 601862 / 200348 / 401514 | 200452 | 200105 | 601960 / 601960 |
| LC217 native after-one-prior-wrapper | 601862 / 200348 / 401514 | 200452 | 200105 | 601960 / 601960 |
| LC238 vm fresh-process | 201667 / 100286 / 101381 | 0 | 100129 | 0 / 0 |
| LC238 vm after-one-prior-wrapper | 201667 / 100286 / 101381 | 0 | 100129 | 0 / 0 |
| LC238 native fresh-process | 302356 / 100413 / 201943 | 100689 | 100129 | 302438 / 302438 |
| LC238 native after-one-prior-wrapper | 302356 / 100413 / 201943 | 100689 | 100129 | 302438 / 302438 |
| LC347 vm fresh-process | 564861 / 121485 / 443376 | 20472 | 120154 | 0 / 0 |
| LC347 vm after-one-prior-wrapper | 564861 / 121485 / 443376 | 20472 | 120154 | 0 / 0 |
| LC347 native fresh-process | 1192383 / 322776 / 869607 | 647994 | 316822 | 690145 / 690145 |
| LC347 native after-one-prior-wrapper | 1192383 / 322776 / 869607 | 647994 | 316822 | 690145 / 690145 |

These additional observer process times cover both complete fresh and warmed executions, including observer startup/compilation; they are separate from the repeated VM process samples and counter intervals. Native mode includes regional execution and fallback. LC128 retained its full 574.938069-second native observation with 1,102,991 regional starts and VM fallbacks per phase, compared with a 2.770722-second VM observer process; neither user body had complete native support. The source-only expected solver bound does not establish native-runtime scaling or identify the cause of this cost.

| Batch | VM observer process seconds | Native observer process seconds |
| --- | ---: | ---: |
| LC1 | 0.148940 | 0.915010 |
| LC11 | 3.112797 | 4.812603 |
| LC15 | 26.301956 | 46.434391 |
| LC128 | 2.770722 | 574.938069 |
| LC167 | 0.337787 | 0.354935 |
| LC217 | 2.140827 | 549.822521 |
| LC238 | 1.149700 | 678.078446 |
| LC347 | 3.911036 | 1149.252622 |

## Source reasoning and reviewer judgments

The rubric is 1 difficult, 3 adequate, 5 unusually clear. A separate Sol reviewer judged all 32 source bodies and bound each citation/hash; the author did not supply these readability scores. No scores are averaged into a language grade.

### LC1

Only the complement map mutates; input is read-only. The returned positions refer to distinct input slots.

Independent Sol readability judgments: [wzi](lc0001_two_sum/main.wzi#L6-L17) 4/5; [py](lc0001_two_sum/main.py#L8-L15) 5/5; [go](lc0001_two_sum/main.go#L13-L22) 4/5; [rs](lc0001_two_sum/main.rs#L8-L17) 4/5.

Single traversal and adjacent lookup/update make index invariant local; needed names the complement in Python, target-value makes it explicit elsewhere.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC11

Both pointers move inward; the shorter wall determines which pointer can improve the area. Input is read-only.

Independent Sol readability judgments: [wzi](lc0011_container_with_most_water/main.wzi#L6-L19) 4/5; [py](lc0011_container_with_most_water/main.py#L8-L16) 4/5; [go](lc0011_container_with_most_water/main.go#L13-L24) 4/5; [rs](lc0011_container_with_most_water/main.rs#L7-L18) 4/5.

lo/hi/best keep the invariant close to the branch; compact min/max expression requires the shorter-endpoint proof from problem context.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC15

All four languages sort a separate sequence and retain every distinct result; the original input is unchanged. Sorting scratch and output growth belong to the cost.

Independent Sol readability judgments: [wzi](lc0015_three_sum/main.wzi#L6-L39) 4/5; [py](lc0015_three_sum/main.py#L8-L31) 4/5; [go](lc0015_three_sum/main.go#L14-L46) 4/5; [rs](lc0015_three_sum/main.rs#L7-L39) 4/5.

Fixed outer index and paired lo/hi loops are direct; duplicate-skipping branches require more reader attention than the other solvers, but remain beside the emitted triple.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC128

A run starts only when its predecessor is absent; each distinct value participates in one forward chain. Input is read-only.

Independent Sol readability judgments: [wzi](lc0128_longest_consecutive_sequence/main.wzi#L6-L23) 4/5; [py](lc0128_longest_consecutive_sequence/main.py#L8-L18) 4/5; [go](lc0128_longest_consecutive_sequence/main.go#L13-L33) 4/5; [rs](lc0128_longest_consecutive_sequence/main.rs#L8-L25) 4/5.

present/start/length explain the chain invariant; predecessor guard and forward membership loop make expected linearity recoverable locally.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC167

Sorted input is read-only. Returned positions are ascending and one-based; the input-order requirement is part of the contract.

Independent Sol readability judgments: [wzi](lc0167_two_sum_ii_input_array_is_sorted/main.wzi#L6-L20) 4/5; [py](lc0167_two_sum_ii_input_array_is_sorted/main.py#L8-L18) 4/5; [go](lc0167_two_sum_ii_input_array_is_sorted/main.go#L13-L27) 4/5; [rs](lc0167_two_sum_ii_input_array_is_sorted/main.rs#L7-L21) 4/5.

lo/hi/total/target make both movement branches and one-based conversion explicit; sortedness is the essential external precondition.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC217

The local set mutates; insertion follows the duplicate check. A late duplicate family reaches the maximum scan.

Independent Sol readability judgments: [wzi](lc0217_contains_duplicate/main.wzi#L6-L15) 5/5; [py](lc0217_contains_duplicate/main.py#L8-L14) 5/5; [go](lc0217_contains_duplicate/main.go#L13-L22) 5/5; [rs](lc0217_contains_duplicate/main.rs#L8-L17) 5/5.

One membership test and one insertion per value give an unusually small, predictable control path.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC238

The output stores exclusive prefixes, then receives suffix multiplication. Input is read-only; no division or copied prefix/suffix arrays are used.

Independent Sol readability judgments: [wzi](lc0238_product_of_array_except_self/main.wzi#L6-L21) 4/5; [py](lc0238_product_of_array_except_self/main.py#L8-L18) 4/5; [go](lc0238_product_of_array_except_self/main.go#L13-L26) 4/5; [rs](lc0238_product_of_array_except_self/main.rs#L7-L20) 4/5.

prefix/suffix are strong names and update order is visible; Wizzy explicit reverse-index expression adds one step of context, Rust/Python reverse ranges are idiomatic.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

### LC347

Python dict and Wizzy Map preserve insertion order. Go and Rust explicitly retain first-seen order in an additional O(u) sequence; Rust consumes that sequence while materializing buckets. These costs and tied-extension semantics are charged explicitly.

Independent Sol readability judgments: [wzi](lc0347_top_k_frequent_elements/main.wzi#L6-L25) 4/5; [py](lc0347_top_k_frequent_elements/main.py#L8-L21) 4/5; [go](lc0347_top_k_frequent_elements/main.go#L13-L36) 4/5; [rs](lc0347_top_k_frequent_elements/main.rs#L8-L32) 4/5.

counts/buckets/answer separate stages clearly. First-appearance order and early return inside nested iteration add context; Rust entry closure and Wizzy count coalescing need language knowledge.

The JSON preserves each language's required-context explanation and individual judgment. These are source reviews, not measured human comprehension or an install/use study.

## Friction and evidence limits

The retained authoring record includes a line-ending preservation correction, five formatter-normalized wrapper files, correction of unsupported wrapper `parts.is_empty()` to supported `parts.len() == 0`, explicit public execution-error conversion in the observer, a corrected public `Value` import for observer tests, and the instrumented Rust compiler's required `cfg(test)` declaration. They are author/build corrections, not compiler defects. The LC167 reversed-index oracle defect has a retained independent witness and rejection control; LC1 still permits either order.

The finite-timeout guard has six retained failing pre-fix dispatch controls and passing focused controls. The exact measured runner is preserved; the valid 1,800-second runs use unchanged execution/validation functions. Boolean schema versions were already refused in that measured runner and now have an explicit regression control. No algorithm batch was repeated for the invalid-input guard.

Sandbox temporary-directory ACL failures remain retained; unchanged focused tests passed under normal host permissions. The observer build whose source changed during its test-import correction was refused by its source-stability guard; a new bound build reused the 24 unchanged passing binaries. No failed attempt was rewritten as a pass.

21 focused harness controls pass. Rust allocator and Wizzy counter success/panic boundary controls pass; actual missing-file guest panic controls retain failure records for VM and native mode. Full human studies, broader algorithm qualification, quiet-host release comparisons and M1 owner signoff remain separate requirements.

Retained run SHA-256: `8af25dcf3a49e11eb2f3d2d5a1f6292629f690ab68504b071b907ea4753174ec`. Independent source-review SHA-256: `1b0004b29769fbc57f5e5b4876b3ece125a7c7e43e170fcf764a3621be93f04e`. The JSON names the complete receipts and checked sources. Required commit/integration checks and the final committed-source review binding are attached to the stage handoff; these scorecards do not claim a merge has occurred.

## Refreshed native-mode evidence

A separately audited refresh at `e40e61b0302ffe4bad69782220a623a53dc39639`
passed all nine identical-input populations: the original 1,073-case batch (1,063
original cases and ten labeled extensions) plus the one-case LC347 maximum supplement.
Its 18 processes produced 36 complete rows and 4,296 independently checked result
frames. The preceding timings and historical counters retain their original compiler
graph; this refresh collected no timing samples.

Every named native-mode body has `complete_native_support=false`. These programs
execute native regions with VM fallback. Every VM row has zero native transitions and
null native support; every native row has nonzero regional entry. Successful mixed
execution does not establish complete native admission.

Both phases construct a fresh VM and driver outside the interval on the same
process/thread. `after-one-prior-wrapper` is the second activation after one prior
wrapper. Source analysis and WIR/native compilation precede counter reset. The interval
includes file reading, parsing, input construction, solver work, formatting/output and
guest teardown. These runtime event counts exclude total host allocator/RSS costs and
are not comparable as solver-only bytes to the reference-language windows above.

All rows end with `live=0` and `deferred=0`. Pooled storage and immortal state remain
separate fields; these zero retained ownership counts do not promise an empty pool.
The JSON preserves every current counter, transition and body admission for both phases.

### Historical and refreshed COW counts

Each value below occurs in both phases. COW means a runtime copy-on-write event,
not a count of copied bytes.

| Population | Historical VM | Refreshed VM | Historical native | Refreshed native |
| --- | ---: | ---: | ---: | ---: |
| LC1 | 0 | 0 | 402 | 402 |
| LC11 | 0 | 0 | 121 | 121 |
| LC15 | 113 | 113 | 227 | 170 |
| LC128 | 0 | 0 | 200561 | 0 |
| LC167 | 0 | 0 | 133 | 133 |
| LC217 | 0 | 0 | 200452 | 0 |
| LC238 | 0 | 0 | 100689 | 123 |
| LC347 | 20472 | 20472 | 647994 | 426507 |
| LC347-maximum | 20001 | 20001 | 360009 | 240006 |

The [readonly iteration repair](../../../../docs/research/native-iteration-cost-2026-10-11.md)
isolates extra owning-list materialization at two native scalar iterator reads. Its
mutation, alias, consuming-Move, projected-place and out-of-frame import controls remain
distinct. This larger refresh establishes complete-program applicability to unchanged
finite populations; different compiler graphs mean it does not isolate every intervening
runtime change. Remaining native COW costs, including 426,507 events for LC347 and
240,006 for its maximum supplement, are not attributed to individual operations. No
all-COW-eliminated or native asymptotic claim follows.

### Current wrapper observations

These rows retain phase identity, allocation/reuse events, ownership, pool state and
native entry/fallback observations. All other fields remain in `native_refresh.populations`
in the JSON.

| Population / backend / phase | Allocations / system allocations / reuses | COW | Live / deferred / pooled | Peak pooled | Regional starts / VM fallbacks |
| --- | ---: | ---: | ---: | ---: | ---: |
| LC1 / vm / fresh-process | 32427 / 10681 / 21746 | 0 | 0 / 0 / 0 | 125 | 0 / 0 |
| LC1 / vm / after-one-prior-wrapper | 32427 / 10681 / 21746 | 0 | 0 / 0 / 0 | 125 | 0 / 0 |
| LC1 / native / fresh-process | 32829 / 10815 / 22014 | 402 | 0 / 0 / 0 | 126 | 32349 / 32349 |
| LC1 / native / after-one-prior-wrapper | 32829 / 10815 / 22014 | 402 | 0 / 0 / 0 | 126 | 32349 / 32349 |
| LC11 / vm / fresh-process | 301171 / 100126 / 201045 | 0 | 0 / 0 / 0 | 161 | 0 / 0 |
| LC11 / vm / after-one-prior-wrapper | 301171 / 100126 / 201045 | 0 | 0 / 0 / 0 | 161 | 0 / 0 |
| LC11 / native / fresh-process | 301292 / 100247 / 201045 | 121 | 0 / 0 / 0 | 161 | 602026 / 601905 |
| LC11 / native / after-one-prior-wrapper | 301292 / 100247 / 201045 | 121 | 0 / 0 / 0 | 161 | 602026 / 601905 |
| LC15 / vm / fresh-process | 4492585 / 4485703 / 6882 | 113 | 0 / 0 / 0 | 282 | 0 / 0 |
| LC15 / vm / after-one-prior-wrapper | 4492585 / 4485703 / 6882 | 113 | 0 / 0 / 0 | 282 | 0 / 0 |
| LC15 / native / fresh-process | 4492642 / 4485703 / 6939 | 170 | 0 / 0 / 0 | 282 | 5628737 / 5628737 |
| LC15 / native / after-one-prior-wrapper | 4492642 / 4485703 / 6939 | 170 | 0 / 0 / 0 | 282 | 5628737 / 5628737 |
| LC128 / vm / fresh-process | 401455 / 200239 / 201216 | 0 | 0 / 0 / 0 | 166 | 0 / 0 |
| LC128 / vm / after-one-prior-wrapper | 401455 / 200239 / 201216 | 0 | 0 / 0 / 0 | 166 | 0 / 0 |
| LC128 / native / fresh-process | 401455 / 200239 / 201216 | 0 | 0 / 0 / 0 | 166 | 1102991 / 1102991 |
| LC128 / native / after-one-prior-wrapper | 401455 / 200239 / 201216 | 0 | 0 / 0 / 0 | 166 | 1102991 / 1102991 |
| LC167 / vm / fresh-process | 61887 / 30547 / 31340 | 0 | 0 / 0 / 0 | 124 | 0 / 0 |
| LC167 / vm / after-one-prior-wrapper | 61887 / 30547 / 31340 | 0 | 0 / 0 / 0 | 124 | 0 / 0 |
| LC167 / native / fresh-process | 62020 / 30547 / 31473 | 133 | 0 / 0 / 0 | 125 | 31664 / 31664 |
| LC167 / native / after-one-prior-wrapper | 62020 / 30547 / 31473 | 133 | 0 / 0 / 0 | 125 | 31664 / 31664 |
| LC217 / vm / fresh-process | 401410 / 200226 / 201184 | 0 | 0 / 0 / 0 | 136 | 0 / 0 |
| LC217 / vm / after-one-prior-wrapper | 401410 / 200226 / 201184 | 0 | 0 / 0 / 0 | 136 | 0 / 0 |
| LC217 / native / fresh-process | 401410 / 200226 / 201184 | 0 | 0 / 0 / 0 | 136 | 601960 / 601960 |
| LC217 / native / after-one-prior-wrapper | 401410 / 200226 / 201184 | 0 | 0 / 0 / 0 | 136 | 601960 / 601960 |
| LC238 / vm / fresh-process | 201667 / 100286 / 101381 | 0 | 0 / 0 / 0 | 114 | 0 / 0 |
| LC238 / vm / after-one-prior-wrapper | 201667 / 100286 / 101381 | 0 | 0 / 0 / 0 | 114 | 0 / 0 |
| LC238 / native / fresh-process | 201790 / 100409 / 101381 | 123 | 0 / 0 / 0 | 115 | 302438 / 302438 |
| LC238 / native / after-one-prior-wrapper | 201790 / 100409 / 101381 | 123 | 0 / 0 / 0 | 115 | 302438 / 302438 |
| LC347 / vm / fresh-process | 564861 / 121485 / 443376 | 20472 | 0 / 0 / 0 | 198 | 0 / 0 |
| LC347 / vm / after-one-prior-wrapper | 564861 / 121485 / 443376 | 20472 | 0 / 0 / 0 | 198 | 0 / 0 |
| LC347 / native / fresh-process | 970896 / 322775 / 648121 | 426507 | 0 / 0 / 0 | 198 | 690145 / 690145 |
| LC347 / native / after-one-prior-wrapper | 970896 / 322775 / 648121 | 426507 | 0 / 0 / 0 | 198 | 690145 / 690145 |
| LC347-maximum / vm / fresh-process | 360001 / 119994 / 240007 | 20001 | 0 / 0 / 0 | 108 | 0 / 0 |
| LC347-maximum / vm / after-one-prior-wrapper | 360001 / 119994 / 240007 | 20001 | 0 / 0 / 0 | 108 | 0 / 0 |
| LC347-maximum / native / fresh-process | 580006 / 219995 / 360011 | 240006 | 0 / 0 / 0 | 108 | 400019 / 400019 |
| LC347-maximum / native / after-one-prior-wrapper | 580006 / 219995 / 360011 | 240006 | 0 / 0 / 0 | 108 | 400019 / 400019 |

The refreshed compiler/runtime graph is
`7dd5a051b962949ee48caba022c6984ae932977dc1e47b8d491f225008596189`,
with 2,189 bound components. Terminal report SHA-256
`d2b39c86b1a2bea7603fe3fab51f76575a45291a4e4035fddb6c445bf6a3e687`
retains every stream. Independent raw-output audit
`1c05dbf89d016f18106b11ab94940ff2bdeb95cded045c7169faa1550591ec01`
checked all frames, including 14,058,452 integers, against qualified historical Python
outputs with direct pair/top-k checks. Final evidence review
`2fd07fff60b215bd27922eb6ea6e4e00b73a88f39585a8a421bd2b2af36593bc`
binds the source, binary, inputs and handoff. No observer, guest or reference-language
invocation was repeated during documentation closure.

The [dated refresh record](../../../../docs/research/arrays-native-refresh-2026-10-11.md)
describes the retained receipts and limits. No remaining catalog domain, quiet-host
release result, roadmap row or M1 signoff is established.
