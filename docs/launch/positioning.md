# Positioning

This is the canonical positioning for Wizzy. Public documentation, the website,
presentations, evaluation material, and social work should cite it rather than inventing
parallel definitions.

## The answer to "why care?"

<!-- thesis:start -->
Wizzy is a frontier-first, human-first, evidence-bound programming language. Its job is to turn the strongest applicable results from modern programming-language research into practical leverage: more power, speed, safety, correctness, security, concurrency, and toolability, without making ordinary programmers carry the full complexity of those guarantees by hand. It is broadly applicable, with a center of gravity in durable backend and userland software: long-lived services, command-line tools, compilers, build and package tools, automation, local applications, data systems, and the userland of an operating system.

Readability is not the reason to choose Wizzy. It is a non-negotiable constraint on how Wizzy delivers technical power: the compiler carries the difficult, mechanically checkable reasoning while the programmer-facing model stays small, useful, and predictable. Human engineers receive the complete language, tooling, diagnostics, and documentation without any AI system; rich compiler facts also give coding agents less room to guess. Every claim about what the language guarantees names its evidence, and public wording never outruns the strongest retained evidence.
<!-- thesis:end -->

The strongest truthful story is not "another syntax." It is one connected contract:

1. value semantics make ownership the normal case without lifetime syntax;
2. structured concurrency keeps task lifetime and cancellation inside visible scopes;
3. effects make important behavior available to compiler tools;
4. authority can be reported and narrowed at the program boundary; and
5. the planned package boundary can turn newly acquired authority into a reviewable
   dependency change and enforce that approval at runtime.

The current tree substantially implements the first four at its present scope. The
fifth is M2 work, not a current claim. If Wizzy completes that path,
it offers a useful systems-language answer to modern software supply-chain review:
behavior in source, compiler inference, package approval, and runtime enforcement can
be one auditable chain.

## Release boundary

Wizzy is experimental and pre-release. Its first credible public milestone is Gate 2:
the Foundation Baseline, self-hosting fixed point, package and capability boundary,
foreign boundaries, installable artifacts, governance, and honest public documentation
held together at one revision. Until then every feature is described at its current
evidence class and no roadmap item is presented as shipped.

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

These are candidate structures to validate against the actual release, not reserved
claims:

- **Wizzy: technical leverage without source-level bookkeeping**
- **A small language surface for backend code that must explain its authority**
- **Wizzy makes package authority part of compiling and running software**
- **Can a compiler carry more of safety, ownership, and authority?**
- **Show HN: Wizzy, an evidence-bound language with enforced package authority**

The Show HN form is usable only after its runnable and authorship constraints pass.
Avoid "first," "revolutionary," "production-ready," comparative superlatives, or a
benchmark number in the title.

## Evidence pressure test

| Story element | What the current tree supports | Boundary on public wording | Next evidence |
| --- | --- | --- | --- |
| Readable source | An accepted syntax, acceptance corpus, formatter, generated problem catalogue, and explicit simplicity decisions. | Readability is a design goal and observable property, not a proven universal fact. Show code and let readers judge. | Independent onboarding and code-review studies. |
| Value semantics and memory safety | Value semantics, inout exclusivity, structural linear resources, optimized reference-counted heap, interpreter/VM/native tests, and adversarial cleanup work. | Say "designed and checked for memory safety at the language boundary" while experimental. Do not imply a `mechanized` soundness proof or audit. | Close all known soundness issues, publish adversarial tests and model status. |
| Structured concurrency | Scope-owned tasks, cancellation and resource cleanup are `specified` and exercised on the VM runtime. | Say "structured concurrency on the current VM." Do not promise deterministic schedules or OS-thread race safety. | Capability-aware runtime tests, broader scheduler work, external evaluation. |
| Effect inference | Rank-1 inference and enforcement, diagnostics, `wzi effects`, and compiler queries exist. | Do not imply effect rows are stored in function types; that remains v0.3 work. | Land effect rows in types and package integration. |
| Authority | Declared and inferred summaries, launch checking and `--allow` boundary narrowing exist at current scope. | Do not call this a complete sandbox or claim scoped path/host attenuation. Capability values, package approvals, and full enforcement remain work. | End-to-end v0.3 capability and package gate. |
| Supply-chain review | Design and compiler pieces show how authority can become reviewable. | Install-time dependency authority diffs and approval flows are future. The launch story is unavailable until they run end to end. | Signed package fixture with authority diff, approval, denial, and attenuated execution. |
| Native performance | A retained schema-3, five-sample Windows record holds all seven project-specific rows against Go under the documented gate. | Quote individual ratios only with environment, sample count, scope, SHA, and slower rows. Never say "faster than Go" generally. | Repeat on supported release platforms and preserve raw records. |
| Compiler as service | Typed holes, queries, LSP, MCP, service protocols, editor-buffer handling, and persistent query-spine routing exist at the tested protocol scope. | Supporting demo only. State exact commands and schema at the release SHA. The checker still invalidates as one whole-program query. | Finer checker invalidation, interoperability transcripts, and retained project-scale measurements. |
| Portable execution | A versioned, verified portable-bytecode contract exists for its implemented subset; a WebAssembly smoke target is not a component backend. | Do not claim full-language portable bytecode, WASI components, or broad OS portability. | Close the bytecode surface and land v0.3 WebAssembly/component output. |
| Self-hosting | `generated/selfhost/` is a checked rehearsal that exercises planned source structure. | Always call it a rehearsal. It is not the compiler that builds the compiler. | Reproducible bootstrap and a meaningful compiler implementation in Wizzy. |
| Formal work | Core laws and theorem obligations are written down; current maturity labels distinguish `specified`, `argued`, and `mechanized`. | `Specified` does not mean proved. No theorem is presently marketed as `mechanized`. | Proof artifacts or a clearly scoped independent argument. |

Primary repository evidence is indexed in the [claims matrix](claims.md).

## What differentiates Wizzy

The defensible differentiation is composition, implementation discipline, and the
planned end-to-end authority path. Individual ideas have important prior art:

- Koka demonstrates serious effect typing.
- Austral and other linear or capability-oriented systems demonstrate authority and
  ownership ideas.
- Rust, Vale, Pony, and others explore memory safety and ownership tradeoffs.
- Go and many structured-concurrency libraries demonstrate direct concurrency surfaces.
- Modern language servers and compiler databases demonstrate query-oriented tooling.

Wizzy therefore does not claim invention of effects, capabilities, structured
concurrency, value semantics, typed holes, or query compilers. Its case is that those
mechanisms can form one readable, enforceable system with one mechanism per job. The
right public proof is an end-to-end program and package, plus evidence that a skeptical
engineer can reproduce, not a novelty adjective.

## AI is an amplifier

AI assistance must be disclosed truthfully where authorship or a community rule makes
it relevant. It is not the project's reason to exist. The useful AI-era observation is
that readable source and compiler-enforced contracts help both generated and human code:
models can propose edits, humans can review small source, and the compiler can reject
violations. This is a supporting demonstration after the systems-language and authority
case has been made. The concrete disclosure practice, one human-written statement
repeated on every public surface plus a published accountability rule, is specified in
[earned media](earned-media.md#ai-provenance-disclosure).

Do not use any of these definitions:

- "Rust but easier"
- "Go but safer"
- "the best of Go, Rust, and Python"
- "a language written by AI"
- "AI-first"

They erase the actual design, provoke comparisons the evidence cannot settle, and make
the permanent story dependent on a transient tool narrative.

## Comparison discipline

Compare mechanisms against a named task and version, not entire languages. A valid
comparison explains the workload, source, compiler versions, flags, platform, raw data,
and tradeoffs. A code example may say that Wizzy omits lifetime annotations in that
example. It may not conclude that Wizzy is simpler in all programs. An authority demo
may show that one package's inferred effects change. It may not claim that other
ecosystems have no security controls.

Every comparison page should include:

- the task and reason for choosing it;
- complete runnable sources;
- the exact Wizzy release and comparison tool versions;
- behavior and diagnostics, not line count alone;
- limitations and features the comparison omits; and
- a link for corrections.

## Voice

Use direct, technically modest language. Prefer "the compiler rejects this program" to
"unparalleled safety." Prefer "the retained record contains seven workloads" to
"blazing fast." Label each statement as current, designed, measured, or future when the
boundary is not obvious. Public copy uses no em dash. The writing guide that applies this
voice to every page is [docs/writing.md](../writing.md).

That rule covers everything written to be read now: the README, the roadmap, the vision,
this directory, `STATUS.md`, the authored site pages, and the normative spec and design
documents the site stages from `docs/`. It stops at the record. Accepted decisions in
`docs/decisions/` and dated audits in `docs/research/` are evidence of what was decided
and when, so they are not restyled after the fact, and `docs/spec/prelude-inventory.md` is
generated from the compiler tables rather than written. It also stops at anything quoted:
a fenced block is a transcript or a program, and a transcript of a diagnostic has to match
the compiler exactly, so restyling one would make the document wrong rather than tidy.
`site/scripts/site.test.mjs` enforces exactly this boundary; widening or narrowing it is a
change to that test, not a judgment call per file.
