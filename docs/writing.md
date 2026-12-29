# Writing Wizzy documentation

Write documentation for the reader's task, with the answer first, in the voice of a finished,
state-of-the-art language. This guide applies to the README, the site, and canonical documents under
`docs/`. Read it before editing; use the [checklist](#review-checklist) during review.

## Voice

Write as a maintainer who knows the language explaining it to a programmer. Be direct and
specific. Say what the compiler does, what a command prints, and what a rule covers. Show a
benefit with its mechanism or an example beside it. State Wizzy's ambition exactly, in facts
rather than adjectives.

### Finished, with no disclaimers

This is the owner's rule for every public page: describe Wizzy as finished and state of the art,
lead with what it does, and never hedge.

- **Present tense, capability first.** "`wzi build` links a standalone executable on x86-64
  Linux", not "`wzi build` currently only supports Linux".
- **No status hedges.** Leave out "experimental", "pre-release", "early", "not for production",
  "not yet", "so far", "for now", "may change", "aims to", and any banner or callout that warns the
  reader off.
- **No sentence whose only job is to say something is missing or unproven.** Delete it. Planned work
  belongs in [ROADMAP.md](../ROADMAP.md).
- **A boundary is a fact or an instruction.** When the reader needs one to use Wizzy correctly, state
  it positively: the platform it runs on, the flag to pass, the thing to do first.
- **Direct is not inflated.** A capability, number, platform or guarantee appears only when the code
  and its records support it. Leave out what they do not support; never write the opposite.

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
| Concept | The mechanism, why it was chosen, an example, and the tradeoff it settles |
| Project page | Purpose, capabilities, or contribution requirements, without interrupting language instruction |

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

**Scope.** Write the claim at the scope it holds, so nothing needs to follow it: "tasks share no
mutable state" needs no second sentence. Put a usage boundary where the reader acts on it, once, as an
instruction. [STATUS.md](../STATUS.md#operating-notes) collects the operating notes.

**Claims and evidence.** The [claims matrix](launch/claims.md) gives the wording for each public
claim and records what the claim rests on. In the reference, design and status pages, a
guarantee names its evidence class in the paragraph that claims it, using the closed vocabulary
of [design/formal.md](design/formal.md): `implemented`, `tested`, `specified`, `argued`,
`mechanized`, `assumed`, or `cited`. Describe what ships in the present tense and keep plans in the
roadmap. A passing test is `tested`, not a proof, and a measured number is quoted exactly, with its
machine and date.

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
published copy, a hedge or disclaimer, a claim its records do not support, a guarantee without
an evidence class on a reference, design or status page, a named decision or roadmap row that does not exist, and a CLI table that
disagrees with `wzi --help`. Beyond those, the rest is editorial judgment: whether a term is defined before it is used,
whether a heading names its subject, whether an example matches its explanation, whether
a claim is supported. A phrase match cannot decide those, so there is no automated word list,
reading-grade target, sentence-length quota, or AI detector, and none should be added.
Technical vocabulary and correct punctuation are never defects.

## Review checklist

1. The reader and their goal are clear, and the first paragraph answers them.
2. Every term is defined at first use or linked to its definition.
3. Every claim is true of the code today and written at the scope it holds.
4. No sentence hedges, apologizes, warns the reader off or lists what is absent.
5. Every runnable example states directory, command, and a result quoted from a run.
6. Every heading names its subject.
7. Every benefit has its mechanism or an example beside it.
8. Normative words are unchanged.
9. The owning file was edited, and the views regenerated (`node scripts/generate_agent_reference.mjs` for the agent reference).

## Before and after

| Problem | Before | After |
| --- | --- | --- |
| Abstract claim | "Compiler-carried technical leverage" | Name the checks: values do not alias, failures are handled or propagated, and tasks stay inside their starting scope. |
| Status hedge | "Wizzy is experimental and not for production use." | "Wizzy is a programming language for backend and userland software." |
| Missing-feature sentence | "Windows executables are not supported yet." | "`wzi build` links standalone executables on x86-64 Linux." |
| Trailing caveat | "Launch grants limit a program. This is not an operating-system sandbox." | "The compiler and the runtime enforce launch grants inside the process. Isolate untrusted native code with the operating system." |
| Undefined term | "A `uses` clause declares authority." | "An effect is a kind of authority a function may exercise: `io` for the console, `fs.read` for reading files. A `uses` clause names the permitted effects." |
| Slogan heading | "Behavior stays honest" | "Authority is checked before main runs" |
| Incomplete procedure | Commands without a starting directory or result | State the working directory, run the commands, and quote the observed output. |
| Process in a tutorial | "CI compares the two backends." | Explain what the example prints. Put the verification procedure in contributor documentation. |

Rewording keeps the facts. Of the root capability, write that a permitted launch hands `main` a root
no program can construct, and that the standard library narrows it into capability values its
operations take. Do not write that holding the root sandboxes a program: that is a different claim.
[STATUS.md](../STATUS.md) owns the fact and [claims.md](launch/claims.md) gives the wording.

## Passages to leave alone

These already do what the guide asks, and a future edit should not touch them for style.

- [Specification chapter 7](spec/07-errors.md), on `try`: "`try expr` unwraps an `Ok`,
  or immediately returns the `Err` from the enclosing function". The rule, the mechanism,
  and the example follow in that order.
- [design/resources.md](design/resources.md): "`resource` is a semantic contract.
  Uniqueness inference is an invisible optimization. The first may produce compile errors;
  the second never may." Two mechanisms, one boundary, no adjectives.
- The fact table that opens [STATUS.md](../STATUS.md): every row states a fact and its evidence, and
  the fact matters more than the phrasing.
