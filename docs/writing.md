# Writing Wizzy documentation

This is the house style for every page a reader sees: the README, the site, and the
canonical documents under `docs/` that the site stages.

Read it before changing documentation. It is short on purpose; the review checklist at
the end is the part to keep open while editing.

## Voice

Write as a maintainer who knows the language explaining it to a programmer. Be direct and
specific. Say what the compiler does, what a command prints, and where a rule stops. Do
not praise the design or announce that something matters; a benefit needs a mechanism or
an example beside it. Preserve Wizzy's ambition by stating it exactly, with its evidence,
rather than by adjectives.

## The reader comes first

Before editing a page, decide who reads it, what they already know, and what they should
be able to do or understand afterward. Then:

- Give the answer first. Open with the definition, behavior, result, or instruction the
  reader came for. No warm-up paragraph, no summary that repeats the page.
- Define a term where it first matters, then use that term consistently. Do not assume
  the reader knows compiler internals, research vocabulary, or the project's milestone
  names. `value semantics`, `authority`, `capability`, `effect`, `green task`,
  `resource`, and `typed hole` get a definition in a sentence, not a synonym.
- Keep the page usable on its own. Explain enough locally to answer its question, and link
  to the canonical owner of the fact for the deeper treatment. A page that is only links
  makes the reader assemble the answer.
- Keep project process out of instruction. A tutorial says what the program prints; how
  CI checks that program belongs in contributor material.

## Page forms

Not every page has the same outline, but each form has things it must contain.

| Form | Must contain |
| --- | --- |
| Tutorial (Learn) | Prerequisites, complete steps in order, and the observable result of each step, quoted from a real run |
| How-to (Guides) | The task, the commands, the expected output, and how to recover from the problems a reader is likely to meet |
| Reference | Syntax, behavior, defaults, constraints, and errors, stated accurately and in a consistent shape across entries |
| Concept | The mechanism, why it was chosen, an example, and the tradeoff or limitation |
| Project page | Purpose, status, or contribution requirements, without interrupting language instruction |

Headings name a subject or answer a recognizable question. A slogan such as "Behavior
stays honest" is not a heading; "Authority is checked before main runs" is. Split a
section that groups unrelated features under one slogan.

## Rules

**Terminology.** One name per concept. The compiler's own words win: a diagnostic code,
a command name, and a spec term are spelled as the tool spells them. A retired term stays
retired; the [positioning document](launch/positioning.md) lists the vocabulary to avoid.

**Examples.** Use checked sources. Site pages embed programs from `examples/site/`; spec
chapters use `wzi` fences that the build syntax-checks, with `wzi no-parse` for a
deliberately invalid fragment. For anything runnable, state the working directory, the
inputs, the command, and the result, and quote the result from a run rather than from
memory. Mark omitted context in an excerpt.

**Caveats.** A limitation stays beside the claim it qualifies, in the same paragraph.
Remove defensive commentary that repeats a caveat the reader has already seen; never move
a necessary caveat somewhere the reader is unlikely to look.

**Claims and evidence.** Public wording is bound by the [claims matrix](launch/claims.md):
what may be said, on which surface, and with which caveat. A guarantee names its evidence
class in the paragraph that claims it, using the closed vocabulary of
[design/formal.md](design/formal.md): `implemented`, `tested`, `specified`, `argued`,
`mechanized`, `assumed`, or `cited`. Say whether a statement is current, designed,
measured, or future whenever the boundary is not obvious. Never present a design as
shipped, a passing test as a proof, or one measurement as a general result.

**Normative words.** "Must", "may", "always", "only", "never", and "exactly once" are
rules, not style. Do not soften or strengthen one while editing prose around it. When a
specification and the implementation disagree, record the specific conflict for the owner;
do not resolve it by choosing wording.

**Ownership.** Edit the file that owns a fact ([docs/README.md](README.md) names it) and
let the views regenerate. Never hand-edit a staged page, a generated export, or a copied
block. Never add a second summary of status or a second copy of a measurement.

**Links.** Relative Markdown links to the canonical file. Link text says what the target
is ("the effects reference", "ADR-0123"), never "here". A staged page's description is
its first paragraph, so the first paragraph of a canonical document is a complete sentence
that describes the page.

**Protected records.** Decision records, dated research, raw evidence, license text, and
immutable release snapshots are not restyled. Improve the navigation around them.

## What review decides and what tests decide

Tests catch objective defects, and they already exist: broken links and anchors, missing
metadata, a second page-level heading, generated drift in the agent reference and the
Markdown twins, spec fences that do not parse, em dashes in published copy, a forbidden
claim stated without its caveat, a guarantee without an evidence class, a named decision or
roadmap row that does not exist, and a CLI table that disagrees with `wzi --help`.

Everything else is editorial judgment: whether a term is defined before it is used,
whether a heading names its subject, whether an example matches its explanation, whether
a claim is supported. A phrase match cannot decide those, so there is no word list,
reading-grade target, sentence-length quota, or AI detector, and none should be added.
Technical vocabulary and correct punctuation are never defects.

## Review checklist

1. The reader and their goal are clear, and the first paragraph answers them.
2. Every term is defined at first use or linked to its definition.
3. Every claim is current, designed, measured, or future, and says which.
4. Every caveat sits beside the claim it qualifies.
5. Every runnable example states directory, command, and a result quoted from a run.
6. Every heading names its subject.
7. No sentence only praises the design.
8. Normative words are unchanged.
9. The owning file was edited, and the views regenerated.
10. `cargo test` documentation tests, `pnpm --dir site check`, and
    `node scripts/generate_agent_reference.mjs --check` pass.

## Before and after

Each pair is a real passage from this repository and the edit that replaced it.

**Replace an abstract claim with what happens** (`site/src/content/docs/learn/index.md`).

Before: "Wizzy is an experimental language for compiler-carried technical leverage."

After: "Wizzy is an experimental language for backend and userland programs. Its compiler
checks that values never alias, that failures are handled or propagated, that tasks stay
inside the scope that started them, and that a program does not reach more of the host
than it declares."

Why: "compiler-carried technical leverage" names a thesis, not a behavior. The reader of
the Learn index needs to know what the compiler will do for them.

**Define the term before using it** (`site/src/content/docs/learn/tour.mdx`).

Before: "A `uses` clause declares the authority a function promises to permit. The
compiler infers actual authority across the call graph and requires it to fit that
declaration. Public APIs may reserve compatible headroom."

After: "An effect is a kind of authority a function may exercise: `io` for the console,
`fs.read` for reading files, `net` for the network. Every function's signature carries a
`uses` clause naming the effects it may use, and the compiler infers the true set across
every call, so a clause that says less than the body does is an error."

Why: the original used "authority", "call graph", and "headroom" before defining any of
them. The rewrite defines effect and authority with three concrete examples, then states
the rule.

**Make the heading name its subject** (`site/src/pages/index.astro`).

Before: "Behavior stays honest".

After: "Authority is checked before main runs".

Why: the section is about the compiler inferring authority and refusing a launch that
exceeds its grant. The new heading says so; the old one could head any section.

**Give a procedure its directory and its result** (`site/src/content/docs/learn/first-project.md`).

Before: a command list starting with `cargo build -p wzi --locked`, followed by "The
generated project contains source, tests, an `AGENTS.md` with the project workflow and
authority rules, and a `CLAUDE.md` that imports that single authored instruction source."

After: "This page assumes you have built the toolchain and are in the repository root, so
the binary is at `target/debug/wzi`." Then, per command, what it prints: "`wzi new` prints
`created hello_wizzy/` and writes four files"; "`wzi run` runs `fn main()` and prints
`Hello, Wizzy!`", with the test summary quoted.

Why: a tutorial step needs a starting point and an observable result. The reader can now
tell whether each step worked.

**Keep the caveat beside the claim, and repair the sentence** (`site/src/content/docs/reference/capabilities.mdx`).

Before: "Holding a root is not yet an enforcement mechanism. Nothing in the standard
library asks for one, so a program that ignores its `caps` parameter reaches the same host
surface as a program that takes it, and authority remains ambient below the entry. What
the root buys today is that the value attenuation will start from exists and cannot be
forged."

After: "Holding the root is not yet an enforcement mechanism. No standard-library
operation asks for it, so a program that ignores its `caps` parameter reaches the same host
surface as one that uses it, and authority below the entry is still ambient. What the root
provides today is a starting point that attenuation can build on and that no program can
forge."

Why: the last sentence was ungrammatical, and the caveat is material: the status page
states it and the claims matrix requires it in the same passage as any mention of the
root. The rewrite keeps every condition and fixes only the wording.

**Remove project process from a tutorial** (`site/src/content/docs/learn/tour.mdx`).

Before: "The site runs this program, checks its test block, compares its stdout, and runs
the same non-concurrent source on the VM and reference tree walker."

After: "`exposed` copies `service` into `next`, pushes a port, and returns the new value.
The original is untouched, so the program prints:" followed by the two output lines.

Why: a first-time reader wants to know what the program does. How CI checks the example
is stated once, on the Checked examples page and in `examples/site/README.md`.

**Split a slogan section into its subjects** (`site/src/pages/index.astro`).

Before: a pillar titled "Modern guarantees without the tax" covering memory safety,
value semantics, immutability, `Result`, exhaustive matching, the formatter, and
structured concurrency in one paragraph.

After: the pillar is titled "Checks on every ordinary program" and each sentence names
one check and its mechanism: values do not alias and `inout` marks both ends of a
mutation; failures use `Result` and prefix `try`; a `match` covers every case; on the VM,
green tasks use `spawn` inside `scope`.

Why: the old title promised a benefit without saying which; the new one names the subject
that unites the paragraph, and each sentence carries its own mechanism.

## Passages to leave alone

These already do what the guide asks, and a future edit should not touch them for style.

- [Specification chapter 7](spec/07-errors.md), on `try`: "`try expr` unwraps an `Ok`,
  or immediately returns the `Err` from the enclosing function". The rule, the mechanism,
  and the example follow in that order.
- [design/resources.md](design/resources.md): "`resource` is a semantic contract.
  Uniqueness inference is an invisible optimization. The first may produce compile errors;
  the second never may." Two mechanisms, one boundary, no adjectives.
- The status block in [STATUS.md](../STATUS.md): every row states a fact, where it stops,
  and its evidence, and the wording is pinned by a test because the fact matters more than
  the phrasing.
