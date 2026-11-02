# The generated corpus

This directory holds the generated evidence of
[ADR-0041](../docs/decisions/0041-evidence-source.md). Agents write Wizzy programs
against the specification and the compiler; the harness
([crates/wizc/tests/generated.rs](../crates/wizc/tests/generated.rs)) runs everything they
write through `check`, `fmt`, `run` and `test` on both backends and sorts what fails.

Generated programs test whether a new user can express a complete task using the spec
and compiler feedback. They complement the designer-written acceptance corpus and supply
reproducible evidence for a decision's revisit conditions.

`programs/` is **not checked in**. It is a stress population, not an acceptance corpus.

## The rule for whoever generates

The point is to reproduce the position a new user is in, so the context is *restricted*,
and the restriction is the experiment:

- **Allowed**: [docs/spec/](../docs/spec/), `wzi explain <code>`, the compiler's own
  diagnostics, and the query API (`wzi serve`: `typeAt`, `expectedType`, `members`,
  `fits`, `holes`). Iterating against the compiler is allowed: ADR-0041 tests whether a
  compiler that can answer *what can legally appear here*
  ([vision.md](../docs/vision.md)) can stand in for a training corpus.
- **Not allowed**: [examples/](../examples/), `crates/wizc/tests/`, the prelude source,
  and this repository's git history. A generator that has read the examples is measuring
  its memory, not the language.
- **Write the whole task**, including the parts that turn out to be awkward. A program
  abandoned because the language made it hard to say is the single most valuable output
  here, and it should be submitted with a note rather than rewritten into something easy.

## Recording a run

A run's record stays outside the tree: the findings are the point, so file each one against
its roadmap row, and keep the record with the evidence bundle.

```
# 2026-08-24-<model>

model:     <exact model identifier>
volume:    <programs generated>
passing:   <n> of <volume>
context:   spec + diagnostics + queries      (or: what was actually allowed)

## Bucket 1: compiler bugs
...
## Bucket 2: a diagnostic that did not teach
...
## Bucket 3: the language made this hard to say
...
```

The model and volume are recorded because **a finding is about the language only if it
does not move when the model does**. One agent failing at something is ambiguous between
"the language is hard to say this in" and "this model is bad at Wizzy"; the same failure
across models is not.

## The three buckets

| Bucket | Means | What happens |
| --- | --- | --- |
| 1: compiler bug | a crash, a backend divergence, a formatter that will not read its own output | the harness fails the build; fix it |
| 2: a diagnostic that did not teach | the program is wrong and the message did not say how to fix it | fix the diagnostic |
| 3: the language made this hard to say | the program is reasonable and Wizzy has no good way to write it | **this is the evidence**; it reopens a decision |

Only bucket 1 is decided mechanically: a crash is a crash. Buckets 2 and 3 are a
judgement, which is why the harness reports rejection codes rather than guessing: one
program rejected for a code is a user error, and forty rejected for the same code is a
finding.

A program that exposes a real defect does **not** move into `examples/` wholesale. It
graduates individually, rewritten to the corpus's standard, with a human reason attached
([ADR-0016](../docs/decisions/0016-corpus-split-and-gates.md)).

## The self-hosting rehearsal

[`selfhost/`](selfhost/) is a compiler for a small language, written in Wizzy: lexer,
parser, resolver and type checker, evaluator, and structured diagnostics, over ten
source modules. It tests whether Wizzy can express a program shaped like a compiler; it does
not compile Wizzy or establish self-hosting. [STATUS.md](../STATUS.md) owns current
limitations; [compiler architecture](../docs/design/compiler-architecture.md#stage-0-and-self-hosting)
and [ROADMAP.md](../ROADMAP.md#program-map) own the bootstrap contract and acceptance.

Like the catalogue, it is evidence rather than acceptance corpus, so it stays here and
nothing in it is promoted into [`examples/`](../examples/) wholesale.

### Rehearsal evidence

The 2026-08-29 rehearsal reported 2,213 lines over nine source modules plus its test
module, with 44 tests. It exposed the missing character/code-point conversion and checked
integer operations, awkward embedded-source quoting, module-boundary UFCS and imported
variant qualification. [ADRs 0089 through 0093](../docs/decisions/README.md) own those
accepted repairs. Its `Map.remove` complexity finding and measured timings remain in
[ADR-0095](../docs/decisions/0095-removing-a-map-entry-is-constant-time.md); the separate
scheduler fan-out measurements remain in
[benchmarks/memory/RESULTS.md](../benchmarks/memory/RESULTS.md).

The 2026-09-01 follow-up started from commit `0b8b7ed` and reported a second rehearsal of
2,360 lines and 47 passing tests on both backends. That rehearsal's final source
manifest is not retained with those counts; they are historical reported evidence, not
qualification of the current tree. The recorded modernization removed the evaluator's
45-line checked-arithmetic helpers and associated sentinels and special cases, 55 net
production lines. Converting all 32 existing embedded-source blocks to `raw` removed
129 doubled-brace escapes. The lexer decoded Unicode escapes with `code_point`, checked
accumulation and `character`, rejecting surrogates, values above `0x10FFFF`, bad digits
and escapes longer than six digits. A 256-level parser nesting budget and three new
Unicode/nesting tests joined the extended integer-boundary test.

That follow-up reported no missing bootstrap primitive or backend divergence and
recommended keeping an executable rehearsal while the language changed. Its proposed
full-version stability interval and bootstrap subset are superseded by
[ADR-0126](../docs/decisions/0126-stability-is-earned-in-stages.md) and
[ADR-0127](../docs/decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md).
It counted four post-freeze surface changes: raw strings, type imports, leading-operator
continuation and intent-specific loops (ADRs 0091, 0093, 0096 and 0117). These facts explain
the historical rationale in those later decisions; they create no current waiting period,
fixed guest-depth limit or bootstrap declaration.

The current source is [`selfhost/`](selfhost/), and
[`crates/wizc/tests/selfhost.rs`](../crates/wizc/tests/selfhost.rs) owns its checks.
Ordinary tests check that the source is clean and canonical, and run the folding
transformation's tests on both backends.
Running all of the rehearsal's own tests on both backends is an explicitly ignored nightly
check; a passing ordinary test run does not establish that full rehearsal result.

## The graded problem catalogue

[`problems/`](problems/) is the checked-in companion evidence source from
[ADR-0068](../docs/decisions/0068-leetcode-evidence.md). Its standard algorithm solutions
span every required category, record reference and achieved complexity separately, and
compare the resulting Wizzy with Python and Rust. Unlike the disposable generated
population, every catalogue record and solution is a build input: the gate discovers them,
checks category and metadata completeness, and runs their test blocks on both backends.
