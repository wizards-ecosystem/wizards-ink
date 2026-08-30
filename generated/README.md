# The generated corpus

Evidence, per [ADR-0041](../docs/decisions/0041-evidence-source.md). Agents write Wizzy
programs against the specification and the compiler; the harness
([crates/wizc/tests/generated.rs](../crates/wizc/tests/generated.rs)) runs everything they
write through `check`, `fmt`, `run` and `test` on both backends and sorts what fails.

This exists because every "revisit if" in the decision corpus asks for the same thing —
*a program that should work and does not* — and nothing else in the project produces one.
The acceptance corpus is seventeen programs written by the language's own designers to
demonstrate the design, and adoption is deliberately not the success metric. Without this,
the condition that reopens a decision can never fire.

`programs/` is **not checked in**. It is a stress population, not an acceptance corpus.

## The rule for whoever generates

The point is to reproduce the position a new user is in, so the context is *restricted*,
and the restriction is the experiment:

- **Allowed**: [docs/spec/](../docs/spec/), `wzi explain <code>`, the compiler's own
  diagnostics, and the query API (`wzi serve` — `typeAt`, `expectedType`, `members`,
  `fits`, `holes`). Iterating against the compiler is not cheating; it is the thesis
  ([vision.md](../docs/vision.md)) that a compiler which can answer *what can legally
  appear here* replaces a training corpus.
- **Not allowed**: [examples/](../examples/), `crates/wizc/tests/`, the prelude source,
  and this repository's git history. A generator that has read the examples is measuring
  its memory, not the language.
- **Write the whole task**, including the parts that turn out to be awkward. A program
  abandoned because the language made it hard to say is the single most valuable output
  here, and it should be submitted with a note rather than rewritten into something easy.

## Recording a run

`runs/` holds one file per run, and it *is* checked in — the findings are the point, and
they must survive the population that produced them.

```
# 2026-08-24-<model>

model:     <exact model identifier>
volume:    <programs generated>
passing:   <n> of <volume>
context:   spec + diagnostics + queries      (or: what was actually allowed)

## Bucket 1 — compiler bugs
...
## Bucket 2 — a diagnostic that did not teach
...
## Bucket 3 — the language made this hard to say
...
```

The model and volume are recorded because **a finding is about the language only if it
does not move when the model does**. One agent failing at something is ambiguous between
"the language is hard to say this in" and "this model is bad at Wizzy"; the same failure
across models is not.

## The three buckets

| Bucket | Means | What happens |
| --- | --- | --- |
| 1 — compiler bug | a crash, a backend divergence, a formatter that will not read its own output | the harness fails the build; fix it |
| 2 — a diagnostic that did not teach | the program is wrong and the message did not say how to fix it | fix the diagnostic |
| 3 — the language made this hard to say | the program is reasonable and Wizzy has no good way to write it | **this is the evidence**; it reopens a decision |

Only bucket 1 is decided mechanically — a crash is a crash. Buckets 2 and 3 are a
judgement, which is why the harness reports rejection codes rather than guessing: one
program rejected for a code is a user error, and forty rejected for the same code is a
finding.

A program that exposes a real defect does **not** move into `examples/` wholesale. It
graduates individually, rewritten to the corpus's standard, with a human reason attached
([ADR-0016](../docs/decisions/0016-corpus-split-and-gates.md)).

## The self-hosting rehearsal

[`selfhost/`](selfhost/) is a compiler for a small language, written in Wizzy: lexer,
parser, resolver and type checker, evaluator, and structured diagnostics, over nine
modules. It exists to answer the question [ROADMAP.md](../ROADMAP.md)'s v0.4 actually
asks, which a single algorithm problem cannot: whether the language carries a compiler at
the shape and size of one. What it found is recorded in the
[pre-bootstrap readiness report](../docs/research/pre-bootstrap-readiness-2026-08-29.md),
including the two gaps that block the real bootstrap.

Like the catalogue, it is evidence rather than acceptance corpus, so it stays here and
nothing in it is promoted into [`examples/`](../examples/) wholesale.

## The graded problem catalogue

[`problems/`](problems/) is the checked-in companion evidence source from
[ADR-0068](../docs/decisions/0068-leetcode-evidence.md). Its standard algorithm solutions
span every required category, record reference and achieved complexity separately, and
compare the resulting Wizzy with Python and Rust. Unlike the disposable generated
population, every catalogue record and solution is a build input: the gate discovers them,
checks category and metadata completeness, and runs their test blocks on both backends.
