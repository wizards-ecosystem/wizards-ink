# Native correctness: projected tags, payload schemas, fused constructions and the whole corpus

This record documents ten defects in the native tier (the Cranelift lowering in
`crates/wizc/src/native.rs`), each of which made native execution answer differently from
the VM, crash the host, or fail to compile, and their repair on `lane/native-correctness`.
The central one: a field projected out of a native tree took its representation tag from
whatever its destination register had held before, so an `Option` handle could be read as
an `Int` and `pair.left != None` printed `1` where the VM prints `0`. Fixtures pin every
shape found, so these shapes cannot return unseen, and two tests compile every corpus
program natively and run every one with a `main` on both tiers through one launcher. The
corpus alone does not catch the central defect: with it restored, every program outside the
lane's fixtures still agrees. On 2026-10-03 an eleventh defect, a `match` passed as a call
argument, is recorded in [its own section](#a-match-passed-as-a-call-argument-2026-10-03). On
2026-10-04 the kind proof's walk stopped reading past a consumption and the tree consumers
read a field's kind from the schema
([its own section](#tree-consumers-read-field-kinds-from-the-schema-2026-10-04)).

- Date: 2026-09-26, revised 2026-09-27 after reviews 1 and 2, on 2026-10-03 and twice on
  2026-10-04, the second time after review 5
- Lifecycle: implementation record
- Change: `0425753` (the first repairs and tests), `e1ee597` (a fixture for the generic-payload
  shape), `f74759f` (constant-time FIFO scheduling in the simulation driver), `c78eb54` (one
  launcher for both tiers), `db969ac` (fused constructions and the corpus module groups),
  whose unit test `6774871`, `2cc0b42` and `8b28a13` revise, and `6a412ff` (modules from the
  whole directory, the launcher's refusal test), on `lane/native-correctness` from
  `b18b45c`; the 2026-10-03 and 2026-10-04 changes on `lane/runtime-tcb` from `ff3358c`
- Evidence classes: `tested` unless a paragraph says otherwise

## Terms

- A *tree* is the native representation of a recursive struct or enum value: its fields
  live in an append-only arena and a 64-bit *handle* names a *schema* (an index into the
  program's schema table) and the offset of the value's first field.
- A register's *tag* records its representation: `SLOT_TREE_OBJECT` for a tree handle, a
  scalar tag for an `Int`, `Float`, `Bool` or `Unit`. Every consumer trusts the tag.
- A *schema* records a variant or struct, its field count, and one tag per field; the
  arena stores field values without tags, so the schema is what says whether a field is a
  scalar or a nested tree.
- `scalar_results` is the compiler's pointwise fact: for each WIR-M instruction, the scalar
  type of its result, or none
  ([ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)).
- A *fused* instruction is one native lowering of a short run of WIR-M instructions: a
  struct construction stored, loaded back and projected (a *fused struct projection*), a
  one-field aggregate wrapped in another (a *fused pair*, packed, in bodies the VM runs),
  or the same wrapping as trees (a *fused tree wrapper*, in *direct* bodies, the ones native
  code calls without the VM).

## The defects

| # | Defect | First affected | Observed at the base |
| --- | --- | --- | --- |
| 1 | A projected tree field took its tag from its destination register's previous value | `cd619af` (2026-08-29) | wrong `!= None`, `== None`; a `match` taking no arm; host panics |
| 2 | Pattern projections carried no scalar fact | `8dd2223` (2026-08-31), which introduced `scalar_results` | masked by defect 1; exposed once it is removed |
| 3 | A projection with no scalar fact was tagged as a tree even where its schema holds a scalar there (a generic payload) | `cd619af` | host panic |
| 4 | Payload schemas were identified by kind and field count only, so field tags were shared | `cd619af` | host panic |
| 5 | A direct predicate read the schema table before checking that its argument is a tree | `8dd2223` | none observed; an unchecked table read |
| 6 | `CheckPlace` was native for any path while its lowering handles only an empty path or one list index | `cd619af` | `instruction N lost list-place eligibility` |
| 7 | A fused pair construction continued at the first instruction it absorbed | `cd619af` | Cranelift `invalid block reference` on `generated/selfhost` |
| 8 | Fusers did not refuse instructions an earlier fusion covered, so fusions overlapped | `cd619af` | Cranelift `invalid block reference` on a three-deep constructor; host panic |
| 9 | A direct body fused struct projections its lowering never emits, dropping the store, load and projection | `cd619af` | a wrong answer on field 1; field 0 agreed because the projection's register still held the field |
| 10 | A fused struct projection with a copy in the middle emitted the copy after the fused operation had jumped on | `cd619af` | none in the corpus; a Cranelift frontend panic ("you cannot add an instruction to a block already filled") in a unit test |

The attribution is from source (`git log -S` on each expression), not from builds of those
commits; the behavior is from `b18b45c` unless a row says otherwise. Defects 8 to 10 were
found by review 1 of the lane (8 and 10) and while fixing them (9).

### 1 and 2: the projected tag

`emit_tree_take_project` computed the tag of the value it writes as

```rust
result_kind
    .or(context.kinds[dst as usize])
    .or_else(|| scalar_kind_at(context.body, pc, dst))
    .map_or(SLOT_TREE_OBJECT, ScalarKind::tag)
```

`scalar_kind_at(body, pc, dst)` answers what reaches `dst` before `pc`: the dead value this
projection overwrites. When the compiler reuses a temporary that last held an `Int`, a tree
handle is tagged `Int`. `Eq` then falls back to the VM, which compares `Int(handle)` with
`None`; `IsVariant` answers false for every variant; VM operations that trust checked
types panic the host. The diagnosis of 2026-09-26 (retained with the round's task records,
`b2-none-predicate-diagnosis.md`) traced it through 28 probes. The same dead-destination
query decided, in `direct_parameter_analysis`, whether a projection result is a tree.

The guess was load-bearing for one case: pattern projections (`Circle(r)`, `Some(v)`) were
emitted with no scalar fact, so an `Int` payload was tagged correctly only when the reused
temporary happened to have last held an `Int`.

Repair. `pattern_walk` hints each pattern projection with the scalar type of its checked
pattern type, so `scalar_results` is exact for pattern payloads. The native tier tags a
projection only from facts about the value it writes: `scalar_results[pc]`, or defect 3's
schema check. `direct_parameter_analysis` reads `scalar_results[pc]` for `Project` and
`TakeProject`, and its producer tracing no longer passes through a projection whose result
is a scalar. Its always-false `relaxed_projections` parameter is gone.

### 3: generic payloads

In a generic body, a payload of type `T` has no scalar fact, since the type is a
parameter. The native tier tagged such a projection as a tree. When the value actually
held a scalar (a `Box<Int>` passed to `fn rehold<T>(b: Box<T>) -> Holder<T> { Holder(value:
b.item) }`), the `Int` became a tree handle, a construction that expected a tree accepted
it, and the VM later read `5` as an arena offset: at `b18b45c` the host panicked. The same
`Box` reconstructed into `Box` agreed at the base only because defect 4 made the rebuilt
`Box` reuse the `Int`-tagged schema.

Repair. The schema is the truthful source of a field's tag. Each schema carries a bit per
field saying whether the field holds a scalar (`TreeSchema::scalar_fields`, derived from the
schema's tags when it is built; bit 63 stands for every field from 63 on). A `TakeProject`
without a scalar fact, from a tree, first asks whether the handle's schema holds a scalar in
that field: with at most four such schemas in the program by comparing the schema index,
otherwise by reading the bit from the schema table. If it does, the projection takes the
helper path, which reads the field with its schema tag; if no schema in the program holds a
scalar in that field, no check is emitted. The helper's tree branch did not first sync the
arena's native append window, so it read a stale length; it now syncs
(`take_project_object`), the same repair every other arena reader already had.

What the check costs, and where. Across the seven memory workloads it is emitted at one
site: `sum` in `alloc_churn`, the `TakeProject` of `Some(node)`'s payload, because `Node`'s
field 0 is an `Int`. The site is in no loop of `sum`, but it runs once per visited node,
1,023 nodes times 200 rounds, 204,600 times per run; each run is a shift, one compare with
the one candidate schema and a branch that is never taken. The other six workloads emit no
check. The count is from a build of the lane's sources with a print at the emission site
(`tested`); the per-run instruction cost is read from the emitted code, not timed
(`argued`). That payload can never be a scalar, since its checked type is `Node`, but WIR-M
does not say so: `scalar_results` is none both for a type parameter and for a concrete
aggregate. Narrowing the check to type-parameter projections needs that fact in WIR-M, a
change to `crates/wizc/src/vm/code.rs`, which this lane does not own.

### 4: payload schema identity

`TreeSchema` identity ignored field tags, and `collect_tree_schemas` kept the tags of the
first construction it met. When `Some(n)` with `n: Int` came first, `Some(p)` with `p: Pair`
shared a schema whose field tag says `Int`; construction validated only tree-expected
fields, so the tree handle was stored under a scalar tag and read back as `Int(8589934611)`:
"projecting field 0 from Int(...) survived checking". Declaring the functions in the other
order agreed.

Repair. An unnested schema's identity is its kind and exact field tags
(`TreeAggregate::simple_schema`, which compares those, the field count following from the
tags); unnested schemas are built only from their tags (`TreeSchema::simple`) and wrappers
only from their inner schema (`TreeSchema::wrapper`). Every schema lookup passes the tags it
needs: a native construction the tags proven at it (`construction_tags`, the same query that
builds the table), a runtime construction the tags of its actual registers, and every import
the tags of the value it imports. A value no schema fits is not imported. Identity by exact
tags is the one mechanism: a native construction's schema has the tags proven at that very
instruction, so a scalar-expected field is proven by construction. The first repair also
validated scalar-expected fields at construction; that check re-asked the same query at the
same instruction, could never fire, and is gone.

### 5: the direct predicate

A guarded constant return tests its argument's variant (`DirectPredicate::Variant`). It
computed `emit_tree_variant_match` on the argument whatever its tag and masked the result
afterwards; with more than four schemas for the variant that match reads the schema table
at `handle >> 32`, unchecked. Review 1 of `lane/native-yield` reported it. No run reached a
fault: object handles are small, so the index stayed in the table (`argued`). The predicate
now branches on the tag first, as `IsVariant` does, and reads the table only for a tree.

### 6 and 7: the three compile failures

The retained `lane/native-sign` probe found three programs `NativeProgram::compile` refused
with an error, at both `f1bab77` and `61e2335`:

- `programs/queries/map_entry_method_identities_use_full_call_viability-01.wzi`:
  `instruction 14 lost list-place eligibility`;
- `programs/vm/computed_range_slices_agree-01.wzi`: `instruction 164 lost list-place
  eligibility`;
- `generated/selfhost`: `invalid block reference block288` (`block292` at `b18b45c`).

The first two are a mismatch between eligibility and lowering: `op_is_native` accepted
`CheckPlace` for any path whose registers are local, while the lowering handles only an
empty path or a single list index. Eligibility now accepts exactly what the lowering
handles, and the instruction is left to the VM otherwise.

The third is in `exec_block` of the rehearsal, at pcs 80 to 82: a variant constructed and
moved into a one-field variant, which the lowering fuses into one pair construction
covering three instructions, followed by a `Return` at pc 83 in a block of its own. The
fused lowering ended with the ordinary continuation to `pc + 1`, which lies in its own
block, so it emitted no jump; its join block stayed empty and was never placed, and both of
its predecessors jumped to a block that did not exist. A fused instruction now continues at
the instruction after the last one it covers (`continue_at` in `emit_op`).

### 8 to 10: fused instructions

Three fusers look for their shapes independently: struct projections, pairs and tree
wrappers.

- **Overlap (8).** No fuser refused an instruction an earlier fusion covered. In
  `Call; Move; Call; Move; Call`, a three-deep constructor such as
  `Outer(wrap: Wrap(inner: Cell(value: n)))` or `Some(Some(Some(n)))`, the first wrapper
  covers the first three instructions and a second starts at the third. That instruction is
  skipped, so the second fusion is never emitted, its block is never filled, and the first
  jumps to it: `invalid block reference` in a direct body, a host panic ("an initialized
  slot is materialized") in a body the VM runs. A pair followed by a struct projection that
  starts at the pair's last instruction overlaps across fusers the same way, and the
  projection is lost. Repair: the three fusers share one covered mask, in a fixed order
  (struct projections, then pairs or wrappers), and each refuses a window that touches a
  covered instruction.
- **Direct bodies (9).** A direct body lowers every construction as a tree
  (`emit_tree_construct`), so it never emits a fused struct projection, but the fuser ran
  for it anyway and its store, load and projection were skipped. At `b18b45c` and at
  `ad9bf4e` the fixture prints `66 5 5` where the VM prints `66 5 22`: `second`, which
  returns `n + Boxed(value: n + 1, other: n * 10).other`, gives `5` for `22`, and `first`,
  the same shape on field 0, agrees only because the skipped projection's register still
  held the field's value from the construction's argument. Restoring the fusion in direct
  bodies at the lane's head, where the argument registers are released differently, prints
  `66 3 3`: both fields go wrong. Repair: struct projections are fused only in bodies the VM
  runs, as pairs already were.
- **The copy in the middle (10).** A fused struct projection may span one scalar copy
  between the store and the load. The copy was left for the instruction loop to emit after
  the fused operation had continued to the instruction following the projection. When that
  instruction starts a block (a jump target, or after an instruction native code does not
  run), the fused operation ends with a jump, and the loop then emitted the copy after it,
  in the closed block. A scalar copy emits instructions (the tag constant `store_reg`
  builds, and for a move the cleared source's), and cranelift-frontend 0.135.2 refuses an
  instruction added to a filled block: the unit test below, in a body the VM runs, panics
  with "you cannot add an instruction to a block already filled" once the base handling is
  restored, in a debug build (in a release build the assertion is compiled out and the
  function would fail verification or run without the copy; that case is argued). Repair:
  the fused operation covers the copy and emits it itself (`emit_scalar_shuffle`), after
  the projection, which reads none of the copy's registers, so the cover is contiguous and
  the continuation is exact. A scan of the
  corpus's bytecode, the rehearsal excluded, finds seven store-load-projection windows;
  none is followed by a jump target, and the two with a copy in the middle, in `frame_reuse`
  and the `vm` fixture `native_regions_construct_and_consume_scalar_structs-01`, are
  followed by an `AddInt` that native code runs, so the flaw never showed. The unit test
  below builds the failing shape. The lane's first version of that test built a direct body,
  where no struct projection fuses, and so never reached this lowering; the record's
  earlier statement that the base handling was harmless rested on it and was wrong.

## The launcher and the simulation driver

`vm::run_main_on` is the one launcher of `fn main()`: validation, the entry's arguments,
including the root capability a `main` may take, and the exit code are the same on either
tier. Given a program and its native lowering (`NativeTier`) it runs natively; otherwise it
compiles the program and runs it on the VM. `run_main_with_driver` and
`run_main_with_profile` are its VM entry points, with unchanged signatures, because their
callers live in tests and in `wzi`, which this lane does not own
([ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md)'s "the same
program on either tier"). A tier whose program or lowering belongs to another program is
refused before anything runs, with exit code 1 and an `error:` failure, and the driver is
still finished; `the_launcher_refuses_a_native_program_compiled_from_another_program` checks
the refusal and the matching success, both replaying one recording of the VM's run, so the
refused launch's replay reports the recorded events it never saw. On `wasm32`, where there
is no native tier, the launcher's tier parameter is uninhabited, and
`cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings` is clean.

`SimulationDriver` chose a queued task by copying the whole ready queue into a list, under
every strategy; with 100,000 tasks (`green_fanout`) a first-in, first-out simulation was
quadratic. It now answers FIFO from the queue's front in constant time, and the other
strategies read a contiguous queue in place, copying only when the ring buffer wraps; the
seeded strategy's choices are unchanged. The trait's default method does the same.

## Evidence

### Fixtures and tests

`crates/wizc/tests/native_agreement.rs` runs each fixture through `run_main_on` on the VM
and natively, requires a native region in a named body, equal outcomes (exit code, failure
and its detail, stdout, stderr), a zero exit and the VM's known output. The fixtures cover
every probe shape of the diagnosis and every shape above:

| Test | Fixtures (diagnosis probes or shapes) |
| --- | --- |
| `a_projected_option_field_compares_with_none_like_the_vm` | `-01` d1; `-02` n1 with n2, n3; `-03` n4, s02, s05, s04, s06; `-04` s11 with m1, m2, m3, d2, d3 |
| `a_match_on_a_projected_field_takes_the_vm_arm` | `-01` m4; `-02` s03; `-03` s07 |
| `a_projected_field_the_vm_consumes_keeps_its_representation` | `-01` s12; `-02` s14; `-03` s15 with the two generic reconstructions of defect 3 |
| `a_variant_with_many_payload_schemas_projects_like_the_vm` | `-01` s09 |
| `a_pattern_payload_keeps_its_scalar_kind` | `-01` s13; `-02` s08 with a generic `unwrap_or` and a `Float`/`Bool` struct pattern |
| `payload_schemas_that_differ_by_field_tag_stay_distinct` | `-01` s16; `-02` s18 (the other declaration order) with s17 as a function |
| `a_direct_predicate_checks_the_tag_before_the_schema_table` | `-01` s10 with list elements, which reach the predicate as VM objects, for a variant with more than four schemas |
| `a_nested_constructor_compiles_natively_like_the_vm` | `-01` a three-deep struct in a direct body; `-02` `Some(Some(Some(n)))` in a direct body; `-03` both in a body the VM runs; `-04` a pair overlapping a struct projection |
| `a_direct_body_runs_every_instruction_a_struct_fusion_would_cover` | `-01` defect 9 on both fields of a two-field struct |

Unit tests:

- `native::tests::a_projection_is_tagged_by_what_it_produces_not_by_its_destination` runs a
  `TakeProject` into a register last assigned an `Int` and requires the tree tag and the
  enum it holds.
- `vm::compile::tests::pattern_projections_of_scalar_payloads_record_their_scalar_results`
  requires the `Int`, `Float` and `Bool` facts of pattern projections and none for the
  `Option` fields beside them.
- `native::tests::a_fused_struct_projection_continues_at_a_jump_target_after_its_shuffle`
  builds a loop, in a body the VM runs (an unreachable empty list keeps it from being
  direct), whose fused struct projection is followed by a jump target, with and without a
  copy in the middle. It requires that compilation fuses the projection, from the same
  eligibility, entries and fuser the compiler uses, and that the loop returns its sum.
- `runtime::tests::fifo_scheduling_cost_is_independent_of_the_queue_length` makes 2,000
  FIFO decisions over wrapped queues of 16 and of 1,000,000 tasks and requires the long
  queue's time to stay within four times the short one's plus 100 ms; copying the queue
  costs 2 x 10^9 element copies there. `a_queued_choice_equals_the_choice_over_the_same_tasks`
  requires the queued choice, decisions and effect trace to equal the listed choice's under
  FIFO and seeded scheduling for four seeds.

### The corpus tests

The corpus is every `.wzi` file under `crates/wizc/tests/fixtures/embedded/programs`,
`examples/v0.1`, `examples/v0.2`, `examples/v0.3`, `examples/site` and `benchmarks/memory`
(1,052 files) and the `generated/selfhost` project: 1,053 sources. A source is a program
when it has no syntax diagnostics, checks without errors and compiles to WIR-M.

- Module groups. A source that imports modules other than `std`'s is compiled as `main`
  with other files of its directory as those modules. The candidates for a module are the
  files that declare (as a function, type, trait, constant or module value) every name the
  source takes from it, those of the source's own fixture group (the same file name up to
  the `-NN` suffix) first; the first assignment that checks is the program. 20 programs load
  this way, among them `vm/modules_agree-02` with `geometry`,
  `run/project_modules_run_qualified-02`, and
  `overloads/a_shadowed_tier_answers_a_call_the_winner_cannot_take-02` with `shapes` from
  another group's file, as its own test loads it.
- Not programs: 12 sources with syntax errors, 389 that do not check alone, and 20 importers
  with no assignment that checks. Review 2 read the owning tests of all 20: each asserts
  diagnostics or a load failure. No source failed WIR-M compilation.
- `every_corpus_program_compiles_natively` requires `NativeProgram::compile` to succeed on
  all 632 programs and prints the counts by reason. A refusal is an instruction or body left
  to the VM, which compilation reports as success, so every error, and every panic, is a
  failure.
- `every_corpus_program_runs_natively_like_the_vm` launches every program with a `main`,
  458 of them, through `run_main_on` on both tiers and requires equal outcomes, exit codes
  included, and no host panic on the VM. The 174 others have no `main`. A `main` that takes
  the root capability runs natively too.
- Determinism by construction: `SimulationDriver` with `ScheduleStrategy::Fifo`, whose
  arguments, files, environment, clock, input and entropy are fixed data.
- Both tests share one selection of the corpus per test binary, kept as plain source text,
  and each compiles the programs it needs, so no lock is held across that work. Runtime,
  debug build on the shared Windows host: 186 s for the binary in the workspace gate at
  `6a412ff`, against 480 s in the gate at
  `ad9bf4e` when each test analyzed the whole corpus itself; the memory workloads take 0.4
  to 9.8 s each.
- Floors are the measured counts: 632 programs compiled and 458 run.

With the change, all 632 compile and all 458 agree.

### The dataflow fixed point

`native::dataflow::tests::the_fixed_point_agrees_with_round_robin_on_random_control_flow`
generates 3,000 bodies of 2 to 24 instructions whose jumps go anywhere (retreating edges,
cycles entered in the middle, unreachable code, jumps past the end) and requires more than
half of them to have a cycle and more than 100 an irreducible one, measured by dominators.
For must and may bitset analyses with edge-dependent transfers and a capped counter
lattice it requires `forward` to terminate within a bound on transfers and sweeps, to equal
the round-robin solver at every instruction, and to be a fixed point; for a widening
lattice, which has no unique fixed point, termination and stability. It replaces the
Python model of review 2 of `lane/native-sign` as the standing guard.

### Negative controls

Each control ran on an isolated copy of the lane head (`git archive`) extracted outside the
target directory it builds into, after every earlier copy was deleted, with every file in
the copy touched so that no library built from another copy of the same package identity
could count as fresh. The tests ran first on the unchanged copy and then on a fresh extract
with the named code restored to its base form. Every run was built with `cargo test -v`,
whose log shows `wizc` marked dirty and rustc compiling `crates\wizc\src\lib.rs` from that
copy, and each log records the sha256 of every test executable it ran. The fixture helper
printed a verdict per fixture instead of stopping at the first. Every unchanged run passed.
The controls ran at `db969ac` (the product code of every later head); cover at `6774871`;
direct and shuffle again at `6a412ff`, whose shuffle test is the one in a VM-run body.

| Control | Restored | Result |
| --- | --- | --- |
| projection | the base projected-tag expression, no schema check for unproven projections, the dead-destination query in `direct_parameter_analysis`, no pattern hints | 10 fixtures diverge: d1 (`1 1`), n1, n4, s02, s05, s11, s09, m4 and s03 (`()`), s12, s14, and s15 with `e1ee597`'s generic cases (host panics); both unit tests fail |
| projection, corpus run | the same, with the `native_agreement` fixtures left out of the corpus run test | all 436 other programs still agree, so no program outside the lane's own fixtures detects defect 1 |
| schema | identity by kind and field count | s16 and s14 (host panics), `Some(Some(Some(n)))` (`0` for `10`) and the non-direct nested constructors (`10` for `20`) |
| compile | the base `CheckPlace` eligibility and the fused pair's base continuation | the corpus compile test, on exactly the three recorded programs |
| sync | no arena sync in the projection helper | the process aborts in the helper |
| cover | fusers that do not refuse a covered instruction | `invalid block reference` compiling the three-deep constructor |
| direct | struct projections fused in direct bodies | the fixture prints `66 3 3` for `66 5 22` (both fields; at the bases it printed `66 5 5`) |
| shuffle | the copy left to the instruction loop | the unit test panics in cranelift-frontend: "you cannot add an instruction to a block already filled" |
| fifo | the simulation driver copying the queue under FIFO | 2,000 decisions over 1,000,000 queued tasks take 11.6 s against 1.1 ms over 16; the scheduling test fails |

An earlier chain of these controls was discarded: its unchanged runs reused a library that
another copy had built, because archive members carry the commit time and so looked older
than that library, while the log's `Compiling wizc` line came from the integration test
alone. Touching every file and proving the library build in the log are the rules that
chain produced. The first controls of this lane, at `0425753`, were rebuilt because each ran
after the earlier copies had been deleted; touching the files did not by itself force the
rebuild. The logs, scripts and harness are retained with the round's task records in
`evidence-native-correctness/`.

### Hot paths and the memory workloads

`memory_workloads_compile_natively_with_hot_paths` (every memory workload's hot loops are
native) and `every_memory_workload_agrees_natively_and_on_the_vm` pass unchanged, and the
run test agrees on all seven workloads. Their timing was not measured here; the schema
check's one site in them is described under defect 3.

## A `match` passed as a call argument (2026-10-03)

On 2026-10-02 the oracles lane's extraction relation found native code printing a different
value from the VM: with `fn id(n: Int) -> Int { n }`,
`print("{id(match Some(7) { Some(q) => 3, _ => 0 })}")` printed `3` on the VM and `0`
natively. This section records the cause, the repair on `lane/runtime-tcb` and its tests.
Evidence classes are `tested` unless a paragraph says otherwise.

### What fails

In every failing shape the body that holds the `match` also prints, so it is not a complete
body, and native code enters it only at a native call and at that call's continuation. The
VM runs the `match` and enters native code at the call. The run then printed `0` for the
argument whichever arm the `match` took: in `main` and in a function, for an arm that is the
bound value, twice in one expression, and with the `match` bound to a `let` before the call.
A body that runs the whole `match` natively agreed, as did the same call with an `if` in
place of the `match`. The programs are the round-3 reduction programs, those of the STATUS.md
review, and variants made for this section, retained with the round-3 and round-4 task
records.

### Why

The bytecode compiler records for each register "the one scalar representation a register
has for its whole lifetime" (`Body.scalar_types`). It types a copy (a `Move`, a `Dup`, or a
`Load`, `Borrow`, `TakeLoad`, `Store` or `TakeStore` of a local) by the latest write to the
copy's source in program order (`copy_scalar_type` in `crates/wizc/src/vm/compile.rs`). A
`match` lowers every arm's value into one result register and ends with a `Unit` write to
that register after the last arm's jump, which no path reaches. In `main` of the reduction
`n-id-match-in-main`, the arms write register 7 (`Int(7, 3)` at pc 7, `Int(7, 0)` at pc 14), `Unit(7)` follows at
pc 16, and `Move(6, 7)` at pc 17 passes the result to the call at pc 18. Register 7 has no
register-wide type, since it is written with two kinds, and register 6 is recorded as `Unit`.
That is measured: a probe outside the repository printed every instruction's result type
and every register's recorded type (retained with the round-4 task records).

The native tier took that recorded type as a proof. `regional_kinds` gave register 6 the kind
`Unit` for the whole body, and `scalar_kind_at` returned the recorded type before it looked at
the writes reaching a point. At the native entry at the call, the resume entry gives each
register it proves initialized with a known kind that kind's tag as a constant
(`direct_scalar_kind_at`), so register 6 got the `Unit` tag. The call's argument check found a
`Unit` where `id` takes an `Int`, the region fell back to the VM, and the export handed the
VM a `Unit` in place of the `3` the VM had computed, so `id` returned `0`. The failing runs make
3 region starts, 2 VM fallbacks and 2 exports, against 1 of each where the tiers agree, which
is this sequence (`argued` from the counts and the code).

Two experiments with a temporary unit test, not committed, establish the cause (its source
and output are retained with the round-4 task records). Clearing register 6's recorded type in
the compiled reduction makes native code print `3`, with 1 region start, 1 fallback and 1
export. Setting the argument register's recorded type to `Unit` in the `if` program, which
agrees as compiled, makes native code print `0`, with 3 region starts, 2 fallbacks and 2
exports. A complete body escapes because its own native code writes the argument with an
`Int` tag, which the call's check reads; the wrong kind does harm where the value comes from
the VM's frame.

This is the class [ADR-0107](../decisions/0107-native-optimization-follows-pointwise-proofs-and-ownership.md)
names: a register-wide scalar fact may guide later code but never proves what an earlier
producer wrote. The tree consumers that read a field's kind from a register's history, item B3
of the same lane, are in the same class. Typing a copy by the latest write came with
`current_scalar_types` in `8dd2223` (2026-08-31), and the native tier relied on the recorded
type from `cd619af` (2026-08-29); the attribution is from source (`git log -S`), not from
builds.

### The repair

`register_kinds` in `crates/wizc/src/native/preparation.rs` checks the recorded types the
native tier relies on. A register that a copy writes keeps its recorded kind only if the
copy's source holds that kind for its whole lifetime or, failing that, if the writes reaching
the copy prove that kind there (`scalar_kind_at`). A dropped kind can unprove another copy,
so the check repeats until nothing changes. `regional_kinds` starts from these kinds, and
`scalar_kind_at` reads them in place of the compiler's types. In the reduction, register 6
loses the `Unit` kind, because the writes reaching the copy are `Int`, `Int` and the
unreachable `Unit`; the resume entry keeps the tag the VM wrote, the argument check passes,
and `id` receives `3`. A copy whose source proves its kind keeps it, so native code over such
registers is unchanged (`argued`). The bytecode compiler's types are not changed, and the
native tier is the only code outside the compiler that relies on `scalar_types`: the
verifier checks its length, a test and a benchmark print it, and the other mentions build
bodies with no types.

### Tests

| Test | Where | What it shows |
| --- | --- | --- |
| `a_match_passed_as_a_call_argument_keeps_its_arm` | `crates/wizc/tests/native_agreement.rs` | four fixtures agree on both tiers: interpolated in `main` (`-01`, prints `7`); in a function with an `Int?` parameter, called with `Some` and `None` (`-02`, `7` and `5`); twice in one expression, as two calls in one string and as two arguments of one call (`-03`, `7 8` and `11`); and bound to a `let`, in `main` and in a function (`-04`, `3`, `7` and `5`). At `2c63db3`, before the repair, native code printed `0` on every line of all four (measured with the probe above) |
| `a_copy_keeps_its_register_wide_kind_only_where_its_source_proves_it` | `crates/wizc/src/native/preparation/tests.rs` | on a body built by hand like the `match`, the copy's `Unit` type is dropped and the kind at the call is unknown; a straight-line copy of a reused register keeps the kind of the write that reaches it |
| `a_matched_call_argument_that_overflows_traps_like_the_vm` | `crates/wizc/src/native/continuation/tests.rs` | native code starts at the call and the callee overflows on the selected arm's value, with the VM's trap and site |

With the repair, the four fixtures, the eight reduction programs of the round-3 records (the
shrunk generated program among them) and the six programs of the STATUS.md review print the
same output on both tiers, and the reduction in `main` makes 1 region start, 1 VM fallback
and 1 export (measured with the probe rebuilt with the repair, retained with the round-4 task
records).

## Tree consumers read field kinds from the schema (2026-10-04)

The 2026-09-22 review of the nonnegative analysis left one native item open: the kind proof
`scalar_kind_at` stayed on reaching assignments, describing the kind a register last carried
past the instructions that consume it, because tree consumers asked it about such registers
and mapped an unproven kind to the tree tag; moving it onto the kill set then crashed the
native tier on a generated program
([that record](nonnegative-analysis-review-2026-09-19.md#what-this-does-not-settle)). This is
item B3 of the native tier's open evidence for G-026. On 2026-10-04 `scalar_kind_at` answers
from the kill set and every tree consumer takes a field's kind from the schema. This section
records what was measured first, the change and its tests. Evidence classes are `tested`
unless a paragraph says otherwise.

### What still read past a consumption

Defect 1's repair above had already taken the destination-register queries out of
`emit_tree_take_project` and `direct_parameter_analysis`. At `fd9d7d3` a probe outside the
repository computed both answers at every query the native tier made while the corpus test,
the generated programs of `tests/differential.rs`, the memory, direct-call and main-thread
tests and the library's `native::` tests compiled their programs. The answers differed at 556
logged queries, 348 of them distinct by body, instruction and register (the probe dropped a
repeat only within one test process, and five test binaries ran), every one from the release
lowering, about a register an earlier instruction had consumed: 337 an argument window of
`Concat` (534 logged), 7 the root of a `TakePlace` (14) and 4 a `Cleanup` (8). There the old
answer was the scalar kind the register had held, `Int`, `Float` or `Bool` (276, 31 and 30 of
the distinct `Concat` queries), and the kill set gave none. No query of a tree consumer
differed, nor a construction's tags, a closure plan, a fused shuffle, a call's argument check,
a resume entry or B7's copy check (measured; the probe kept the old answers, every test passed
under it, and its patch and logs are retained with the round-4 task records).

### The change

- `scalar_kind_at` walks the writes reaching a point (`reaching_writes`,
  `entry_reaches_without_write`), the kill set producer tracing already uses, and a reaching
  write that does not assign the register, such as a consuming move, an argument window or a
  writeback, proves nothing. The assignment-based queries are gone; nothing else used them.
  Its callers are `construction_tags`, `register_kinds`, `scalar_closure_plan`, the fused
  struct projection's shuffle check and `direct_scalar_kind_at`.
- The release lowering, the one place that relied on the old answer, checks the register's
  tag when no kind is proven and clears inline every tag whose release only clears the
  register: nothing, a scalar or a tree. That is one set, `CLEARED_TAGS`, which the call
  lowering's inline return below reads too. A consumed register holds nothing, the scalar a
  `Concat` window only read, the `Unit` hole a take leaves (an inout commit's binder) or
  whatever a `Cleanup` left there, so its release is one tag check, and the release helper is
  called only for any other tag, such as a list or a borrow of one. As first committed on
  2026-10-04 (`7a8b0a5`), the lowering cleared only a tree or an uninitialized register
  inline, so an inout commit's `Unit` hole went through the helper at every step; review 5
  of that commit counted it (Measurements).
- Projections: `emit_tree_take_project` and the `TakeProject` lowering tag the projected value
  by the compiler's pointwise fact (`scalar_results`) or, without one, by the schema: no check
  where no schema holds a scalar in that field, and the handle's schema at run time otherwise
  (defect 3). Unchanged.
- Constructions: `collect_tree_schemas`, `emit_tree_construct` and `fused_tree_wrappers` take
  each field's tag from `construction_tags`, now a kill-set proof at the construction. A field
  without a proof is a tree in the schema, and native code stores into it only after checking
  the register's tag at run time, unless the field's unique producer is itself a construction
  (`guaranteed_tree_value`); the construction helper refuses any tag the schema does not name.
  So the tree tag stands for a value proven or checked to be a tree, never for an unproven kind
  (`argued` from the code).
- The direct parameter analysis took a projection the compiler did not prove scalar for a
  tree, but "no scalar fact" covers both an aggregate field and a type-parameter payload, which
  may hold an `Int`. `projection_is_tree` now asks the schema table: a projection yields a tree
  only where no schema the source can have holds a scalar in that field. A match arm's
  `IsVariant` and `JumpIfFalse` leading straight into the projection narrow the schemas to the
  tested variant's (`tested_variant`); otherwise every unnested schema with that field counts.
  A parameter not proven a tree is passed with its tag.
- A guarded constant return (a direct body's constant result under a predicate on its
  parameters) replaced a direct call only when every parameter was a scalar or a tree, because
  taking it inline clears the arguments where a release would drop them. A tagged argument now
  shows by its tag whether its release is a clear: an `Int`, `Float`, `Bool`, `Unit`, tree or
  uninitialized register, the release lowering's set, takes the return inline, and anything
  else makes the call through the trampoline as before.
  Without it, a parameter the schema reading no longer proves a tree loses its inlined return
  (measured, below).

### B7's copy check and the kill set

B3 does not subsume B7's check, which stays the base of `regional_kinds`. They close different
gaps. B7's check decides which register-wide types may stand for a register's kind at every
point where the register holds a value: `scalar_kind_at` and `direct_scalar_kind_at` return
that kind before they look at any write, and it decides the resume entry's constant tags and
whether a call's argument check runs. After a consumption such a kind still names the value
that was there; only the release lowering asks about such a register, and for a scalar kind it
clears the register, which is right for the scalar, the `Unit` hole or the nothing a
consumption leaves (`argued`). B3 changes the walk over the writes behind it. A wrong
register-wide kind would mislead a scalar consumer whichever walk ran, and a walk that read past
a consumption would mislead one whatever the register-wide kinds were. B7's check now proves a
copy's kind on the kill set as well.

### Tests

| Test | Where | What it shows |
| --- | --- | --- |
| `a_tree_consumer_reads_field_kinds_from_the_schema` | `crates/wizc/tests/native_agreement.rs` | three fixtures agree on both tiers, with their transitions: `-01`, a box holding an `Int` whose generic payload `measure` passes to the generic `weight`, makes no VM fallback, 1 region start and no export, where `fd9d7d3` made 2,000, 6,001 and 4,000; `-02`, an `Int` and an `Option` payload in one loop, the same; `-03`, a recursive sum over `Node?` whose `Node` holds an `Int` in field 0, 1 VM fallback, 1 region start and 1 export, as at `fd9d7d3` |
| `a_tagged_argument_takes_a_guarded_return_inline_only_where_its_release_clears_it` | `crates/wizc/src/native/schema_tests.rs` | `weight` takes its argument tagged; 2,000 calls with an `Int` take its constant return inline, with 2 call exits in the run, and 2,000 calls with a list go through the trampoline, with 2,000 |
| `a_projection_is_a_tree_only_where_no_schema_holds_a_scalar_there` | `crates/wizc/src/native/schema_tests.rs` | `weight`'s parameter is passed tagged and `measure`'s stays a tree |
| `a_match_arm_reads_the_schemas_of_its_variant` | same | `sum`'s parameter stays a tree, though `Node` holds an `Int` in the field a `Some` payload occupies |
| `a_kind_proof_stops_at_a_consumed_register` | `crates/wizc/src/native/preparation/tests.rs` | the kind of a register a move consumed is unknown, and the move's destination keeps `Int` |
| `an_inout_loop_releases_its_elements_inline` | `crates/wizc/src/native/schema_tests.rs` | an inout loop over 64 `Int`s in 20 rounds agrees on both tiers in one native region and calls the release helper 20 times, once a round for the list borrow that reads the loop's length: the `Int` each step loads from the binder and the `Unit` hole its commit leaves are released inline |

`producer_tracing_stops_at_a_consumed_register` (`native/dataflow/tests.rs`, formerly
`kind_proofs_read_past_a_consumed_register_and_producer_tracing_does_not`) keeps its
producer-tracing assertions and loses the two on the removed queries, whose replacement is the
kind-proof test above. `reaching_writes_include_loop_backedges_and_entry_paths` (formerly
`reaching_assignments_...`) asserts the same instructions on the kill set.

### Measurements

With the probe built against `fd9d7d3` and against the change (debug builds, on a machine with
other builds running; retained with the round-4 task records):

- The seven memory workloads print the same and make the same transitions, in all nine
  counters, at both (measured).
- The 500 single-file programs of the corpus with a `main`, run natively: no exit code or output
  changed, and three programs' transitions did. The fixtures `-01` and `-02` went from 2,000 VM
  fallbacks, 6,001 region starts and 4,000 exports to none, 1 and none, and
  `a_direct_predicate_checks_the_tag_before_the_schema_table-01` lost the one call exit it made
  at `fd9d7d3` (measured).
- The classification change alone, before the call lowering change, cost inlined returns:
  `a_direct_predicate_checks_the_tag_before_the_schema_table-01` made 17 call exits for 1, its
  `count` parameter no longer proven a tree because four structs hold a scalar in the field it
  projects, and a probe program over a box of `Option`s made 2,002 for 2 and took 3.1 ms for
  0.19 ms. With the whole change those are 0 and 2, and the probe program takes 0.18 ms
  (measured, one run each).
- `-01` took 44.0 ms natively at `fd9d7d3` and 2.3 ms with the change, against about 20 ms on
  the VM (measured, one run each).
- Release helper calls, counted by review 5's probe, which adds a counter to the helper in an
  extracted copy of each tree and runs a program on both tiers: a loop adding one to each of 64
  `Int`s in 20,000 rounds called the helper 1,320,000 times at `fd9d7d3`, 2,580,000 times at
  `7a8b0a5` and 20,000 times with one set of cleared tags, once a round for the list borrow
  that reads the loop's length; the same loop in a function called 20,000 times made
  1,280,000, 2,560,000 and 0 helper calls; the corpus fixtures
  `vm/mutating_iteration_agrees-01` and `vm/native_mutating_iteration_stays_on_the_hot_tier-01`
  made 5, 10 and 0, and 3, 6 and 0. Outputs and transitions are equal at all three (measured,
  one run each; the probe and its runs are retained with the round-4 task records).

## Limits

- The tests show agreement on the corpus and the fixtures, not that no other projection,
  schema or fusion shape diverges; the generator of `tests/differential.rs` still has no
  `Option` field or recursive type.
- The schema check runs wherever some schema holds a scalar at the projected field, not only
  for type-parameter payloads, until WIR-M records that fact.
- On 2026-10-03: the bytecode compiler still types a copy by the latest write to its source
  and still ends a `match` with an unreachable `Unit` write. The native tier no longer takes
  such a type as proven, and any other reader of `scalar_types` would have to check copies the
  same way. No timing was taken; the check makes a reaching-write query only for a copy whose
  source does not hold the copy's recorded kind for its whole lifetime (`argued`).
- On 2026-10-04: WIR-M does not say whether a projection's type is a type parameter, so the
  schema table is the direct parameter analysis's only witness, and outside a match arm's
  variant test it counts every schema with the field. A concrete aggregate field whose index
  holds a scalar in another type is then not proven a tree, and its argument is passed with its
  tag. The call lowering still takes such a call's guarded constant return inline when the
  argument's tag shows a tree, but a tagged argument costs a tag check and a second register in
  the direct call (`argued`). Recording that fact in WIR-M, the change defect 3 names, would
  let the analysis read the schema only for type-parameter payloads.
- On 2026-10-04: a construction in a generic body whose field holds a scalar falls back to the
  VM at every construction: the field is unproven, so its schema says tree, and the
  construction refuses the scalar. A probe program that boxes an `Int` with a generic `wrap` in
  each of 2,000 turns made 6,000 VM fallbacks at `fd9d7d3` and with the change (measured).
