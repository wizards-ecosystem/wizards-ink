# Explicit interfaces, 2026-10-02

This is the implementation record for
[G-046](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
explicit interfaces under
[ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md): what each
delivery stage changed, the tests that hold it, the evidence class of each claim, and the
design choices ADR-0133 leaves open. It decides nothing: each choice it records is a
reserved spelling awaiting [the owner's sitting](../../GOVERNANCE.md#proposals), ADR-0133
and [spec chapter 10](../spec/10-traits.md) govern, and [STATUS.md](../../STATUS.md) owns
what holds today.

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
  recovered tree, so each is reported beside that refusal and qualified by it.
  `implemented`, and `tested` by
  `an_interface_or_conformance_is_refused_and_registers_nothing` in
  `crates/wizc/src/check/world/register/tests.rs` (exact budget, a unit under on work or
  storage, cancellation and panic at the last admission, none of which publishes) and by
  `the_checker_refuses_each_interface_and_conformance` in `crates/wizc/tests/traits.rs`,
  which runs the whole front end over two programs, finds no syntax diagnostic and one
  refusal per declaration ending with the clause, and asserts the code's explanation. The
  REPL test above still
  holds with the refusal coming from the checker. That no program compiles with one stays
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
  a name a type already has is not refused until that stage reports the clash.
- Wizzy Core indexes the two new item keys, `item.interface` and `item.conformance`, under
  `E-PROGRAM`, which now says that the checker refuses both until G-046 gives them a
  meaning, so elaboration never meets one. No Core rule is added before the checker stage
  gives them one. `tested` by `every_lowered_surface_variant_is_indexed` in
  `crates/wizc/tests/core_law.rs`.
- The site's syntax grammar, `site/src/languages/wzi.tmLanguage.json`, highlights
  `interface` and `conform` as future keywords, beside the other claimed words, while every
  declaration is refused. `implemented`; no test reads the grammar's keyword groups.

## What the later stages deliver

The checker stage records interfaces and conformances as nominal facts and checks exactly
one conformance per type and interface pair, treating every module of one program as one
package until G-073 delivers packages. It puts a conformance's parameters in scope in its
functions, matches each implementation against its requirement, holds each
implementation's inferred authority under its requirement's `uses` ceiling where the
conformance is declared, and resolves `x.req()` on a bounded parameter through UFCS. It
removes `unchecked-interface` and every interim caveat, moves `interface` and `conform`
to the site grammar's keywords, and adds the two declarations to the items
`expected-item` suggests. The execution stage passes conformances to generic bodies as
dictionaries on the tree walker, the VM and the native tier. A requirement that takes
`inout Self`, such as an iterator's `next`, needs its own account there, because
[chapter 5](../spec/05-functions.md) lets a function with an `inout` parameter be called
but not passed as a value. The last stage runs the eight crucibles, extends
[Wizzy Core](../formal/core.md) with total elaboration for the construct (G-120), and
rewrites chapter 10 as the law of the tree.

## Decisions ADR-0133 leaves open

ADR-0133 fixes the mechanism and says every spelling in its sketch is reserved, not
frozen. Where it is silent, the implementation has to choose. Each choice below is a
**reserved spelling awaiting the owner's sitting**: under ADR-0122 it can still change,
and it freezes the first time a program compiles with it. No spec chapter states any of
them as law. The explanation of each code that enforces one says the rule can still
change before the checker lands, and each parse message that enforces one is reported
beside the refusal that says the declaration's shape is reserved, not frozen; `tested` by
`explanations_that_show_an_interface_say_it_is_refused` and
`the_checker_refuses_each_interface_and_conformance`. Each later stage adds the choices it
makes.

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
   - Status: reserved spelling awaiting the owner's sitting. The parser accepts any
     parameter list, and its messages and explanations show this form; the checker stage
     will refuse a requirement whose first parameter is not of type `Self`.
2. **A requirement has no default body and no type parameters of its own.**
   - Reason: ADR-0133 makes requirements signatures that each conformance supplies, so
     what a conforming type does is written in its own conformance. The interface's own
     parameters (`interface Decode<T>`) do the work a requirement's would, supplied once
     by each conformance and bound. A requirement with its own type parameters would need
     an implementation that stays generic after the conformance is chosen, and the
     execution stage will reach an implementation as an ordinary function value, whose
     type (`fn(Int) -> Int`) has no type parameters ([chapter 5](../spec/05-functions.md)).
   - Refused: default bodies, under which a conforming type's behavior could come from
     the interface rather than its conformance; and requirement-level type parameters,
     which would need generic function values Wizzy does not have.
   - Status: reserved spelling awaiting the owner's sitting. The parser refuses a body
     (`requirement-body`), `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`; it accepts type
     parameters, which the checker stage will refuse.
3. **An interface holds requirements only: no type or constant members.**
   - Reason: ADR-0133 defines an interface as a named set of function requirements. A
     type or constant member would be a second kind of member with its own resolution
     and coherence rules, and no crucible needs one: the iterator states its item type
     as an interface argument, `Iterator<Item>`.
   - Refused: associated types and constants, in the manner of Rust's `type Item`, which
     would make an iterator's item a projection from the conforming type instead of an
     argument its conformance states.
   - Status: reserved spelling awaiting the owner's sitting. The parser refuses any member
     that is not a requirement (`expected-requirement`), `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`.
4. **A conformance has no visibility, and the functions in it keep their own.**
   - Reason: ADR-0133 makes the answer to whether a type meets an interface the same in
     every module that can ask, so a conformance cannot be private, and `pub` on it would
     mark nothing. Its functions are ordinary functions, so each takes `pub` like any
     function, and an `interface` takes `pub` like any other item.
   - Refused: requiring `pub` on a conformance, a marker with no effect; and a private
     conformance, which would make the answer depend on the module asking, the accidental
     conformance ADR-0133 rejects.
   - Status: reserved spelling awaiting the owner's sitting. The parser refuses
     `pub conform` (`pub-conformance`), `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`.
5. **A `conform` block holds only the functions that implement its requirements.**
   - Reason: ADR-0133 says a conformance only asserts that its functions meet the
     interface, so a function in the block that meets no requirement would read as part
     of the conformance while asserting nothing. A helper the implementations share is an
     ordinary function at the top level of the module.
   - Refused: helpers inside the block.
   - Status: reserved spelling awaiting the owner's sitting. The parser refuses a member
     that is not a function (`expected-implementation`), `tested` by
     `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`; the checker stage
     will refuse a function that implements no requirement.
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
   - Status: reserved spelling awaiting the owner's sitting. The parser reads the target's
     angle brackets as parameter declarations, `tested` by
     `interface_and_conform_declarations_parse_and_wait_for_their_checker`; the checker
     stage will refuse a target that is not a named type applied to its own parameters.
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
   - Status: reserved spelling awaiting the owner's sitting. The checker stage will
     enforce it.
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
   - Status: reserved spelling awaiting the owner's sitting. A later stage adds it to the
     prelude; `try` uses it under G-057, not G-046.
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
   - Status: reserved spelling awaiting the owner's sitting. The checker stage will
     enforce the literal rule; the wider reading waits on G-057, not on G-046.
