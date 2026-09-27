# Native correctness: projected tags, payload schemas and the whole corpus

This record documents seven defects in the native tier (the Cranelift lowering in
`crates/wizc/src/native.rs`), each of which made native execution answer differently from
the VM, crash the host, or fail to compile, and their repair in `0425753` and `e1ee597`.
The central one: a field projected out of a native tree took its representation tag from
whatever its destination register had held before, so an `Option` handle could be read as
an `Int` and `pair.left != None` printed `1` where the VM prints `0`. Two new tests now
compile every fixture and corpus program natively and run every one that has an ordinary
`main` on both tiers, so a defect of this class cannot return unseen.

- Date: 2026-09-26
- Lifecycle: implementation record
- Change: `0425753` (the repairs and tests) and `e1ee597` (a fixture for the pre-existing
  generic-payload shape), on `lane/native-correctness` from `b18b45c`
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

The attribution is from source (`git log -S` on each expression), not from builds of those
commits; the behavior is from `b18b45c`.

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

Repair. The schema is the truthful source of a field's tag. Each schema now carries a bit
per field saying whether the field is a scalar (`TreeSchema::scalar_fields`; bit 63 stands
for every field from 63 on). A `TakeProject` without a scalar fact, from a tree, first asks
whether the handle's schema holds a scalar in that field: with at most four such schemas in
the program by comparing the schema index, otherwise by reading the bit from the schema
table. If it does, the projection takes the helper path, which reads the field with its
schema tag; if no schema in the program holds a scalar in that field, no check is emitted.
The helper's tree branch did not first sync the arena's native append window, so it read a
stale length; it now syncs (`take_project_object`), the same repair every other arena reader
already had.

### 4: payload schema identity

`TreeSchema` identity ignored field tags, and `collect_tree_schemas` kept the tags of the
first construction it met. When `Some(n)` with `n: Int` came first, `Some(p)` with `p: Pair`
shared a schema whose field tag says `Int`; construction validated only tree-expected
fields, so the tree handle was stored under a scalar tag and read back as `Int(8589934611)`:
"projecting field 0 from Int(...) survived checking". Declaring the functions in the other
order agreed.

Repair. A schema's identity is its kind, field count and exact field tags
(`TreeAggregate::simple_schema`). Every schema lookup passes the tags it needs: a native
construction the tags proven at it (`construction_tags`, the same query that builds the
table), a runtime construction the tags of its actual registers, and every import the tags
of the value it imports. A value no schema fits is not imported. A construction also
validates a scalar-expected field unless the kind is proven at that instruction, as it
already did for a tree-expected one.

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
the instruction after the last one it covers (`continue_at` in `emit_op`): `pc + 3` for the
pair, and the absorbed projection's successor for the fused struct projection, which had
the same flaw with no program known to reach it (`argued`).

## Evidence

### Fixtures and tests

`crates/wizc/tests/native_agreement.rs` runs each fixture on the VM and natively, requires
a native region in a named body, equal output, trap text and failure, and the VM's known
output. The fixtures cover every probe shape of the diagnosis:

| Test | Fixtures (diagnosis probes) |
| --- | --- |
| `a_projected_option_field_compares_with_none_like_the_vm` | `-01` d1; `-02` n1 with n2, n3; `-03` n4, s02, s05, s04, s06; `-04` s11 with m1, m2, m3, d2, d3 |
| `a_match_on_a_projected_field_takes_the_vm_arm` | `-01` m4; `-02` s03; `-03` s07 |
| `a_projected_field_the_vm_consumes_keeps_its_representation` | `-01` s12; `-02` s14; `-03` s15 with the two generic reconstructions of defect 3 |
| `a_variant_with_many_payload_schemas_projects_like_the_vm` | `-01` s09 |
| `a_pattern_payload_keeps_its_scalar_kind` | `-01` s13; `-02` s08 with a generic `unwrap_or` and a `Float`/`Bool` struct pattern |
| `payload_schemas_that_differ_by_field_tag_stay_distinct` | `-01` s16; `-02` s18 (the other declaration order) with s17 as a function |
| `a_direct_predicate_checks_the_tag_before_the_schema_table` | `-01` s10 with list elements, which reach the predicate as VM objects, for a variant with more than four schemas |

Unit tests: `native::tests::a_projection_is_tagged_by_what_it_produces_not_by_its_destination`
runs a `TakeProject` into a register last assigned an `Int` and requires the tree tag and the
enum it holds; `vm::compile::tests::pattern_projections_of_scalar_payloads_record_their_scalar_results`
requires the `Int`, `Float` and `Bool` facts of pattern projections and none for the `Option`
fields beside them.

### The corpus tests

The corpus is every `.wzi` file under `crates/wizc/tests/fixtures/embedded/programs`,
`examples/v0.1`, `examples/v0.2`, `examples/v0.3`, `examples/site` and `benchmarks/memory`
(1,047 files, each analyzed as the module `main` with the prelude), and the
`generated/selfhost` project. A source is a program when it has no syntax diagnostics,
checks without errors and compiles to WIR-M; 607 are, and the other 441 are fixtures written
to fail.

- `every_corpus_program_compiles_natively` requires `NativeProgram::compile` to succeed on
  all 607. A refusal is an instruction or body left to the VM, which compilation reports as
  success, so every error, and every panic, is a failure. Before this change three failed
  (above).
- `every_corpus_program_runs_natively_like_the_vm` runs every program whose `main` is
  ordinary on both tiers and requires equal stdout, stderr and failure text, and no host
  panic on the VM. 429 programs run. Two rules exclude the rest, both stated in the test:
  172 programs have no `main`, and 6 have a `main` that takes the root capability, which
  only `vm::run_main_with_driver` launches and which has no native form.
- Determinism by construction: the driver is the simulation driver's host, whose
  arguments, files, environment, clock, input and entropy are fixed data, scheduling first
  in, first out, as the production driver does (`FixedHost`). The simulation driver's own
  seeded scheduler is linear in the runnable tasks per decision, so `green_fanout`'s 100,000
  tasks ran for over ten minutes without finishing; the exploring scheduler is not what this
  test checks.
- Runtime, debug build on the shared Windows host: 199 to 257 s for the compile test and
  281 s for the run test, most of it checking the 1,048 sources and lowering 607 programs;
  the seven memory workloads take 0.4 to 8.4 s each on both tiers together.

With the change, all 607 compile and all 429 agree.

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

Each control ran in an isolated copy (`git archive` of `0425753` under the worktree's
ignored `target/`), with the named code restored to the base's and every `.rs` file touched
so the shared target directory rebuilt it; each log shows `Compiling wizc` from the copy's
path. The fixture helper printed a verdict per fixture instead of stopping at the first.

| Control | Restored | Fails |
| --- | --- | --- |
| projection | the base projected-tag expression, no schema check for unproven projections, the dead-destination query in `direct_parameter_analysis`, no pattern hints | d1 (`1 1`), n1, n4, s02, s05, s11, m4 (`()`), s03, s12, s14 and s15 (host panics), s09; both unit tests |
| schema | identity by kind and field count; scalar fields not validated | s16 (host panic), s14 (host panic); s18 agrees, as at the base |
| compile | the base `CheckPlace` eligibility and the fused pair's base continuation | the corpus compile test, on exactly the three recorded programs |
| sync | no arena sync in the projection helper | the process aborts in the helper on the generic reconstruction |

At `b18b45c` itself (the probe harness of the diagnosis built against an archive of the
base), 11 of the 16 fixtures diverge. The five that agree are
`a_match_on_a_projected_field_takes_the_vm_arm-03`, both `a_pattern_payload_keeps_its_scalar_kind`
fixtures, `payload_schemas_that_differ_by_field_tag_stay_distinct-02` and the direct
predicate fixture, as the diagnosis found for their probes; defect 3's generic
reconstruction alone (`g8` in the retained probes) panics the host at the base. The logs, scripts and harness
are retained with the round's task records in `evidence-native-correctness/`.

### Hot paths and the memory workloads

`memory_workloads_compile_natively_with_hot_paths` (every memory workload's hot loops are
native) and `every_memory_workload_agrees_natively_and_on_the_vm` pass unchanged, and the
run test agrees on all seven workloads. Their timing was not measured here.

## Limits

- The tests show agreement on the corpus and the fixtures, not that no other projection or
  schema shape diverges; the generator of `tests/differential.rs` still has no `Option`
  field or recursive type.
- Root-capability entries are compiled natively but not run natively by the corpus test.
- A projection with no scalar fact now costs a schema check where some schema of the
  program holds a scalar in that field; its effect on the memory gate's timing is not
  measured in this record.
