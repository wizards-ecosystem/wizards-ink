# Wizzy language specification

These chapters define Wizzy's syntax and semantics under the accepted
[decision records](../decisions/). Consult [STATUS.md](../../STATUS.md) for what is
implemented and the [foundation matrix](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/foundation-law-matrix.md), frozen at the
evidence tag, for evidence by decision through ADR-0173.

| Chapter | What it settles |
| --- | --- |
| [01. Lexical](01-lexical.md) | Tokens, keywords, comments, newline-terminated statements, reserved words that exist only to power a diagnostic |
| [02. Bindings and mutation](02-bindings-and-mutation.md) | `let` / `var`, value semantics, `inout`, shadowing |
| [03. Types](03-types.md) | Scalars, structs, enums, generics, `Option` / `Result`, collections, `Task` / `Channel`, no null |
| [04. Expressions and control flow](04-expressions-and-control-flow.md) | `for` / `while` / `loop`, `if` as an expression, typed holes, ranges, tuples, precedence |
| [05. Functions](05-functions.md) | UFCS, labels and defaults, closures and escape analysis, effect clauses |
| [06. Pattern matching](06-pattern-matching.md) | `match`, exhaustiveness with an example of a missing case, guards, or-patterns |
| [07. Errors](07-errors.md) | `Result`, the `try` prefix, panics, `supervise` and `Fault`, no exceptions |
| [08. Strings](08-strings.md) | Always-on `{}` interpolation, format specs, tagged strings (design) |
| [09. Modules](09-modules.md) | `import`, `pub`, projects, `fn main()` |
| [10. Traits](10-traits.md) | `Show` / `Eq` / `Ord` / `Hash` / `Transfer` / `Copy` derived structurally; bounds are the only trait syntax; interfaces conformed to explicitly |
| [11. Concurrency](11-concurrency.md) | `spawn`, `scope` and `supervise`, `Task<T>`, `Channel<T>`, cancellation, preemption |
| [12. Resources](12-resources.md) | `resource`: structural linearity, `Copy`, moves, and one cleanup/unwind protocol |
| [13. Effects](13-effects.md) | `uses` clauses checked both ways, canonical spelling, effect-polymorphic parameters, `pub` headroom |
| [14. Packages](14-packages.md) | `wzi.toml`, the lockfile, minimal version selection, the directory registry, tree digests, the cache, and the package graph |
| [15. Foreign boundaries](15-foreign-boundaries.md) | `binding` and `component` declarations, their closed vocabularies, instantiating a component, evidence classes, the dirty entry |
| [16. Actors](16-actors.md) | `actor` declarations, handles, calls that wait, one turn at a time, lifetime at the last handle, failure; designed for M6, not built |

The generated [prelude and primitive inventory](prelude-inventory.md) lists every standard
name with its signature, authority and behavior.

Chapters 1 to 9 began as the v0.1 surface; chapters 10 to 13 add v0.2, and chapter 14 adds v0.3. Later accepted
records amend both sets. A version names a gate, not maturity
([ROADMAP](../../ROADMAP.md#program-map)), so a chapter's version label says where its
surface was first decided, not how finished it is. Every unbuilt promise remains named
where it belongs: attenuating the root capability, capability-taking operations, the install diff
and components are in chapters 13 to 15, and `Shared`, information flow and the outer library ring
are future chapters rather than hidden exceptions to this surface.

Beyond the language itself:

- [../decisions/](../decisions/): every design fork that has been settled, with rationale.
- [../design/](../design/): decided architecture past v0.1, covering memory, effects,
  authority, concurrency, tooling, and the compiler.
- [../decisions/README.md](../decisions/README.md#researched-and-not-taken): what was
  researched and refused, with the kill reason and the condition that would reopen it, so
  nobody rediscovers a good idea that was rejected for a real reason.

## Maintaining this specification

Every sample must follow the accepted decisions. The build syntax-checks each `wzi`
fence; `wzi no-parse` is the only opt-out, for deliberately invalid or non-program
fragments. Follow the [writing guide](../writing.md) and
[documentation workflow](../README.md#changing-a-fact) when editing.

The [foundation matrix](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/foundation-law-matrix.md), frozen at the evidence tag, maps the
rules accepted through ADR-0173 to their specifications and implementation evidence.
