# Writing Wizzy documentation

Write documentation for the reader's task, with the answer first and evidence beside
claims. This guide applies to the README, the site, and canonical documents under
`docs/`. Read it before editing; use the [checklist](#review-checklist) during review.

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
chapters use `wzi` fences, with `wzi no-parse` for a deliberately invalid fragment, and
review parses them. [Writing Wizzy](wizzy.md) types no code: a link to a corpus file alone
on its line, or in a table row, is replaced by the file's text, and `#name` narrows it to
the lines marked `// #name`, the line refused with that code, or the items so named.
For anything runnable, state the working directory, the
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

## What review decides

No test binds the docs to the code. Documentation is reviewed against the code after a
milestone or release: links and anchors, metadata, a second page-level heading, drift in the
agent reference and the Markdown twins, spec fences that do not parse, em dashes in
published copy, a forbidden claim stated without its caveat, a guarantee without an
evidence class, a named decision or roadmap row that does not exist, and a CLI table that
disagrees with `wzi --help`. Beyond those, the rest is editorial judgment: whether a term is defined before it is used,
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
9. The owning file was edited, and the views regenerated (`node scripts/generate_agent_reference.mjs` for the agent reference).

## Before and after

| Problem | Before | After |
| --- | --- | --- |
| Abstract claim | "Compiler-carried technical leverage" | Name the checks: values do not alias, failures are handled or propagated, and tasks stay inside their starting scope. |
| Undefined term | "A `uses` clause declares authority." | "An effect is a kind of authority a function may exercise: `io` for the console, `fs.read` for reading files. A `uses` clause names the permitted effects." |
| Slogan heading | "Behavior stays honest" | "Authority is checked before main runs" |
| Incomplete procedure | Commands without a starting directory or result | State the working directory, run the commands, and quote the observed output. |
| Process in a tutorial | "CI compares the two backends." | Explain what the example prints. Put the verification procedure in contributor documentation. |

A shorter caveat must keep the same boundary. For example: "Holding the root is not an
enforcement mechanism by itself. The standard library narrows it into capability values,
but the ambient forms of its operations remain, so a program that takes no `Caps` is
still ambient." Keep that limitation beside any root-capability claim;
[STATUS.md](../STATUS.md) owns the fact and [claims.md](launch/claims.md) governs its use.

## Passages to leave alone

These already do what the guide asks, and a future edit should not touch them for style.

- [Specification chapter 7](spec/07-errors.md), on `try`: "`try expr` unwraps an `Ok`,
  or immediately returns the `Err` from the enclosing function". The rule, the mechanism,
  and the example follow in that order.
- [design/resources.md](design/resources.md): "`resource` is a semantic contract.
  Uniqueness inference is an invisible optimization. The first may produce compile errors;
  the second never may." Two mechanisms, one boundary, no adjectives.
- The status block in [STATUS.md](../STATUS.md): every row states a fact, where it stops,
  and its evidence, and the fact matters more than the phrasing.
