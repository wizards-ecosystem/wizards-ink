# ADR-0059: Doc Comments Are Prose; Examples Are Tests

- Status: accepted
- Date: 2026-08-25
- Amends: [ADR-0007](0007-comments-doc-comments.md)

## Problem

[ADR-0007](0007-comments-doc-comments.md) settles `///`, and
[docs.rs](../../crates/wizc/tests/docs.rs) enforces that the first paragraph reaches hover,
the rendered page and every query-API client. Undecided: whether a doc comment has
**sections** — parameters, returns, panics, examples — and whether examples in one are
checked the way spec fences will be.

This is expensive at v0.3 and not at v0.4: it is the shape of every package's rendered
documentation, so it wants deciding before packages exist.

## Decision

**A doc comment is prose.** The first paragraph is the summary; the rest is free text.

- **No sections.** No recognised headings.
- **No tags.** No `@param`, `@returns`, `@throws`.
- **No doctests.** A `///` fence is illustrative text, not compiled.
- **Examples are tests.** A code example that must stay correct is written as a
  `test "..." { }` block, which already compiles, runs and gates CI.
- If a function panics, a sentence says so. Panics are deliberately not tracked as effects
  ([07 — Errors](../spec/07-errors.md)), so prose is the channel.

```wzi
/// Parses a port from text. Panics if `text` is longer than 64 characters.
fn parse_port(text: String) -> Result<Int, PortError> { ... }

test "parse_port accepts a bare number" {
    assert try parse_port("8080") == 8080
}
```

## Rationale

The field's clearest lesson is that **tags restating the signature are noise**. Java's
`@param name the name` is the canonical failure and Python's three competing docstring
conventions are the canonical mess; Go rejected tags outright with no ill effect.

That test is unusually decisive here, because a Wizzy signature already carries what tags
elsewhere exist to say: parameter types, mutation via `inout`, effects via `uses`, and
errors via `Result<T, E>`. Only two things a documentation system might record are *not* in
the signature — panics, and examples.

Rust's headings survive for exactly that reason, and doctests are its most-praised
documentation feature. Adopting both was the main alternative and was refused on
[ADR-0020](0020-simplicity-triple.md)'s rule. Wizzy already has a mechanism for "code that
must keep working": the `test` block. An example that is not a test is an example that rots;
an example that is a test is a test. Shipping doctests would be a second place where
checked code lives, with its own extraction, its own scoping rules and its own failure
output.

The consequence accepted is that a rendered documentation page does not embed its examples
inline unless the renderer is later taught to pull them from tests. That is a tooling
question, not a language one, and it can be answered without changing anything here.

An open heading set was refused for reproducing Python's outcome: several conventions, none
canonical, tools guessing.

The fence checker being built for the spec chapters stays pointed at the spec chapters.

## Revisit if

Rendered package documentation is judged materially worse than Rust's or Go's *because*
examples are not inline, and pulling them from named tests proves insufficient. The answer
would be a convention linking a test to a function, not a second checked-code mechanism.
