# Explicit interfaces, 2026-10-02

This is the implementation record for
[G-046](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface),
explicit interfaces under
[ADR-0133](../decisions/0133-an-interface-is-conformed-to-explicitly.md): what each
delivery stage changed, the tests that hold it, and the evidence class of each claim. It
decides nothing; ADR-0133 and [spec chapter 10](../spec/10-traits.md) govern, and
[STATUS.md](../../STATUS.md) owns what holds today.

G-046 lands in stages, each reviewed on its own under
[ADR-0150](../decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md). Every
module of one program is treated as one package until G-073 delivers packages.

## Stage 1a: the two words move into the lexer

ADR-0133 says the implementing record "moves them into the lexer with a diagnostic naming
that milestone". This stage does that and nothing that needs the checker.

- `interface` and `conform` are lexer keywords and appear in the keyword list of
  [spec chapter 1](../spec/01-lexical.md). A program that uses either as a name is refused
  with `keyword-name`, whose message names ADR-0133. `to`, the word between a conformance's
  type and its interface, stays an ordinary name. `implemented`, and `tested`:
  `a_reserved_spelling_names_its_record` in `crates/wizc/tests/traits.rs` runs two
  syntax-error fixtures that use each word as a field, parameter, binding, function and
  member name, and `crates/wizc/tests/vocabulary.rs` holds the lexer's keyword table equal
  to the spec's list, with `to` among the words it checks the lexer does not know.
- Both declarations parse into their own syntax nodes: an `interface` holds requirement
  signatures, which have no body, and a `conform` holds a target (a type path and its own
  parameters), the word `to`, the interface as a type, and ordinary function items.
  `implemented`, and `tested` by the parser unit tests
  `interface_and_conform_declarations_parse_and_wait_for_their_checker` (node shapes and a
  lossless tree) and `a_malformed_interface_or_conformance_is_one_refusal_per_mistake`
  (a requirement with a body, a non-function member in either block, `pub` on a
  conformance and a missing `to` each give one diagnostic and keep the tree lossless).
- Until the checker gives them a meaning, both declarations are refused at parse time
  with `unchecked-interface`, which names G-046 and ADR-0133. They are therefore still
  reserved forms in the sense of
  [ADR-0122](../decisions/0122-the-freeze-covers-what-compiles.md): lowering skips item
  nodes it does not know, so it never sees one, and no program compiles with one.
  `implemented`, and `tested` by the parser test above. Because the formatter refuses a
  file with syntax diagnostics, formatting the two declarations lands with the stage that
  moves this refusal into the checker.
- The `no-user-traits` refusal of `trait` names `interface` and `conform`, and its refusal
  of `impl` names `conform`, as the mechanism Wizzy has. `implemented`, and `tested` by
  `trait_and_impl_point_at_interfaces`. Every new code has an entry in the explanation
  catalogue, which `crates/wizc/tests/explain.rs` checks against the codes the compiler
  emits.
- An entry beginning with `interface` or `conform` is an item to the REPL, so it is
  checked as a declaration rather than as a statement inside `main`. `implemented`; the
  REPL test for it lands with the next stage that edits that file, because the file is
  shared with another lane's contract this round.

## What the later stages deliver

The checker stage moves the refusal into the checker, gives both declarations an AST,
lowers bounds as types so an interface bound can carry a path and arguments, and lands
formatting with its idempotence fixtures. It then records interfaces and conformances as
nominal facts, checks exactly one conformance per type and interface pair, matches each
implementation against its requirement, holds each implementation's inferred authority
under its requirement's `uses` ceiling where the conformance is declared, and resolves
`x.req()` on a bounded parameter through UFCS. The execution stage passes conformances to
generic bodies as dictionaries of ordinary function values on the tree walker, the VM and
the native tier. The last stage runs the eight crucibles, extends
[Wizzy Core](../formal/core.md) with total elaboration for the construct (G-120), and
rewrites chapter 10 as the law of the tree.
