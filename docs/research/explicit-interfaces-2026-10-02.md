# Explicit interfaces, 2026-10-02

This is the implementation record for
[G-046](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
explicit interfaces under
[ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md): what each
delivery stage changed, the tests that hold it, the evidence class of each claim, and the
design choices ADR-0133 leaves open. It decides nothing: each choice it records awaits
[the owner's sitting](../../GOVERNANCE.md#proposals) and, under
[ADR-0122](../decisions/0122-the-freeze-covers-what-compiles.md), freezes with the first
program on `main` that compiles with it. ADR-0133 and
[spec chapter 10](../spec/10-traits.md) govern, and [STATUS.md](../../STATUS.md) owns what
holds today.

G-046 lands in stages, each reviewed on its own under
[ADR-0150](../decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md). Each
stage's section records what that stage changed, and a later section says what it
replaced.

## Stage 1a: the two words move into the lexer

ADR-0133 says the implementing record "moves them into the lexer with a diagnostic naming
that milestone". This stage does that and nothing that needs the checker.

- `interface` and `conform` are lexer keywords and appear in the keyword list of
  [spec chapter 1](../spec/01-lexical.md). A program that uses either as a name is refused
  with `keyword-name`, whose message names ADR-0133. `to`, the word between a conformance's
  type and its interface, stays an ordinary name. `implemented`, and `tested`:
  `a_reserved_spelling_names_its_record` in `crates/wizc/tests/traits.rs` runs two
  syntax-error fixtures and holds every diagnostic they draw to `keyword-name` naming
  ADR-0133. The first uses `interface` as a field, a parameter, a plain name, a member, a
  labelled argument, a labelled pattern and a type; the second uses `conform` as a
  function, a `let` binding, a plain name, a field, a labelled argument, a labelled
  pattern and a type. `crates/wizc/tests/vocabulary.rs` holds the lexer's keyword table
  equal to the spec's list, with `to` among the words it checks the lexer does not know.
- `rust_tests_do_not_embed_wizzy_programs` in `crates/wizc/tests/fixtures.rs`, which keeps
  Wizzy programs out of Rust test sources, recognises a program that starts with
  `interface` or `conform`, so the later stages' interface programs live in fixture files
  like every other program. `implemented`, and `tested` by
  `interface_and_conform_declarations_are_embedded_programs` in the same file.
- Both declarations parse into their own syntax nodes: an `interface` holds requirement
  signatures, which have no body, and a `conform` holds a target (a type path and its own
  parameters), the word `to`, the interface as a type, and ordinary function items.
  `implemented`, and `tested` by the parser unit tests
  `interface_and_conform_declarations_parse_and_wait_for_their_checker` (node shapes and a
  lossless tree) and `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`
  (a requirement with a body, a non-function member in either block, `pub` on a
  conformance and a missing `to` each give one diagnostic and keep the tree lossless).
- Until the checker gives them a meaning, both declarations are refused at parse time
  with `unchecked-interface`, which names G-046 and ADR-0133. `implemented`, and `tested`
  by the parser test above. They are therefore still reserved forms in the sense of
  [ADR-0122](../decisions/0122-the-freeze-covers-what-compiles.md). That no program
  compiles with one is `argued`, not tested: a syntax diagnostic stops compilation, and
  lowering skips item nodes it does not know, so it never sees one. Because the formatter
  refuses a file with syntax diagnostics, formatting the two declarations lands with the
  stage that moves this refusal into the checker.
- Every new code has an entry in the explanation catalogue that `wzi explain` reads.
  `tested`: the two parser tests above assert an entry for each new code they draw
  (`unchecked-interface`, `requirement-body`, `expected-requirement`,
  `expected-implementation` and `pub-conformance`).
- The `no-user-traits` refusal of `trait` names `interface` and `conform`, and its refusal
  of `impl` names `conform`, as the mechanism Wizzy has. Until the checker lands, every
  text that shows an interface also says that an `interface` or `conform` declaration is
  refused with `unchecked-interface`: both of those messages, the explanations of
  `no-user-traits`, `requirement-body`, `expected-requirement`, `expected-implementation`
  and `pub-conformance`, and spec chapters 1 and 10. `implemented`, and `tested` by
  `trait_and_impl_point_at_interfaces` and
  `explanations_that_show_an_interface_say_it_is_refused` in `crates/wizc/tests/traits.rs`,
  except the spec sentences, which no test holds. The `expected-item` message, which
  suggests the items a file can hold, leaves the two declarations out until then. The
  stage that lets a program compile with an interface removes the clause together with
  the code.
- An entry beginning with `interface` or `conform` is an item to the REPL: it is checked
  as a declaration rather than as a statement inside `main`, and it is not finished until
  its body closes. `implemented`, and `tested` in `crates/wizc/src/repl.rs` by
  `an_interface_or_conformance_entry_is_refused_as_a_declaration` (each entry is refused
  with `unchecked-interface` and leaves the session as it was) and
  `an_entry_ends_where_the_language_says_a_line_does`.

## Stage 1b: an AST for both declarations, and the refusal moves into the checker

This stage gives both declarations their place in the AST, reads every bound as a type,
and moves the refusal from the parser to the checker, so the declarations now parse
cleanly, lower, format and rename while a program that declares one still does not
compile.

- `Item::Interface` holds the name, the type parameters and the requirement signatures,
  and `Item::Conform` holds the target's path, its own parameters and the interface as a
  type. A conform block's functions follow it as ordinary `Item::Fn` items that name it
  (`FnDef::conformance`), each with its own source site, so every consumer of functions
  already handles them. `implemented`, and `tested` in `crates/wizc/src/lower.rs` by
  `interfaces_and_conformances_lower_to_their_items`,
  `a_requirement_with_a_refused_body_returns_nothing`, and the recovered-name tests
  `item_keywords_recover_as_names_without_becoming_modifiers` and
  `item_modifiers_are_recognized_only_before_the_declaration_keyword`; lowering both under
  an exact budget is `tested` by `interface_and_conformance_lowering_has_exact_boundaries`.
- A bound is parsed and lowered as a type, so `I: Iterator<Int>` and `T: shapes.Describe`
  have their shape; a missing bound is one `expected-type` that leaves the `>` or `+`
  after it in place. The checker reads a one-word bound as before and refuses any other
  bound with `unknown-trait`, saying interface bounds wait for G-046. `implemented`, and
  `tested` by `a_bound_is_written_as_a_type` and
  `an_interface_bound_waits_for_its_checker_and_a_missing_bound_is_silent`. A one-word
  bound costs what it did: the exact budgets of
  `generic_bound_resolution_owns_output_scratch_and_closed_members` (34 work and 448
  storage for `T: Ord`) are unchanged.
- The parser no longer refuses the declarations; registration refuses each interface and
  each conformance with `unchecked-interface` and registers nothing for either. Its
  message is the parser's with one clause added: the declaration's shape is reserved, not
  frozen (ADR-0122). The four parse messages that state a choice from the decisions
  section below (`requirement-body`, `expected-requirement`, `expected-implementation` and
  `pub-conformance`) are drawn only inside a declaration, and the checker runs on the
  recovered tree, so in `wzi check` and the session API each is reported beside that
  refusal and qualified by it. The REPL rejects an entry with syntax diagnostics before it
  checks, so there a malformed declaration showed its parse message alone (review 3,
  finding 1); stage 2 removes the refusal everywhere, which ends the difference.
  `implemented`, and `tested` for `wzi check` and the session API by
  `an_interface_or_conformance_is_refused_and_registers_nothing` in
  `crates/wizc/src/check/world/register/tests.rs` (exact budget, a unit under on work or
  storage, cancellation and panic at the last admission, none of which publishes) and by
  `the_checker_refuses_each_interface_and_conformance` in `crates/wizc/tests/traits.rs`,
  which runs the whole front end over two programs, finds no syntax diagnostic and one
  refusal per declaration ending with the clause, and asserts the code's explanation. The
  REPL test above still holds for a well-formed declaration, with the refusal coming from
  the checker. That no program compiles with one stays
  `argued`: a checker error stops compilation. In this stage a conformance's parameters
  are not yet in scope where the checker reads its functions, so a generic conformance
  draws further diagnostics beside the refusal; the checker stage puts them in scope.
- The naming check covers what each declaration declares: an interface's name
  (UpperCamel), its parameters, each requirement's name (snake_case) and parameters, and
  a conformance's parameters, but not its target, which is a type declared elsewhere.
  `tested` by `interface_and_conformance_names_are_checked_where_they_are_declared`.
- The formatter lays out both declarations: requirements one per line, a conformance's
  functions separated by blank lines as items are, and a requirement too long for the
  line keeping its parameters together and moving its `uses` clause to the next line.
  `tested` by `interface_declarations_format_idempotently` in `crates/wizc/tests/fmt.rs`
  over two programs in canonical form, formatting each twice and from a noisy layout; the
  fixture test holds both canonical.
- Rename treats an interface as an identity: its declaration, the bounds and conformance
  headers that name it in its module, the path of an import that brings it into another
  module, and a bound qualified by a module import. A bound that names a derived trait is
  never a type reference, so renaming a type that shares the trait's name leaves the
  bound alone, and a conformance's parameters are in scope in its functions. `tested` by
  four unit tests in `crates/wizc/src/api/rename.rs`:
  `an_interface_renames_with_its_bounds_and_conformances`,
  `an_interface_renames_across_the_modules_that_import_it`,
  `a_conformance_parameter_renames_with_its_uses_in_the_block` and
  `a_type_named_like_a_derived_trait_leaves_bounds_alone`. Two limits hold until the
  checker stage: a requirement and its implementations are not yet renamed together, and
  because the checker does not register interfaces yet, a rename that gives an interface
  the name of a type, or a type the name of an interface, is not refused until that stage
  reports the clash.
- Wizzy Core indexes the two new item keys, `item.interface` and `item.conformance`, under
  `E-PROGRAM`, which now says that the checker refuses both until G-046 gives them a
  meaning, so elaboration never meets one. No Core rule is added before the checker stage
  gives them one. `tested` by `every_lowered_surface_variant_is_indexed` in
  `crates/wizc/tests/core_law.rs`.
- The site's syntax grammar, `site/src/languages/wzi.tmLanguage.json`, highlights
  `interface` and `conform` as future keywords, beside the other claimed words, while every
  declaration is refused. `implemented`; no test reads the grammar's keyword groups.

Stage 2 replaced the refusal and the tests that held it; the next section says what took
their place.

## Stage 2: the checker

This stage gives both declarations their meaning in the checker. A program that declares
interfaces and conformances, and calls a conformance's functions on concrete types,
compiles and runs on the tree walker, the VM and the native tier. A program with an
interface bound is checked in full, calls through the bound included, and is then refused
with `unexecuted-bound`, because running it needs conformances passed to the code that
takes the bound, which the execution stage delivers.

- Registration records each interface with its requirements, and each conformance, as
  facts of the world beside the module's types. An interface shares the module's type
  namespace: an interface and a type with one name are `duplicate-name`, and an interface
  named like a derived trait is `reserved-interface-name` (decision 10). An import binds an
  interface by name, as it binds a type. A conformance's functions register as ordinary
  functions whose leading type parameters and derived bounds are the conformance's, and
  each records its conformance. `implemented`, and `tested` by
  `an_interface_and_a_conformance_register_with_their_function` (exact budget, a unit under
  on work or storage, cancellation and panic at the last admission, none of which
  publishes) and `an_interface_name_is_neither_a_trait_nor_a_type_already_declared` in
  `crates/wizc/src/check/world/register/tests.rs`, and by `an_interface_is_imported_by_name`
  in `crates/wizc/src/check/interfaces.rs`.
- Signature lowering reads each requirement with `Self` as the type parameter after the
  interface's own (`requirement-receiver`, `generic-requirement`, `requirement-default`),
  each conformance's header (the conforming type's head, `conformance-target`, the
  interface instance, `not-an-interface`, `unknown-trait`), and every interface bound,
  which joins the derived bounds as a witness on its parameter; an interface bound on a
  type's or an interface's own parameters is `interface-bound-place` (decision 11). A
  bound that names no derived trait is no longer read at registration, so the unit test
  `generic_bound_resolution_owns_output_scratch_and_closed_members` no longer builds a
  diagnostic batch, and its exact budgets drop by that batch's one unit of work (33 work
  and 448 storage for `T: Ord`); the resolution itself costs what it did. Each function of
  a `conform` block is matched to the requirement it is named for (`unknown-requirement`,
  `duplicate-implementation`, `missing-requirement`). `implemented`, and `tested` by the
  unit tests in `crates/wizc/src/check/interfaces.rs`.
- Once every module's signatures exist, a pass checks each conformance: ownership read
  literally (`foreign-conformance`, decision 9), one conformance per type and interface
  instance (`duplicate-conformance`, decision 7), and each implementation's signature
  against its requirement read for the conformance (`requirement-mismatch`, naming the
  requirement, decisions 12 and 13). A duplicate is reported in the module that imports
  the other's declarations, or, between modules that do not import each other, in module
  and source order, so a program that repeats a library's conformance is told so in its
  own module. `implemented`, and `tested` by `one_conformance_per_pair_per_package_graph`
  in `crates/wizc/tests/traits.rs` (two pairs of one type that differ in their interface
  argument run on every backend, and a repeated pair, by equal arguments or by arguments
  that could be equal, is refused in the importing module, naming `shapes`),
  `an_implementation_has_its_requirements_signature`, and the world-level unit tests in
  `crates/wizc/src/check/world/conformances/tests.rs` (entailment with an exact budget, a
  unit under and cancellation; overlap; signature matching; and the ownership rule).
  Because no standard interface exists before the execution stage adds the prelude's, the
  refusal of a standard type conformed to a standard interface is `tested` only over a
  world built for it, and `argued` for a program.
- Effect checking holds each implementation's inferred authority under its requirement's
  ceiling, where the conformance is declared (`ceiling-exceeded`). `tested` by
  `an_implementation_stays_under_its_requirements_ceiling`.
- Inference resolves a call on a bounded parameter, by dot and by name, to the bound's
  requirement as its nearest candidate, and records the requirement as the call's target;
  two bounds that require one name are `ambiguous-call` (decision 14). An interface bound
  is checked where the generic is used, like a derived bound (`missing-bound`). A call
  through a bound carries the requirement's ceiling as supplied authority and every
  behavior facet (decision 15). Hover and definition answer for such a call with the
  requirement. `implemented`, and `tested` by
  `a_call_on_a_bounded_parameter_reaches_the_requirement`,
  `two_bounds_that_require_one_name_are_ambiguous`,
  `an_interface_bound_is_checked_where_the_generic_is_used` and
  `a_call_through_a_bound_hovers_and_jumps_to_its_requirement`.
- Until the execution stage, every interface bound is refused with `unexecuted-bound`, so
  no backend meets a call through one, and Wizzy Core's `E-PROGRAM` says elaboration
  never does. `tested` by `interface_declarations_check_and_their_bounds_wait_for_execution`
  (each formatter program draws that refusal and nothing else).
- Rename treats a requirement and the functions that implement it as one name: renaming
  any of them renames the requirement, every implementation and every call that reaches
  one. `tested` by `a_requirement_renames_with_its_implementations_and_their_calls` in
  `crates/wizc/src/api/rename.rs`. The checker now reports an interface and a type that
  share a name, so a rename that would make them clash is refused, in either direction,
  `tested` by `an_interface_and_a_type_never_rename_into_one_name`.
- `unchecked-interface`, its explanation, and every interim caveat are gone: the two
  `no-user-traits` clauses, the five explanation sentences, and spec chapters 1 and 10.
  `expected-item` lists both declarations, the explanations no longer mark a rule as
  changeable, and the site grammar highlights `interface` and `conform` as keywords.
  Chapter 10 states the rules of this section as the law of the tree. `implemented`, and
  `tested` by `trait_and_impl_point_at_interfaces`, `every_interface_code_is_explained`
  (an explanation for each code the interface checker draws, none of which mentions the
  removed refusal) and the REPL test
  `an_interface_and_a_conformance_entry_join_the_session`.
- Two conformances of one type to interfaces that require one name declare two functions
  of that name whose first parameters are the same type, so in one module they collide as
  overloads (`duplicate-name`). This follows from implementations being ordinary
  functions and is ADR-0020's revisit trigger, not a new rule; two such conformances live
  in different modules.

## Stage 3: execution

This stage runs calls through interface bounds on the tree walker, the VM and the native
tier, adds the prelude's error-conversion interface, and makes the eight crucibles of
ADR-0133 tests. `unexecuted-bound` is gone: a program with interface bounds compiles and
runs.

- A function with interface bounds takes one **dictionary** per bound after its
  parameters, in bound order, and a caller passes them after its arguments. A dictionary
  is a tuple of a conformance's index followed by the dictionaries for that conformance's
  own interface bounds, so `Pair<Pair<Point>>` meets `Describe` with
  `(pair, (pair, (point)))`. The checker reserves the dictionary slots right after the
  parameters, so the frame layout is one for every backend. A closure written in such a
  function carries the function's dictionaries as its first captures, through the
  checker's ordinary capture rules, so a call in a closure, however deeply nested, reads
  dictionary `i` as capture `i`. At the end of each body's check, the checker records for
  each call to a bounded function how its types meet each bound, as entailment evidence
  in preorder (`ModuleTables.dictionaries`), and a backend builds the dictionaries from it
  without deciding anything. ADR-0133 says interface-bounded generics add no
  representation, and no value gains one: a dictionary is a hidden argument of a call, the
  way of reaching the implementation that `E-REQUIRE` leaves to the backends.
  `implemented`, and `tested` by
  `a_call_records_how_each_bound_is_met` in `crates/wizc/src/check/interfaces.rs` and by
  `dictionaries_are_settled_within_the_checks_budget` (the measured budget exactly, a unit
  under on work or storage, and a cancelled request).
- A call through a bound is an **ordinary static call** of the implementation the
  dictionary's conformance supplies, with the dictionaries for that conformance's own
  bounds after the arguments. The tree walker looks the conformance up by its index; the
  VM compares the index with each conformance of the interface in turn and calls the
  matching implementation. So an `inout` receiver is written back, the call-depth limit
  counts the call, and a trace names the implementation, exactly as for any call, and
  neither backend needs a new instruction or a function value. The VM's comparison is
  linear: after loading the dictionary and projecting its index, a call runs three
  instructions (`Int`, `Eq`, `JumpIfFalse`) for each conformance it compares and none for
  the last, so a call that reaches the k-th of the interface's N conformances, in
  declaration order, runs 3 min(k, N - 1) dispatch instructions. A table jump would make
  it constant, and nothing in the crucibles needs one. `implemented`, and `tested` by every
  crucible below and by `a_call_through_a_bound_meets_the_depth_limit_like_any_call` in
  `crates/wizc/tests/traits.rs`, where the tree walker, the VM and the native tier fail
  the same way at the first call through a bound that would go one frame too deep, with
  the same output and a trace of the same frames, each named by the function it runs. At
  a limit of five the refused call is made inside an implementation reached through a
  bound, and the trace shows that implementation's frame (`describe`) beneath it.
- The native tier runs the VM's code, so a call through a bound reaches it as compares, a
  tuple projection and a static call, which it compiles or, region by region, hands back
  to the VM as it does for any code. Counted with the tier on, in one Windows run of each
  of the nine programs: the dispatch program started 4 native regions with 3 returns to
  the VM, the middleware crucible 6 and 6, the error-conversion crucible 3 and 3, and the
  six other crucibles none, so for those six the tier's agreement is the VM's. That the
  tier agrees with the tree walker and the VM is `tested` on every crucible; the counts
  are a measurement of that one run. A result register whose
  scalar kind differs between implementations takes each implementation's result through
  a register of its own kind before the shared one, the fix for a native mismatch the
  first run of `an_interface_bound_dispatches_on_every_backend` caught (`0` for `12`).
- A function with an interface bound is called, never passed as a value
  (`bounded-fn-value`, decision 16), by its own name or a module's. The same check now
  refuses a module-qualified function with an `inout` parameter as a value, which the
  unqualified rule of [chapter 5](../spec/05-functions.md) always meant and the qualified
  path did not check. `tested` by `a_function_with_a_bound_is_called_not_passed`.
- A bound's type argument that nothing settles is `cannot-infer` at the call
  (decision 17), and an entailment question about a type that still holds an unsettled
  part is unknown rather than missing, so no `missing-bound` names an error type.
  `tested` by `a_bound_whose_type_nothing_settles_cannot_be_inferred`.
- The prelude declares `ConvertsTo<Target>` with `fn convert(error: Self) -> Target`
  (decision 8), and the generated [prelude inventory](../spec/prelude-inventory.md) lists
  prelude interfaces. `try` converting through it is G-057, not G-046. A standard type
  conformed to the prelude's interface is now refused in a program, not only over a world
  built for it (`foreign-conformance`, `tested` by
  `a_conformance_lives_with_the_type_or_the_interface`).
- The eight crucibles are tests in `crates/wizc/tests/traits.rs` over the fixtures in
  `crates/wizc/tests/fixtures/embedded/programs/interfaces/`; each clean program runs on
  the tree walker, the VM and the native tier with its output asserted, and each refusal
  asserts its code and message:
  `a_serializer_and_decoder_conform_explicitly` (a list serializes when its elements do;
  a function with the requirement's shape is no conformance, `missing-bound`),
  `a_logger_sink_keeps_its_authority_ceiling` (a sink that writes files,
  `ceiling-exceeded`), `a_database_driver_is_swapped_by_conformance` (two drivers changed
  through `inout`, across modules; a substitute with another error type,
  `requirement-mismatch`), `an_iterator_is_a_conformance_not_a_privilege` (`next` that
  cannot advance its caller's state, `requirement-mismatch`),
  `an_error_converts_through_the_prelude_interface` (a conversion that prints,
  `ceiling-exceeded`), `http_middleware_composes_through_an_interface` (layers composed by
  a conditional conformance with hooks before and after the handler, decision 12; a layer
  that keeps the handler it was lent, `requirement-mismatch`),
  `a_mock_conforms_beside_the_real_implementation` (its `test` block passes on the tree
  walker and the VM; a mock that names its function differently, `unknown-requirement`
  and `missing-requirement`) and `a_conditional_generic_conformance_needs_its_bound`
  (nested pairs; a pair of a type that does not conform, `missing-bound`).
  `an_interface_bound_dispatches_on_every_backend` covers calls by dot, by name and with a
  label, a bound passed on, polymorphic recursion, closures stored and not, an `inout`
  receiver, an interface with an argument, written type arguments and a requirement that
  returns `Self`; its refusal is `bounded-fn-value`. `the_formatter_programs_check_and_run`
  runs the first formatter program, whose call through a bound sits in a closure.
- [Wizzy Core](../formal/core.md) gains interfaces and conformances in `G-PROGRAM`,
  `S-CONFORM` and `S-ENTAIL`, and `E-REQUIRE`, which elaborates a call through a bound in
  a closed instance to a direct call of the conformance's function, with
  [index](../formal/core-index.md) rows (G-120). `specified`, with the crucibles as
  conformance evidence.
- The exact numbers of four tests move, each by the one table this stage adds to a
  module's tables: an empty map retires for one unit of work and charges one while its
  retirement is computed, and the table's storage owner charges one. So
  `MODULE_TABLE_RETIREMENT_WORK` goes from 24 to 25 with
  `table_retirement_counts_owned_payloads_without_scanning_text`
  (24, 27 and 29 to 25, 28 and 30); `temporary_checked_retirement_matches_every_owned_field`
  and `temporary_checked_retirement_is_exact_and_one_under` move the module-table formula
  from (25, 25, 0) to (26, 26, 0), the field sums from 46 and 49 to 47 and 50, and the
  fixture from 1,716 to 1,718 work; and
  `table_storage_tracks_every_linear_map_owner_and_settlement` moves from 20 to 21 work.

## The corpus example

`examples/v0.3/interfaces.wzi` shows the surface the way the corpus shows each feature:
two interfaces, one with an argument and an `inout` requirement; a struct, a built-in type
and a generic pair conformed, the pair only when its elements conform; calls through a
bound by dot, from a closure and with an `inout` receiver; and an error converted through
the prelude's `ConvertsTo`. It runs to its golden output on the tree walker
(`v03_examples_run_to_golden_output` in `crates/wizc/tests/run.rs`), the corpus
agreement test runs it on the VM and the native tier, its test block passes, and it is
in canonical form and effect-honest. `tested`.

Two spellings in it read worse than they should; the example keeps them, as an example
is a design test. The iterator's total is a `loop` around a `match` whose arm needs braces
for `sum += n`, where ADR-0133's sketch writes `while let Some(n) = items.next() { sum += n }`;
`while let` is accepted by
[ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md) for M1 and
is not in the language yet. And a conversion is the helper `lift`, because `try` converts
through `ConvertsTo` only under G-057.

## Corrections after review

A review of stages 2 and 3 ran small programs on every backend. It found programs the
checker accepted and should have refused, and failure boundaries tested only on success.
The corrections below landed after the corpus example; decisions 18 and 19 are new.

- A requirement lends a parameter for the call only when it types it as a function
  (decision 12). Before, it lent every parameter, so a closure passed through a bound for
  an interface parameter (`handler: Handler`) was lent while a generic implementation
  (`handler: H`) stored it, and the closure went on writing a variable of a frame that had
  returned. Now that closure is held to the escaping rules, as when the function is called
  directly, and an implementation is held to its requirement's own lending, so one whose
  conformance makes `Handler` a concrete function type may capture its handler in a
  closure of its own. `tested` by
  `a_parameter_is_lent_only_when_the_requirement_types_it_as_a_function` and, for the
  implementation's half, by
  `a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it`, which runs that
  program on every backend; with the implementation held to a lending as before, it is
  `requirement-mismatch`.
- A resource's `close` takes no interface bound (`bounded-close`, decision 18). Before,
  cleanup called a bounded `close` with no dictionaries and stopped the host. `tested` by
  `a_resource_close_takes_no_interface_bound`, for a `close` with a bound of its own and
  for one whose conformance gives it one. Chapters 10 and 12 state the rule, chapter 12
  beside its rule that every resource has one `close`.
- A type that holds `Never` is settled, so a bound it must meet and no conformance meets is
  `missing-bound`. Before, entailment left it unknown, the call kept no dictionary, and
  `show(panic)` stopped the host. `tested` by
  `a_bound_met_by_a_type_that_holds_never_is_missing`. The tree walker also asserts,
  wherever it enters a named function, that it passes one dictionary per interface bound;
  and the host entries of the tree walker and the VM, which the native tier enters through
  too, refuse a function with an interface bound (`tested` by
  `the_host_enters_no_function_with_an_interface_bound` and
  `the_vms_host_entry_refuses_a_function_with_an_interface_bound`). On the tree walker a
  route the checker misses therefore fails where the function is entered. On the VM and
  the native tier only the host entry is guarded, and any other such route fails at their
  own invariants: when the program compiles, that a named call supplies every parameter,
  or inside the body, that the checker guarantees definite assignment.
- A conformance declares exactly its type's own parameters, so `conform Int<T> to Describe`
  is `conformance-target`. Before, it stopped the checker, or stood in one module beside a
  conformance of the same pair in another. `tested` by
  `a_conformance_declares_exactly_its_types_own_parameters`.
- Whether a type conforms no longer depends on the module that asks: a conformance's
  derived bounds are judged where the conformance is declared (decision 19), and
  entailment takes no asking module. Before, `Box<Token>`, for an opaque `Token`,
  conformed in `Token`'s module and not in the next. `tested` by
  `whether_a_type_conforms_is_one_answer_in_every_module`, which asks from both.
- Inside a bounded function, a call by a requirement's name reaches the requirement only
  with an argument the requirement could dispatch on, so `describe()` calls an ordinary
  `describe` there as anywhere; an imported interface takes no derived trait's name
  (decision 10); and a repeated requirement name is `duplicate-name`. `tested` by
  `a_call_with_nothing_to_dispatch_on_resolves_by_name_as_anywhere`,
  `an_imported_interface_takes_no_derived_trait_name` and
  `an_interface_requires_each_name_once`.
- The new failure boundaries are tested on the abnormal exit. The conformance pass joins
  the late world boundaries, with exact and one-under bills on work, storage and
  diagnostics and an error, a cancellation and a panic at its final poll, and signature
  lowering's case there now lowers an interface and a conformance. Entailment has a row a
  unit under on storage beside work, and an error, a cancellation and a panic at each of
  its polls. The check of a bounded body, the settlement of its calls' dictionaries among
  it, has an exact bill, a unit under on work and on storage, and an error, a cancellation
  and a panic at every admission and poll, after which nothing more is charged
  (`a_bounded_body_check_stops_cleanly_at_every_admission_and_poll`); the conformance pass
  and the lowering of refused bounds are swept the same way
  (`the_conformance_pass_stops_cleanly_at_every_admission_and_poll`,
  `lowering_refused_bounds_stops_cleanly_at_every_admission_and_poll`). The sweeps found
  the conformance lookup and an implementation's mismatch report charging for retiring
  their temporaries after a stop, and three more places of this work had the same shape:
  dictionary settlement, the signature match and the report of a refused bound. Each now
  returns the stop first, as the rest of the checker does, and each of the five, put
  back, fails its sweep. `tested`.
- The corpus agreement tests in `crates/wizc/tests/vm.rs` cover `examples/v0.3`, so the
  example's VM output is held to the tree walker's, which its golden holds. `tested`.
- The stage 3 section's dispatch cost, native counts and trace evidence are corrected in
  place.

## What later work delivers

G-046's stages are complete. `try` converting a propagated error through `ConvertsTo`,
with the ownership reading it needs (decision 9), is G-057's.

## Decisions ADR-0133 leaves open

> **Disposition, 2026-10-07.** The three-stream implementation and integration
> authorization covers the candidate forms below. Independent checker, backend and
> authority reviews found no contradiction with accepted language law; the checker
> retirement findings are assigned to the compiler stream before publication.
> Accepted forms in decisions 1, 4, 6, 7, 8, 9, 12, 14, 15 and 19 are retained for the
> integrated implementation. The other decisions describe current refusals and do not
> freeze a future extension. This resolves the pending disposition below; G-046 itself
> is not declared held. G-057 still owns implicit error conversion and its ownership rule.
>
> Decision 12's authority-free restriction describes a bare stored function under the
> current function-type rules; it does not prohibit the stored effect rows G-047 accepts.
> The compiler's hidden witness parameters and captures are execution metadata. They
> do not add fields to ordinary values or change their value semantics.

ADR-0133 fixes the mechanism and says every spelling in its sketch is reserved, not
frozen. Where it is silent, the implementation has to choose. Each choice below awaits
**the owner's sitting**. Under ADR-0122 what freezes is what compiles: the first time a
program on `main` compiles with a form, the form's spelling and meaning freeze together. A
refusal does not freeze, because a program rejected today that compiles tomorrow is not a
break. So each status below names the accepted part that freezes, and when, and the
refusals that stay open: stage 2 freezes the declaration forms, `interface` and `conform`
with their parts, and stage 3 the bound spelling and calls through it. The owner's
sitting takes up each accepted part before its stage merges.

1. **A requirement names its receiver as an ordinary parameter of type `Self`:**
   `fn next(items: inout Self) -> Option<Item>`. `Self` names the conforming type, and
   only inside an interface.
   - Reason: an implementation is an ordinary function whose first parameter is the
     conforming type (`fn next(counter: inout Countdown) -> Option<Int>`), so a
     requirement spelled the same way, with `Self` in place of the type, is that
     signature before a conformance fills it in. Wizzy's parameter grammar is
     `name: inout Type`, and the sketch's `fn next(inout self)` does not parse as Wizzy.
   - Refused: a `self` receiver with a grammar of its own, which would give one construct
     a parameter form no ordinary function has; and adding `Self` to the reserved type
     names, which the query layer would then offer in every module, where it means
     nothing.
   - Status: its accepted form, the receiver written `name: Self` or `name: inout Self`
     with `Self` naming the conforming type only inside an interface, freezes when stage 2
     reaches `main`. The refusal of any other first parameter (`requirement-receiver`,
     `tested` by `a_requirement_takes_the_conforming_type_first`) stays open.
2. **A requirement has no default body and no type parameters of its own.**
   - Reason: ADR-0133 makes requirements signatures that each conformance supplies, so
     what a conforming type does is written in its own conformance. The interface's own
     parameters (`interface Decode<T>`) do the work a requirement's would, supplied once
     by each conformance and bound. A requirement with its own type parameters would need
     an implementation that stays generic after the conformance is chosen, with type
     arguments, and the conformances they bring, chosen again at every call through the
     bound.
   - Refused: default bodies, under which a conforming type's behavior could come from
     the interface rather than its conformance; and requirement-level type parameters,
     which would need generic function values Wizzy does not have.
   - Status: only refusals, which stay open after the merge: a body
     (`requirement-body`, `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`), and type
     parameters (`generic-requirement`) and defaults (`requirement-default`), `tested` by
     `a_requirement_has_no_type_parameters_or_defaults`.
3. **An interface holds requirements only: no type or constant members.**
   - Reason: ADR-0133 defines an interface as a named set of function requirements. A
     type or constant member would be a second kind of member with its own resolution
     and coherence rules, and no crucible needs one: the iterator states its item type
     as an interface argument, `Iterator<Item>`.
   - Refused: associated types and constants, in the manner of Rust's `type Item`, which
     would make an iterator's item a projection from the conforming type instead of an
     argument its conformance states.
   - Status: a refusal, which stays open after the merge (`expected-requirement`,
     `tested` by `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`).
4. **A conformance has no visibility, and the functions in it keep their own.**
   - Reason: ADR-0133 makes the answer to whether a type meets an interface the same in
     every module that can ask, so a conformance cannot be private, and `pub` on it would
     mark nothing. Its functions are ordinary functions, so each takes `pub` like any
     function, and an `interface` takes `pub` like any other item.
   - Refused: requiring `pub` on a conformance, a marker with no effect; and a private
     conformance, which would make the answer depend on the module asking, the accidental
     conformance ADR-0133 rejects.
   - Status: its accepted part, a conformance that holds in every module while its
     functions keep their own visibility, freezes when stage 2 reaches `main`. The refusal
     of `pub conform` (`pub-conformance`, `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`) stays open.
5. **A `conform` block holds only the functions that implement its requirements.**
   - Reason: ADR-0133 says a conformance only asserts that its functions meet the
     interface, so a function in the block that meets no requirement would read as part
     of the conformance while asserting nothing. A helper the implementations share is an
     ordinary function at the top level of the module.
   - Refused: helpers inside the block.
   - Status: only refusals, which stay open after the merge: a member that is not a
     function (`expected-implementation`, `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`), and a function
     that implements no requirement (`unknown-requirement`, `tested` by
     `a_block_supplies_each_requirement_once`).
6. **The `conform` target declares its own parameters.** The target is a named type
   followed by exactly its own type parameters, in order, each with the bounds the
   conformance needs: `conform Pair<T: Describe> to Describe`. So
   `conform List<Int> to Describe` names a parameter `Int`; it does not conform the one
   instantiation `List<Int>`.
   - Reason: whether two conformances collide is then a question about one type
     constructor and one interface instance, answered without a rule for which of two
     overlapping conformances is more specific, and the parameters are declared where the
     block's functions use them. A tuple or function type has no name to head a
     conformance; a struct names the shape.
   - Refused: conforming one instantiation, which needs overlap and specialization rules;
     and a separate parameter list on `conform` (`conform<T> Pair<T> to Describe`), a
     second place to declare parameters.
   - Status: its accepted form, a header naming the type and then exactly its own
     parameters, the conformance covering the type for every argument (`tested` by
     `interface_and_conform_declarations_parse_into_their_own_nodes`), freezes when stage 2
     reaches `main`. The refusals stay open: a parameter named like a type
     (`conformance-target`, `tested` by `a_conformance_names_its_types_own_parameters`),
     and a parameter count that is not the type's (`conformance-target`, `tested` by
     `a_conformance_declares_exactly_its_types_own_parameters`).
7. **One conformance per head and interface instance.** Interface arguments distinguish
   pairs: `conform ParseFailure to ConvertsTo<AppError>` and
   `conform ParseFailure to ConvertsTo<CliError>` are two pairs. Two conformances whose
   arguments could be equal, such as `conform Box<T> to ConvertsTo<T>` beside
   `conform Box<T> to ConvertsTo<Int>`, are one pair, and the second is refused.
   - Reason: ADR-0133 requires exactly one conformance per type and interface pair without
     saying whether an interface's arguments are part of it. Error conversion needs one
     error type to convert to several targets, so the arguments count, and treating
     arguments that could be equal as one pair keeps every answer unique without a rule
     for which conformance is more specific.
   - Refused: one conformance per interface name whatever its arguments, under which an
     error type could convert to one target only; and overlapping conformances ranked by
     specificity, which makes the answer depend on the ranking.
   - Status: its accepted part, interface arguments telling pairs apart, freezes when
     stage 2 reaches `main`. The refusal of a second conformance of one pair
     (`duplicate-conformance`, `tested` by `one_conformance_per_pair_per_package_graph`)
     stays open.
8. **The prelude's error-conversion interface is `ConvertsTo<Target>`, and its one
   requirement is `convert`:** `pub interface ConvertsTo<Target>` with
   `fn convert(error: Self) -> Target` and no `uses` clause, so it is authority-free as
   ADR-0133 requires.
   - Reason: a bound reads as the claim it makes, `E: ConvertsTo<AppError>`, and the name
     says which way the conversion runs; `error.convert()` is the call a reader sees. One
     interface states one relation.
   - Refused: a `From` and `Into` pair, two interfaces for one relation joined by a
     blanket conformance, which a target that must be a named type does not allow; and a
     name with no direction, such as `Convert<T>`, which leaves the reader to guess
     whether `T` is the source or the target.
   - Status: compiles from stage 3, which adds it to the prelude (`tested` by
     `an_error_converts_through_the_prelude_interface`). The names freeze when stage 3
     reaches `main`; `try` uses the interface under G-057, not G-046.
9. **Ownership is ADR-0133's rule read literally.** A conformance is accepted only where
   the program declares the conforming type or the interface. Every module of one program
   counts as one package until G-073 delivers packages, and a standard type conformed to
   a standard interface is refused.
   - Reason: it is the rule ADR-0133 states, so G-046 implements it as written.
   - The reading `try` needs: `conform fs.Error to ConvertsTo<AppError>` converts a
     standard error into the program's own, and the literal rule refuses it, because
     `fs.Error` and `ConvertsTo` are both standard. The recommendation for G-057's record
     is to count a program-declared type among the interface's arguments as ownership, as
     Rust's orphan rule does: only the package that declares `AppError` can write that
     conformance, so every pair stays unique.
   - Refused: widening the rule inside G-046, which would decide G-057's question before
     its crucible is written; and a compiler-owned table of conversions, which ADR-0133
     rejects.
   - Status: its accepted part, a program conforming any of its own types to any
     interface and any type to its own interfaces, freezes when stage 2 reaches `main`.
     The refusal of a conformance between a standard type and a standard interface
     (`foreign-conformance`, `tested` by
     `a_conformance_lives_with_the_type_or_the_interface`) stays open, and the wider
     reading waits on G-057, not on G-046.
10. **An interface never takes a derived trait's name** (`Show`, `Eq`, `Ord`, `Hash`,
    `Data` or `Copy`).
    - Reason: a bound names a derived trait or an interface, so an interface named `Ord`
      would make `T: Ord` mean the interface in its module and the trait in the next.
      Refusing the name keeps every bound that names a trait meaning the trait, as a type
      may not take a built-in type's name.
    - Refused: an interface that shadows a trait in the bounds of its own module, the
      scope-dependent reading ADR-0133 rejects for conformance; and a separate syntax for
      interface bounds, a second generic syntax beside bounds.
    - Status: a refusal, which stays open after the merge, for an interface declared
      or imported under a trait's name (`reserved-interface-name`, `tested` by
      `an_interface_takes_no_derived_trait_name` and
      `an_imported_interface_takes_no_derived_trait_name`).
11. **Interface bounds go on the type parameters of a function or a conformance only.**
    - Reason: only a call goes through an interface bound. The parameters of a struct, an
      enum or an interface take derived bounds, which say what a value may hold; an
      interface bound there would be checked wherever the type is written and used by no
      code.
    - Refused: interface bounds on a type's own parameters, checked where the type is
      written with nothing to call through them.
    - Status: a refusal, which stays open after the merge (`interface-bound-place`,
      `tested` by `an_interface_bound_goes_where_a_call_can_go_through_it`).
12. **A function-typed requirement parameter is lent for the call.**
    - Reason: a caller through a bound cannot see which implementation runs, so the
      requirement fixes whether a callback may be kept. Lending it lets the caller pass a
      closure that captures its own variables, as every non-escaping parameter allows
      ([chapter 5](../spec/05-functions.md)).
    - Refused: an escaping requirement parameter, which would make every caller's closure
      capture copies and stay authority-free; and an escape status read from each
      implementation, which a caller through a bound cannot see.
    - Consequence: an implementation that captures the callback in a closure of its own,
      as an onion middleware captures `next`, is refused (`requirement-mismatch`). The
      HTTP middleware crucible composes with hooks that run before and after the handler.
    - Status: only a parameter the requirement types as a function is lent. One of any
      other type is not, even an interface parameter a bound makes a function type, so a
      closure passed for it is held to the escaping rules and an implementation may keep
      it under chapter 5's effect rules (`tested` by
      `an_implementation_has_its_requirements_signature`,
      `a_parameter_is_lent_only_when_the_requirement_types_it_as_a_function` and
      `a_concrete_handler_is_kept_where_its_requirement_does_not_lend_it`). The lending
      binds callers from stage 3, when a call through a bound first compiles, and freezes
      when stage 3 reaches `main`.
13. **An implementation has exactly its requirement's signature**: the same parameter
    names after the receiver, no defaults, and no type parameters of its own, the
    conformance's parameters leading its own.
    - Reason: a call through a bound uses the requirement's signature and a call on a
      concrete type uses the implementation's, so the two agree on labels and arguments.
      Once a conformance is chosen, its implementation is one function, whose type
      parameters are the conformance's.
    - Refused: matching by position alone, under which a label could name different
      parameters through a bound and on a concrete type; and defaults that a concrete call
      may omit and a call through a bound may not.
    - Status: a refusal, which stays open after the merge (`requirement-mismatch`,
      `tested` by `an_implementation_has_its_requirements_signature`).
14. **On a bounded parameter, the bound's requirements are the nearest candidates for a
    call by dot and by name**, and two bounds that require one name are ambiguous.
    - Reason: ADR-0133 keeps one dispatch path, UFCS, under which `x.f()` is `f(x)`. A
      type parameter has no module of its own, so its bounds are where its functions come
      from.
    - Refused: a call qualified by the interface (`Describe.describe(x)`), a second call
      syntax; and choosing between two bounds' requirements by the order they are written.
    - Status: its accepted part, a call by dot or by name on a bounded parameter reaching
      the bound's requirement, freezes when stage 3 reaches `main` (`tested` by
      `a_call_on_a_bounded_parameter_reaches_the_requirement`,
      `a_call_with_nothing_to_dispatch_on_resolves_by_name_as_anywhere` and
      `an_interface_bound_dispatches_on_every_backend`). The ambiguity refusal (`tested` by
      `two_bounds_that_require_one_name_are_ambiguous`) stays open.
15. **A call through a bound carries its requirement's ceiling as authority, supplied by
    the caller's type argument, and every behavior facet.**
    - Reason: the implementation the call reaches is chosen by the caller's type argument,
      so the ceiling is all the caller can rely on, and a `uses` clause says nothing about
      behavior facets, so the call takes all of them.
    - Refused: tracking each conformance's facets to the call, which a generic body cannot
      see; and a facet clause on requirements, a declaration ADR-0133 does not have.
    - Status: its accepted part, the call's summary, freezes when stage 3 reaches `main`
      (`tested` by `a_logger_sink_keeps_its_authority_ceiling`, whose generic `log_all`
      declares the ceiling it calls through).
16. **A function with an interface bound is called and never passed as a value**
    (`bounded-fn-value`), by its own name or a module's.
    - Reason: each call passes the conformances its type arguments meet the bound with,
      chosen where the call is written, and a function type such as
      `fn(Point) -> String` has no place to carry them, as it has none for an `inout`
      write-back ([chapter 5](../spec/05-functions.md)). A closure that makes the call is
      a value, so `values.map(fn(v) { describe(v) })` says what `values.map(describe)`
      would.
    - Refused: function values that capture the conformances chosen where they are taken,
      a second kind of function value with a representation of its own; and dropping the
      bound from the value's type, after which no call could reach an implementation.
    - Status: a refusal, which stays open after the merge (`tested` by
      `a_function_with_a_bound_is_called_not_passed` and by the refusal of
      `an_interface_bound_dispatches_on_every_backend`).
17. **A bound's type argument is settled where the call is written.** A call to a bounded
    function whose bound names a type nothing in the program settles is `cannot-infer`;
    written type arguments settle it.
    - Reason: the call passes the conformance its type argument meets the bound with, so
      the argument must be known there. A derived bound never needed this, because no
      derived trait passes anything at run time.
    - Refused: choosing a conformance by default when the type is unsettled, such as the
      only conformance of the interface, under which adding a conformance anywhere would
      change what an existing call does.
    - Status: a refusal, which stays open after the merge (`tested` by
      `a_bound_whose_type_nothing_settles_cannot_be_inferred`).
18. **A resource's `close` takes no interface bound** (`bounded-close`).
    - Reason: cleanup runs `close` at a scope's end, on every exit and while a panic
      unwinds ([chapter 12](../spec/12-resources.md)), where no call is written to choose
      the conformances a bound asks for; and it closes a resource held in a list or a map
      from the value alone, which carries no type arguments to choose them from.
    - Refused: cleanup that carries each closed value's conformances, chosen where its
      owner's type is known, which every cleanup path on every backend would have to thread
      through a generic owner's own bounds; and letting only an explicit call run a
      bounded `close`, which would leave every implicit exit, a panic's among them, with
      no `close` to run.
    - Status: a refusal, which stays open after the merge (`tested` by
      `a_resource_close_takes_no_interface_bound`), so a later design may accept a bounded
      `close` without a break.
19. **A conformance's derived bounds are judged where the conformance is declared.**
    - Reason: ADR-0133 makes the answer to whether a type conforms the same in every
      module that can ask, and an opaque type has its derived traits only in its own
      module. Judged from the conformance's module, the answer is one, and a conformance
      declared outside an opaque type's module finds none of the type's structure.
    - Refused: judging from the asking module, which gave `Box<Token>` two answers; and
      judging from the opaque type's own module, under which a conformance declared
      elsewhere would show the type's hidden fields through `Show`.
    - Status: it decides which programs compile, so it freezes when stage 3 reaches `main`
      (`tested` by `whether_a_type_conforms_is_one_answer_in_every_module`).

## 2026-10-09 acceptance evidence clarification

A read-only source audit at `b8b4a942b2280f1aa3c75d97173c2b9860c5d62e` maps all eight
crucibles to their positive and refusal fixtures and asserted outputs. The fixtures,
`traits.rs`, Core rules and corpus golden are unchanged from the three-stream task's
base. Two earlier descriptions need narrower evidence boundaries.

The mock refusal in `a_mock_conforms_beside_the_real_implementation` asserts the ordered
`unknown-requirement` and `missing-requirement` codes. It does not assert their messages;
the other seven crucibles use the helper that asserts one code and a message phrase.
The mock's guest test blocks run on the tree walker and plain VM.

The corpus agreement helper for `examples/v0.3/interfaces.wzi` selects the tree walker
and plain VM, not a native tier. The eight dedicated crucibles separately select a
native-enabled VM and compare output, exit code and failure. That selection permits
regional fallback and does not prove complete native compilation. These distinctions
correct the earlier prose; no test or expectation changed for the audit. Fresh combined
qualification, G-046's hold dependencies and its declaration under ADR-0167 were outstanding
at this audit; the [declaration](milestone-declarations-2026-10-29.md) holds G-046 at `80cf76c`.

## 2026-10-10 resource requirement-call controls

Three additional fixtures are `tested` by `cargo test -p wizc --test traits --locked
requirement_resource_ -- --nocapture`, run from the repository root with the default
execution profile and FIFO simulation scheduling. Each forwards an `inout` resource
through two generic functions before calling its interface requirement. The three tests
pass, and `complete_fixture_programs_are_canonical` passes with their sources included.

`requirement_resource_error_writes_back_on_both_returns` checks both `Ok(1)` and
`Err("rejected")`: the caller sees one entry after either return and explicitly closes
each ledger once with that entry. The tree walker, VM and native-enabled VM agree on
the successful exit and exact output. An ordinary `Err` returns, so its `inout` receiver
is written back under [the resource rules](../spec/12-resources.md#every-exit-cleans-up).

`requirement_resource_panic_closes_the_active_receiver_once` first checks a successful
return and writeback. Its next call panics after adding one entry. All three backends
close that active receiver once, then the caller's untouched guard once, and render the
same failure with frames `record`, `invoke`, `relay`, `main`. Panic never returns or
writes back; the active callee owns the receiver's cleanup.

`requirement_resource_cancellation_closes_the_suspended_receiver_once` uses a channel
handshake to reach the requirement after it adds an entry. Its success control resumes
that requirement, joins the task with result `9`, and observes ledger cleanup before
guard cleanup. Its abnormal control leaves the requirement suspended and starts a
failing sibling. The VM and native-enabled VM close the suspended receiver once with
one entry, then its task's untouched guard once, and render the same sibling failure.
The tree walker explicitly refuses this concurrency program with `VM_ONLY` before
printing anything; it supplies no cancellation execution evidence.

The existing `nominal_resource_dictionary_inout_preserves_success_and_abnormal_ownership`
test in `vm/exec/depth_tests/plans.rs` already covers VM and native-enabled success,
panic, suppressed cleanup panic, depth refusal, and cancellation immediately before and
after dictionary dispatch. The new fixtures extend that scope to ordinary `Err`
writeback, two forwarding layers, main-root panic traces, and suspension followed by
resumption or sibling-driven cancellation.

The focused run records the native tier's actual transitions. None of the user-module
bodies compiles whole natively in any of the three fixtures. These are regional execution
and fallback observations, not evidence that hidden requirement calls execute wholly
as native code.

| Fixture | Native region starts | VM fallbacks | Spawn exits | Continuation exports |
| --- | --- | --- | --- | --- |
| `requirement_resource_error.wzi` | 12 | 12 | 0 | 12 |
| `requirement_resource_panic.wzi` | 12 | 12 | 0 | 12 |
| `requirement_resource_cancellation.wzi` | 23 | 20 | 3 | 23 |

These controls establish the stated `tested` behavior; they add no interface syntax or
failure rule. Combined qualification, G-046's hold dependencies and the owner's
declaration remain separate from this focused result.

## 2026-10-24 backend attribution and unattended jobs

M1-S1 asks for the eight crucibles with backend attribution and applicable unattended
reports. This section states both at `main` `50183a7a` plus the fuzz seeds added with it.

### Which backend runs each crucible

`interface_crucibles_attribute_their_backends` in `crates/wizc/tests/traits.rs` pins the
attribution. For each crucible's clean program it runs the tree walker and the VM, checks
that they print the same output, then runs the native-enabled VM with the default
execution profile and FIFO simulation scheduling, checks exit 0 and the same output, and
asserts the native tier's region starts and VM fallbacks. `cargo test --locked -p wizc
--test traits interface_crucibles_attribute_their_backends`, run from the repository root
on Windows, passed. The counts are `tested`:

| Crucible | Program | Native region starts | VM fallbacks |
| --- | --- | ---: | ---: |
| Serializer and decoder | `a_serializer_and_decoder_conform_explicitly-01.wzi` | 30 | 30 |
| Serializer and decoder, derived `std.json` twin | `a_serializer_and_decoder_conform_explicitly-03.wzi` | 1161 | 1153 |
| Logger sink | `a_logger_sink_keeps_its_authority_ceiling-01.wzi` with `sink-01.wzi` | 10 | 10 |
| Database driver | `a_database_driver_is_swapped_by_conformance-01.wzi` with `driver-01.wzi` | 25 | 25 |
| Iterator, prelude `Iterator` | `an_iterator_is_a_conformance_not_a_privilege-01.wzi` | 42 | 41 |
| Iterator, the program's own | `an_iterator_is_a_conformance_not_a_privilege-03.wzi` | 42 | 41 |
| Error conversion | `an_error_converts_through_the_prelude_interface-01.wzi` | 37 | 37 |
| Error conversion, generic | `an_error_converts_through_the_prelude_interface-03.wzi` | 3 | 3 |
| HTTP middleware | `http_middleware_composes_through_an_interface-01.wzi` | 36 | 36 |
| Mock beside the real implementation | `a_mock_conforms_beside_the_real_implementation-01.wzi` | 12 | 12 |
| Conditional generic conformance | `a_conditional_generic_conformance_needs_its_bound-01.wzi` | 32 | 32 |

Every crucible now enters native code, which replaces the Stage 3 observation that six
of them started no native region. Every region but ten hands its chunk back to the VM:
the derived twin finishes eight regions natively and each iterator program one. No
crucible runs wholly native, so these counts are regional execution with fallback, not
evidence that a requirement call compiles completely to native code. The mock's guest
`test` blocks run on the tree walker and the VM only.

### Which unattended jobs apply

`scripts/nightly.py` runs six jobs. No nightly manifest at this revision is retained,
so this states what each job exercises once it runs, not a result.

- **fuzz.** The five targets whose input carries source each gained an
  `interface-conformance` seed, derived from
  `a_conditional_generic_conformance_needs_its_bound-01.wzi`: an interface, two
  conformances, one of them conditional on its element's bound, and a call through a
  bounded generic function. `lexer` and `parser` hold their reconstruction invariants
  over the `interface` and `conform` declarations and bounds; `formatter_idempotence`
  formats them twice; `checker_rollback` type-checks the conformances and the dispatched
  call in a prepared candidate, drops it, and compares the commit with a fresh session;
  `compiler_budgets` runs every phase, checking included, twice under the maximum
  profile and compares outcomes and accounting. [`fuzz/corpus/inventory.json`](../../fuzz/corpus/inventory.json)
  binds each seed to its digest and a new shape. Each seed replayed once through its
  target on Windows with status zero; no AFL campaign has run them yet. No fuzz target
  executes an interface program: `backend_differential` generates programs without
  interfaces, and the bytecode seeds hold none.
- **coverage.** `cargo llvm-cov --workspace --locked --summary-only` runs every
  workspace test that is not ignored, so it runs the eight crucible tests, the
  attribution test and the requirement-call resource controls under instrumentation and
  fails if one fails. Its report is a whole-workspace summary; it does not say which
  lines interface code covers and adds no check beyond the tests' own.
- **soak.** `cargo test --release --locked -- --ignored --nocapture` runs only ignored
  tests, and no interface crucible is ignored, so the soak does not run them. The one
  interface program it does run is the predictability snippet `s11_mirrors`, which
  converts an error through a `ConvertsTo` conformance, under eight seeded schedules on
  the VM in `predictability_keys_hold_under_every_seeded_schedule`.
- **asan.** Its `interp::` filter includes
  `the_host_enters_no_function_with_an_interface_bound`, a host-entry refusal over one
  interface declaration; no dispatch program runs under the sanitizer.
- **miri** and **compiler-memory** exercise no interface program: Miri's filters select
  heap, value, unifier and native continuation tests, and the memory gate checks three
  generated workloads without interfaces.

The applicable reports for M1-S1 are therefore fuzz and coverage. Interface dispatch
under unattended mutation, sanitizers or long schedules remains unexercised, and a
nightly manifest at the candidate revision is still due.
