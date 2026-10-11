<!-- WZAUDIT: structured source and finite-population scorecards. -->

# Structured algorithm scorecards

All 3,378 admitted primary cases passed on the Wizzy VM, tree walker, Python, Go and Rust, including complete maximum outputs and the selected recursive 10,000-node trees. Fifteen original corpus implementations are preserved; Same Tree (LC100) and Last Stone Weight (LC1046) are new catalog programs. The denominator remains **150**. Together with preceding families, these are 76 comparison delivery entries; qualification of at least 76 faithful solutions, full native costs, human-reader evidence and M1 signoff remain separate.

These scorecards project the independently audited retained terminal run. The [JSON scorecards](scorecards.json) retain exact process, source, historical and current applicability identities. The [method](README.md) defines the original promises, full output relations and observation boundaries.

Measured timings and counters bind compiler graph `e6d628461a2236a8b86cb3b37ae342baf056130294c29f0b574eb7c3d6b432c2` and exact binaries. Later compiler changes require explicit applicability or affected qualification; unchanged solver bodies do not transfer earlier runtime measurements by themselves.

## Original domains and source costs

The table gives source algorithm arguments. Here n counts inputs or nodes, h is tree height, d is search depth, Q counts returned entries including row overhead, B is the number of boards, V/E are graph vertices/edges, and m is the command count. Physical operation costs and the finite wrapper counters are reported separately; neither establishes VM or native asymptotic equivalence.

| Problem | Primary cases | Original maximum and output obligations | Source time | Work and output storage |
| --- | ---: | --- | --- | --- |
| LC39 | 124 | 30 distinct candidates; target 40; depth-20 reuse; unsorted and endpoint twins; every case independently admits fewer than 150 answers | O(n log n + explored search + Q) | O(n+d) work plus Q returned entries; d <= 20 |
| LC40 | 963 | 100 candidates including duplicates and endpoint values; targets 1 and 30; every answer occurrence | O(n log n + explored search + Q) | O(n+d) work plus Q returned entries; d <= 30 |
| LC46 | 17 | Six distinct values; all 720 complete permutations | O(n*n!) | O(n) search state plus O(n*n!) returned entries |
| LC51 | 11 | Every n from 1 through 9; all 352 fully rendered nine-queen boards; zero-solution sizes 2 and 3 | Search work plus O(B*n*n) board rendering | O(n) occupancy/path state plus O(B*n*n) output |
| LC78 | 17 | Ten distinct values; all 1,024 complete subsets | O(n*2^n) | O(n*2^n) returned entries; O(n) recursive state in Wizzy |
| LC90 | 123 | Ten distinct values yield 1,024 subsets; ten equal values yield 11; mixed multiplicities and unsorted twins | O(n log n + visited extensions + Q) | Q returned entries plus sorted input and copied rows |
| LC98 | 19 | 10,000-node left, right, alternating and wide trees; valid and deep-invalid ancestors; signed 32-bit label endpoints | O(n) source node visits | O(h) recursive calls; input/decoder storage separate |
| LC100 | 35 | Two independently built 100-node trees; equal shapes, ordered null mismatches and final-label differences; labels -10,000 and 10,000 | O(n) compared node pairs in the worst case | O(h) pending pairs in Wizzy Eq; recursive reference stacks separate |
| LC102 | 11 | 2,000-node chains and widest tree; every ordered level and label; endpoint labels -1,000 and 1,000 | O(n) visits and complete level output | O(n) returned labels; O(width) logical frontier, Go retains O(n) queue capacity |
| LC104 | 13 | 10,000-node left, right, alternating and wide trees; lawful labels from -100 through 100; selected recursive primary | O(n) source node visits | O(h) recursive calls; input/decoder storage separate |
| LC146 | 686 | 200,000 commands at capacities 1 and 3,000; overwrite, hit/miss refresh and eviction; every ordered void/query result | Expected/amortized O(1) per cache operation | O(capacity) cache plus complete O(m) command results |
| LC207 | 534 | 2,000 courses and 5,000 unique edges; cyclic and acyclic, self-loop and disconnected controls | O(V+E) | O(V+E) adjacency, indegrees and queue |
| LC242 | 199 | Two 50,000-character lowercase strings; complete alphabet, anagrams and final-character mismatch | O(n) | 26 counts plus actual Wizzy materialized character lists |
| LC295 | 123 | 50,000 combined commands; interleaved add/query and 49,999 adds then query; exact doubled returned Float | O(log n) add; O(1) query | O(n) heap state plus complete command results |
| LC743 | 199 | 100 nodes and 6,000 unique non-self edges; weights 0 and 100, zero cycles, unreachable and endpoint-source twins | O(V + E log(E+1)) | O(V+E) adjacency and lazy heap entries |
| LC853 | 180 | 100,000 cars; lawful maximum target/speed, permuted order, merged/separate fleets and close rational arrivals | O(n log n) | O(n) sorted pairs; Wizzy also retains fleet records |
| LC1046 | 124 | 30 stones with weights 1 through 1,000; equal, mixed and nearby values; complete small exhaustive vectors | O(n log n), at most n-1 reductions | O(n) heap storage |

## Source size and readability

Physical nonblank noncomment lines, including braces and actual called solver/helpers/types. Separate concrete Python/Go Tree declarations are also charged in total solver/domain size; original reviewer span counts remain unchanged beside that projection. Unused historical helpers, decoding, imports and observers are other lines. Source ratings are cited agent judgments, not human-study results.

| Problem | Language | Solver/helpers/types | Other lines | Cited score |
| --- | --- | ---: | ---: | ---: |
| LC39 | Wizzy | 27 | 31 | 4 / 5 |
| LC39 | Python | 16 | 38 | 4 / 5 |
| LC39 | Go | 23 | 87 | 4 / 5 |
| LC39 | Rust | 28 | 76 | 4 / 5 |
| LC40 | Wizzy | 30 | 31 | 4 / 5 |
| LC40 | Python | 18 | 38 | 4 / 5 |
| LC40 | Go | 26 | 87 | 4 / 5 |
| LC40 | Rust | 31 | 76 | 4 / 5 |
| LC46 | Wizzy | 21 | 32 | 4 / 5 |
| LC46 | Python | 15 | 38 | 4 / 5 |
| LC46 | Go | 22 | 86 | 4 / 5 |
| LC46 | Rust | 26 | 75 | 4 / 5 |
| LC51 | Wizzy | 51 | 32 | 4 / 5 |
| LC51 | Python | 21 | 33 | 4 / 5 |
| LC51 | Go | 28 | 78 | 4 / 5 |
| LC51 | Rust | 50 | 69 | 3 / 5 |
| LC78 | Wizzy | 19 | 32 | 4 / 5 |
| LC78 | Python | 5 | 38 | 5 / 5 |
| LC78 | Go | 13 | 86 | 5 / 5 |
| LC78 | Rust | 12 | 75 | 5 / 5 |
| LC90 | Wizzy | 20 | 32 | 3 / 5 |
| LC90 | Python | 8 | 38 | 3 / 5 |
| LC90 | Go | 19 | 87 | 4 / 5 |
| LC90 | Rust | 19 | 76 | 4 / 5 |
| LC98 | Wizzy | 15 | 83 | 4 / 5 |
| LC98 | Python | 8 | 56 | 3 / 5 |
| LC98 | Go | 8 | 123 | 3 / 5 |
| LC98 | Rust | 19 | 114 | 4 / 5 |
| LC100 | Wizzy | 8 | 63 | 5 / 5 |
| LC100 | Python | 8 | 56 | 4 / 5 |
| LC100 | Go | 10 | 125 | 4 / 5 |
| LC100 | Rust | 16 | 107 | 5 / 5 |
| LC102 | Wizzy | 22 | 69 | 4 / 5 |
| LC102 | Python | 19 | 58 | 5 / 5 |
| LC102 | Go | 28 | 123 | 4 / 5 |
| LC102 | Rust | 27 | 109 | 4 / 5 |
| LC104 | Wizzy | 11 | 146 | 5 / 5 |
| LC104 | Python | 8 | 56 | 5 / 5 |
| LC104 | Go | 10 | 119 | 5 / 5 |
| LC104 | Rust | 11 | 114 | 5 / 5 |
| LC146 | Wizzy | 57 | 45 | 3 / 5 |
| LC146 | Python | 48 | 42 | 4 / 5 |
| LC146 | Go | 64 | 102 | 3 / 5 |
| LC146 | Rust | 94 | 84 | 3 / 5 |
| LC207 | Wizzy | 26 | 29 | 4 / 5 |
| LC207 | Python | 15 | 33 | 5 / 5 |
| LC207 | Go | 22 | 83 | 4 / 5 |
| LC207 | Rust | 23 | 70 | 4 / 5 |
| LC242 | Wizzy | 16 | 37 | 4 / 5 |
| LC242 | Python | 9 | 38 | 5 / 5 |
| LC242 | Go | 18 | 104 | 4 / 5 |
| LC242 | Rust | 13 | 80 | 5 / 5 |
| LC295 | Wizzy | 29 | 45 | 4 / 5 |
| LC295 | Python | 21 | 49 | 4 / 5 |
| LC295 | Go | 35 | 106 | 3 / 5 |
| LC295 | Rust | 40 | 87 | 4 / 5 |
| LC743 | Wizzy | 30 | 31 | 4 / 5 |
| LC743 | Python | 18 | 33 | 4 / 5 |
| LC743 | Go | 43 | 80 | 4 / 5 |
| LC743 | Rust | 22 | 75 | 4 / 5 |
| LC853 | Wizzy | 21 | 27 | 4 / 5 |
| LC853 | Python | 9 | 37 | 4 / 5 |
| LC853 | Go | 17 | 85 | 4 / 5 |
| LC853 | Rust | 17 | 73 | 4 / 5 |
| LC1046 | Wizzy | 21 | 26 | 4 / 5 |
| LC1046 | Python | 8 | 37 | 4 / 5 |
| LC1046 | Go | 23 | 83 | 4 / 5 |
| LC1046 | Rust | 10 | 71 | 5 / 5 |

LC100's equality expression is one source line; its table count also includes the concrete Tree declaration. The runtime uses a pending-pair work vector, so compact syntax is not evidence of allocation-free equality. Preserved unused builders and alternate algorithms remain outside the called solver count.

## Process elapsed observations

Each cell is the median of exactly three full-inventory process samples after one warmup. Startup, decoding, solver calls, output formatting and I/O are included. The host was not reserved; these contended observations do not establish quiet scale or a universal ordering.

| Problem | Wizzy VM seconds | Python seconds | Go seconds | Rust seconds |
| --- | ---: | ---: | ---: | ---: |
| LC39 | 0.029677 | 0.030977 | 0.006991 | 0.005647 |
| LC40 | 0.071749 | 0.034839 | 0.007713 | 0.007840 |
| LC46 | 0.034584 | 0.030667 | 0.007226 | 0.005794 |
| LC51 | 0.329701 | 0.048696 | 0.011259 | 0.011126 |
| LC78 | 0.034034 | 0.030151 | 0.007319 | 0.005690 |
| LC90 | 0.042580 | 0.036358 | 0.007937 | 0.006511 |
| LC98 | 1.679846 | 0.102043 | 0.016057 | 0.050276 |
| LC100 | 0.055161 | 0.031330 | 0.007134 | 0.005478 |
| LC102 | 0.226860 | 0.039900 | 0.008885 | 0.008110 |
| LC104 | 0.822928 | 0.068908 | 0.012420 | 0.033452 |
| LC146 | 8.476659 | 0.575389 | 0.114939 | 0.174129 |
| LC207 | 0.150092 | 0.037627 | 0.008767 | 0.008407 |
| LC242 | 1.451793 | 0.067653 | 0.014210 | 0.014208 |
| LC295 | 1.482084 | 0.115046 | 0.032315 | 0.029581 |
| LC743 | 0.336960 | 0.041025 | 0.009454 | 0.008938 |
| LC853 | 4.352458 | 0.154100 | 0.027022 | 0.032657 |
| LC1046 | 0.025280 | 0.031485 | 0.007232 | 0.005683 |

## Reference allocation observations

After decoded public input construction and before output framing, with one unmeasured warmup; Python traced bytes, Go runtime counters and Rust allocation events are different populations. Go retains decoded roots through ReadMemStats; Rust result destruction is outside freed-byte claims. No guessed input allocation subtraction.

The table selects a maximum recipe by greatest encoded input count, then complete output frame length, then inventory order. Exact case indices and every per-case metric remain in JSON. Python cells show current/peak traced bytes; Go shows mallocs/total allocated bytes; Rust shows allocations/reallocations/requested bytes. These units and lifetimes are not interchangeable.

| Problem | Maximum representative | Python bytes | Go events / bytes | Rust events / reallocs / bytes |
| --- | --- | ---: | ---: | ---: |
| LC39 | maximum-39-candidate-count | 2352 / 2384 | 31 / 2352 | 22 / 3 / 2072 |
| LC40 | maximum-40-mixed | 4528 / 4912 | 27 / 4448 | 16 / 5 / 4136 |
| LC46 | maximum-46-distinct | 77152 / 77648 | 735 / 94056 | 723 / 9 / 83718 |
| LC51 | maximum-51-all-nine-boards | 229944 / 230163 | 8463 / 173160 | 9157 / 3177 / 202157 |
| LC78 | maximum-78-distinct | 102184 / 106344 | 1033 / 103360 | 1024 / 1022 / 148448 |
| LC90 | maximum-90-distinct | 102240 / 106552 | 1037 / 103520 | 1025 / 1022 / 148528 |
| LC98 | maximum-98-right | 0 / 0 | 0 / 0 | 0 / 0 / 0 |
| LC100 | maximum-100-right | 0 / 0 | 0 / 0 | 0 / 0 / 0 |
| LC102 | maximum-102-right | 187704 / 188464 | 2025 / 221912 | 2002 / 9 / 162216 |
| LC104 | maximum-104-right | 0 / 0 | 0 / 0 | 0 / 0 / 0 |
| LC146 | maximum-146-capacity-1 | 1624192 / 1624616 | 6 / 3203360 | 3 / 0 / 3200132 |
| LC207 | maximum-207-acyclic | 4480 / 205000 | 5013 / 205568 | 2002 / 0 / 120000 |
| LC242 | maximum-242-anagram | 0 / 584 | 0 / 0 | 0 / 0 / 0 |
| LC295 | maximum-295-last-query | 447520 / 2479256 | 200044 / 4166688 | 3 / 26 / 1848512 |
| LC743 | maximum-743-edge-count | 129288 / 321896 | 798 / 263400 | 64 / 311 / 255248 |
| LC853 | maximum-853-equal-speed | 64 / 7073120 | 4 / 1605720 | 1 / 0 / 1600000 |
| LC1046 | maximum-1046-equal | 0 / 256 | 32 / 504 | 1 / 0 / 240 |

## VM wrapper counters

WIR/NativeProgram and a new Vm are prepared before reset. call_named_fn counts the complete guest wrapper and teardown. Raw phases fresh-process and after-one-prior-wrapper run on the same process thread, with no empty-pool or fresh-thread guarantee. Observer process time includes preparation and both wrapper executions.

Both phases process the entire problem inventory. Allocations include reused guest handles; system allocations count backing allocations. COW counts physical copy-on-write separations. End values are live/pooled/deferred after teardown; peak values and queued/drained totals describe activity inside the interval and are not solver-only costs.

| Problem | Raw phase | Allocations | System allocations | COW | Peak live | Deferred queued / drained | End live / pooled / deferred |
| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |
| LC39 | fresh-process | 2895 | 1186 | 301 | 194 | 0 / 0 | 0 / 0 / 0 |
| LC39 | after-one-prior-wrapper | 2895 | 1186 | 301 | 194 | 0 / 0 | 0 / 0 / 0 |
| LC40 | fresh-process | 19729 | 8508 | 1828 | 1021 | 0 / 0 | 0 / 0 / 0 |
| LC40 | after-one-prior-wrapper | 19729 | 8508 | 1828 | 1021 | 0 / 0 | 0 / 0 / 0 |
| LC46 | fresh-process | 5395 | 5154 | 794 | 5063 | 4018 / 4018 | 0 / 0 / 0 |
| LC46 | after-one-prior-wrapper | 5395 | 5154 | 794 | 5063 | 4018 / 4018 | 0 / 0 / 0 |
| LC51 | fresh-process | 116584 | 100786 | 855 | 53931 | 69482 / 73964 | 0 / 0 / 0 |
| LC51 | after-one-prior-wrapper | 116584 | 100786 | 855 | 53931 | 69482 / 73964 | 0 / 0 / 0 |
| LC78 | fresh-process | 5568 | 4795 | 1110 | 4120 | 5122 / 5122 | 0 / 0 / 0 |
| LC78 | after-one-prior-wrapper | 5568 | 4795 | 1110 | 4120 | 5122 / 5122 | 0 / 0 / 0 |
| LC90 | fresh-process | 7851 | 6375 | 2049 | 4226 | 5122 / 5122 | 0 / 0 / 0 |
| LC90 | after-one-prior-wrapper | 7851 | 6375 | 2049 | 4226 | 5122 / 5122 | 0 / 0 / 0 |
| LC98 | fresh-process | 1095520 | 697528 | 0 | 299849 | 438480 / 648480 | 0 / 0 / 0 |
| LC98 | after-one-prior-wrapper | 1095520 | 697528 | 0 | 299849 | 438480 / 648480 | 0 / 0 / 0 |
| LC100 | fresh-process | 11673 | 3595 | 0 | 745 | 0 / 0 | 0 / 0 / 0 |
| LC100 | after-one-prior-wrapper | 11673 | 3595 | 0 | 745 | 0 / 0 | 0 / 0 / 0 |
| LC102 | fresh-process | 82360 | 37725 | 0 | 30730 | 50556 / 74556 | 0 / 0 / 0 |
| LC102 | after-one-prior-wrapper | 82360 | 37725 | 0 | 30730 | 50556 / 74556 | 0 / 0 / 0 |
| LC104 | fresh-process | 323645 | 180534 | 0 | 162379 | 237705 / 357705 | 0 / 0 / 0 |
| LC104 | after-one-prior-wrapper | 323645 | 180534 | 0 | 162379 | 237705 / 357705 | 0 / 0 / 0 |
| LC146 | fresh-process | 4917388 | 1806622 | 0 | 971613 | 2397828 / 2397826 | 0 / 0 / 0 |
| LC146 | after-one-prior-wrapper | 4917388 | 1806622 | 0 | 971613 | 2397828 / 2397826 | 0 / 0 / 0 |
| LC207 | fresh-process | 100367 | 37513 | 12339 | 26310 | 28836 / 28836 | 0 / 0 / 0 |
| LC207 | after-one-prior-wrapper | 100367 | 37513 | 12339 | 26310 | 28836 / 28836 | 0 / 0 / 0 |
| LC242 | fresh-process | 806757 | 200612 | 0 | 196112 | 589766 / 589766 | 0 / 0 / 0 |
| LC242 | after-one-prior-wrapper | 806757 | 200612 | 0 | 196112 | 589766 / 589766 | 0 / 0 / 0 |
| LC295 | fresh-process | 630317 | 264586 | 0 | 99535 | 331368 / 331368 | 0 / 0 / 0 |
| LC295 | after-one-prior-wrapper | 630317 | 264586 | 0 | 99535 | 331368 / 331368 | 0 / 0 / 0 |
| LC743 | fresh-process | 220456 | 93704 | 18587 | 69717 | 66198 / 81096 | 0 / 0 / 0 |
| LC743 | after-one-prior-wrapper | 220456 | 93704 | 18587 | 69717 | 66198 / 81096 | 0 / 0 / 0 |
| LC853 | fresh-process | 2805214 | 1602284 | 0 | 1344867 | 1489254 / 1787718 | 0 / 0 / 0 |
| LC853 | after-one-prior-wrapper | 2805214 | 1602284 | 0 | 1344867 | 1489254 / 1787718 | 0 / 0 / 0 |
| LC1046 | fresh-process | 3167 | 931 | 0 | 161 | 0 / 0 | 0 / 0 / 0 |
| LC1046 | after-one-prior-wrapper | 3167 | 931 | 0 | 161 | 0 / 0 | 0 / 0 / 0 |

## Bounded native diagnostics

Seventeen fixed bounded diagnostics only; full native domain, performance and asymptotic qualification remain open regardless of diagnostic success. All 17 diagnostics completed, but every admitted body reports complete_native_support=false; mixed regional/fallback results are not complete-native body evidence.

Each phase receives only its frozen small example. Regional starts and VM fallbacks are actual transition counts; their presence does not mean a complete native body ran. Body-by-body support/admission facts stay in JSON. Counts and process duration do not isolate native compilation, fallback execution or solver time.

| Problem | Raw phase | Outcome | Allocations | COW | Region starts / VM fallbacks | End live / pooled / deferred |
| --- | --- | --- | ---: | ---: | ---: | ---: |
| LC39 | fresh-process | complete | 42 | 13 | 59 / 55 | 0 / 0 / 0 |
| LC39 | after-one-prior-wrapper | complete | 42 | 13 | 59 / 55 | 0 / 0 / 0 |
| LC40 | fresh-process | complete | 76 | 35 | 112 / 99 | 0 / 0 / 0 |
| LC40 | after-one-prior-wrapper | complete | 76 | 35 | 112 / 99 | 0 / 0 / 0 |
| LC46 | fresh-process | complete | 36 | 18 | 111 / 101 | 0 / 0 / 0 |
| LC46 | after-one-prior-wrapper | complete | 36 | 18 | 111 / 101 | 0 / 0 / 0 |
| LC51 | fresh-process | complete | 101 | 2 | 212 / 197 | 0 / 0 / 0 |
| LC51 | after-one-prior-wrapper | complete | 101 | 2 | 212 / 197 | 0 / 0 / 0 |
| LC78 | fresh-process | complete | 45 | 19 | 66 / 62 | 0 / 0 / 0 |
| LC78 | after-one-prior-wrapper | complete | 45 | 19 | 66 / 62 | 0 / 0 / 0 |
| LC90 | fresh-process | complete | 27 | 8 | 40 / 40 | 0 / 0 / 0 |
| LC90 | after-one-prior-wrapper | complete | 27 | 8 | 40 / 40 | 0 / 0 / 0 |
| LC98 | fresh-process | complete | 67 | 7 | 69 / 67 | 0 / 0 / 0 |
| LC98 | after-one-prior-wrapper | complete | 67 | 7 | 69 / 67 | 0 / 0 / 0 |
| LC100 | fresh-process | complete | 75 | 14 | 62 / 62 | 0 / 0 / 0 |
| LC100 | after-one-prior-wrapper | complete | 75 | 14 | 62 / 62 | 0 / 0 / 0 |
| LC102 | fresh-process | complete | 85 | 13 | 91 / 91 | 0 / 0 / 0 |
| LC102 | after-one-prior-wrapper | complete | 85 | 13 | 91 / 91 | 0 / 0 / 0 |
| LC104 | fresh-process | complete | 68 | 13 | 70 / 65 | 0 / 0 / 0 |
| LC104 | after-one-prior-wrapper | complete | 68 | 13 | 70 / 65 | 0 / 0 / 0 |
| LC146 | fresh-process | complete | 70 | 9 | 119 / 119 | 0 / 0 / 0 |
| LC146 | after-one-prior-wrapper | complete | 70 | 9 | 119 / 119 | 0 / 0 / 0 |
| LC207 | fresh-process | complete | 28 | 4 | 28 / 28 | 0 / 0 / 0 |
| LC207 | after-one-prior-wrapper | complete | 28 | 4 | 28 / 28 | 0 / 0 / 0 |
| LC242 | fresh-process | complete | 83 | 4 | 82 / 68 | 0 / 0 / 0 |
| LC242 | after-one-prior-wrapper | complete | 83 | 4 | 82 / 68 | 0 / 0 / 0 |
| LC295 | fresh-process | complete | 44 | 5 | 93 / 92 | 0 / 0 / 0 |
| LC295 | after-one-prior-wrapper | complete | 44 | 5 | 93 / 92 | 0 / 0 / 0 |
| LC743 | fresh-process | complete | 58 | 9 | 55 / 55 | 0 / 0 / 0 |
| LC743 | after-one-prior-wrapper | complete | 58 | 9 | 55 / 55 | 0 / 0 / 0 |
| LC853 | fresh-process | complete | 57 | 3 | 63 / 63 | 0 / 0 / 0 |
| LC853 | after-one-prior-wrapper | complete | 57 | 3 | 63 / 63 | 0 / 0 / 0 |
| LC1046 | fresh-process | complete | 40 | 1 | 38 / 38 | 0 / 0 / 0 |
| LC1046 | after-one-prior-wrapper | complete | 40 | 1 | 38 / 38 | 0 / 0 / 0 |

## Source judgments and ownership

These cited source judgments are separate from actual process and counter results. Inputs are constructed before each reference solver interval. Containers, saved results, work stacks and copy-on-write remain charged where the source uses them; unchanged raw reviewer prose remains in JSON even when it describes measurements that were pending at review time.

### LC39

1..30 distinct candidate values 2..40; target 1..40; strictly fewer than 150 answer multisets. Unlimited reuse.

Current source argument: O(n log n + explored search + Q); O(n+d) work plus Q returned entries; d <= 20. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** The public entry and one named remainder helper expose termination and reuse directly; path push/pop and early break stay local.

O(n log n + explored search edges + total returned path elements); depth <=20. O(n) sorted values plus O(depth) path/calls; total result contents retained. Saved path is a value: subsequent mutation may detach and its cost is output work.

**Python (4/5):** The start index and decreasing remainder show reuse and pruning directly. The nested visitor closes over path and answers; its append/recurse/pop discipline is local but requires tracing paired mutation.

Sorting O(n log n), then output-sensitive positive-candidate search; no polynomial bound independent of output. O(n + target/minimum) auxiliary state plus full output. Sorting copies the input list; each answer copies the current path. Path and recursion depth track target/minimum value; total result payload is retained.

**Go (4/5):** Sorted positive candidates and local visit closure make reuse via visit(index,remaining-value) explicit. Path backtracking and independent answer snapshots are adjacent.

O(n log n + n V + K), where V is visited search prefixes and K expanded answer elements; positive pruning bounds depth L=target/min candidate. O(n+L) work plus O(K+R) complete answer storage.

**Rust (4/5):** Sorted pruning and push/recurse/pop make candidate reuse visible; the helper start index and mutable output/path parameters require backtracking context.

The public call copies and sorts input, owns one mutable path, and clones each completed answer. All helpers and full answer materialization count as solver work.

### LC40

1..100 candidate occurrences 1..50; target 1..30. Each occurrence used at most once; equal-valued occurrences allowed.

Current source argument: O(n log n + explored search + Q); O(n+d) work plus Q returned entries; d <= 30. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** The skip condition and index+1 make duplicate handling and single use visible next to recursive choice/restoration.

O(n log n + explored edges + returned path elements); depth <=min(n,target)<=30. Sorted array, bounded recursion/path plus complete result storage; COW after saving paths must be charged.

**Python (4/5):** The same-depth duplicate skip and index+1 recursive call expose the single-use rule. Local push/pop makes ownership of the working path visible.

O(n log n) sorting plus exponential/output-sensitive search. O(n) auxiliary sorted input and recursion/path; full emitted combinations additionally retained. A sorted list copy is retained. Each completed combination copies path; sibling branches mutate and restore one shared working list.

**Go (4/5):** The start-relative duplicate skip and index+1 recurrence visibly separate one-use from reusable search.

O(n log n + n V + K), V bounded by subset search, with positive target pruning; full materialized outputs charged. O(n+L) work plus O(K+R) output, L<=n.

**Rust (4/5):** The adjacent-duplicate guard and index+1 recursive call make single use explicit; understanding sibling duplicate skipping still needs the sorted-prefix invariant.

Input copy/sort and completed-path clones occur inside the solver; full answer rows remain owned rather than replaced by a count.

### LC46

1..6 distinct integers -10..10.

Current source argument: O(n*n!); O(n) search state plus O(n*n!) returned entries. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** One direct swap-recursion helper, explicit inout work/answer and restoration show the invariant without extra state.

O(n*n!) output-inclusive work; depth<=6. O(n) mutable work/call depth plus O(n*n!) complete returned values; detached saved snapshots charged.

**Python (4/5):** The used array names the invariant and each branch restores both path and flag immediately. The conditional nesting adds little indirection.

O(n*n!) full-result work; O(n) working flags/path/stack plus O(n*n!) result payload. Used flags and a mutable path are temporary; all n!-many rows are independent path copies with shared immutable integer payloads.

**Go (4/5):** used/path/answers and adjacent set/clear operations expose selection and restoration; closure capture needs modest context.

Theta(n*n!) including full answer copies for distinct original input. O(n) path/bitmap/stack plus Theta(n*n!) output.

**Rust (4/5):** Used flags, path push/pop, and flag reset expose restoration directly, with a separate helper carrying three mutable state references.

Used bitmap/path/output vectors are created by the public call. Each result clones the entire path; input is borrowed.

### LC51

n in 1..9; each answer is the full n-row, n-column board of dot/Q scalars.

Current source argument: Search work plus O(B*n*n) board rendering; O(n) occupancy/path state plus O(B*n*n) output. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** Search fields name occupancy roles, place owns all mark/unmark transitions, and render separates representation from search. Supporting functions add context but remain local.

Search trials plus O(S*n^2) complete board rendering; n<=9. O(n) occupancy/queens and recursion plus O(S*n^2) board strings; string repeat/map and output copies charged.

**Python (4/5):** Named column and diagonal sets make attacks explicit; paired insert/remove operations and board rendering are nearby. Row+col versus row-col is understandable but requires geometric context.

Backtracking search with expected constant-time set probes plus O(Q*n*n) board construction; O(n) working state and recursion plus O(Q*n*n) character output. Three sets and a path track occupied positions. Every solution constructs n new length-n strings, including intermediate string concatenations; output is not merely queen positions.

**Go (4/5):** Column and shifted-diagonal occupancy sit next to their paired restoration; board rendering is visible at the terminal case.

O(n V + B*n*n), visited states V and B complete boards. O(n) occupancy/path/stack plus O(B*n*n) board bytes and row descriptors.

**Rust (3/5):** Column and two diagonal bitmaps, their index formulas, and paired restoration require tracking six state arguments. Board-string construction is visible but shares the search helper.

The public call allocates three constraint vectors and path/output state. Each completed board constructs owned row strings with repeated dots and formatting; this is real answer storage.

### LC78

1..10 distinct integers -10..10.

Current source argument: O(n*2^n); O(n*2^n) returned entries; O(n) recursive state in Wizzy. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** The small entry and extend helper show one monotone index choice; output snapshots and push/pop are immediately adjacent.

O(n*2^n) output-inclusive work. O(n) prefix/call depth plus O(n*2^n) returned element contents; saved-prefix detachment is real work.

**Python (5/5):** The five-line doubling step states the entire algorithm, and eager comprehension prevents extension from feeding its own iteration. No separate control state obscures the recurrence.

O(n*2^n) total copied result elements; O(n*2^n) output and transient batch storage, without recursion. row+[value] allocates a fresh list for every new subset; an eager list of new rows also exists during each extend. Integer payloads are immutable references, not deep copied objects.

**Go (5/5):** Captured end before append makes doubling and independent row copy unusually easy to see.

Theta(n*2^n) materialized elements. Theta(n*2^n) output; output descriptors and copy destination dominate, no recursive work stack.

**Rust (5/5):** The snapshot end index and clone/push extension form a short direct subset construction; the ownership copy is explicit.

Input is borrowed. Previously emitted rows are cloned to construct new owned output rows; exponential output storage is included in the solver.

### LC90

1..10 integers -10..10, duplicates permitted.

Current source argument: O(n log n + visited extensions + Q); Q returned entries plus sorted input and copied rows. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (3/5):** The iterative end/previous_start invariant is compact but requires understanding which batch a duplicate may extend; mutation remains local.

O(n log n + total subset contents), worst O(n*2^n). Sorted values and complete subset contents O(n*2^n), each grown answer row owns an independent value.

**Python (3/5):** The short loop is economical, but previous_start has two temporal meanings: the prior batch start and the current batch end after reassignment. Readers must understand that boundary invariant to see duplicate removal.

O(n log n + n*2^n) worst-case work; O(n) sorted-input overhead plus full unique result and transient batches. Sorted input is copied. Each newly admitted row concatenation allocates a fresh list; the eager batch temporarily coexists with the retained result.

**Go (4/5):** previousStart and captured end encode the duplicate-only extension boundary locally, though names require understanding the invariant.

O(n log n + P + K), P distinct subset rows and K their expanded elements. O(n) sorted input clone plus O(P+K) retained output.

**Rust (4/5):** The previous_start boundary makes duplicate extension compact, but distinguishing the prior iteration boundary from the newly captured output length requires care.

Input is copied and sorted. Selected existing rows are cloned into the full owned answer collection; no count-only substitute.

### LC98

1..10000 proper binary-tree nodes; signed32 labels -2147483648..2147483647.

Current source argument: O(n) source node visits; O(h) recursive calls; input/decoder storage separate. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** within names two optional bounds and direct child propagation. Original builders are preserved separately but are not called by primary solver.

O(n) node visits with short circuit; O(height) source guest frames. Actual by-value Node/Option handles and closure capture/frames charged; O(height) source recursion. Bottom-up transport retains O(serialized slots) owners outside solver-only comparisons.

**Python (3/5):** Strict bounds are explicit and exclude duplicates, but the single-line boolean chain combines the null case, precedence, both bounds and both recursive calls. Literal sentinels need signed-32 domain context.

O(n) worst-case traversal and O(height) recursion. Explicit wrapper recursionlimit 30000 is not Python default behavior or proof of complete-depth execution. Only borrowed Tree links are traversed; no solver tree copy. Recursion uses O(height) activation state. Wrapper-created slotted nodes and decoder lists are separate input construction.

**Go (3/5):** Compact short-circuit bound conjunction is understandable but sentinel limits rely on the signed 32 domain rather than self-documenting optional bounds.

O(N) worst case, can stop at first violation. O(H) recursive frames; actual growing Go stack behavior unqualified pending runs.

**Rust (4/5):** A borrowed recursive bound helper and short wrapper express the BST rule; as_deref conversions and literal bounds beyond i32 endpoints add representation context.

Tree shape/type scaffold is charged to implementation size. Owned Box decoding and the 32 MiB driver worker are outside solver allocation observation; recursive checks borrow nodes and use scalar bounds.

The current selected recursive primary passed every required 10,000-node shape on all five paths. These executions and teardown supplement the preserved historical limits; they do not claim unbounded depth or default reference stack behavior.

### LC100

Each proper ordered tree has0..100 nodes, labels -10000..10000.

Current source argument: O(n) compared node pairs in the worst case; O(h) pending pairs in Wizzy Eq; recursive reference stacks separate. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (5/5):** The one expression exactly states structural equality; tiny Tree declaration supplies needed ordered-shape context. Runtime work must be explained separately from source brevity.

Worst O(n) structural comparisons; existing values_equal uses a borrowed-pair work Vec, so one source line is not constant physical work. O(height) pending pairs for bounded-field Tree/Option values in actual DFS work vector, plus existing input trees; no allocation-free claim.

**Python (4/5):** The explicit null branch establishes matching shape, followed by one clear recursive equality expression. Left/right short-circuit order is visible without a separate traversal mechanism.

O(n) worst-case paired traversal, O(height) recursive stack; this is not Wizzy runtimeEq pointer identity or an allocation-free claim. The solver borrows existing Tree nodes and compares integer payloads, allocating no second tree. O(height) recursive frames remain real storage.

**Go (4/5):** Nil mismatch and value/left/right equality directly express structural equality; short-circuit order is clear.

O(N) visited paired nodes worst case with early mismatch. O(H) recursion, input nodes constructed outside solver.

**Rust (5/5):** The paired Option match visibly distinguishes both absent, both present with equal values/subtrees, and a shape mismatch.

Tree representation is included in source size. Decoder allocations are outside the borrowed recursive public call; the scalar Boolean result does not materialize another tree.

The actual equality expression is one source line. Its concrete Tree type is included in total source size, and pending borrowed pairs remain a real runtime work-vector cost. The VM table measures the full decoded two-tree wrapper, so it cannot isolate equality's allocation count.

### LC102

0..2000 nodes, labels -1000..1000, finite ordered binary tree.

Current source argument: O(n) visits and complete level output; O(n) returned labels; O(width) logical frontier, Go retains O(n) queue capacity. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** The fixed current-level loop and explicit children show level grouping; standard Deque operations express FIFO without manual indices.

O(n) source traversal plus full O(n) output. O(width) logical live queue and O(n) returned values; actual queue capacities/retained Tree handles and temporary child lists charged. Transport storage is separate.

**Python (5/5):** The snapshot len(queue) cleanly marks one level. Named row/answers and adjacent left/right enqueue operations make breadth-first order apparent.

O(n) traversal, O(width) queue beyond O(n) full result lists; no pop(0) shifting or node cloning. deque holds node references with constant-time removal; each level has a new list. Complete output retains every value reference; immutable integer payloads are shared.

**Go (4/5):** Layer end and head make each BFS level visible; clearing consumed entries exposes retention intent.

Theta(N) solver visits plus Theta(N) output values. O(N) queue backing capacity plus O(N) output; logical live frontier O(width).

**Rust (4/5):** Borrowed queue entries and the captured per-level queue length make breadth-first grouping clear; the level snapshot must be understood as fixed for that loop.

Tree scaffold is charged. Input tree construction is outside the solver; queue and complete level/output vectors allocate during the solver.

### LC104

0..10000 proper binary-tree nodes; labels -100..100.

Current source argument: O(n) source node visits; O(h) recursive calls; input/decoder storage separate. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (5/5):** The match and one maximum expression state the mathematical recurrence directly; unused legacy helpers enlarge complete source but do not enlarge called solver.

O(n) visits/O(height) guest calls,. O(height) frames plus by-value Tree handles; bottom-up decoder/built slots are wrapper work. Preserved BFS/builders are separately unused here.

**Python (5/5):** The null base case and one plus maximum recurrence state the mathematical definition directly. No auxiliary traversal state obscures the selected recursive algorithm.

O(n) traversal, O(height) recursive stack. Wrapper recursionlimit 30000 is explicit setup; historical Wizzy depth 2500 and current limit 65536 qualification remain separate. The solver borrows nodes; recursive activation depth follows actual tree height. Input Tree construction is outside the observed solver call.

**Go (5/5):** Nil base and 1+max of two recursive calls state the exact depth recurrence with little context.

Theta(N). O(H) recursive frames, worst-case chain H=N.

**Rust (5/5):** The null base case and one-plus-max recursive branch directly state the depth recurrence.

Tree scaffold is counted. Box decoding and the explicitly enlarged driver-thread stack are outside the solver interval; the recursive public call borrows input nodes.

The current selected recursive primary passed every required 10,000-node shape on all five paths. These executions and teardown supplement the preserved historical limits; they do not claim unbounded depth or default reference stack behavior.

### LC146

Capacity 1..3000; keys 0..10000; values 0..100000; <=200000 get/put calls. Average O(1) each is required.

Current source argument: Expected/amortized O(1) per cache operation; O(capacity) cache plus complete O(m) command results. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (3/5):** Explicit prev/next integer bookkeeping makes every update inspectable but needs the sentinel invariant across get/put/link/unlink; useful named helpers limit repetition.

Expected/amortized O(1) source get/put with O(capacity) persistent state; actual runtime copy costs/full200000 trace remain acceptance, not source-proof performance. Private nodes/map O(capacity), bounded recycled slots, complete command results O(m). Tombstones/compaction, COW and snapshot detachment charged; decoder/formatting extra.

**Python (4/5):** unlink and link_front centralize the pointer invariant; sentinel endpoints avoid special head/tail branches. put visibly reuses the least-recent node, though four link updates and dictionary coherence require careful reading.

Expected/amortized O(1) get/put from dictionary operations and fixed pointer updates; O(capacity) cache plus O(commands) returned history. This source bound is not a measured allocation ranking or proof of arbitrary hash adversaries. One dictionary and a doubly linked list own at most capacity nodes plus two sentinels. Full-cache insertion reuses a node; answer history adds one entry per operation. Integer keys and values are immutable references; cycles and warmup retention can affect actual tracing/GC.

**Go (3/5):** Small methods expose link rewrites and eviction reuse, but the sentinel and map/list invariants require reading several methods together.

Expected O(C+m) whole public run including capacity-sized map construction, m commands; get/put expected O(1), not worst-case proof. O(C) cache nodes/map plus O(m) result trace.

**Rust (3/5):** Index-based previous/next links, map entries, front/back endpoints and node reuse span several methods. Named unlink/link_front helpers reduce repetition but the shared invariant still dominates reading.

CacheNode/LruCache declarations and all methods are concrete algorithm scaffolding, not wrapper exclusions. Constructor reserves vector/hash storage within run_cache; lookup/update/eviction use index slots, and collected operation results allocate inside the observed public call.

The ordinary cache trace uses unique mutable state without a saved snapshot between operations. Finite wrapper COW counts and complete 200,000-command results do not prove expected/amortized constant-time behavior for every runtime path; the source argument and snapshot-detachment obligations remain distinct.

### LC207

1..2000 courses; 0..5000 unique directed prerequisite pairs; valid endpoints. Self-loops are not excluded.

Current source argument: O(V+E); O(V+E) adjacency, indegrees and queue. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** unlocks/indegree/ready/taken clearly name topological roles, with dequeue and edge updates in one loop.

O(V+E) adjacency/queue source work. O(V+E) nested adjacency + indegrees/queue; filled lists are values, indexed mutation does not alias other courses; actual nested storage and decoder charged.

**Python (5/5):** followers and incoming match graph roles, and queue processing directly implements removing prerequisite edges. completed==count expresses cycle detection without hidden state.

O(V+E) time and O(V+E) graph/queue storage under admitted vertex indices. Fresh adjacency lists, incoming counters and deque are solver-owned. Input edge pairs are read, not mutated; decremented counters are explicit local graph work.

**Go (4/5):** incoming decrement and zero-degree queueing directly expose topological progress; indexed head avoids shifting.

O(V+E). O(V+E) adjacency/indegrees/queue; parsed edges borrowed outside interval.

**Rust (4/5):** Named followers/incoming/completed state keeps Kahn traversal direct; interpreting edge[0]/edge[1] requires the admitted prerequisite ordering.

Adjacency vectors, incoming counters and the queue are constructed within the public solver from borrowed decoded edges. The returned Boolean is scalar.

### LC242

Each string is nonempty, length 1..50000, lowercase English letters.

Current source argument: O(n); 26 counts plus actual Wizzy materialized character lists. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** Length guard, increment/decrement loops and zero-count equality are direct; letter_index isolates the admitted alphabet offset.

O(len(s)+len(t)) character work. 26 counts are fixed, but actual chars Lists materialize O(n) scalar handles; second filled26 comparison also charged, not an O(1) allocation assertion.

**Python (5/5):** Length refusal, two opposing counting loops and an all-zero check expose the conservation rule. The fixed 26-cell domain is visible.

O(n) time, O(26) logical auxiliary cells for admitted lowercase ASCII. Unicode generalization is not implemented or qualified. Only 26 count cells beyond existing strings; direct iteration does not create a character list. ord values and Python integer updates are not a promise of zero physical allocations.

**Go (4/5):** Length guard, fixed alphabet counts and final zero check are direct; range is scalar-based under lowercase admission.

O(|s|+|t|). O(26) solver work, conversion/decoded string input outside solver.

**Rust (5/5):** A length check, two opposing byte-count loops and an all-zero result state the admitted lowercase rule clearly.

The solver borrows both strings and uses a fixed 26-element scalar array. Decoder-created owned strings and formatting remain outside the solver interval; no arbitrary Unicode guarantee is implied.

### LC295

Inserted values -100000..100000; every query follows >=1 insertion; <=50000 combined add/query calls. Public Float answer tolerance 1e-5.

Current source argument: O(log n) add; O(1) query; O(n) heap state plus complete command results. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** Named low/high heaps make balance visible; inner unwrapping is small and median branches directly match odd/even cardinality.

Add O(log n), find O(1); entire trace O(m log m). Two retained heaps O(insertions) and full query/void results O(m); constructor inside trace, heap operations/Desc and answer formatting charged.

**Python (4/5):** Two heap names and the balance step make the invariant local. Negated low values and transfer-through-high need heap convention knowledge; median returns the actual Float before serialization.

O(log n) insertion, O(1) median, O(n) heap storage plus complete command history. Float exact-half serialization is independently approved by root; this supplement does not rerun it. Two integer heaps retain all inserted values; negation and list growth occur inside the solver. The command wrapper retains full None/median history. Tracing covers new finder/heaps but not decoded commands.

**Go (3/5):** Two named heaps are local, but negative-value maxheap encoding and balancing/type assertions need context.

O(a log a + q) for a additions and q queries, plus O(m) result array. O(a) heap storage plus O(m) void/query trace.

**Rust (4/5):** Two named heaps and a short rebalance establish median state, while Reverse wrappers and the even-count arithmetic add type and representation detail.

MedianFinder declarations/methods are charged. Heap construction/growth and collected optional f64 query answers happen within run_stream; exact returned-median serialization is outside solver observation.

### LC743

Source 1..n<=100; 1..6000 distinct directed edges, no self-loop, endpoint 1..n, weight 0..100.

Current source argument: O(V + E log(E+1)); O(V+E) adjacency and lazy heap entries. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** shortest_times separates reachability/settlement from final maximum; pending/settled names and one stale check make lazy selection readable.

O(V+E log(E+1)) source work; stale candidates may be retained until popped. O(V+E) adjacency/settled/frontier; every source nested tuple/list and duplicate candidate charged. References may relax before push, so counters are not identical.

**Python (4/5):** distance and candidate show relaxation clearly; the stale-entry refusal sits before edge visits. Converting one-based vertices in two nearby places is an extra indexing burden but keeps graph storage conventional.

O(V+E*log(E+1)) conventional lazy-heap bound including final O(V) scan; O(V+E) adjacency/distance/heap state. Queue traffic differs from Wizzy settled-only pushes and is charged separately. Builds fresh adjacency lists and edge tuples, distances, and a heap of queued tuples. Relaxation occurs before push; stale entries can coexist and are popped later. No full path copies are retained.

**Go (4/5):** Stale frontier skip and shorter candidate relaxation make Dijkstra flow readable; heap boilerplate is separate.

O(V+E log(E+1)) worst case; possible duplicate frontier entries charged. O(V+E) adjacency/distances/frontier.

**Rust (4/5):** Named distance/followers state, stale-entry skipping and relaxation expose Dijkstra directly; Reverse tuples and one-based source/edge conversion require local context.

Adjacency storage, distance vector and heap are solver-owned allocations from borrowed decoded edges. Scalar answer framing is outside observation; source review does not predict actual allocator counts.

### LC853

1..100000 cars; target 1..1000000; distinct positions 0<=position<target; speed 1..1000000.

Current source argument: O(n log n); O(n) sorted pairs; Wizzy also retains fleet records. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** Descending position key and leader comparison expose fleet invariant; Desc clarifies order, lists make retained fleet records explicit.

O(n log n) sorting plus O(n) arrivals scan. O(n) owned position/speed pairs and possibly O(n) fleets Float list, sort/capture/tuple work charged; references with scalar leader allocate differently.

**Python (4/5):** Descending zipped pairs followed by a record arrival time makes the fleet merge rule concise. Strict arrival>last_arrival is clear once road-order context is known.

O(n log n) sorting and O(n) traversal; O(n) sorted-pair storage. Binary64 suitability is tied to the separately reviewed bounded original domain and independent rational oracle, not a wider real-number guarantee. sorted(zip(...)) constructs pair tuples and a copied sorted list; division produces Float arrivals. Solver retains one leader time and count after sorting, rather than all fleet records.

**Go (4/5):** Descending car sort and one lastArrival make leader/fleet counting local and clear.

O(n log n). O(n) car copy, scalar fleet state instead of O(fleets) arrival list.

**Rust (4/5):** Descending-position sorting and the increasing last-arrival comparison express the fleet rule; the comparator and f64 ratios need the original unique-position/positive-speed domain.

The public call materializes and sorts an owned car-pair vector from borrowed slices. Scalar fleet result has no owned fleet collection; source alone is not a rational-oracle execution result.

### LC1046

1..30 stones, each weight1..1000.

Current source argument: O(n log n), at most n-1 reductions; O(n) heap storage. Complete selected outputs passed on all five required paths; counters above count the whole VM wrapper, not an isolated solver.

**Wizzy (4/5):** The maxheap element type and direct equal/unequal branches clearly express the rule; explicit enum matching adds small readable representation detail.

O(n log n) repeated pushes and <=n-1 smashes. O(n) actual heap/Desc payloads, no new primitive; reference heapify setup may differ but is honestly separately charged.

**Python (4/5):** Negative heap values are a compact max-heap encoding; the unequal-pair condition and zero fallback are direct. second-first needs readers to track the sign representation.

O(n) heapify followed by O(n log n) smashes; O(n) heap storage. Wizzy repeated pushes have O(n log n) setup and distinct allocation costs. Negated values form a fresh list; heapify mutates it in place. Each smash pops two entries and may allocate a negated difference. Immutable payload sharing does not make heap mutation free.

**Go (4/5):** Negative heap encoding is conventional but needs context; equal/different pair branches directly state smash rule.

O(n log n) overall, Go initial heap.Init O(n) differs from original repeated pushes O(n log n). O(n) heap work.

**Rust (5/5):** The max heap, paired pops and optional residual insertion follow the stated stone operation with little auxiliary state.

The borrowed input is intentionally copied into an owned heap inside the public solver; heap work and residual insertions are observed solver work, not decoder costs.

## Historical and current boundaries

The exact archived manifest substantiates historical contract rows. The live catalog separately records 84 present programs and recomputed applicability; original82 source and raw failures remain unchanged. The two new corpus programs have their own attested release formatter/check/VM/tree records. Family comparison output does not stand in for those corpus-file records.

The first build attempt retained four passes and a Windows startup failure. The next retained those four plus 24 new passes, then refused the unused Rust LC104 label field under warnings-as-errors. The two field identifiers now explicitly mark depth's unused labels; solver bytes, stored labels and transport are unchanged. A separately admitted actual continuation retained all 28 successful row dictionaries and ran only the remaining 24 recipes. No historical receipt was restamped as a current invocation.

LC208's full 60-million-symbol resource obligation remains a separate stage. Optional LC242 Unicode and median distribution follow-ups are not primary-domain failures. Physical constant-space matrix adaptations, linked-node identity changes, full native performance, quiet G-028, human readers and owner M1 signoff remain separate obligations.
