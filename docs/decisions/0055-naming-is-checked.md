# ADR-0055: Naming Is Checked, Not Suggested

- Status: accepted; top-level value case clarified by
  [ADR-0074](0074-top-level-let-uses-value-case.md), exact grammar and migration mechanics
  supplied by [ADR-0075](0075-naming-grammar-and-semantic-renames.md)
- Date: 2026-08-25

## Problem

[01 — Lexical](../spec/01-lexical.md) states the conventions — `snake_case` for functions,
variables and modules, `UpperCamelCase` for types and enum variants — and, until recently,
claimed they were "enforced by `wzi fmt` as warnings". Nothing enforced them. The claim was
corrected to "not yet machine-enforced", which turned a false statement into an open
question.

[ADR-0047](0047-diagnostics-are-answerable.md) then closed one of the answers: there is no
way to write "this name is deliberately not `snake_case`", so naming cannot be a warning. It
is an error or it is nothing.

There is also a fact that makes case more than style. Pattern resolution was
**type-directed**: a bare name in a pattern was a variant if the scrutinee's enum declared
one by that name, and a binding otherwise. So a typo silently became a catch-all:

```wzi
match color {
    red => "warm"        // meant Color.Red; binds everything instead
}
```

Exhaustive via the binding, so no exhaustiveness error. Caught only by an unused-binding
warning when `red` goes unused, or an unreachable-arm error when another arm follows —
neither guaranteed.

## Decision

**`wzi check` errors on a name that is not canonical.**

- **Values** — functions, variables, parameters, modules, import bindings: `snake_case`.
- **Types and enum variants**: `UpperCamelCase`.
- **Acronyms are words**: `HttpClient`, `parse_url`, `Uuid` — not `HTTPClient`.
- A leading `_` marks a deliberately unused binding
  ([ADR-0047](0047-diagnostics-are-answerable.md)) and is **lowercase-class**: `_name` is
  valid, `_Name` is an error.

**Case is grammar.** A bare uppercase name in a pattern is a variant; a bare lowercase name
is a binding. The decision no longer consults types. A lowercase name that matches a
variant case-insensitively carries a note suggesting the qualified form.

**Interop names are mapped, not exempted.** A component boundary that must expose a foreign
spelling writes it once, as data:

```wzi
component auth {
    fn get_user_name() -> String as "getUserName"
}
```

The Wizzy name always follows the rules; the foreign name is a string, checked as a string.
Nothing is suppressed, so [ADR-0047](0047-diagnostics-are-answerable.md) stands. This
constrains [ADR-0026](0026-interop-components.md), which designs the rest of the boundary.

## Rationale

The argument is the one already accepted for layout. `wzi fmt` is one canonical style at 90
columns with no options ([ADR-0060](0060-formatter-frozen.md)), and CI fails on a file that
disagrees. A name is a style question of exactly the same kind, and the reasons for one
canonical answer are the same: no per-project dialects, no argument, no reviewer time spent
on it.

[vision.md](../vision.md) names AI usability as an evaluation criterion, and a
machine-checkable naming rule is worth more in a language written by agents than in one
written only by people — it removes an entire axis on which generated code can be
subtly non-idiomatic.

The refused alternatives were dropping the claim, enforcing only the first letter, and
enforcing through `wzi fmt --check`.

Dropping it leaves the pattern-typo hazard to two partial safety nets and leaves chapter 1
documenting a convention nothing upholds — the defect this entry was filed about.

First-letter-only is the principled minimum: enforce exactly what resolution depends on, and
leave `parseUrl` legal but unconventional. It was refused because it stops halfway for no
reason that survives inspection. If one canonical spelling is right for layout, it is right
for names.

Enforcing through `wzi fmt --check` keeps the type checker out of style and gets the same CI
teeth. It was refused because a formatter that can only complain is not a formatter — `fmt`
cannot rewrite a name without breaking every call site, so the check would live in a tool
whose contract is "I fix this for you".

The acronym rule is stated rather than discovered because it is the one place a checker must
make an arbitrary call, and Rust settled the same question the same way after argument.

## Revisit if

A legitimate name is found that cannot be spelled canonically and is not an interop name —
that is, a case where the mapping clause is the wrong shape. The answer would be to widen
the mapping, not to add an exemption, since an exemption is a suppression by another name.
