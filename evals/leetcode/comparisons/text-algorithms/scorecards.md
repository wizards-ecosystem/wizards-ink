<!-- WZAUDIT: source-bound seventeen-domain text scorecards. -->

# Text algorithm scorecards

All seventeen required original-domain inventories passed on the Wizzy VM, independent tree walker, Python, Go and Rust, including complete maximum outputs. Representation extensions are recorded separately. The catalog denominator remains **150**; this stage does not establish 76 completed solutions, full native costs, human-reader acceptance, a held row or M1 signoff.

Measured elapsed times and counters bind the text-stage compiler graph `fe116346f0ed7df3726caa1de5ef1dc7512de5a552d2381732616a5b25966a14` and exact binaries. Later compiler changes require explicit applicability or affected qualification; unchanged solver fidelity remains separate.

The [JSON scorecards](scorecards.json) retain observed populations, source judgments, compiler/tool/input/binary identities and receipt hashes. The [method](README.md) defines counted scalar transport, primary-domain promises, complete output relations and counter intervals.

## Original domains and source costs

Source costs charge character materialization, key and container storage, result ownership and copies. Protocol wrappers additionally retain decoded inputs and output text. Reference allocator intervals begin after actual input construction; wider Wizzy guest intervals include the entire wrapper and teardown. Independent source judgments are agent review, separate from a human study.

The table summarizes the preserved Wizzy source, with language-specific ownership differences retained in the per-problem review. Here n, m, s and t are scalar lengths, u is distinct scalar count, N is word count, D is dictionary size, L is maximum word length, T is RPN token count and B is the corresponding total text length. Catalan(n) is the number of balanced outputs.

| Problem | Original maximum | Original / extension cases | Source time | Auxiliary / output storage |
| --- | --- | ---: | --- | --- |
| LC3 | 100,000 scalars | 3911 / 5432 | Expected O(n) | O(n) scalar views plus O(u) map |
| LC5 | 1,000 characters | 518 / 0 | O(n^2) | O(n) scalar views and result |
| LC17 | 4 digits; 256 words | 4681 / 1 | O(n * 4^n) | O(n * 4^n) intermediate/output strings |
| LC20 | 10,000 brackets | 9336 / 0 | O(n) | O(n) scalar views and stack |
| LC22 | n = 8; 1,430 words | 9 / 0 | O(n * Catalan(n)) | O(n) path/frames plus complete output |
| LC43 | 200 digits per operand | 10004 / 0 | O(m * n) | O(m + n) digits and output |
| LC49 | 10,000 words; 100 characters each | 1558 / 0 | Expected O(B + 26N) | Keys, group order, word references and output; owned Rust word copies charged |
| LC72 | 500 characters per side | 965 / 0 | O(m * n + m + n) | O(m + n) scalar views plus shorter rolling row |
| LC76 | 100,000 characters per side | 3638 / 0 | Expected O(s + t) | O(s + t) scalar views, map and result |
| LC91 | 100 digits | 19536 / 0 | O(n) | O(n) scalar views, reachability and counts |
| LC97 | 100 / 100 / 200 characters | 28580 / 0 | O((m + 1) * (n + 1)) | O(n + 1) additional row; immutable ASCII inputs |
| LC125 | 200,000 printable ASCII characters | 3910 / 0 | O(n) | O(n) Wizzy scalar views; reference input views separate |
| LC139 | 300 text characters; 1,000 dictionary words | 3910 / 0 | Expected O(D * L + n * L^2) | O(n + D * L) DP, dictionary and keys |
| LC150 | 9,999 valid tokens | 3676 / 4 | O(T + B) | O(T) operand stack; input token bytes and conversions separate |
| LC424 | 100,000 characters | 4102 / 0 | O(n) | O(n) scalar views plus 26 counters |
| LC567 | 10,000 characters per side | 3849 / 0 | O(m + n) | O(m + n) scalar views plus 26 balances |
| LC1143 | 1,000 characters per side | 3849 / 0 | O(m * n) | O(m + n) scalar views plus O(min(m,n)) row |

## Solver/helper size and independent readability

Counts use checked language formatting and cited noncomment spans, including helper declarations. Wrappers, imports and observer scaffolding are charged separately. The shared Rust allocator remains one helper. Readability uses the retained 1..5 source-review rubric; it is not human-study evidence.

| Problem | Language | Solver/helper lines | Wrapper/import/observer lines | Readability |
| --- | --- | ---: | ---: | ---: |
| LC3 | wizzy | 16 | 41 | 4 / 5 |
| LC3 | python | 9 | 57 | 4 / 5 |
| LC3 | go | 13 | 107 | 4 / 5 |
| LC3 | rust | 13 | 86 | 4 / 5 |
| LC5 | wizzy | 21 | 44 | 4 / 5 |
| LC5 | python | 11 | 57 | 4 / 5 |
| LC5 | go | 16 | 107 | 4 / 5 |
| LC5 | rust | 19 | 87 | 3 / 5 |
| LC17 | wizzy | 15 | 47 | 4 / 5 |
| LC17 | python | 7 | 57 | 4 / 5 |
| LC17 | go | 14 | 107 | 4 / 5 |
| LC17 | rust | 16 | 94 | 4 / 5 |
| LC20 | wizzy | 22 | 42 | 4 / 5 |
| LC20 | python | 9 | 57 | 4 / 5 |
| LC20 | go | 16 | 110 | 4 / 5 |
| LC20 | rust | 16 | 85 | 4 / 5 |
| LC22 | wizzy | 28 | 46 | 4 / 5 |
| LC22 | python | 12 | 55 | 4 / 5 |
| LC22 | go | 18 | 104 | 3 / 5 |
| LC22 | rust | 17 | 93 | 3 / 5 |
| LC43 | wizzy | 23 | 44 | 4 / 5 |
| LC43 | python | 13 | 57 | 4 / 5 |
| LC43 | go | 19 | 107 | 4 / 5 |
| LC43 | rust | 19 | 87 | 3 / 5 |
| LC49 | wizzy | 22 | 49 | 4 / 5 |
| LC49 | python | 12 | 55 | 4 / 5 |
| LC49 | go | 18 | 107 | 4 / 5 |
| LC49 | rust | 21 | 95 | 4 / 5 |
| LC72 | wizzy | 20 | 41 | 4 / 5 |
| LC72 | python | 11 | 57 | 3 / 5 |
| LC72 | go | 22 | 107 | 4 / 5 |
| LC72 | rust | 19 | 86 | 3 / 5 |
| LC76 | wizzy | 41 | 44 | 4 / 5 |
| LC76 | python | 19 | 57 | 4 / 5 |
| LC76 | go | 30 | 107 | 4 / 5 |
| LC76 | rust | 34 | 87 | 3 / 5 |
| LC91 | wizzy | 32 | 41 | 3 / 5 |
| LC91 | python | 21 | 57 | 3 / 5 |
| LC91 | go | 28 | 107 | 3 / 5 |
| LC91 | rust | 31 | 85 | 3 / 5 |
| LC97 | wizzy | 24 | 42 | 4 / 5 |
| LC97 | python | 13 | 57 | 3 / 5 |
| LC97 | go | 17 | 110 | 3 / 5 |
| LC97 | rust | 19 | 87 | 3 / 5 |
| LC125 | wizzy | 21 | 42 | 4 / 5 |
| LC125 | python | 13 | 57 | 4 / 5 |
| LC125 | go | 26 | 110 | 3 / 5 |
| LC125 | rust | 20 | 85 | 4 / 5 |
| LC139 | wizzy | 20 | 41 | 4 / 5 |
| LC139 | python | 9 | 56 | 4 / 5 |
| LC139 | go | 19 | 107 | 4 / 5 |
| LC139 | rust | 19 | 85 | 4 / 5 |
| LC150 | wizzy | 54 | 40 | 4 / 5 |
| LC150 | python | 19 | 55 | 3 / 5 |
| LC150 | go | 28 | 104 | 4 / 5 |
| LC150 | rust | 21 | 84 | 4 / 5 |
| LC424 | wizzy | 21 | 40 | 3 / 5 |
| LC424 | python | 12 | 55 | 3 / 5 |
| LC424 | go | 15 | 104 | 3 / 5 |
| LC424 | rust | 16 | 85 | 3 / 5 |
| LC567 | wizzy | 30 | 42 | 4 / 5 |
| LC567 | python | 17 | 57 | 3 / 5 |
| LC567 | go | 35 | 110 | 4 / 5 |
| LC567 | rust | 27 | 86 | 3 / 5 |
| LC1143 | wizzy | 18 | 41 | 4 / 5 |
| LC1143 | python | 11 | 57 | 4 / 5 |
| LC1143 | go | 19 | 107 | 4 / 5 |
| LC1143 | rust | 21 | 87 | 4 / 5 |

## Whole-process seconds

Medians come from three complete checked repetitions after one warmup over each full batch. Startup, decoded input construction, applicable frontend work, solver, output formatting and I/O are included. Samples may be contended and establish no quiet-host latency or universal language ranking.

| Problem | Wizzy VM | Python | Go | Rust |
| --- | ---: | ---: | ---: | ---: |
| LC3 | 3.609926 | 0.278472 | 0.037728 | 0.101002 |
| LC5 | 0.994518 | 0.095597 | 0.008783 | 0.008612 |
| LC17 | 7.533974 | 0.393820 | 0.098093 | 0.213984 |
| LC20 | 2.313162 | 0.293929 | 0.171253 | 0.114444 |
| LC22 | 0.224642 | 0.068417 | 0.021736 | 0.021523 |
| LC43 | 1.868480 | 0.177576 | 0.032413 | 0.047178 |
| LC49 | 27.588300 | 1.344825 | 0.121736 | 0.420729 |
| LC72 | 3.717089 | 0.140454 | 0.016221 | 0.017056 |
| LC76 | 6.535620 | 0.402935 | 0.050596 | 0.193701 |
| LC91 | 2.199584 | 0.226330 | 0.047064 | 0.080237 |
| LC97 | 4.531853 | 0.346164 | 0.065323 | 0.107139 |
| LC125 | 7.147437 | 0.504388 | 0.038893 | 0.066918 |
| LC139 | 0.897826 | 0.105881 | 0.027204 | 0.025768 |
| LC150 | 0.905044 | 0.099128 | 0.025043 | 0.030829 |
| LC424 | 6.620506 | 0.411306 | 0.033267 | 0.047683 |
| LC567 | 1.280315 | 0.119686 | 0.023038 | 0.027332 |
| LC1143 | 5.360004 | 0.318005 | 0.017409 | 0.021614 |

## Reference solver allocator intervals

The representative is the first declared original maximum control with the largest total input-scalar population among those controls. Complete input shapes and output framing remain in JSON. Counter intervals begin after actual input construction and an unmeasured warmup, and end before output framing. Python traced current/peak bytes, Go allocator events/bytes and Rust allocator events/requested bytes are different populations. Rust returned results are alive at counter read; requested reallocations charge their full new size. No guessed input allocation subtraction is applied.

| Problem | Representative | Python current / peak bytes | Go allocations / bytes | Rust allocations / reallocations / requested bytes |
| --- | --- | ---: | ---: | ---: |
| LC3 | lc3-max-repeated | 0 / 120 | 1 / 401408 | 2 / 2 / 700112 |
| LC5 | lc5-max-repeated | 0 / 0 | 0 / 0 | 1 / 0 / 1000 |
| LC17 | small-17-3509 | 13664 / 17632 | 364 / 13360 | 345 / 348 / 19592 |
| LC20 | lc20-max-nested | 0 / 41872 | 10 / 17856 | 1 / 10 / 16376 |
| LC22 | small-22-7 | 94542 / 95235 | 6927 / 169056 | 6917 / 6778 / 360576 |
| LC43 | lc43-max-0 | 441 / 30016 | 3 / 4032 | 2 / 0 / 3600 |
| LC49 | lc49-max-identical-million-chars | 85152 / 86288 | 19 / 666176 | 10003 / 12 / 1787316 |
| LC72 | lc72-max-0 | 2904 / 11160 | 1 / 4096 | 1 / 0 / 4008 |
| LC76 | lc76-max-0 | 0 / 120 | 0 / 0 | 2 / 0 / 100084 |
| LC91 | lc91-max-0 | 0 / 1744 | 1 / 112 | 1 / 0 / 101 |
| LC97 | lc97-max-0 | 0 / 816 | 1 / 112 | 1 / 0 / 101 |
| LC125 | lc125-max-2 | 0 / 84 | 0 / 0 | 0 / 0 / 0 |
| LC139 | lc139-max-dictionary20000-chars | 0 / 41336 | 21 / 109080 | 2 / 0 / 35133 |
| LC150 | lc150-max9999-live-stack | 0 / 41824 | 13 / 128192 | 1 / 11 / 131040 |
| LC424 | lc424-max-0 | 0 / 328 | 0 / 0 | 0 / 0 / 0 |
| LC567 | lc567-max-0 | 0 / 584 | 0 / 0 | 0 / 0 / 0 |
| LC1143 | lc1143-max-0 | 2848 / 28880 | 1 / 8192 | 1 / 0 / 8008 |

## VM whole-wrapper counters

The unchanged standalone observer compiles WIR and constructs each VM before resetting counters. Both intervals include the complete guest wrapper, file read, scalar decode, input construction, solver, output and teardown. All live, pooled and deferred counters are zero after teardown. Raw phases `fresh-process` and `after-one-prior-wrapper` are two executions on the same process thread, with fresh VM instances; they establish no empty starting pool or fresh-thread state. This differs from the separate native fixture probe that invokes `run_main_on(None)` and recompiles WIR after reset.

| Problem | Fresh allocations / COW | Warmed allocations / COW |
| --- | ---: | ---: |
| LC3 | 1845593 / 0 | 1845593 / 0 |
| LC5 | 38841 / 0 | 38841 / 0 |
| LC17 | 3200339 / 0 | 3200339 / 0 |
| LC20 | 590698 / 0 | 590698 / 0 |
| LC22 | 47229 / 0 | 47229 / 0 |
| LC43 | 431639 / 0 | 431639 / 0 |
| LC49 | 10320623 / 21504 | 10320623 / 21504 |
| LC72 | 53601 / 0 | 53601 / 0 |
| LC76 | 3433654 / 0 | 3433654 / 0 |
| LC91 | 753658 / 0 | 753658 / 0 |
| LC97 | 1780736 / 0 | 1780736 / 0 |
| LC125 | 3321255 / 0 | 3321255 / 0 |
| LC139 | 346038 / 0 | 346038 / 0 |
| LC150 | 358891 / 0 | 358891 / 0 |
| LC424 | 2172144 / 0 | 2172144 / 0 |
| LC567 | 437205 / 0 | 437205 / 0 |
| LC1143 | 254997 / 0 | 254997 / 0 |

## Bounded native diagnostics

The exact population is one small primary example per task plus the LC3 two-scalar grapheme boundary. A complete outcome means only those diagnostic outputs and fresh/warmed counter rows were checked; a refused outcome preserves the actual failure with no invented counters. Body admission and actual regional/fallback transitions remain separate in JSON. Full-domain native cost and asymptotic acceptance remain open.

| Problem | Diagnostic cases | Outcome | Fresh COW | Warmed COW |
| --- | ---: | --- | ---: | ---: |
| LC3 | 2 | complete | 0 | 0 |
| LC5 | 1 | complete | 0 | 0 |
| LC17 | 1 | complete | 0 | 0 |
| LC20 | 1 | complete | 0 | 0 |
| LC22 | 1 | complete | 0 | 0 |
| LC43 | 1 | complete | 20 | 20 |
| LC49 | 1 | complete | 13 | 13 |
| LC72 | 1 | complete | 1 | 1 |
| LC76 | 1 | complete | 0 | 0 |
| LC91 | 1 | complete | 0 | 0 |
| LC97 | 1 | complete | 0 | 0 |
| LC125 | 1 | complete | 0 | 0 |
| LC139 | 1 | complete | 0 | 0 |
| LC150 | 1 | complete | 0 | 0 |
| LC424 | 1 | complete | 0 | 0 |
| LC567 | 1 | complete | 1 | 1 |
| LC1143 | 1 | complete | 0 | 0 |

## Observer invocation seconds

Whole observer invocation time includes session/frontend work, WIR compilation, optional native compilation and both guest executions. VM observes full batches; native observes the fixed small diagnostics. This does not isolate compiler versus guest cost or compare equivalent input populations.

| Problem | VM full batch | Native bounded diagnostic |
| --- | ---: | ---: |
| LC3 | 7.750609 | 0.088802 |
| LC5 | 1.988295 | 0.092724 |
| LC17 | 15.697790 | 0.113004 |
| LC20 | 3.186021 | 0.140009 |
| LC22 | 0.419518 | 0.144402 |
| LC43 | 3.549146 | 0.139592 |
| LC49 | 56.673091 | 0.153030 |
| LC72 | 7.393561 | 0.117366 |
| LC76 | 13.694149 | 0.152389 |
| LC91 | 4.335411 | 0.108694 |
| LC97 | 7.548926 | 0.137432 |
| LC125 | 14.495541 | 0.102726 |
| LC139 | 1.754541 | 0.105365 |
| LC150 | 1.673187 | 0.134375 |
| LC424 | 13.791624 | 0.101489 |
| LC567 | 2.721300 | 0.128820 |
| LC1143 | 10.815582 | 0.101262 |

## Per-problem source review

### LC3

Primary maximum: 100,000 scalars. All four retain last-seen scalar positions and advance left monotonically, preventing an older repeated character outside the window from moving left backwards. They count Unicode scalars, not bytes or graphemes; e+combining-accent has two distinct elements. Wizzy materializes n one-scalar String views plus map entries; Go materializes []rune and Rust Vec<char>. Python iterates its existing scalar string without a second full vector. All maps retain at most min(n, distinct scalars) entries. None mutates the input text.

### LC5

Primary maximum: 1,000 characters. Odd and even center expansion examines every palindrome. Strict improvement selects one maximum; the contract accepts any tied maximum. Nonempty admitted ASCII inputs make best_length=1 and byte slices safe. Wizzy additionally materializes scalar views and joins the selected list slice. Python/Rust produce an owned result substring; Go returns a substring sharing the input backing bytes, potentially retaining all n bytes. Go/Rust inspect admitted ASCII bytes directly. Working center variables alone are constant storage.

### LC17

Primary maximum: 4 digits; 256 words. Each digit extends every current prefix by every keypad choice. All lengths 1..4 over 2..9 are covered, with complete multiplicity-free output. The preserved empty-input extension returns the singleton empty word, independently labeled outside current nonempty primary wording. Every implementation owns newly extended strings and an old/new frontier simultaneously. Wizzy interpolation, Python/Go concatenation, and Rust prefix.clone()+push all copy prefix characters. Output dominates O(n*4^n); digit/letter character views are extra Wizzy storage.

### LC20

Primary maximum: 10,000 brackets. The stack stores expected closing symbols; every non-opening bracket must match the most recent expectation. Final emptiness rejects unfinished stacks. Admitted inputs contain only the six bracket symbols. Wizzy also materializes scalar String views; Python stores one-character immutable strings, Go/Rust store bytes. Wizzy pop consumes the local stack item; input strings remain unchanged.

### LC22

Primary maximum: n = 8; 1,430 words. Backtracking only opens below n and closes below opened, so prefixes stay valid; closed==n implies all n opens also occurred. Each balanced output is produced once; complete sets and multiplicities remain observable. Wizzy uses one inout partial list and push/pop restoration, O(n) working stack plus output. Python/Go/Rust retain copied prefix strings along recursive frames, potentially O(n^2) active prefix characters; all own O(n*Catalan(n)) output. At n = 8, depth is at most 17 frames including root.

### LC43

Primary maximum: 200 digits per operand. Right-to-left digit products and carry normalization implement decimal multiplication without parsing entire operands or using big integers. Leading-zero removal retains one digit for zero; bounded digit products fit native intermediates. Wizzy/Python allocate operand digit lists; Go/Rust borrow ASCII input bytes. All allocate an m+n accumulator and full output. Wizzy adds per-digit output strings and join storage. Mutation is confined to the owned accumulator.

### LC49

Primary maximum: 10,000 words; 100 characters each. All four group by an exact signature of 26 counts, preserving duplicate occurrences and empty words. A first-seen slot map preserves one convenient ordering without imposing it on acceptance; signature equality prevents cross-anagram groups. Wizzy allocates list keys of 26 integers and scalar views per word; Python tuple keys own 26 count references; Go/Rust fixed arrays are value keys. Output group containers hold N occurrences. Python immutable string references, Go string headers and Wizzy value-semantic immutable String payloads can share input text. Rust word.clone() at line 24 owns a fresh String for every output occurrence, O(B) additional copied bytes; do not treat these populations as equal allocation costs.

### LC72

Primary maximum: 500 characters per side. The saved diagonal, old above cell and current left cell preserve insertion/deletion/substitution dependencies in one overwritten row. Swapping input order uses the shorter row; empty sides initialize correctly. Wizzy owns both scalar-view lists plus min(m,n)+1 Int cells: O(m+n) total auxiliary storage. Python uses a single scalar string pair and O(min(m,n)) row; Go/Rust borrow ASCII bytes with the same row bound. All mutate only their owned costs row.

### LC76

Primary maximum: 100,000 characters per side. missing counts outstanding target occurrences. Expansion discharges positive deficits, contraction restores them; each optimum candidate is examined. Wizzy omits irrelevant keys whereas references retain negative irrelevant counts, with equivalent admitted output. Primary targets are nonempty; distinct-content ties are separate extensions. Wizzy materializes source/target scalar views, retains only target map keys and returns a String slice value. Python/Go/Rust may retain keys for all seen characters (bounded by admitted English alphabet). Python/Rust copy the selected answer; Go substring shares backing source. All deficits are local mutable state, not input mutation.

### LC91

Primary maximum: 100 digits. All four first compute valid-prefix reachability, return `0` if the end is unreachable, then count only reachable suffix positions. For any reachable index, at least one valid prefix injects its suffix completions into full decodings, so each computed suffix count is bounded by the promised final signed 32-bit answer. Legal huge dead-prefix/dead-suffix counts are never computed or capped. O(n) reachable and ways vectors in every implementation. Wizzy/Python additionally own digit lists; Go/Rust borrow digit bytes. Ways mutate in reverse dependency order; there is no guessed intermediate overflow promise.

### LC97

Primary maximum: 100 / 100 / 200 characters. The prior row cell and already-updated left cell represent consuming first or second source. The origin base case prevents target[-1] access; wrong total length returns `false`. Empty source/target combinations preserve the recurrence. All own one n+1 Boolean row. Wizzy uses admitted-ASCII byte_slice String views rather than full chars() vectors; their creation and eventual retirement are real operations, not a guarantee of zero allocations. Go/Rust borrow ASCII bytes; Python indexes immutable scalar strings. Inputs are not mutated.

### LC125

Primary maximum: 200,000 printable ASCII characters. All implementations compare ASCII alphanumeric content case-insensitively, skipping punctuation from both ends. Python explicitly combines isascii with isalnum; no Unicode-wide classification substitution is made. Nonempty primary admission makes Rust len()-1 safe. Wizzy materializes n scalar String views, so total auxiliary storage is O(n), even though pointer state is constant. Python/Go/Rust inspect existing admitted ASCII strings/bytes with constant logical working storage. Single-character lowercase results and their runtime cost remain real, small operations.

### LC139

Primary maximum: 300 text characters; 1,000 dictionary words. A prefix is reachable iff some reachable bounded predecessor ends in a dictionary word. The maximum dictionary length bounds search; all four allow repeated dictionary-word reuse and require a nonempty dictionary in primary admission. O(n+D) container slots plus dictionary payloads up to D*L and a transient candidate up to L. Wizzy String slices/Set values, Go substrings and Rust borrowed &str keys can share immutable payloads; Python slices copy candidate text while set entries reference original words. Owned Boolean reachability is the only changed input-independent state.

### LC150

Primary maximum: 9,999 valid tokens. Every reference preserves operand order a op b and truncates division toward zero (Python implements sign and absolute quotient explicitly). Primary admission supplies valid syntax, nonzero divisors and every signed 32-bit intermediate; references do not duplicate Wizzy Result error semantics outside that domain. Sign/leading-zero operand representations remain intact through transport. Python strips leading zeros before int conversion while preserving sign, avoiding artificial interpreter digit-cap refusal on admitted small numeric values. O(T) worst-case operand stack; borrowed/shared input token strings remain distinct from local numeric stack. Python sign/zero stripping creates temporary operand substrings; Go/Rust parse existing token text. Wizzy owns Result/error payload paths and checked 64-bit arithmetic; 64-bit reference operations are safe under the actual primary 32-bit promise, not universally checked equivalents.

### LC424

Primary maximum: 100,000 characters. The historical maximum frequency is monotone, so retained window length is an optimum search bound rather than a claim that every current window is feasible. Wizzy single shrink and reference while shrink are equivalent: width grows by at most one and most never decreases, so at most one removal restores width-most<=k. Wizzy additionally materializes n scalar views; Python/Go/Rust use existing admitted uppercase strings/bytes and 26 counters, giving constant logical working storage. All mutations are counters/window indices only.

### LC567

Primary maximum: 10,000 characters per side. The fixed-width window carries 26 text-minus-pattern balances. unbalanced changes only on transitions through zero, so zero means exact multiplicity match. The final check covers the last window; too-short text is rejected first. Wizzy materializes both scalar-view lists and a temporary filtered list of 26 balances; only balances are constant-size. Python/Go/Rust use existing ASCII input and 26 counters. Incoming/outgoing updates mutate local balance state, not either string.

### LC1143

Primary maximum: 1,000 characters per side. Wizzy two-row swap and reference one-row saved-diagonal recurrences both implement the same LCS length. Current row boundary cell remainszero; each next cell is overwritten before use. Swapping dimensions consistently chooses shorter storage. Wizzy has two min(m,n)+1 Int rows plus both scalar-view lists, O(m+n) total auxiliary storage. References own one shorter row and borrow/index existing admitted ASCII input; swapping Wizzy row values expresses value semantics and must not be interpreted as observed zero copying without runtime evidence.
