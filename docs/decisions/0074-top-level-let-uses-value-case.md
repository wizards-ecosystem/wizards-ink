# ADR-0074: Top-Level `let` Uses Value Case

- Status: accepted
- Date: 2026-08-26
- Supersedes: [ADR-0021](0021-calls-and-constants.md) decision 4's
  `UPPER_SNAKE_CASE` convention
- Amends: [ADR-0055](0055-naming-is-checked.md)

## Problem

ADR-0021 calls for `UPPER_SNAKE_CASE` module constants. ADR-0055 later makes naming a
checked grammar: values are `snake_case`, while a bare uppercase name is an enum variant.
One top-level declaration cannot obey both rules, and treating constants as an exception
would make the same token shape mean a variant or a value depending on lookup:

```wzi
let MAX_RETRIES = 3

fn main() {
    print("{MAX_RETRIES}") // constant under ADR-0021, variant shape under ADR-0055
}
```

The contradiction must be resolved before naming or bare-variant resolution can be
implemented.

## Decision

**A top-level `let` uses `snake_case`, like every other value binding.**

```wzi
let max_retries = 3

fn main() {
    print("{max_retries}")
}
```

`UPPER_SNAKE_CASE` top-level names receive the same noncanonical-value-name error as any
other uppercase value. The diagnostic and migration rename the declaration and every
resolved reference across the project; a formatter does not rewrite identifiers.

Case remains grammar without a symbol-table exception:

- lowercase bare names are value bindings;
- uppercase bare names are types or enum variants in their respective positions.

The declaration's top-level position and `let` keyword already communicate that the value
is a module constant. No second casing system is needed to repeat that fact.

## Rationale

Keeping `UPPER_SNAKE_CASE` would require type-directed name classification, the exact
mechanism ADR-0055 removes because a misspelled variant can silently become a binding. It
would also force tools to ask resolution whether uppercase syntax is a variant before they
can classify it.

Uniform value case makes moving a constant into a function, extracting a local constant to
module scope, and renaming through either boundary ordinary semantic refactors. The lost
visual distinction is already stated by `let` and module placement and is not worth a
grammar exception.

## Revisit if

Readers repeatedly mistake module constants for mutable or per-call state in real code.
Any replacement must preserve syntax-only distinction between values and variants; it
cannot restore lookup-dependent uppercase values.
