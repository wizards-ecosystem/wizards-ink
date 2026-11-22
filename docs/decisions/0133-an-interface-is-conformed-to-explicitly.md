# ADR-0133: An interface is conformed to explicitly

- Status: accepted
- Amended on 2026-10-10 by [ADR-0158](0158-a-local-interface-argument-owns-its-conformance.md): local nominal interface arguments can establish conformance ownership; `ConvertsTo<Target>` remains the one authority-free error conversion, and `try` converts through it as G-057 ([record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/m1-surface-completion-2026-10-15.md)).
- Date: 2026-09-04
- Supersedes: [ADR-0024](0024-derived-traits.md) decision 4 (user-defined traits satisfied
  structurally by in-scope functions)
- Supersedes: [spec/10](../spec/10-traits.md) "User-defined traits", the structural sentence
- Extends: [ADR-0061](0061-loops-and-matching-stand.md) (answers its matching Revisit-if)
- Reaffirms: [ADR-0024](0024-derived-traits.md) decisions 1 to 3, [ADR-0020](0020-simplicity-triple.md)
  decision 2, [ADR-0056](0056-reserved-ledger.md) (`trait` and `impl` stay shut)

## Problem

Owner decision D13 in the [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) reads:
"User interfaces use explicit conformance and ordinary UFCS functions; no scope-dependent
accidental conformance and no Rust-style `impl` blocks." Its change items are G-046
(explicit user interfaces with UFCS functions) and G-057 (interface-based error conversion),
and its refusal list closes the door on "structural conformance determined by whichever
functions happen to be in scope."

The law that collides with it is [ADR-0024](0024-derived-traits.md) decision 4, lines 58 to
64. It deferred user traits and fixed their eventual shape in advance: "a named set of
function signatures satisfied structurally", where "a type satisfies `Drawable` when
in-scope functions with the right first parameter exist", and it drew the consequence
"There are no impls, so there is no coherence question to answer." ADR-0024 has no Revisit
if section, so nothing in it says what evidence would reopen decision 4; this record supplies
that section as well as the superseding decision.
[spec/10](../spec/10-traits.md) lines 139 to 146 restate the same shape in normative voice:
"The shape is a named set of function signatures satisfied structurally, the same way
`x.draw()` already resolves to an in-scope `draw` whose first parameter fits." Another record
in this slice edits that prose; this record is the law it points at.

Structural in-scope satisfaction was the wrong shape for a reason that surfaces only when a
program spans packages. Under it, whether `Config` is a `Serializer` depends on which
`encode` functions the current module happens to import, so the same type conforms in one
file and not in the next, and a package that adds an unrelated `encode` can make a
downstream generic call resolve differently without either side changing a signature. The
identity register in [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md)
classifies interface conformance as an identity choice, and the source program refuses the
structural form at that level rather than as an implementation detail.

[ADR-0061](0061-loops-and-matching-stand.md) lines 104 to 106 wrote a cheque against the
same feature from the other side: "user-written trait implementations arrive. At that point
iterability becomes a trait rather than a privilege, `Channel` implements it like anything
else, and this decision is superseded by that mechanism rather than by sugar." The mechanism
that arrives is explicit conformance, and
[ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) spends it on `if let` and
`while let`.

## Program

[generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) is the largest accepted program in the
tree. Its `checker.wzi` and `evaluator.wzi` dispatch over the same `Expr` and `Stmt` enums,
which is the shape a trait-bearing language would write as a visitor.
[The module-ergonomics record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/module-ergonomics-at-scale-2026-09-02.md) read
that program for abstraction pressure and found none: the two passes "share a subject, not a
behavior, so a trait would abstract over nothing they actually have in common", and nowhere
in the rehearsal did derived bounds, function values, `inout` threading, enums, and
structural data fail to express what the code needed. That finding stands and is the reason
this record lands as law at M0 and as code at M1, not sooner.

The programs that do need the feature are the acceptance crucibles G-046 names, and this
record binds them as G-046's acceptance: a serializer and decoder, a logger sink, a database
driver, an iterator, error conversion, HTTP middleware, a mock and test implementation, and a
conditional generic conformance. Each becomes a test in
[`crates/wizc/tests/traits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/traits.rs), beside the derived-trait
tests already there. The sketch below is the iterator crucible; every spelling in it is
reserved, not frozen.

```wzi no-parse
interface Iterator<Item> {
    fn next(inout self) -> Option<Item>
}

conform Channel<T> to Iterator<T> {
    fn next(inout ch: Channel<T>) -> Option<T> { ch.recv() }
}

fn total<I: Iterator<Int>>(inout items: I) -> Int {
    var sum = 0
    while let Some(n) = items.next() { sum += n }
    sum
}
```

## Decision

**A user interface is a named declaration, and a type conforms to it only where a
conformance says so.** An `interface` names a set of function requirements. A
`conform Type to Interface` relationship supplies them, and both spellings are reserved as
landing sites under [ADR-0122](0122-the-freeze-covers-what-compiles.md): the shapes are held
for this feature, their spelling and meaning freeze the first time a program compiles with
them, and neither word is lexer-reserved at M0; the M1 implementing record moves them into
the lexer with a diagnostic naming that milestone. Requirements and implementations are
ordinary functions resolved by UFCS, so `x.next()` is `next(x)` exactly as
[ADR-0020](0020-simplicity-triple.md) decision 2 defines it, and a conformance adds no
second dispatch path. Coherence is by package: a conformance is declared only in the package
that owns the type or the package that owns the interface, any other package conforms a
wrapper type, and exactly one conformance exists per type and interface pair in a package
graph, so the answer to "is `T` an `I`" is the same in every module that can ask. A
requirement may carry a public authority ceiling in the sense of
[ADR-0080](0080-uses-projects-nominal-captures.md), and an implementation's inferred
behavior must fit under it; a requirement with no clause admits no effect, as everywhere
else. One standard error-conversion interface in the prelude is what `try` uses when a
propagated `E` must become the enclosing `E2` ([spec/07](../spec/07-errors.md)), replacing
the v0.1 rule that the two types be identical; there is no compiler-only list of convertible
error types. The six derived traits of [ADR-0024](0024-derived-traits.md) decisions 1 to 3,
extended by [ADR-0071](0071-identity-payloads-require-data.md) and
[ADR-0082](0082-linearity-is-structural.md), stay compiler-derived and structural, bounds
stay the only generic syntax and accept interfaces beside them, and `trait` and `impl` stay
in [ADR-0056](0056-reserved-ledger.md)'s shut row, and the M1 implementing record makes their
`no-user-traits` message name interfaces as the mechanism Wizzy has instead.

## Rejected

- **Structural in-scope conformance** (ADR-0024 decision 4). Conformance decided by which
  functions happen to be imported is accidental conformance: a type gains or loses an
  interface by the import list of the asking module, two packages can disagree about one
  type, and no coherence rule can exist because there is nothing to be coherent about. The
  source program refuses this shape at the identity level.
- **Rust-style `impl` blocks.** An `impl` block attaches functions to a type, which is a
  second dispatch mechanism beside UFCS and is the duplication
  [ADR-0020](0020-simplicity-triple.md) exists to forbid. It also reintroduces the question
  of which functions are "methods", which Wizzy answered by having none.
- **Orphan conformances anywhere with a first-wins or last-wins rule.** Any rule that picks
  among two conformances for the same pair makes a program's meaning depend on link order.
  The wrapper-type rule costs one newtype and keeps every answer unique.
- **A compiler-owned table of error conversions for `try`.** It would make the standard
  library's errors convertible and everyone else's not, which is the "ad hoc compiler magic"
  G-057 exits by removing.

## Interactions

- Memory: `none`. A conformance is a compile-time fact; interface-bounded generics are
  resolved the way derived-bound generics are today and add no representation.
- Effects: a requirement's clause is a ceiling on every implementation; an implementation
  that exercises more is refused where it is declared, not where it is called. Effect rows
  in stored function types (G-047) are the same mechanism applied to a requirement's function
  type.
- Authority: the ceiling is a public contract, so widening a requirement's clause is an
  interface break under [ADR-0080](0080-uses-projects-nominal-captures.md) and the
  compatibility rules of [ADR-0126](0126-stability-is-earned-in-stages.md). The error
  conversion requirement is authority-free.
- Concurrency: iterability over `Channel` becomes a conformance rather than a privilege, which
  is the [ADR-0061](0061-loops-and-matching-stand.md) trigger this record answers. Nothing
  about tasks or scheduling changes.
- Tooling: the checker records each conformance as a nominal fact, so hover, rename,
  `interface_diff`, and the authority manifest see one declaration site per pair; a
  conformance participates in the public-clause diff.
- Native and component boundaries: `none` at M1. A generated binding may later declare a
  conformance for the type it exposes under the ownership rule above; the boundary records
  own that.
- Self-hosting: the rehearsal needs no interface, and the subset
  [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) closes widens to
  include them only after the crucibles hold.

## Migration status

Pre-baseline, landing in M1 as the first item of the corpus-driven batch after G-020 to
G-028. No compiled program uses `interface` or `conform`, so under
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md) the change needs no
migration epoch. A pinned project experiences nothing at M0; when the M1 record reserves the
two words, a program using either as an ordinary name is refused with the diagnostic naming
that record, which is a pre-baseline rejection and not a break. `try` across differing error
types moves from a refusal to a resolved conversion, which loosens and never tightens.

## Acceptance

research gate: the eight G-046 crucibles as tests in
[`crates/wizc/tests/traits.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/traits.rs) at delivery (G-046, M1).
G-057's acceptance (local and package-defined errors, ambiguous conversions, the
authority-free conversion requirement, and diagnostic quality) is the error-conversion
crucible in that file.

## Rationale

Explicit conformance is the form that keeps every other rule in this language true at once.
UFCS already resolves a call by the receiver's type among in-scope functions; what it cannot
say is whether a type is a `Serializer`, because that is a claim about a type and a contract,
not about one call site. A declaration makes the claim once, in a place the compiler can
point at, and coherence follows from ownership rather than from a search. Haskell's instance
declarations and Rust's `impl Trait for Type` reached the same answer for the same reason,
and Rust's orphan rule is the package-graph coherence stated here; Go's structural
interfaces are the nearest prior art for ADR-0024's shape, and their well-documented cost is
exactly accidental conformance, where a type satisfies an interface nobody intended.

Keeping implementations as ordinary functions is what separates this from `impl` blocks. A
`conform` body is a set of function definitions whose first parameter is the conforming type;
they are callable by name and by dot before, inside, and outside the conformance, and the
conformance only asserts that they meet the interface. One mechanism does the dispatch, and
the declaration does the checking.

The authority ceiling on a requirement is the reason interfaces arrive after the root
capability and the public-clause ceiling rather than before. A logger sink that may write
files and one that may not are different contracts, and a language whose whole authority
story is inferred exercise under a public ceiling cannot let an interface be the one place
that story goes silent. The error-conversion interface is the same rule applied to `try`:
conversion is a function, it has a clause, and the clause is empty.

Landing the law now and the code at M1 follows the evidence rule. The rehearsal showed no
pressure, and this record says so; the crucibles are the programs that do, and the feature
enters an active milestone with them as its acceptance rather than on a schedule.

## Revisit if

- A crucible cannot be expressed without scope-dependent conformance: a real program needs
  one type to be an interface in one module and not in another, and no wrapper or explicit
  conformance expresses it without duplicating the implementation.
- Coherence blocks a real package graph: two packages that neither own the type nor the
  interface both need the conformance, the wrapper rule forces a copy into each, and the
  copies must agree.
