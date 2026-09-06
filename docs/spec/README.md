# The Wizzy Specification

Thirteen short chapters, each meant to be read in a sitting. Every `wzi` fence is governed
by the build: it is syntax-checked unless `wzi no-parse` marks a deliberately invalid or
non-program fragment. That is the one opt-out. The stronger invariant is that every sample
follows every accepted [decision record](../decisions/). The live implementation and
evidence status is the [foundation matrix](../research/foundation-law-matrix.md); the
[syntax-lock handoff](../research/archive/syntax-lock-handoff-2026-08-26.md) and earlier
[foundation audit](../research/archive/audit-2026-08-26-foundations.md) are historical evidence.

| Chapter | What it settles |
| --- | --- |
| [01. Lexical](01-lexical.md) | Tokens, keywords, comments, newline-terminated statements, reserved words that exist only to power a diagnostic |
| [02. Bindings and mutation](02-bindings-and-mutation.md) | `let` / `var`, value semantics, `inout`, shadowing |
| [03. Types](03-types.md) | Scalars, structs, enums, generics, `Option` / `Result`, collections, `Task` / `Channel`, no null |
| [04. Expressions and control flow](04-expressions-and-control-flow.md) | One `for`, `if` as an expression, typed holes, ranges, tuples, precedence |
| [05. Functions](05-functions.md) | UFCS, labels and defaults, closures and escape analysis, effect clauses |
| [06. Pattern matching](06-pattern-matching.md) | `match`, exhaustiveness with witnesses, guards, or-patterns |
| [07. Errors](07-errors.md) | `Result`, the `try` prefix, panics, no exceptions |
| [08. Strings](08-strings.md) | Always-on `{}` interpolation, format specs, tagged strings (design) |
| [09. Modules](09-modules.md) | `import`, `pub`, projects, `fn main()` |
| [10. Traits](10-traits.md) | `Show` / `Eq` / `Ord` / `Hash` / `Data` derived structurally; bounds are the only trait syntax |
| [11. Concurrency](11-concurrency.md) | `spawn` and `scope`, `Task<T>`, `Channel<T>`, cancellation, preemption |
| [12. Resources](12-resources.md) | `resource`: structural linearity, `Copy`, moves, and one cleanup/unwind protocol |
| [13. Effects](13-effects.md) | `uses` clauses checked both ways, canonical spelling, effect-polymorphic parameters, `pub` headroom |

Chapters 1–9 began as the v0.1 surface; chapters 10–13 add v0.2. Later accepted records
amend both sets. Every unbuilt promise remains named where it belongs; capability values,
stored function effect rows, `Shared`, components, information flow, packages, and the
outer library ring are future chapters rather than hidden exceptions to this surface.

Beyond the language itself:

- [../decisions/](../decisions/): every design fork that has been settled, with rationale.
- [../design/](../design/): decided architecture past v0.1, covering memory, effects,
  authority, concurrency, tooling, and the compiler.
- [../decisions/README.md](../decisions/README.md#researched-and-not-taken): what was
  researched and refused, with the kill reason and the condition that would reopen it, so
  nobody rediscovers a good idea that was rejected for a real reason.
