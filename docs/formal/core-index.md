# Wizzy Core rule and conformance index

This is the executable index required by ADR-0085. Rule identifiers are defined in
[core.md](core.md). Fixture paths are repository-relative and name the checker or both
execution backends that exercise the rule family. A fixture is conformance evidence, not
a proof.

## Guest-depth extension

[ADR-0137](../decisions/0137-call-depth-is-a-declared-execution-budget.md) extends the
relation with declared guest-call depth and typed resource-limit propagation. The
extension is implemented: the
[runtime record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-runtime-2026-09-05.md) is its implementation
evidence, [STATUS.md](../../STATUS.md) states what holds today, and the
[2026-09-06 declaration](../declarations/m0.md) holds G-027 on
the local Windows GNU and Linux gates with hosted platform qualification a recorded
limitation.

Its conformance evidence is independent of the production admission owner and is
attached to the rule families it exercises in the table below.
`crates/wizc/tests/call_depth_oracle.rs` checks the
[fourteen declared controls](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/guest-depth-budget-2026-09-05.md#acceptance-plan)
against the reference model in `crates/wizc/tests/call_depth_reference/mod.rs`, which
does not import the production owner. `crates/wizc/tests/call_depth_children.rs` covers
child failure, waiting cleanup failure and replay after quiescence;
`crates/wizc/tests/call_depth_defaults.rs` covers synthetic defaults and constants with
their cleanup order; `crates/wizc/tests/call_depth_portable.rs` covers the lawful
countdown on the tree walker, the VM and the native path; and
`crates/wizc/tests/call_depth_artifact.rs` covers detached images. Legacy fixed-4,000
observations do not substitute for the reference.

`crates/wizc/tests/guest_depth_boundaries.rs` supplies the two dedicated controls the
[documentation reset](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/documentation-reset-2026-09-06.md) recorded as missing
under G-023. Its inout-element cases (`R-CALL`) compare typed admission and refusal outcomes at limits
zero through three, the taken element and remaining cleanup owners with an independent
reference. Its strategy cases (`R-SCHEDULE`) compare FIFO and four seeded profiles under
declared limits with the legal terminal observations of a finite scheduler reference.
The separate suspension comparison in `crates/wizc/tests/core_oracle/suspension.rs`
observes actual receive/join parking and helper completion before cleanup returns.
These controls are `tested` in the
[bounded-reference record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/semantic-oracles-2026-09-05.md#2026-10-09-wider-core-references-and-complete-native-domain).
They certify the named protocols without inspecting every private task slot. T1 and T7
remain `specified`; scoped conformance does not prove either proposition. The executed
countdown supplies one Windows observation at 65,536 calls; it does not establish all
program shapes, aggregate memory bounds or other target platforms.

## Read parameters

[ADR-0164](../decisions/0164-a-query-reads-its-receiver.md) adds a direct-call parameter
mode whose caller retains ownership. `S-CALL` and `S-CONFORM` require matching modes and
reject overlapping loans or consuming uses; `E-PLACE` distinguishes a loan from a Copy
value read; `R-CALL` leaves temporary and default cleanup with the caller. These rules
are `specified`, with scoped executable controls in
`crates/wizc/tests/resources.rs` and `crates/wizc/tests/native_agreement.rs`.

The resource fixtures
`crates/wizc/tests/fixtures/embedded/programs/resources/a_read_parameter_borrows_and_a_by_value_one_consumes-01.wzi`
and
`crates/wizc/tests/fixtures/embedded/programs/resources/a_read_parameter_cannot_be_given_away-01.wzi`
cover direct calls, interfaces, consuming wrappers and rejected uses. The four
`a_read_default_stays_owned_by_the_call` fixtures exercise caller-owned defaults on
success, callee panic, later-default failure, and cleanup failure with a pending linear
result. The cancellation fixture is
`crates/wizc/tests/fixtures/embedded/programs/resources/cancellation_closes_a_parked_read_default-01.wzi`;
the call-site authority refusal is
`crates/wizc/tests/fixtures/embedded/programs/resources/a_read_default_requires_its_cleanup_authority-01.wzi`.
The native default-ownership test requires observed native execution and VM agreement.
The tree walker covers its common subset and refuses tasks. These controls establish
neither a general proof nor final M1 qualification.

## Rules

| Rule | Family | Fixtures |
| --- | --- | --- |
| `G-PROGRAM` | closed program | `crates/wizc/tests/project.rs`, `crates/wizc/tests/vm.rs` |
| `G-TYPE` | types | `crates/wizc/tests/check.rs`, `crates/wizc/tests/traits.rs`, `crates/wizc/tests/scalar_oracle.rs`, `crates/wizc/tests/float.rs`, `crates/wizc/tests/fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/bytes/bytes_mean_the_same_on_every_backend-01.wzi` |
| `G-SUMMARY` | capture summaries | `crates/wizc/tests/effects.rs`, `crates/wizc/tests/authority.rs`, `crates/wizc/tests/fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-02.wzi` |
| `G-EVIDENCE` | evidence sets | `crates/wizc/tests/foreign_spine.rs`, `crates/wizc/src/check/effects/summary/tests.rs`, `crates/wizc/src/foreign/evidence.rs` |
| `G-PLACE` | places | `crates/wizc/tests/in_place.rs`, `crates/wizc/tests/check.rs`, `crates/wizc/tests/core_oracle.rs` |
| `G-VALUE` | values | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/memory.rs`, `crates/wizc/src/vm/memory/oracle.rs`, `crates/wizc/tests/scalar_oracle.rs`, `crates/wizc/tests/float.rs`, `crates/wizc/tests/fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-02.wzi` |
| `G-PATTERN` | patterns | `crates/wizc/tests/check.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/labeled_variants_agree-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-01.wzi` |
| `G-TERM` | terms | `crates/wizc/tests/run.rs`, `crates/wizc/tests/vm.rs` |
| `G-SIGNAL` | abrupt results | `crates/wizc/tests/run.rs`, `crates/wizc/tests/termination.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/src/interp/failure/tests.rs` |
| `G-MACHINE` | machine configuration | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/determinism.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/tests/call_depth_children.rs` |
| `S-TRAITS` | structural predicates | `crates/wizc/tests/traits.rs`, `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/traits/transfer_is_derived_structurally-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/check/raw_floats_have_no_equality_order_or_hash-01.wzi` |
| `S-JUDGMENT` | typing/ownership judgment | `crates/wizc/tests/check.rs`, `crates/wizc/tests/resources.rs` |
| `S-VALUE` | value typing and moves | `crates/wizc/tests/check.rs`, `crates/wizc/tests/resources.rs` |
| `S-BIND` | bindings/assignment | `crates/wizc/tests/check.rs`, `crates/wizc/tests/in_place.rs` |
| `S-CLOSE` | own-close argument retirement | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-12.wzi`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_close_takes_its_argument_apart_only_with_its_constructor-13.wzi`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_failing_close_never_closes_its_own_argument_again-07.wzi` |
| `S-CONTROL` | branches and loops | `crates/wizc/tests/check.rs`, `crates/wizc/tests/range.rs`, `crates/wizc/tests/stride.rs` |
| `S-CLOSURE` | capture and escape | `crates/wizc/tests/effects.rs`, `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-01.wzi` |
| `S-CALL` | calls and exclusivity | `crates/wizc/tests/check.rs`, `crates/wizc/tests/overloads.rs`, `crates/wizc/tests/fixtures/embedded/programs/check/arguments_evaluate_before_exclusive_access_begins-01.wzi` |
| `S-PRIMITIVE` | primitive typing | `crates/wizc/tests/prelude.rs`, `crates/wizc/tests/traits.rs` |
| `S-SPAWN` | spawned typing | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/traits.rs`, `crates/wizc/src/check/linear/tests.rs`, `crates/wizc/tests/fixtures/embedded/programs/traits/transfer_is_derived_structurally-03.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-10.wzi` |
| `S-SUPERVISE` | supervised typing | `crates/wizc/tests/supervise.rs`, `crates/wizc/src/check/linear/tests.rs` |
| `S-SCOPE` | scope typing, task handle regions | `crates/wizc/tests/determinism.rs`, `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_task_handle_cannot_outlive_its_scope-06.wzi` |
| `S-MARK` | unknown recovery | `crates/wizc/tests/holes.rs`, `crates/wizc/tests/resilience.rs` |
| `S-CONFORM` | conformance well-formedness | `crates/wizc/tests/traits.rs`, `crates/wizc/src/check/interfaces.rs`, `crates/wizc/tests/fixtures/embedded/programs/interfaces/a_try_converts_across_modules_and_import_aliases-01.wzi` |
| `S-BINDING` | native binding well-formedness | `crates/wizc/tests/foreign_spine.rs`, `crates/wizc/tests/native_binding.rs` |
| `S-COMPONENT` | component well-formedness and wrappers | `crates/wizc/tests/foreign_spine.rs`, `crates/wizc/tests/component.rs` |
| `S-ENTAIL` | interface bound entailment | `crates/wizc/tests/traits.rs`, `crates/wizc/src/check/interfaces.rs` |
| `S-DERIVE` | derived JSON conformances | `crates/wizc/tests/traits.rs`, `crates/wizc/tests/fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-14.wzi`, `crates/wizc/tests/fixtures/embedded/programs/json/a_part_without_an_encoding_is_named-15.wzi`, `crates/wizc/tests/fixtures/embedded/programs/json/a_program_without_std_json_derives_nothing-02.wzi` |
| `S-FREE` | lexical captures | `crates/wizc/tests/effects.rs`, `crates/wizc/tests/concurrency.rs` |
| `S-READS` | exclusivity reads | `crates/wizc/tests/check.rs` |
| `S-OVERLAP` | place overlap | `crates/wizc/tests/check.rs` |
| `S-CLEANUP-PLAN` | structural cleanup plans | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-14.wzi` |
| `P-PURE` | pure primitives | `crates/wizc/tests/float.rs`, `crates/wizc/tests/traits.rs`, `crates/wizc/tests/differential.rs`, `crates/wizc/tests/scalar_oracle.rs`, `crates/wizc/tests/stride.rs`, `crates/wizc/tests/fixtures/embedded/programs/scalar_oracle/fixed_width_values_move_like_int_on_every_backend-01.wzi` |
| `P-BYTES` | byte primitives and value semantics | `crates/wizc/tests/bytes.rs`, `crates/wizc/tests/fixtures/embedded/programs/bytes/bytes_mean_the_same_on_every_backend-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/bytes/a_write_separates_only_shared_storage-02.wzi`, `crates/wizc/tests/fixtures/embedded/programs/bytes/large_slices_are_windows_that_report_what_they_retain-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/bytes/out_of_range_bytes_trap_alike-02.wzi` |
| `P-DRIVER` | runtime-driver requests/replay, target-driver requests | `crates/wizrt/tests/driver.rs`, `crates/wizrt-target-witness/tests/driver.rs`, `crates/wizc/tests/determinism.rs`, `crates/wizc/tests/call_depth_children.rs`, `crates/wizc/tests/host_process.rs`, `crates/wizc/tests/host_matrix.rs`, `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/bytes/byte_files_round_trip_and_fail_like_text_files-02.wzi` |
| `P-CAP` | capability values, possession, denial and revocation | `crates/wizc/tests/capabilities.rs`, `crates/wizc/tests/capability_threats.rs`, `crates/wizc/tests/host_files.rs` |
| `P-NET` | sockets, listeners, scoped net grants and per-address admission | `crates/wizc/tests/host_net.rs`, `crates/wzi/tests/cli.rs`, `crates/wizc/tests/capabilities.rs` |
| `P-SECRET` | secret values, the secret draw and redaction | `crates/wizc/tests/secrets.rs`, `crates/wizc/tests/fixtures/embedded/programs/secrets/a_secret_is_minted_exposed_and_compared-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/secrets/the_twin_is_seeded_apart_from_random_and_the_scheduler-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/secrets/a_fault_report_leaves_secret_text_out-01.wzi` |
| `P-HOST` | guest host-result mapping | `crates/wizc/tests/host_process.rs`, `crates/wizc/tests/host_matrix.rs`, `crates/wizc/tests/determinism.rs`, `crates/wizc/tests/termination.rs`, `crates/wizc/tests/fixtures/embedded/programs/bytes/byte_files_round_trip_and_fail_like_text_files-01.wzi` |
| `P-NATIVE` | binding call: driver answer, contract checks, shape-table call | `crates/wizc/tests/native_binding.rs`, `crates/wizc/src/foreign/native/call.rs` |
| `P-COMPONENT` | component instantiation, calls and traps | `crates/wizc/tests/component.rs`, `crates/wizc/src/vm/exec/tests/component.rs` |
| `E-ROOT` | the entry and test-block root | `crates/wizc/tests/capabilities.rs`, `crates/wizc/tests/authority.rs` |
| `E-PROGRAM` | items/modules/generics | `crates/wizc/tests/project.rs`, `crates/wizc/tests/check.rs`, `crates/wizc/tests/imports.rs`, `crates/wizc/tests/fixtures/embedded/programs/imports/an_implicit_binding_answers_every_query_like_a_written_one-01.wzi` |
| `E-TYPE` | type elaboration | `crates/wizc/tests/check.rs`, `crates/wizc/tests/fixtures/embedded/programs/effects/stored_function_types_carry_their_rows-01.wzi` |
| `E-PATTERN` | pattern elaboration | `crates/wizc/tests/check.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/labeled_variants_agree-02.wzi` |
| `E-PLACE` | place/read/move elaboration | `crates/wizc/tests/in_place.rs`, `crates/wizc/tests/resources.rs`, `crates/wizc/tests/core_oracle.rs` |
| `E-EXPR` | expression elaboration | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/core_oracle.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/an_ordering_chain_evaluates_each_operand_once-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/vm/conditional_patterns_bind_only_when_they_match-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/vm/struct_updates_agree-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi` |
| `E-STMT` | statement elaboration | `crates/wizc/tests/run.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_while_let_drain_cleans_up_and_cancels_like_a_loop-01.wzi` |
| `E-SUGAR` | resolved surface sugar | `crates/wizc/tests/check.rs`, `crates/wizc/tests/vm.rs` |
| `E-REQUIRE` | requirement-call elaboration | `crates/wizc/tests/traits.rs` |
| `E-DERIVE` | derived codec elaboration | `crates/wizc/tests/traits.rs`, `crates/wizc/src/lower/derive/tests.rs`, `crates/wizc/tests/fixtures/embedded/programs/json/a_derived_codec_writes_one_encoding_and_reads_it_back-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/json/a_document_that_does_not_fit_is_refused_at_its_path-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/interfaces/a_serializer_and_decoder_conform_explicitly-03.wzi` |
| `R-CONTEXT` | evaluation contexts | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/core_oracle.rs` |
| `R-LOCAL` | local reductions | `crates/wizc/tests/run.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/core_oracle.rs`, `crates/wizc/src/vm/memory/oracle.rs` |
| `R-MAP` | map collision reduction and cleanup | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/resources/duplicate_map_keys_close_displaced_linear_values-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/resources/duplicate_map_key_cleanup_preserves_pending_values-01.wzi` |
| `R-CONTROL` | control transitions | `crates/wizc/tests/run.rs`, `crates/wizc/tests/range.rs`, `crates/wizc/tests/core_oracle.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_wildcard_abandons_what_it_discards_when_it_binds-01.wzi` |
| `R-CALL` | calls/writeback | `crates/wizc/tests/in_place.rs`, `crates/wizc/tests/differential.rs`, `crates/wizc/tests/core_oracle.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/tests/call_depth_defaults.rs`, `crates/wizc/tests/call_depth_artifact.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/two_phase_calls_agree-01.wzi` |
| `R-CONST` | constant forcing/cache | `crates/wizc/tests/const_stack.rs`, `crates/wizc/tests/call_depth_defaults.rs` |
| `R-CLEAN` | normal cleanup | `crates/wizc/tests/resources.rs`, `crates/wizc/src/vm/memory/oracle.rs`, `crates/wizc/tests/call_depth_defaults.rs`, `crates/wizc/tests/call_depth_children.rs` |
| `R-UNWIND` | re-entrant unwind | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/termination.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/tests/call_depth_children.rs` |
| `R-DROP` | explicit abandonment | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_wildcard_abandons_what_it_discards_when_it_binds-02.wzi`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_rest_pattern_abandons_the_resources_it_omits-01.wzi` |
| `R-SCHEDULE` | scheduler/fuel, strategy differential | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/determinism.rs`, `crates/wizc/tests/call_depth_children.rs`, `crates/wizc/tests/call_depth_portable.rs`, `crates/wizc/tests/guest_depth_boundaries.rs` |
| `R-SPAWN` | task creation | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/call_depth_children.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-11.wzi` |
| `R-JOIN` | task joining | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/traits/transfer_is_derived_structurally-05.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-13.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-15.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-17.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_join_after_its_scope_exits_fails-01.wzi` |
| `R-SCOPE` | structured scope | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/core_oracle/suspension.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/an_unjoined_task_result_closes_when_its_scope_exits-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_failing_scope_closes_its_unjoined_results_in_its_own_task-02.wzi` |
| `R-CHILD-FAIL` | child failure | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/resources.rs`, `crates/wizc/tests/call_depth_children.rs` |
| `R-SUPERVISE` | supervised domain | `crates/wizc/tests/supervise.rs` |
| `R-DOMAIN-FAIL` | domain failure as a value | `crates/wizc/tests/supervise.rs`, `crates/wizc/tests/backend_artifact_store.rs` |
| `R-RESTART` | restart policy | `crates/wizc/tests/supervise.rs` |
| `R-CANCEL` | cancellation/cleanup shield | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/resources.rs` |
| `R-DIRTY` | nested entry for foreign calls | `crates/wizc/tests/foreign_spine.rs`, `crates/wizc/src/vm/exec/tests/dirty.rs`, `crates/wizc/tests/native_binding.rs` |
| `R-CHANNEL` | channel creation | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-06.wzi` |
| `R-SEND` | channel send | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-05.wzi` |
| `R-RECEIVE` | channel receive | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-08.wzi` |
| `R-CLOSE-CHANNEL` | channel close | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-04.wzi`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-09.wzi` |
| `R-DEADLOCK` | all-blocked failure | `crates/wizc/tests/concurrency.rs` |
| `R-TERMINATE` | machine termination | `crates/wizc/tests/termination.rs`, `crates/wizc/tests/call_depth_oracle.rs` |
| `R-MAIN` | entry result | `crates/wizc/tests/termination.rs`, `crates/wzi/tests/cli.rs`, `crates/wizc/tests/call_depth_oracle.rs`, `crates/wizc/tests/call_depth_portable.rs` |

## Shipped surface coverage

The `core_law` test defines an exhaustive Rust match over every lowered enum. Adding a
variant therefore fails compilation until its stable key is mapped here, and each row
must name at least one rule of
[Core's total surface elaboration](core.md#4-total-surface-elaboration).

| Surface key | Rules | Fixtures |
| --- | --- | --- |
| `item.import` | `E-PROGRAM` | `crates/wizc/tests/project.rs`, `crates/wizc/tests/imports.rs` |
| `item.struct` | `E-PROGRAM`, `G-TYPE` | `crates/wizc/tests/check.rs` |
| `item.enum` | `E-PROGRAM`, `G-TYPE` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/fixtures/embedded/programs/check/a_labeled_variant_takes_the_struct_rules-01.wzi` |
| `item.function` | `E-PROGRAM`, `S-CLOSURE` | `crates/wizc/tests/run.rs` |
| `item.constant` | `E-PROGRAM`, `R-CONST` | `crates/wizc/tests/const_stack.rs` |
| `item.test` | `E-PROGRAM` | `crates/wizc/tests/run.rs` |
| `item.effect` | `E-PROGRAM`, `G-SUMMARY` | `crates/wizc/tests/effects.rs` |
| `item.interface` | `E-PROGRAM`, `S-CONFORM` | `crates/wizc/tests/traits.rs` |
| `item.conformance` | `E-PROGRAM`, `S-CONFORM`, `S-ENTAIL`, `E-REQUIRE` | `crates/wizc/tests/traits.rs` |
| `item.foreign` | `E-PROGRAM`, `S-BINDING`, `S-COMPONENT` | `crates/wizc/tests/foreign_spine.rs` |
| `expr.missing` | `E-EXPR`, `S-MARK` | `crates/wizc/tests/resilience.rs` |
| `expr.hole` | `E-EXPR`, `S-MARK` | `crates/wizc/tests/holes.rs` |
| `expr.break` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/run.rs`, `crates/wizc/tests/core_oracle.rs` |
| `expr.continue` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/run.rs`, `crates/wizc/tests/core_oracle.rs` |
| `expr.return` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/run.rs`, `crates/wizc/tests/core_oracle.rs` |
| `expr.int` | `E-EXPR`, `G-VALUE`, `P-PURE` | `crates/wizc/tests/run.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `expr.float` | `E-EXPR`, `P-PURE` | `crates/wizc/tests/float.rs`, `crates/wizc/tests/fixtures/embedded/programs/check/raw_float_literals_must_fit_their_width-01.wzi` |
| `expr.bool` | `E-EXPR`, `G-VALUE` | `crates/wizc/tests/run.rs` |
| `expr.string` | `E-EXPR`, `E-SUGAR` | `crates/wizc/tests/run.rs` |
| `expr.name` | `E-EXPR`, `R-LOCAL` | `crates/wizc/tests/run.rs` |
| `expr.field` | `E-EXPR`, `R-LOCAL` | `crates/wizc/tests/vm.rs` |
| `expr.method_call` | `E-EXPR`, `E-SUGAR`, `R-CALL` | `crates/wizc/tests/vm.rs` |
| `expr.call` | `E-EXPR`, `R-CALL` | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/core_oracle.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/struct_updates_agree-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/vm/labeled_variants_agree-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/vm/two_phase_calls_agree-01.wzi` |
| `expr.index` | `E-EXPR`, `R-LOCAL` | `crates/wizc/tests/vm.rs` |
| `expr.range` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/range.rs`, `crates/wizc/tests/core_oracle.rs` |
| `expr.unary` | `E-EXPR`, `P-PURE` | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `expr.binary` | `E-EXPR`, `P-PURE`, `R-CONTROL` | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `expr.chain` | `E-EXPR`, `P-PURE`, `R-CONTROL` | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/an_ordering_chain_evaluates_each_operand_once-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/native_agreement/an_ordering_chain_runs_natively_like_the_vm-01.wzi` |
| `expr.if` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/run.rs` |
| `expr.match` | `E-EXPR`, `R-CONTROL` | `crates/wizc/tests/vm.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/conditional_patterns_bind_only_when_they_match-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/native_agreement/conditional_patterns_run_natively_like_the_vm-01.wzi` |
| `expr.block` | `E-EXPR`, `R-CONTEXT` | `crates/wizc/tests/run.rs` |
| `expr.closure` | `E-EXPR`, `S-CLOSURE` | `crates/wizc/tests/effects.rs` |
| `expr.try` | `E-EXPR`, `E-SUGAR`, `R-CONTROL`, `E-REQUIRE` | `crates/wizc/tests/run.rs`, `crates/wizc/tests/fixtures/embedded/programs/interfaces/an_error_converts_through_the_prelude_interface-01.wzi` |
| `expr.spawn` | `E-EXPR`, `S-SPAWN`, `R-SPAWN` | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-10.wzi` |
| `expr.scope` | `E-EXPR`, `S-SCOPE`, `R-SCOPE` | `crates/wizc/tests/determinism.rs` |
| `expr.supervise` | `E-EXPR`, `S-SUPERVISE`, `R-SUPERVISE`, `R-DOMAIN-FAIL`, `R-RESTART` | `crates/wizc/tests/supervise.rs` |
| `expr.list` | `E-EXPR`, `G-VALUE` | `crates/wizc/tests/run.rs` |
| `expr.map` | `E-EXPR`, `G-VALUE`, `R-MAP` | `crates/wizc/tests/resources.rs` |
| `expr.tuple` | `E-EXPR`, `G-VALUE` | `crates/wizc/tests/run.rs` |
| `stmt.let` | `E-STMT`, `S-BIND` | `crates/wizc/tests/check.rs` |
| `stmt.assign` | `E-STMT`, `S-BIND` | `crates/wizc/tests/in_place.rs` |
| `stmt.expr` | `E-STMT`, `R-CONTEXT` | `crates/wizc/tests/run.rs` |
| `stmt.loop` | `E-STMT`, `S-CONTROL`, `R-CONTROL` | `crates/wizc/tests/vm.rs` |
| `stmt.assert` | `E-STMT`, `E-SUGAR` | `crates/wizc/tests/run.rs` |
| `stmt.rejected_function` | `E-STMT`, `S-MARK` | `crates/wizc/tests/resilience.rs` |
| `loop.iter` | `E-STMT`, `R-CONTROL` | `crates/wizc/tests/range.rs`, `crates/wizc/tests/stride.rs`, `crates/wizc/tests/core_oracle.rs` |
| `loop.while` | `E-STMT`, `S-CONTROL`, `R-CONTROL` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/vm.rs`, `crates/wizc/tests/core_oracle.rs` |
| `loop.infinite` | `E-STMT`, `S-CONTROL`, `R-CONTROL` | `crates/wizc/tests/vm.rs`, `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/a_while_let_drain_cleans_up_and_cancels_like_a_loop-01.wzi` |
| `pat.missing` | `E-PATTERN`, `S-MARK` | `crates/wizc/tests/resilience.rs` |
| `pat.wildcard` | `E-PATTERN`, `G-PATTERN`, `R-DROP` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/fixtures/embedded/programs/resources/a_wildcard_abandons_what_it_discards_when_it_binds-01.wzi` |
| `pat.path` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/labeled_variants_agree-02.wzi` |
| `pat.tuple` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs` |
| `pat.int` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `pat.bool` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs` |
| `pat.string` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs` |
| `pat.range` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `pat.or` | `E-PATTERN`, `G-PATTERN` | `crates/wizc/tests/check.rs` |
| `type.missing` | `E-TYPE`, `S-MARK` | `crates/wizc/tests/resilience.rs` |
| `type.path` | `E-TYPE`, `G-TYPE` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/scalar_oracle.rs` |
| `type.tuple` | `E-TYPE`, `G-TYPE` | `crates/wizc/tests/check.rs` |
| `type.optional` | `E-TYPE`, `E-SUGAR` | `crates/wizc/tests/check.rs` |
| `type.function` | `E-TYPE`, `G-TYPE`, `G-SUMMARY` | `crates/wizc/tests/effects.rs`, `crates/wizc/tests/fixtures/embedded/programs/effects/rows_are_ordered_by_inclusion-01.wzi` |

## Specified propositions

| Property | Evidence | Rules | Fixtures |
| --- | --- | --- | --- |
| `T1` | `specified` | `G-TYPE`, `G-TERM`, `G-SIGNAL`, `G-MACHINE`, `S-JUDGMENT`, `R-CONTEXT`, `R-LOCAL`, `R-CONTROL`, `R-CALL` | `crates/wizc/tests/differential.rs`, `crates/wizc/tests/vm.rs` |
| `T2` | `specified` | `G-SUMMARY`, `S-CALL`, `S-PRIMITIVE`, `S-MARK`, `P-DRIVER` | `crates/wizc/tests/effects.rs`, `crates/wizc/tests/authority.rs` |
| `T3` | `specified` | `G-VALUE`, `G-PLACE`, `R-CALL` | `crates/wizc/tests/memory.rs`, `crates/wizc/tests/in_place.rs`, `crates/wizc/src/vm/memory/oracle.rs` |
| `T4` | `specified` | `S-READS`, `S-OVERLAP`, `S-CALL`, `R-CALL` | `crates/wizc/tests/check.rs`, `crates/wizc/tests/resources.rs`, `crates/wizc/tests/fixtures/embedded/programs/vm/two_phase_calls_agree-01.wzi` |
| `T5` | `specified` | `S-TRAITS`, `S-SPAWN`, `R-SPAWN`, `R-JOIN`, `R-CHANNEL`, `R-SEND`, `R-RECEIVE`, `R-CLOSE-CHANNEL` | `crates/wizc/tests/concurrency.rs`, `crates/wizc/tests/traits.rs`, `crates/wizc/tests/fixtures/embedded/programs/concurrency/handoffs_follow_the_ownership_model-01.wzi`, `crates/wizc/tests/fixtures/embedded/programs/traits/transfer_is_derived_structurally-01.wzi` |
| `T6` | `specified` | `R-SCHEDULE` | `crates/wizc/tests/concurrency.rs` |
| `T7` | `specified` | `R-CALL`, `R-CLEAN`, `R-UNWIND`, `R-SCOPE`, `R-CHILD-FAIL`, `R-SUPERVISE`, `R-DOMAIN-FAIL`, `R-RESTART`, `R-CANCEL`, `R-TERMINATE`, `R-MAIN` | `crates/wizc/tests/resources.rs`, `crates/wizc/tests/termination.rs` |
