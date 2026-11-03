# ADR-0037: Four Surface Forks — Channel Effects, Overloading, Tag Payloads, Effect Rows

- Status: accepted; channel-identity wording amended by
  [ADR-0071](0071-identity-payloads-require-data.md), and §1's ambient-only effect model
  superseded by [ADR-0080](0080-uses-projects-nominal-captures.md)
- Amended by: [ADR-0182](0182-scope-deterministic-leaves-the-language.md) (`deterministic` scopes no longer exist to exclude channels from)
- Date: 2026-08-24
- Supersedes: [ADR-0021](0021-calls-and-constants.md) decision 2's overloading clause (§2 below)

Four small forks, each recorded when an audit or an implementation ran into it. They are
decided together because three of them turn on the same question — *what is a `uses`
clause about* — and the fourth is what the standard library needs to exist.

## 1. Channel operations carry no effect (§6b)

> **Correction — [ADR-0080](0080-uses-projects-nominal-captures.md):** channel operations
> still add no authority to the source `uses` projection, but they carry derived `state`,
> `suspend`, and where applicable `nondeterministic` facets. A bare signature is
> authority-free, not proof of referential purity. The ambient-only model below is
> historical.

`ch.send(v)` and `ch.receive()` carry no effect, and that is deliberate. The rule behind
it is the part worth writing down:

> **`uses` tracks ambient authority. It never tracks mutation of a value you were
> handed.**

A channel handle is a value someone gave you, exactly like a `List` you are pushing
onto. `xs.push(x)` needs no effect for the same reason. What a `uses` clause answers is
*what can this function reach without being given anything* — and the answer for a
function that only reads a channel is "nothing", which is why a bare signature on it is a
true proof of purity.

This pre-decides two things the design left dangling:

- **`Shared<T>` carries no `state` effect either.** [design/concurrency.md](../design/concurrency.md)
  slated one; it is removed. A `Shared` is a value you were handed. The reasons to treat
  it specially — it is outside `deterministic` scopes and requires a `Data` payload
  ([ADR-0032](0032-shared-acyclic.md)) — are all *capability predicates*, which is a
  different machine from the effect clause.
- **Nondeterminism is not smuggled in.** `receive` returning a different value each time
  would be alarming if scheduling were nondeterministic. It is not
  ([ADR-0030](0030-deterministic-simulation.md)), so there is nothing observable to
  declare.

The three subsystems that disagreed now agree: the effect system says a channel is an
explicitly passed value, the exclusivity checker treats the handle as one, and the
runtime implements its deliberate shared reference semantics. Effects track ambient
authority, not whether a passed value contains identity.

## 2. A name may be overloaded on its first parameter (§6c)

This supersedes the sentence in [ADR-0021](0021-calls-and-constants.md) decision 2 that
overloading "remains disallowed". That sentence read ADR-0020's UFCS rule as forbidding
it; the rule resolves on the first parameter, which is a weaker thing.

[spec/05](../spec/05-functions.md) already says a dot-call resolves among in-scope
functions *whose first parameter type matches*, and that two candidates with the same
name **and matching first parameter** is the error. The implementation was stricter —
any two functions sharing a name in one module was `duplicate-name` — so the spec was
right and the code was wrong.

**Decision: implement what the spec says.** Two functions may share a name when their
first parameter types cannot both match a single argument; overlapping ones remain
`duplicate-name`, reported at the second declaration with a note at the first.

It is not a new mechanism. Overloaded builtins already work this way — `abs` on `Int`
and on `Float` are two ids under one name — so what changes is that user and prelude
functions may use the resolution that already exists.

Three things need it:

- **`close` per resource.** [spec/12](../spec/12-resources.md) makes `close` the name of
  a resource's cleanup, so one name per module meant **one resource per module**.
  `std.fs` has a `FileHandle` and a `Dir`.
- **`map` on one shelf.** `map` is a prelude function on `List` and still a builtin on
  `Option`, kept apart by `World::prelude_fns` sitting beside `World::prelude_values`.
  With overloading they are one name with two candidates, `Option.map` moves into the
  Wizzy prelude, and the last host-stack edge closes.
- **A large standard library** ([ADR-0028](0028-stdlib-scope.md)) cannot be written
  under one-name-per-module.

## 3. A tag receives an enum, not a variadic (§6d)

> **Correction — [ADR-0064](0064-tag-protocol-deferred.md): this entire section's
> protocol decision is struck.** Tags remain unimplemented, and no replacement wire type
> is recorded. The protocol is designed only when user-written trait implementations or a
> typed dynamic value can carry non-scalar holes without flattening them to text. The text
> below is retained as the historical decision that ADR-0064 amends; it is not current law.

[spec/08](../spec/08-strings.md) originally specified the tagged-string protocol as
`List<TemplateValue<T>>`, which cannot be written: a `List` is homogeneous, so a literal
with an `Int` hole and a `String` hole has no type.

**Decision: a hole's value is an enum over the scalar types (`TemplateScalar`), plus a
rendered fallback; `TemplateValue` stays the per-hole record spec/08 specifies, wrapping
that enum beside the hole's source text and format spec.**

```wzi
enum TemplateScalar {
    Int(Int)
    Float(Float)
    Bool(Bool)
    Text(String)
    /// Anything else: its `Show` rendering, then its type's name.
    Other(String, String)
}
```

The alternatives each add a whole language mechanism for one feature: variadic calls
(Wizzy has none) or variadic generics (a large type system on its own). The decisive
question is whether a tag ever needs a user type it did not anticipate, and SQL, HTML and
logging all say no — a tag escapes and quotes, which is a question about scalars. `Other`
carries the type's name so a tag can still *refuse* what it does not understand, which is
the behaviour that matters.

Two defect-driven corrections after acceptance, neither changing the decision: the
`Other` payload is positional, because named variant payloads are not Wizzy
([spec/03](../spec/03-types.md)); and the enum replaces only the *value* half of
[spec/08](../spec/08-strings.md)'s protocol. The hole's `expr` (source text) and
`format` fields were argued for there — the PEP 750 lesson behind debug tags, named SQL
parameters, and structured logging — and this record never weighed dropping them, so
they stand, on the `TemplateValue` struct that wraps the enum. The full protocol, which
is writable v0.1 Wizzy, is in [spec/08](../spec/08-strings.md).

Note what the enum is: a **closed-world existential**, which is the small version of the
general answer. If a tag ever genuinely needs open user types, existential packaging is
the researched route and this enum is its degenerate case — not a design that has to be
undone.

## 4. Effect rows get width subtyping, and nothing else does (§6e)

[design/effects.md](../design/effects.md) promises effect rows in function types
(`fn() -> T uses net`) so an effectful function value can be stored or returned. The type
change is mechanical; the rule was not. With rows, `fn() -> T` and `fn() -> T uses io`
are different types, and Wizzy has no subtyping — so a pure function could not be stored
where an effectful one is expected, which is the one direction that is obviously safe.

**Decision: effect rows are ordered by set inclusion, and that is the only subtyping in
the language.**

- A function whose row is a **subset** flows where a larger row is expected. `fn() -> T`
  goes wherever `fn() -> T uses io` is wanted; the reverse does not.
- Variance falls out mechanically and is stated once: covariant in a return position,
  contravariant in a parameter position.
- **Nowhere else.** No struct subtyping, no variance on type arguments, no top type. The
  relation is on rows, which are sets, and set inclusion is a relation the language
  already computes in both directions when it checks a `uses` clause.

This is **subeffecting**, the standard answer in the effect-system literature (Koka, Eff,
Frank), and it is contained because a row is not a type — it is a set beside one. The
alternative, invariant rows with coercion at the binding site, works for function
literals and fails for named functions, which is the common case: storing `log` in a
field of type `fn(String) uses io` would be rejected.

## Consequences

- The `uses`-is-ambient-authority rule is now a stated principle, and it is what a future
  feature is measured against when someone proposes a new effect.
- `duplicate-name` gains an overlap test; `unknown-method` gains an ambiguity case with
  both candidates named.
- `TemplateValue` becomes writable Wizzy, so [spec/08](../spec/08-strings.md)'s protocol
  can be declared in the language it is for. **Struck by
  [ADR-0064](0064-tag-protocol-deferred.md); no tag protocol is currently specified.**
- Effect rows are the first subtyping relation, and the ADR states its boundary so that
  "Wizzy has no subtyping" remains true of types.

## Revisit if

Subeffecting leaks — if variance on rows starts wanting variance on the types beside
them, that is evidence the boundary does not hold and the answer is a superseding ADR,
not a quiet extension.
