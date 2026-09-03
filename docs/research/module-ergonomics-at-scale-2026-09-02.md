# Module ergonomics at compiler scale, 2026-09-02

[ADR-0092](../decisions/0092-dot-calls-reach-the-type-s-home-module.md) and
[ADR-0093](../decisions/0093-an-import-may-name-a-type.md) were accepted on the argument
that cross-module qualification is a corner case in an application and the main text in a
compiler. This record measures that against the only compiler-shaped Wizzy program the
repository has, `generated/selfhost/`: nine modules, lexer through evaluator, 47 tests.

## What was measured

Qualified cross-module references, counted as occurrences of a module binding followed by
a dot, before and after moving each module's type references onto ADR-0093 type imports.

| Module | Before | After |
| --- | ---: | ---: |
| `parser.wzi` | 151 | 29 |
| `evaluator.wzi` | 79 | 21 |
| `checker.wzi` | 67 | 25 |
| `lexer.wzi` | 20 | 4 |
| `ast.wzi` | 15 | 0 |
| `pipeline.wzi` | 7 | 6 |
| `main.wzi` | 2 | 2 |
| `tests/pipeline_test.wzi` | 2 | 2 |
| **Total** | **343** | **89** |

**254 of 343 qualifications, 74%, were removable, at a cost of 16 lines of import
declarations.** The corpus grew from 2,360 to 2,376 lines and its longest line did not
move. All 47 rehearsal tests pass on both backends, and the tree is format-clean and
warning-clean through the release CLI.

## What that says about the decision

The distribution matters more than the total. What remained after the change is exactly
what ADR-0093 does not address and did not claim to: module-qualified *functions*
(`lex.tokenize`, `diag.render`, `sema.check`), which still need a module import because a
module import is what reaches a module's functions. The 254 that disappeared were all type
and variant names, and 47 of them in the parser alone were `lex.TokenKind`, the exact
three-level shape ADR-0093 quotes as its motivating case.

So the decision is confirmed at scale in the narrow sense it was argued: it removes the
qualification cost of *types* crossing a module boundary, and it removes essentially all of
it. It does nothing for functions, and the measurement gives no reason to want it to. A
compiler reads better when `lex.tokenize` says which stage it belongs to, and reads worse
when `lex.TokenKind.Plus` says it three times in one match arm.

One import ordering note: type imports are written after the module imports they refine,
and `wzi fmt` leaves that grouping alone, so the block stays readable as "modules, then
the types taken from them."

## User-defined abstraction: retain the deferral

[ADR-0024](../decisions/0024-derived-traits.md) defers user-defined traits until the corpus
needs them, and the ROADMAP has been waiting for a specific program that cannot be written
cleanly without one. The rehearsal is now the largest candidate, and it is not that
program.

The closest thing to abstraction pressure in it is that `checker.wzi` and `evaluator.wzi`
both dispatch over the same `Expr` and `Stmt` enums. In a language with user-defined traits
that shape invites a visitor. Here it is two ordinary functions that happen to match on the
same type, and they are not a duplicated algorithm: one computes types and reports
diagnostics, the other computes values and can fail at runtime. They share a subject, not a
behavior, so a trait would abstract over nothing they actually have in common.

Nowhere in the 2,376 lines did generics with derived bounds, function values, `inout`
threading, enums, and structural data fail to express what the code needed. The deferral
stands, and this record is the evidence for it rather than an absence of evidence.

## Limits of this record

One program, written to be a rehearsal rather than a product, by an author who knew the
language's rules. It says the decided rules scale to a compiler-shaped codebase; it does
not say they scale to code written by someone meeting Wizzy for the first time, and it is
not a substitute for the friction reports the graded catalogue produces.
