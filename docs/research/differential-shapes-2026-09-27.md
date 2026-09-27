# Differential shapes: generated programs that detect the native projection defects

This record documents how the program generator of `crates/wizc/tests/differential.rs`
was extended so that the native tier's round-2 defect class is caught by programs nobody
wrote, not only by hand-written fixtures. The generator now emits recursive structs and
enums, `Option` fields compared with `None` and matched, variants nested three deep,
generic payloads holding scalars and trees, and generated functions beside `main`. With
the native projection-tag code of `b18b45c` restored, the generated native agreement test
fails on its 16th program of 96 within its default budget; with the payload-schema identity
of `b18b45c` restored, it fails on its first. Each program now costs about twice as much
CPU time, and running each test's seeds in parallel brings the test binary from 115 s at the
base to 47 s on this machine.

- Date: 2026-09-27
- Lifecycle: implementation record
- Change: `1e296ea` (the shapes), `b42d387` and `20c8ca5` (seeds in parallel) on
  `lane/differential-shapes` from `f1682fd`
- Evidence classes: `tested` unless a paragraph says otherwise

## Terms

- The *generator* (`crates/wizc/tests/support/generated.rs`) writes well-typed programs
  from a seeded random source: every expression is generated for a type, so every program
  checks by construction. A program is a list of *pieces*, each a statement of `main` or a
  function declared beside it; the *shrinker* deletes pieces while a failure persists.
- The *native tier* is the Cranelift lowering in `crates/wizc/src/native.rs`. It runs
  *regions* of a body the VM runs, and whole *direct* bodies, which native code calls
  without the VM.
- A *tree* is the native representation of a struct or enum value; its *schema* records
  its variant and one representation tag per field. The defects are those of
  [the native-correctness record](native-correctness-2026-09-26.md).

## Why the corpus missed the defect

Before this change the generator's only declared types were `P { a: Int, b: String }` and
`enum E { Zero, One(Int), Two(Int, String) }`: no `Option` field, no recursive type, and
its `E.One(x) => x` payloads were the case the defective tag guess got right by chance. Its
native test ran 8 programs per seed. The native-correctness lane showed that with the
central defect restored, every corpus program outside that lane's own fixtures still agreed.

## The shapes

Every generated program now starts with the declarations of the template
`crates/wizc/tests/fixtures/embedded/templates/differential/program-05.wzi`, after the
existing prelude:

| Type | Shape |
| --- | --- |
| `Pair` | a recursive struct: `left: Pair?`, `right: Pair?`, `weight: Int` |
| `Node` | a recursive enum: `Leaf`, `Tip(Int)`, `Branch(Node, Node)` |
| `Holder` | an enum field and two `Option` fields: `node: Node`, `spare: Node?`, `count: Int?` |
| `Box<T>` | a generic payload, used as `Box<Int>` and `Box<Pair>` |

and helpers over them: `tree`, `node` and `hold` build trees of bounded depth (a larger
argument is clamped, a negative one gives a leaf), `depth_of`, `weigh` and `size` recurse
over them, `number` answers `Some(n)` or `None`, `boxed` wraps a `Pair`, and the generic
`unbox` and `rebox` project and rebuild a `Box<T>` payload.

The expression generator gained a type for each shape (`Pair`, `Pair?`, `Node`, `Node?`,
`Int?`, `Holder`, `Box<Int>`, `Box<Pair>`) with these forms:

- Projections: `.left`, `.right`, `.weight`, `.node`, `.spare`, `.count`, `.item`, each on
  a generated receiver, so the projected value lands in whatever temporary the compiler
  reuses.
- `Option` predicates and matches: `x == None` and `x != None` for `Pair?`, `Int?` and
  `Node?`; `match` on each with an arm that reads the payload, including a `Pair?` match
  whose `Some` arm projects the bound child again.
- Nested variants: `Node.Branch` and `Node.Tip` nested by generation depth, `node(n)` up to
  three levels, `match Some(Some(Some(e))) { Some(Some(Some(q))) => ... }`, and a struct
  pattern three deep, `Holder(node: Branch(Tip(q), _), ..)`.
- Generic payloads: `Box(item: e)`, `rebox`, `unbox` and `.item` over both `Box<Int>` and
  `Box<Pair>`.
- Equality of whole trees (`Pair`, `Node`, `Holder`) and interpolation of any shape into a
  string, which renders it.

A leaf `Option` is a projection or a call, such as `tree(0).left`, never a bare `None`: a
bare `None` has no type of its own and appears only where a constructor field types it.

Three new statement kinds use the templates `program-06.wzi` to `program-08.wzi`:

- A loop that builds a shape from the loop index and accumulates an `Int` read from it, so
  projections land in registers the previous iteration used.
- A function with an `Int` parameter that builds a shape, then loops over it.
- A function whose parameter is a shape and whose body is one generated `Int` expression.

Each function is called from `main`. Half are generated in a *direct* mode that leaves out
strings, lists, closures and prelude calls, so that the native tier can take the whole
body as direct. In the 96 programs of the default native test, 9 of the 59 generated
functions were direct bodies, as were `tree`, `node`, `depth_of`, `number` and `boxed` in
every program; `main` and the other functions are bodies the VM runs with native regions.
The count is from a copy of `1e296ea` with a print of the native tier's direct-body
classification added (`tested`, instrumented copy, not a committed test: the
classification is private to `native.rs`).

The native test (`native_regions_agree_on_generated_programs`) now also catches a host
panic under native execution and reports it as that program's outcome, so a defect that
panics the host is shrunk like a wrong answer instead of ending the run. A generated
function is its own piece, so the shrinker keeps a function only while the failure still
calls it; `shrinking_keeps_the_function_a_failure_calls` checks that it keeps the called
function and its call and drops an unused one.

## Detector power

Two controls ran under the provenance rule of 2026-09-27, first at `1e296ea` (sequential
seeds, the timings in the table) and again at `20c8ca5` (parallel seeds, same outcomes): each
phase extracted `git archive` of the head outside the target directory it built into, after every earlier copy was
deleted; every file of the copy was touched; the build used a fresh target directory of its
own under the worktree's `target/`, deleted afterwards; `cargo test -v` shows the `wizc`
library compiled by rustc from that copy's path; the log records the test executable's
sha256 (the logs' footer counts the library build once per run at `20c8ca5`; the footer of
the `1e296ea` logs printed 0 because its pattern missed the quoted path, though their rustc
line is present). The unchanged copy ran first, then a fresh copy with the base code restored. The
test run is the default one, `cargo test -p wizc --test differential --
native_regions_agree_on_generated_programs`, unmodified.

| Control | Restored in the copy | Unchanged copy | Restored copy |
| --- | --- | --- | --- |
| projection (defects 1 and 2) | the `b18b45c` projected-tag expression with the dead-destination query, no schema check for projections without a scalar fact, the dead-destination query in `direct_parameter_analysis`, no scalar hints on pattern projections | passes, 96 programs, 42.9 s | fails at seed 2, case 7: the host panics under native execution ("an Int register survived checking with another slot kind") where the VM prints `Pair(left: None, right: None, weight: 200)` |
| schema (defect 4) | payload schemas identified by kind and field count, not by field tags | passes, 96 programs, 42.7 s | fails at seed 1, case 0: native prints `Pair(left: Some(8589934596), right: Some(8589934600), weight: 2)`, tree handles read as integers, where the VM prints the tree |

Each failure arrives shrunk to one statement of `main`. The projection control's:

```wzi no-parse
print("{Pair(left: (unbox(Box(item: tree(0)))).right, right: None, weight: (twice(100) + match (tree(1).right) { Some(q2) => -3, None => 0 }))}")
```

The `match` projects `tree(1).right`, an `Option` field, into a temporary that last held
an `Int`, the shape of the diagnosis's `n4` probe. The schema control's:

```wzi no-parse
print("{(Box(item: (Box(item: tree(2))).item)).item}")
```

Identified by kind and field count alone, `tree`'s `Some(tree(depth - 1))` shares the
schema of `number`'s `Some(n)`, declared first, whose field tag says `Int`, so the
`Some` payloads of the tree are read back as integers: the order-dependent collision of
the diagnosis's `s16` probe (`argued` from the restored code; the log shows the output).

The restoring edits are those of the native-correctness lane's controls. Each log shows
`Compiling wizc` and rustc compiling the library (`crates\wizc\src\lib.rs`) from its own
copy's path into its own fresh target directory, and records the test executable's sha256.

The logs, scripts and the instrumented count are retained with the round's task records in
`evidence-differential-shapes/`.

## Runtime

Every program now carries the shape declarations, and checking them again for each
program is what costs: a program with no statements takes 69 ms to check and run on the
tree-walker and the VM at `f1682fd` and 145 ms at `1e296ea`. Cutting the declarations
back one function at a time lowers it in steps of 8 to 16 ms per helper. The mean generated
program grew from 711 to 2,769 bytes, 1,885 of them the declarations.

The case counts, assertions and floors are unchanged; the two soaks keep their `#[ignore]`.
The generated tests instead run their seeds in parallel (`per_seed`, `b42d387` and
`20c8ca5`): one seed per thread, up to `std::thread::available_parallelism`, with each
seed's cases still sequential. Answers are collected in seed order. A seed that fails is
re-raised only after every earlier seed has finished; the earliest failing seed in seed
order is re-raised last, from the test thread, with its own message. No seed later than a
known failure is started. So the failure a run reports, its seed, its case and its shrunk
program, is the one the sequential loop reported. Seeds already running when another seed
fails still print their own panic messages first; the test thread's panic, printed last,
is the one to read. `seeds_answer_in_order_and_the_first_failing_seed_is_reported` checks
the order of the answers and that a slow earlier failure wins over a fast later one.

Measured in one session on the shared Windows host (24 hardware threads), debug build, one
`cargo test` at a time, each test alone (`cargo test -p wizc --test differential -- <name>`)
and the whole binary, from archives built into one timing target:

| Test | `f1682fd` | `1e296ea`, sequential | `20c8ca5`, parallel |
| --- | --- | --- | --- |
| `the_two_backends_agree_on_programs_nobody_wrote` (720 programs) | 76.1 s | 139.7 s | 18.9 s |
| `formatting_does_not_change_what_a_program_does` (480 programs) | 115.0 s | 227.8 s | 30.6 s |
| `native_regions_agree_on_generated_programs` (96 programs) | 19.7 s | 48.9 s | 6.9 s |
| `declared_limits_refuse_exactly_and_deterministically_on_generated_programs` | 27.0 s | 49.6 s | 10.3 s |
| the whole binary | 115.2 s | 233.9 s | 47.5 s |

The parallel figures depend on the free cores: on a machine with fewer, the time moves
toward the sequential column, which is the CPU the tests now spend (`tested`, one run each;
this host was shared with other builds).

The detector-power controls were run again at `20c8ca5` under the same procedure. The
unchanged copies pass, and the restored copies' test threads report exactly the seeds,
cases and shrunk programs given above.

Follow-on, not this lane's: the cost is re-analysis of identical shared declarations for
every generated program. Reusing that analysis across programs belongs to the incremental
query spine, which would return the generated tests to about their base cost per program.

## Limits

- The generator covers the shapes above, not every shape the native tier lowers: no lists
  of trees, no maps, no closures capturing trees, no mutation of a tree field in place.
- Detection is shown for two restored defects. The other round-2 defects (compile
  eligibility, fused constructions, the arena sync) were not tried as controls here.
- Direct bodies are a minority of generated functions: the native tier refuses a whole
  body as direct for any instruction outside its direct set, and most generated matches
  project with an instruction outside it.
