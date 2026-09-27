# Differential shapes: generated programs that detect the native projection defects

This record documents how the program generator of `crates/wizc/tests/differential.rs`
was extended so that the native tier's round-2 defect class is caught by programs nobody
wrote, not only by hand-written fixtures. The generator now emits recursive structs and
enums, `Option` fields compared with `None` and matched, variants nested three deep,
generic payloads holding scalars and trees, an all-scalar struct read back by projection,
and generated functions beside `main`. With the base code of any of four round-2 native
defects restored (the projected tag, payload-schema identity, struct fusion in direct bodies,
overlapping fusions), the generated native agreement test fails within its default budget,
at the latest on its 46th program of 96. Each program now costs about twice as much CPU
time; running each test's seeds in parallel brings the test binary to under the base's
time on this machine (70 s against 181 s at the base, measured one after the other under
load).

- Date: 2026-09-27
- Lifecycle: implementation record
- Change: `1e296ea` (the shapes), `b42d387` and `20c8ca5` (seeds in parallel), `42c0190`
  and `0c49dca` (the all-scalar struct, direct functions kept off never-direct helpers, the
  seed runner's tests) on `lane/differential-shapes` from `f1682fd`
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
| `Duo` | an all-scalar struct: `first: Int`, `second: Int` |

and helpers over them: `tree`, `node` and `hold` build trees of bounded depth (a larger
argument is clamped, a negative one gives a leaf), `depth_of`, `weigh` and `size` recurse
over them, `number` answers `Some(n)` or `None`, `boxed` wraps a `Pair`, and the generic
`unbox` and `rebox` project and rebuild a `Box<T>` payload.

The expression generator gained a type for each shape (`Pair`, `Pair?`, `Node`, `Node?`,
`Int?`, `Holder`, `Box<Int>`, `Box<Pair>`, `Duo`) with these forms:

- Projections: `.left`, `.right`, `.weight`, `.node`, `.spare`, `.count`, `.item`,
  `.first`, `.second`, each on a generated receiver, so the projected value lands in
  whatever temporary the compiler reuses.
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

In the loop and the first kind of function, when the local's type has a scalar field
(`Duo`, `Pair`, `Box<Int>`), the first `Int` read from it is a projection of that field,
right after the binding: a value bound and projected at once is what the native tier fuses
into one struct projection, the shape of defect 9. An inline construction projected in the
same expression does not form that window, and a direct control run at `42c0190`, before
this change, passed for that reason.

Each function is called from `main`. Half are generated in a *direct* mode that leaves out
strings, lists, closures, prelude calls and calls to the helpers that are never direct
bodies themselves (`weigh`, `size`, `hold`, `unbox`, `rebox`), so that the native tier can
take the whole body as direct. In the 96 programs of the default native test at `0c49dca`,
25 of the 53 generated functions were direct bodies (9 of 59 at `1e296ea`, before
direct mode left out the never-direct helpers), as were `tree`, `node`, `depth_of`,
`number` and `boxed` in every program; `main` and the other functions are bodies the VM
runs with native regions. The counts are from a copy of the head with a print of the native
tier's direct-body classification added (`tested`, instrumented copy, not a committed test:
the classification is private to `native.rs`).

The native test (`native_regions_agree_on_generated_programs`) now also catches a host
panic under native execution and reports it as that program's outcome, so a defect that
panics the host is shrunk like a wrong answer instead of ending the run. The catch covers
a panic raised in Rust after control has returned from native code, in the VM or a helper
it calls, which is where every control's panic arose. A panic inside an `extern "C"`
native helper cannot unwind and aborts the whole test process: loud, not hidden. The
bytecode run is not wrapped: a VM host panic ends the program's thread, and the test fails
with "the compiler thread finishes" instead of the original message, as before this lane.
A caught native panic is rendered `host panic: <message>`, which never equals a rendered
Wizzy panic, so it always fails the comparison (`argued` from the code). A generated
function is its own piece, so the shrinker keeps a function only while the failure still
calls it; `shrinking_keeps_the_function_a_failure_calls` checks that it keeps the called
function and its call and drops an unused one.

## Detector power

Four controls ran at `0c49dca` under the provenance rule of 2026-09-27. For each phase
(the unchanged copy first, then a fresh copy with the base code restored):

- every earlier copy was deleted, and `git archive` of the head was extracted outside the
  target directory it built into;
- every file of the copy was touched (6,606 files; the log records the count, and a failed
  `touch` stops the control);
- the build used a fresh target directory of its own under the worktree's `target/`,
  deleted afterwards;
- `cargo test -v` shows the `wizc` library compiled by rustc from that copy's path, once;
- the log records the test executable's sha256, which differs between phases.

The test run is the default one, `cargo test -p wizc --test differential --
native_regions_agree_on_generated_programs`, unmodified. The restoring edits are those of
the native-correctness lane's controls.

| Control | Restored in the copy | Unchanged copy | Restored copy |
| --- | --- | --- | --- |
| projection (defects 1 and 2) | the `b18b45c` projected-tag expression with the dead-destination query, no schema check for projections without a scalar fact, the dead-destination query in `direct_parameter_analysis`, no scalar hints on pattern projections | passes | fails at seed 1, case 2 (program 3 of 96): native prints `8589934591` for `tree(0).left`, where the VM prints `None` |
| schema (defect 4) | payload schemas identified by kind and field count, not by field tags | passes | fails at seed 1, case 2 (program 3): native prints `Some(8589934600)` for `tree(2).right`, where the VM prints `Some(Pair(left: None, right: None, weight: 0))` |
| direct (defect 9) | struct projections fused in direct bodies too | passes | fails at seed 13, case 5 (program 46): the direct function below returns `8` where the VM returns `14` |
| cover (defect 8) | fusers that do not refuse an instruction an earlier fusion covered | passes | fails at seed 1, case 5 (program 6): the host panics under native execution ("the checker guarantees definite assignment") in a `main` of two pieces, one a loop over `Some(Some(Some(1)))` |

Each failure arrives shrunk to a list of pieces from which no piece can be dropped. The
direct control's is one function and its call, `f0(7)`:

```wzi no-parse
fn f0(p: Int) -> Int {
    let l = Duo(first: (Duo(first: 0, second: 1)).second, second: p)
    var t = (l).second + p
    for i in 0..0 {
        t += (p * (1 % -9223372036854775808))
    }
    t
}
```

The schema control's is one statement, `print("{tree(2).right}")`. Identified by kind and
field count alone, `tree`'s `Some(tree(depth - 2))` shares the schema of `number`'s
`Some(n)`, declared first, whose field tag says `Int`, so the tree's payload is read back
as an integer: the order-dependent collision of the diagnosis's `s16` probe (`argued` from
the restored code; the log shows the output).

Earlier runs of the projection and schema controls, at `1e296ea` (sequential seeds) and
`20c8ca5` (parallel seeds), failed at seed 2, case 7 and at seed 1, case 0, with the
unchanged copies passing; the generator has changed since, so the programs differ. In those
runs the restored phases did not touch their files. The control script ran each phase in
the current shell, which the unchanged phase left inside its own copy; the restored phase
then deleted that copy, so every `find ... -exec touch` batch failed ("Failed to change
directory", about 80 lines in each restored log). Their provenance rests on the fresh
copy-specific target directory, which cannot hold a library built from another copy, and on
the log's `Compiling wizc` line and library rustc invocation from that copy's own path, with
the executables' sha256. At `1e296ea` their footer also printed "compiled 0 time(s)",
because its pattern missed the quoted path; the rustc line is present. The script now runs
each phase in a subshell, and the `0c49dca` runs touched every file.

The logs, scripts and the instrumented count are retained with the round's task records in
`evidence-differential-shapes/`.

## Runtime

Every program now carries the shape declarations, and each generated program analyzes and
compiles them again. A program with no statements takes 69 ms to check and run on the
tree-walker and the VM at `f1682fd` and 145 ms at `1e296ea`; the measurement includes
checking, VM compilation and the two runs. With the types alone it is 76 ms, and each
helper function adds 8 to 16 ms, so the helpers, not the types, carry most of the cost. The
mean generated program grew from 711 to 2,769 bytes, 1,885 of them the declarations.

The case counts, assertions and floors are unchanged; the two soaks keep their `#[ignore]`.
The generated tests instead run their seeds in parallel (`per_seed`): one seed per thread,
up to `std::thread::available_parallelism`, with each seed's cases still sequential.
Answers are collected in seed order. A seed that fails is re-raised only after every
earlier seed has finished; the earliest failing seed in seed order is re-raised last, from
the test thread, with its own message. No seed later than a known failure is started. So
the failure a run reports, its seed, its case and its shrunk program, is the one the
sequential loop reported. Seeds already running when another seed fails still print their
own panic messages first; the test thread's panic, printed last, is the one to read.
`seeds_answer_in_order_and_the_first_failing_seed_is_reported` checks, on two workers
whatever the machine, that answers come back in seed order, that an earlier seed failing
after a later one (it waits for the later one's failure) is the one reported, that no seed
after the known failure starts, and that a payload that is not text comes back unchanged.

Measured on the shared Windows host (24 hardware threads), debug build, one `cargo test` at
a time, each test alone (`cargo test -p wizc --test differential -- <name>`) and the whole
binary, from archives built into one timing target:

Two sessions, because the host's load changed between them. The first measured the base,
the shapes with sequential seeds and the first parallel head one after the other; the second,
after the review's changes, measured the base and the final head one after the other, on a
more loaded host:

| Test | `f1682fd` | `1e296ea`, sequential | `20c8ca5`, parallel | `f1682fd`, second session | `0c49dca`, parallel, second session |
| --- | --- | --- | --- | --- | --- |
| `the_two_backends_agree_on_programs_nobody_wrote` (720 programs) | 76.1 s | 139.7 s | 18.9 s | 112.8 s | 26.4 s |
| `formatting_does_not_change_what_a_program_does` (480 programs) | 115.0 s | 227.8 s | 30.6 s | 157.1 s | 43.6 s |
| `native_regions_agree_on_generated_programs` (96 programs) | 19.7 s | 48.9 s | 6.9 s | 26.0 s | 11.9 s |
| `declared_limits_refuse_exactly_and_deterministically_on_generated_programs` | 27.0 s | 49.6 s | 10.3 s | 39.1 s | 12.0 s |
| the whole binary | 115.2 s | 233.9 s | 47.5 s | 180.5 s | 70.1 s |

The parallel figures depend on the free cores: on a machine with fewer, the time moves
toward the sequential column, which is the CPU the tests now spend (`tested`, one run each;
this host was shared with other builds).

Follow-on, not this lane's: re-analysis and VM compilation of the shared helpers for every
generated program. Reusing that work across programs belongs to the incremental query
spine; that doing so would bring the generated tests back to about their base cost per
program is `argued` from the empty-program measurement above, not measured.

## Limits

- The generator covers the shapes above, not every shape the native tier lowers: no lists
  of trees, no maps, no closures capturing trees, no mutation of a tree field in place.
- Detection is shown for four restored defects (1 and 2, 4, 8, 9). Defects 3, 5, 6, 7 and
  10, the arena sync and the `alloc_churn` native divergence were not tried as controls.
- Timing on the CI-equivalent Linux runner and on machines with fewer cores was not
  measured.
- Direct bodies are still a minority of generated functions: the native tier refuses a
  whole body as direct for any instruction outside its direct set.
