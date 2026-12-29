# Positioning

This is the canonical positioning for Wizzy. Public documentation, the website,
presentations, evaluation material, and social work should cite it rather than inventing
parallel definitions.

## The answer to "why care?"

The answer is the thesis in [vision.md](../vision.md#the-thesis): six known mechanisms, designed
as one system, give a language that is safe by construction, simple to read and fast enough.
Public copy quotes that sentence or links it, and never writes a second version. The useful
supply-chain consequence is that behavior in source, compiler inference, package approval and
launch narrowing form one auditable chain, `tested` on Linux and held with M2 ([declaration](../declarations/m2.md)).

## How to present Wizzy

Present Wizzy as a finished, state-of-the-art language: what it does, in the present tense, with a
program that shows it. Public copy carries no status label, disclaimer or list of what is missing.
[Writing Wizzy documentation](../writing.md#finished-with-no-disclaimers) holds the rule, and
[claims.md](claims.md) holds the wording. Roadmap work stays in [ROADMAP.md](../../ROADMAP.md).

## Brand hierarchy

Use these in this order:

1. **Use-case story:** practical technical leverage for durable backend and userland software.
2. **Design philosophy:** **Simple source. Sophisticated compiler.**
3. **Design principle:** **Humans shouldn't have to prove what the compiler can infer.**
4. **AI-context extension:** **AI should have an easier time writing it. Humans should
   have an easier time reading it. The compiler should have the final say.**
5. **AI-context punchline:** **The model proposes. The compiler decides.**
6. **Social-only hook:** **Vibe code. Verify everything.**

The last two are hooks, not definitions of the project. The first three must still make
sense if code-generating models disappear.

## Headline candidates

Headlines to choose from:

- **Wizzy: technical leverage without source-level bookkeeping**
- **A small language surface for backend code that must explain its authority**
- **Wizzy makes package authority part of compiling and running software**
- **Can a compiler carry more of safety, ownership, and authority?**
- **Show HN: Wizzy, an evidence-bound language with enforced package authority**

The Show HN form follows that site's rules on runnable work and authorship. A title states what Wizzy
does, and leaves "first," "revolutionary," comparative superlatives and benchmark numbers out.

## Story and evidence

| Story element | What to say | What it rests on |
| --- | --- | --- |
| Readable source | Show a complete program and let the reader judge it. | An accepted syntax, the acceptance corpus, one formatter with no configuration and 130 solved algorithm problems. |
| Value semantics and memory safety | Values copy by default, `inout` is explicit, and there is no lifetime syntax. Wizzy is designed and checked for memory safety at its language boundary. | Exclusivity and linearity checks, optimized reference counting, comparisons of the VM, native code and a reference oracle, and adversarial cleanup programs. |
| Structured concurrency | Tasks live in scopes, share no mutable state, and are joined or cancelled when the scope ends. | The concurrency and law programs, schedule exploration and the `argued` transfer and cleanup cases. |
| Effect inference | The compiler infers what authority a function uses and checks its `uses` clause. | Refusal programs, `wzi effects`, compiler queries and effect rows on stored and returned function types. |
| Authority | A launch that grants less than a program needs is refused before `main`, and capability values narrow what each part holds. The compiler and the runtime enforce it inside the process. | Launch checks, scoped `--allow effect:target` grants, the root `Caps` and the capability-taking standard library, held with M2 ([declaration](../declarations/m2.md)). |
| Supply-chain review | An update that gains authority is shown as a change, and policy can deny it. | The install diff under `allow`, `warn` and `deny` policy, signed provenance and a directory registry. |
| Native performance | Wizzy compiles ahead of time with Cranelift. Quote a ratio with its workload, machine, revision and date. | [Results](../../benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine): the previous engine took 0.252 to 2.493 times the paired Go programs' time at `80cf76c` on 2026-10-29, five of the seven rows below 1.5 times. The numbers are information ([ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md)). |
| Compiler as service | Put `???` in a program and ask the compiler what fits. The same queries serve the command line, editors and tools. | Typed holes, `wzi query`, `serve`, the LSP and MCP over one query spine, with [saved sessions](../evaluate.md#ask-the-compiler). |
| Portable execution | A detached runtime with no compiler in it runs a verified portable image of a scalar program. | The portable-bytecode contract and the `wizrt` and `wizrun` crates. |
| A compiler in Wizzy | Wizzy has a compiler written in Wizzy that compiles its own source, and it shares the verifier, code generator and linker written in Rust. | [`compiler/`](../../compiler/) and the [bootstrap check](../design/compiler-architecture.md#reproducing-the-compiler), which compares two native generations. |
| Formal work | The language has a written calculus, and its laws are argued against it. | [Wizzy Core](../formal/core.md) and the [argued cases](../formal/arguments.md). |

The [claims matrix](claims.md) indexes the repository evidence for each.

## What differentiates Wizzy

Wizzy differs by composition, implementation discipline and an end-to-end authority path, from
inferred effects through package approval to a denied operation. Its ideas have important prior art:

- Koka demonstrates serious effect typing.
- Austral and other linear or capability-oriented systems demonstrate authority and
  ownership ideas.
- Rust, Vale, Pony, and others explore memory safety and ownership tradeoffs.
- Go and many structured-concurrency libraries demonstrate direct concurrency surfaces.
- Modern language servers and compiler databases demonstrate query-oriented tooling.

Wizzy brings effects, capabilities, structured concurrency, value semantics, typed holes and a query
compiler into one readable, enforceable system with one mechanism per job. The public evidence is an
end-to-end program and package that a skeptical engineer can reproduce, in
[ten minutes](../evaluate.md).

## AI is an amplifier

AI assistance must be disclosed truthfully where authorship or a community rule makes
it relevant. It is not the project's reason to exist. The useful AI-era observation is
that readable source and compiler-enforced contracts help both generated and human code:
models can propose edits, humans can review small source, and the compiler can reject
violations. This is a supporting demonstration after the systems-language and authority
case has been made.

Do not use any of these definitions:

- "Rust but easier"
- "Go but safer"
- "the best of Go, Rust, and Python"
- "a language written by AI"
- "AI-first"

They erase the actual design and make the permanent story depend on a transient tool narrative.

## Comparison discipline

Compare mechanisms against a named task and version, not entire languages. A valid
comparison explains the workload, source, compiler versions, flags, platform, raw data,
and tradeoffs. A code example may say that Wizzy omits lifetime annotations in that
example, and an authority demo may show that one package's inferred effects change. Keep the
conclusion to the task shown.

Every comparison page should include:

- the task and reason for choosing it;
- complete runnable sources;
- the exact Wizzy release and comparison tool versions;
- behavior and diagnostics, not line count alone;
- the scope of the comparison; and
- a link for corrections.

## Voice

Use direct, confident, exact language. Prefer "the compiler rejects this program" to
"unparalleled safety." Prefer "the retained record contains seven workloads" to
"blazing fast." State capabilities in the present tense and leave disclaimers out. Public
copy uses no em dash. The writing guide that applies this voice to every page is [docs/writing.md](../writing.md).

The rule covers living public prose, including the staged spec and design pages.
Protected records, generated content, and quoted programs or transcripts retain their
exact text under the [writing guide](../writing.md#rules).
