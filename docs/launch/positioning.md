# Positioning

This is the canonical positioning for Wizzy. Public documentation, the website,
presentations, evaluation material, and social work should cite it rather than inventing
parallel definitions.

## The answer to "why care?"

<!-- thesis:start -->
Wizzy is a frontier-first, human-first, evidence-bound programming language. Its job is to turn the strongest applicable results from modern programming-language research into practical leverage: more power, speed, safety, correctness, security, concurrency, and toolability, without making ordinary programmers carry the full complexity of those guarantees by hand. It is broadly applicable, with a center of gravity in durable backend and userland software: long-lived services, command-line tools, compilers, build and package tools, automation, local applications, data systems, and the userland of an operating system.

Readability is not the reason to choose Wizzy. It is a non-negotiable constraint on how Wizzy delivers technical power: the compiler carries the difficult, mechanically checkable reasoning while the programmer-facing model stays small, useful, and predictable. Human engineers receive the complete language, tooling, diagnostics, and documentation without any AI system; rich compiler facts also give coding agents less room to guess. Every claim about what the language guarantees names its evidence, and public wording never outruns the strongest retained evidence.
<!-- thesis:end -->

The story is one contract that connects five mechanisms:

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
| Effect inference | Rank-1 inference and enforcement, diagnostics, `wzi effects`, compiler queries, and effect rows on stored and returned function types exist. | Do not imply every function type carries a row: by-value and `read` parameter callbacks stay capture-polymorphic, and `wzi fix` does not write rows. | Package manifests and native callbacks consuming those rows at M2. |
| Authority | Declared and inferred summaries, launch checking, `--allow` boundary narrowing, and the root `Caps` handed to `fn main(caps: Caps)` exist at current scope. | Do not call this a complete sandbox or claim scoped path/host attenuation. Nothing narrows the root below the entry and no standard-library operation takes one, so authority below the entry is still ambient. Attenuation, capability-taking primitives, package approvals, and full enforcement remain work. | End-to-end v0.3 capability and package gate. |
| Supply-chain review | Design and compiler pieces show how authority can become reviewable. | Install-time dependency authority diffs and approval flows are future. The launch story is unavailable until they run end to end. | Signed package fixture with authority diff, approval, denial, and attenuated execution. |
| Native performance | Native performance is measured and reported as comparisons on a named machine, with no pass mark ([ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md)). It describes the native tier, which only tests and benchmark runners reach; `wzi run` executes on the VM ([ADR-0180](../decisions/0180-two-engines-with-separate-jobs.md)). The latest retained records, measured on 2026-10-29 at `80cf76c` on the laptop reference machine, put `cow_unique` and `green_fanout` above 1.5x Go in both samples and the other five rows below it ([results](../../benchmarks/memory/RESULTS.md#candidate-80cf76c-on-the-laptop-reference-machine)). Retained schema-3, five-sample Windows records at earlier commits, on another machine, have all seven rows at or below 1.5x on 2026-08-31, 2026-09-01, 2026-09-02, 2026-09-27 and 2026-09-28 and four above it on 2026-09-23. | State the 2026-09-23 and 2026-10-29 rows above 1.5x whenever a Windows record with none above it is quoted. Quote individual ratios only with environment, sample count, scope, SHA, and slower rows. Never say "faster than Go" generally. | The ranked post-M1 fixes in the results, a repeat on supported release platforms, and preserved raw records. |
| Compiler as service | Typed holes, queries, LSP, MCP, service protocols, editor-buffer handling, and persistent query-spine routing exist at the tested protocol scope. | Supporting demo only. State exact commands and schema at the release SHA. Per-definition checker results are reused while their dependencies stay valid, which is `implemented` and `tested`; that is not a latency claim. | A reported measurement at 1M lines, finer checker invalidation, interoperability transcripts, and retained project-scale measurements. |
| Portable execution | A versioned, verified portable-bytecode contract exists for its implemented subset; a type-check of the compiler for a WebAssembly target is not a component backend. | Do not claim full-language portable bytecode, WASI components, or broad OS portability. | Close the bytecode surface and land v0.3 WebAssembly/component output. |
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
public evidence for that case is an end-to-end program and package that a skeptical
engineer can reproduce.

## AI is an amplifier

AI assistance must be disclosed truthfully where authorship or a community rule makes
it relevant. It is not the project's reason to exist. The useful AI-era observation is
that readable source and compiler-enforced contracts help both generated and human code:
models can propose edits, humans can review small source, and the compiler can reject
violations. This is a supporting demonstration after the systems-language and authority
case has been made. The concrete disclosure practice, one human-written statement
repeated on every public surface plus a published accountability rule, is specified in
earned media.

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

The rule covers living public prose, including the staged spec and design pages.
Protected records, generated content, and quoted programs or transcripts retain their
exact text under the [writing guide](../writing.md#rules).
`site/scripts/site.test.mjs` enforces this boundary; changing it requires changing the
test, not making exceptions per file.
