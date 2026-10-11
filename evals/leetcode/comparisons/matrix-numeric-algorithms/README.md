<!-- WZAUDIT: seventeen matrix/numeric comparison contracts; not language law. -->

# Comparing the seventeen matrix and numeric algorithms

This family compares 17 existing Wizzy solutions with concrete Python, Go and Rust
implementations under the original problem constraints. All selected primary cases
passed complete VM, tree-walker and reference output checks at the exact source and
compiler identities in the [scorecards](scorecards.json). Process and allocation
observations bind those same identities. The catalog denominator remains 150. These
entries do not establish 76 completed solutions, full native performance, a human
readability study or M1 signoff.

The selected IDs are 4, 36, 54, 56, 57, 62, 66, 74, 84, 134, 136, 200, 202, 239,
338, 704 and 973. [contract.json](contract.json) binds all original sources, 25 complete
solver/helper regions, historical reviews and manifest dispositions. The 68 drivers
add transport and allocation observers without editing original problem files.
[cases.json](cases.json) uses compact literal, repeat, range and concatenation recipes;
the oracle materializes them deterministically and adds its fixed small domains.
Retained artifacts contain the exact inputs and complete outputs, rather than expanded
copies of every maximum in the tracked inventory.

## Integer transport

Each input line begins with a parameter, followed by a counted payload. Wire integers
use canonical decimal spelling: `0`, or nonzero decimal digits with an optional minus
sign for a negative value. Plus signs, leading zeros and negative zero are refused.
Every count and field is consumed. Booleans are not integers in the inventory schema.

| Tasks | Payload after the parameter | Parameter |
| --- | --- | --- |
| LC4 | First vector count and values, then second vector count and values | 0 |
| LC36, LC54, LC74, LC200 | Row count, column count, then all cells in row order | Target for LC74; otherwise 0 |
| LC56, LC973 | Pair count, all first coordinates, then all second coordinates | Selected count for LC973; 0 for LC56 |
| LC57 | New interval start/end, pair count, all starts, then all ends | 0 |
| LC62 | Column count | Row count |
| LC66, LC84, LC136, LC239, LC704 | Vector count and values | Window width for LC239, target for LC704; otherwise 0 |
| LC134 | Station count, all gas values, then all cost values | 0 |
| LC202, LC338 | No payload | Input integer |

Sudoku cells are ASCII codes for `.` or `1` through `9`. Island cells are numeric `0`
or `1`; the Wizzy wrapper constructs the original nested String grid. Wrappers check
canonical spelling and structural counts. Original semantic promises, including sorted
input, unique answers, alphabets and lawful numeric bounds, are enforced by family
admission before any driver is dispatched. The wrappers are not independent validators
for arbitrary out-of-domain inputs. In particular, a negative LC202 scalar is refused
before execution; the Python happy-number algorithm relies on positive input.

Every output line starts with `R`. Scalar answers contain one integer and Boolean
answers exactly `0` or `1`. LC4 keeps its real `Float?` solver interface: the wrapper
emits twice the median as one exact integer, including negative half-integers. This
constant-work conversion does not replace the logarithmic partition algorithm.
Interval and point outputs begin with a returned pair count and then alternating
coordinates. Spiral, plus-one, sliding-maximum and counting-bits outputs contain the
complete vector without an extra count. Validators inspect every value and occurrence;
hashes or lengths cannot substitute for complete output assessment.

## Original domains and output relations

| Task | Required maximum and relation |
| --- | --- |
| LC4 | Each sorted vector up to 1,000, combined nonempty; values within +/-1,000,000; exact doubled median, including an empty side and negative half-integers |
| LC36 | All 81 cells of a 9 by 9 Sudoku; check row, column and box consistency only, including consistent but unsolvable boards |
| LC54 | Every shape up to 10 by 10; complete clockwise spiral, with values within +/-100 |
| LC56 | Up to 10,000 arbitrarily ordered closed intervals with endpoints 0 through 10,000; complete maximal continuous union, output order unspecified |
| LC57 | Up to 10,000 sorted disjoint closed intervals and one new interval; endpoints 0 through 100,000; complete sorted union, including an empty source |
| LC62 | Both dimensions 1 through 100, admitted only when the exact answer is at most 2,000,000,000; every lawful dimension pair is included |
| LC66 | 1 through 100 canonical decimal digits; full carry result of up to 101 digits; `[0]` is the retained canonical zero representation |
| LC74 | Up to 100 by 100, sorted rows with each row starting above the preceding row's end; values/target within +/-10,000; exact membership |
| LC84 | Up to 100,000 heights from 0 through 10,000; exact maximum rectangle area, including increasing/decreasing, plateau and valley populations |
| LC134 | Up to 100,000 stations, gas/cost from 0 through 10,000; no feasible circuit or one unique starting index |
| LC136 | One singleton and every other value exactly twice, within +/-30,000; 29,999 is the largest lawful length under the 30,000 cap |
| LC200 | Up to 300 by 300 binary cells; orthogonal land components, including all land/water, checkerboard and serpentine maxima |
| LC202 | Positive integer through 2,147,483,647; exact convergence to 1 under squared decimal digits |
| LC239 | Up to 100,000 values within +/-10,000, width 1 through length; all windows, including complete 100,000 outputs at width 1 |
| LC338 | Input 0 through 100,000; all 100,001 bit counts at the maximum, without a builtin population-count solver |
| LC704 | Up to 10,000 strictly increasing distinct values; values/target strictly between -10,000 and 10,000; exact index or -1 |
| LC973 | Up to 10,000 points within +/-10,000 per coordinate and count 1 through length; complete unique nearest coordinate multiset, with multiplicity |

Closed intervals denote continuous coverage: `[1, 1]` and `[2, 2]` have a gap and remain
separate; `[1, 2]` and `[2, 3]` touch and merge. LC56 includes descending and permuted
maximum inputs and an overlap bridge arriving last. LC973 uniqueness concerns the
coordinate multiset: splitting identical copies at the distance boundary is lawful;
choosing among different coordinates at that boundary is refused as ambiguous primary
input. LC134 admission checks complete circular feasibility independently of the
greedy reset algorithm. LC62 uses arbitrary-precision binomial arithmetic for its
answer promise; an invalid 100 by 100 grid is not counted as a maximum.

The retained LC66 review gives a zero exception, while the current primary statement
does not show zero explicitly. This family preserves `[0]` as the canonical nonnegative
representation, an interpretation of that wording; other leading-zero sequences are
refused. LC338's linear-time follow-up is distinguished from its primary correctness
domain. Historical wider, empty and tie extensions remain in their original records
and cannot replace a missing primary maximum here. Copied LC74/LC704 region comments
about generator values describe historical tests, not restrictions on decoded inputs.

## Evidence populations

Required correctness covers all selected primary cases on VM, independent tree walker,
Python, Go and Rust. Independent expectations use sorted ranks, pairwise Sudoku
relations, occupied-cell walks, doubled-coordinate interval coverage, binomial counts,
decimal arithmetic, component unions, circular feasibility, block maxima and complete
coordinate multisets. A required timeout, panic, malformed output or stale receipt
leaves the run incomplete.

Required process observations use one warmup and three recorded repetitions with
rotated language dispatch. Reference allocation intervals start after actual decoding
and construction and stop before output framing. Python uses one unmeasured solver
warmup and tracemalloc current/peak bytes. Go uses one unmeasured solver warmup and
an explicit GC before its two MemStats reads; explicit `KeepAlive` calls after the
second read retain decoded input through that read. The earlier Go writing receipts
precede these calls and do not establish that stronger input-lifetime boundary.
Rust uses one unmeasured public solver warmup and the existing single allocator helper.
Returned results remain alive at the
counter read; Rust does not claim their later destruction as freed bytes. These are
different populations, with no guessed subtraction or shared memory ranking.

Go drivers check their final buffered stdout flush and each observation write to stderr.
Focused controls retain the earlier exit-zero defects on closed output channels and
the corrected nonzero exits. These controls exercise the output failure boundary;
they do not replace complete family correctness or allocation evidence.

Sorted copies in LC56, digit copies in LC66 and nested row copies before LC200 visited
mutation are inside the public solver intervals. Read-only input remains unchanged.
Output storage, stacks, bounded heaps and deques are charged separately in source cost
reasoning. Python LC57 additionally materializes a tail slice before extending output;
Go/Rust append borrowed tail slices. LC239 uses an actual bounded deque in every
reference, including Go's ring of capacity `k`.

Guest counters cover file input, decoding, construction, solver, formatting and teardown.
The unchanged standalone observer prepares Session/WIR/optional native code and each
fresh VM before resetting counters; `call_named_fn` enters already compiled code.
Its raw phases `fresh-process` and `after-one-prior-wrapper` use the same process
thread. Neither proves an empty pool or fresh-thread state. Whole observer process
time includes preparation and both wrappers, and is not solver-only elapsed time.

Native has exactly 17 fixed diagnostic examples, one per task. Any refusal or failure
is retained as nonqualification. Success cannot establish full-domain native cost,
asymptotic equivalence or performance. Actual list/tuple reads, nested indexing and
COW work may reveal implementation costs beyond the source algorithm argument; no
source-shape claim overrides such a runtime defect. Earlier arrays keep their required
full native population; numeric and text families keep their own frozen boundaries.

Every result binds exact sources, original regions, compiler inputs, tools, target,
binaries, recipes and materialized bytes. Process observations may be contended and
supply no quiet-host or universal performance ranking claim. Agent source/readability
reviews remain separate from six real readers and owner acceptance.
