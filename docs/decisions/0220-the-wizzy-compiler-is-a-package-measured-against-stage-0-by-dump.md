# ADR-0220: The Wizzy compiler is a package, measured against stage 0 by a dump

- Status: accepted
- Date: 2026-11-21
- Amended 2026-11-21: the dump of the tree is structural, with no node numbers; request
  limits are outside the comparison; the Wizzy compiler's images need not equal stage 0's
  bytes, only its behaviour (see the note at the end)
- Extends: [ADR-0127](0127-self-hosting-closes-the-compiler-not-the-runtime.md) (where the closure is
  written and how each stage is compared), [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md)

## Problem

ADR-0127 says the compiler is rewritten in Wizzy and compared with stage 0, and ADR-0207 says how it
holds its graphs. Neither says where the source lives, how it is built and checked, or what exactly is
compared at the syntax stage, where stage 0 has no textual output a second implementation could match:
its tokens, tree and syntax diagnostics are in-memory values.

## Program

[`compiler/src/main.wzi`](../../compiler/src/main.wzi) reads a source from standard input with
`io.read_bytes` ([ADR-0215](0215-standard-output-and-input-are-exact-byte-streams.md)) and writes, with
`io.write`, one line per token, diagnostic, fix, edit and hole:

```text
token Fn 0 2
token Whitespace 2 3
token Ident 3 7
diagnostic error no-semicolons 15 16 "Wizzy has no semicolons"
fixit machine "remove it: statements end at newlines"
edit 15 16 ""
```

The corpus runner feeds it every input it knows and compares the output with stage 0's
`wizc::syntax::dump::lexed` for the same source.

## Decision

**The production compiler written in Wizzy is the package `compiler/` at the repository root, which
the corpus runner's project mode checks, formats, tests and runs like any other project. Each stage is
compared with stage 0 through a canonical text dump that both write: stage 0 as a library function,
`wizc::syntax::dump`, with no command behind it, and the Wizzy frontend as its `main` over standard
input.** The dump names kinds as Wizzy spells enum variants (`Lparen`, not `LParen`), writes byte
offsets, and quotes text with only `"`, `\`, and control characters escaped. A comparison mode of the
corpus runner samples the inputs in the commit tier and sweeps them all in the ignored soak test. The
rehearsal in `generated/selfhost/` is not a base. It stays as the corpus's compiler-shaped project until
the Wizzy frontend parses, and then it is deleted.

## Rejected

- **A `wzi` debug subcommand for the dump.** It would be user-facing surface whose only reader is the
  corpus runner, and a library call is enough for that.
- **JSON through serde.** A second implementation would have to reproduce serde_json's escaping and
  field order. A line format whose every rule is written in the dump module is smaller to match.
- **Growing `generated/selfhost/`.** It compiles a toy language over `chars()` lists. Nothing of its
  lexer or parser carries over to byte offsets and Wizzy's recovery, so building on it would mean
  rewriting it in place.
- **The compiler under `crates/`.** That tree is Rust's workspace, and the package's own loader, formatter
  and tests should see it as any project.

## Interactions

- **Memory, effects, authority, concurrency:** none. The frontend is pure except `main`, which uses
  `io`.
- **Tooling:** the corpus runner gains the `compiler` project and two tests, one sampled and one ignored.
  Stage 0 gains `wizc::syntax::dump`, which nothing else calls.
- **Native and component boundaries:** none.
- **Self-hosting:** this is where G-112's closure is written; later stages add sections to the dump
  (the tree, the checker's diagnostics) as they hold.

## Migration status

Pre-baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). No program changes meaning.

## Acceptance

`cargo test -p wizc --test corpus`: the `compiler` project checks and is canonical, and a sample of the
inputs lexes, parses and formats identically; `every_input_lexes_parses_and_formats_alike_in_wizzy_and_stage_0`,
ignored, sweeps every input.

## Rationale

A dump both sides write turns "the same frontend" into a byte comparison anyone can rerun, and keeping
it a library function adds no surface a user could come to rely on. A package at the root is what the
compiler will be once it is the compiler of record, so building it that way from the first module
avoids a move later.

## Revisit if

- A user-facing tool needs a syntax dump: it then gets a record and a command, and this function
  becomes its implementation.
- The dump's line format cannot express a later stage's output without ambiguity.

**Amended 2026-11-21.** The `parsed` half of the dump writes the tree depth first from its root,
each node as its kind and span, then its token and node children in order, then `end`, so neither
compiler's node numbering is compared. Stops at the `work` and `storage` request limits are outside
the comparison, since those limits are not verdicts ([tooling.md](../design/tooling.md)). The Wizzy
compiler's WIR-M images must verify and behave as stage 0's do, not equal their bytes; byte
equality is between the Wizzy compiler's own generations, as G-113 asks.

**Amended 2026-11-21.** The dump ends with the formatter's answer, `format` and the canonical text as
one quoted line, or `format refused` for a source with a syntax complaint or whose canonical text does not
read back as the same program (`wizc::syntax::dump::formatted` over `wizc::fmt::format`). The Wizzy frontend also formats its own output again and fails an input whose
canonical text would change, and the sweep holds the Wizzy compiler's own sources to their canonical
form.

**Amended 2026-11-21.** The outline stage is compared through `wizc::syntax::dump::outline`, over the
modules a program loads: each program module's name and path relative to the project root, its items as
written with their kind, visibility and span, its imports, the name each import binds and what it
resolves to, and the diagnostics a check shows for it up to name registration and import resolution,
sorted by span with repeats removed. Standard modules are left out, since they are the same in every
program. `wzi interface` is not compared at this stage: it prints facts the checker infers and a hash
of each checked definition, so it joins the comparison with the checker.

**Amended 2026-12-06.** The body stage is compared through `wizc::syntax::dump::bodies`: every expression and
pattern by span with its type, then every diagnostic the full check shows. An input is compared when every code
stage 0 reports for it is one that some Wizzy dump of the same sweep shows; the others are counted by their first
such code, and every count is printed. The Wizzy body pass walks the tree recursively, and the parser's nesting
limit of 256 bounds that walk: the deepest input it accepts is 253 for operator runs, parentheses, `match` and
patterns, 254 for types in annotations, and 126 for calls, postfix chains, blocks, `if` and closures, which spend
two levels per step. At those depths each family types alike in both compilers. At the limit the cost follows the
input and the dump, not the depth: a `match` of 253 arms whose missing case is nested 252 deep, a 97,000-token
input with a 44 MB dump, takes 111 s with a ready release `wzi` on the desktop, about 5 s of it in exhaustiveness.
