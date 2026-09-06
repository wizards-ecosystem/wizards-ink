# Research Plan: AI-Era-Native Wizzy

> **Archived 2026-09-06.** A retired plan, kept for the trail. Its findings, schedules and next
> steps describe the state it examined and are not live instructions; the facts it settled
> are owned by the records it names, by [STATUS.md](../../../STATUS.md) and by the
> [roadmap](../../../ROADMAP.md). Start from the [documentation map](../../README.md).

Status: **historical investigation proposal — no decisions made**

Archived as a proposal on 2026-09-04. This file schedules no active work. Any investigation
must enter through the [roadmap subtraction gate](../../../ROADMAP.md#roadmap-subtraction)
and the [current thesis](../../vision.md); the original questions below remain evidence of
what was proposed, including framing superseded by ADR-0125.

- Written: 2026-08-25
- Relationship to current work: separate from the syntax-freeze correctness queue and
  started only after its own repositories, access, and evidence budget are confirmed

This document defines the work needed to decide whether Wizzy should become a better
language for software that is built, operated, or extended by AI systems. It is not a
specification and it must not be cited as evidence for a language feature. Findings move
to a research report; accepted design changes move to a superseding ADR, spec chapter,
or design document.

The central question is not "how do we add an AI API?" It is:

> What should the language, compiler, runtime, and surrounding tools know so that
> probabilistic agents can produce useful software without receiving authority they
> cannot justify?

## Scope

Investigate the full stack rather than assuming every problem belongs in the language:

- **Language:** types, effects, capabilities, resources, concurrency, partial programs,
  provenance, validation, and workflow syntax.
- **Compiler:** typed holes, expected types, effect/capability queries, diagnostics,
  fix-its, source and data-flow facts, and generation-time feedback.
- **Runtime:** sandboxing, durable execution, cancellation, retries, budgets, model
  backends, tool calls, persistence, and replay.
- **Standard library:** model clients, structured output, documents, queues, HTTP,
  serialization, storage, media, and cryptography.
- **Ecosystem:** packages, component boundaries, manifests, approvals, observability,
  deployment, and compatibility with existing Rust/Python/TypeScript systems.

Use the existing evaluation criteria in [the vision](../../vision.md): human usability, AI
usability, compiler inferability, safety, toolability, performance, complexity budget,
composability, and escape hatch.

## Evidence process

This investigation is an input to the existing process, not a third design channel beside
[ADR-0041](../../decisions/0041-evidence-source.md) and
[ADR-0068](../../decisions/0068-leetcode-evidence.md).

- Each Wizzy prototype is checked, formatted, and run or tested through the public `wzi`
  path; every supported backend must agree where both apply.
- Record the model/tool version, supplied spec context, prompt or task, compiler responses,
  retries, failures, and human interventions needed to produce it.
- Triage every result into the same buckets: compiler defect, diagnostic/tooling defect,
  or evidence that the language/library made the program hard to express.
- A prototype may reopen a decision only with the concrete program, measurement, threat,
  or operational failure required by that decision's revisit clause.
- Hand-written acceptance examples remain curated; generated or agent-produced evidence
  stays in its evidence corpus until explicitly promoted.

## Existing-stack investigation

Read the code, tests, runbooks, and design documents in each project. Record concrete
workflows, not feature wish lists.

| Project | Questions to answer | Candidate Wizzy validation |
| --- | --- | --- |
| `wizards-ink` | Which AI-facing queries and guarantees already exist? Which planned claims are not implemented? | A partial-program compile/fix loop using `wzi serve` or MCP |
| `wizards-conclave` | What does a multi-agent job need for routing, jail boundaries, review, merge, retry, and cancellation? | A typed agent job supervisor with deterministic merge decisions |
| `orinth-sidekick` | What is the smallest trustworthy local agent: context, tools, streaming, editing, and model transport? | A dependency-light local agent with compiler-provided tool contracts |
| `wizards-brush` | How are GPU lanes, queues, progress, cancellation, persistence, and post-processing represented? | A durable media-generation workflow with resource budgets |
| `limbserver` | Which service, secret, backup, health, and disaster-recovery boundaries are operationally real? | A capability-audited service manifest and supervisor |
| `the-wizards-os` | Which kernel/userland, IPC, storage, scheduling, and application boundaries should be stable? | A capability-scoped Wizzy userland service |
| Bella projects | Which assistant workflows require identity, memory, tools, human approval, and external effects? | A personal assistant workflow with explicit authority and audit history |
| Hearthvale, Daggerheart, and Lorcana projects | Which game state and rules are deterministic, replayable, and separated from rendering? | A deterministic rules/simulation core with replay and scenario tests |
| Academia research tools and ObsidianBrain | Which ingestion, citation, analysis, and human-review steps need provenance? | A reproducible research pipeline with evidence-carrying outputs |

Before writing conclusions, confirm the exact local and remote repository names. In
particular, resolve whether the relevant project is named `wizards-bard` or
`wizards-brush` in the current GitHub account.

## Research questions

### 1. What is the trusted boundary?

- Which model outputs are always untrusted values?
- Where must parsing, schema validation, policy checks, or human approval occur?
- Can a model call acquire authority, or must authority always be injected by trusted code?
- How do effects, capability values, launch flags, and package manifests compose?
- What must be visible in code review when a dependency gains network, filesystem, model,
  GPU, or process authority?

### 2. What should be typed?

Compare ordinary return types, `Result`, validated structured output, refinement/
contract checks, tagged strings, and evidence/provenance values.

- Can a model return `Result<Plan, ModelError>` without pretending the plan is true?
- Should confidence, citations, source hashes, or validation state be library data rather
  than language primitives?
- Which schemas are stable enough for the standard library?
- How are versioned model outputs kept compatible?

### 3. How should agents use tools?

- Can every tool be represented as a typed function with declared effects and capabilities?
- Which tool facts must be available to the compiler and MCP/LSP clients?
- How are idempotence, cancellation, cost, latency, and approval requirements declared?
- Can the compiler generate a tool description from WIR-H without a second schema source?
- What prevents an agent from confusing a capability it can describe with one it possesses?

### 4. How should long-running work behave?

Compare Wizzy `spawn`/`scope` with durable workflow systems, queues, actors, and event
streams.

- What state is checkpointed, and what makes replay sound?
- How are retries, backoff, timeouts, cancellation, and compensation represented?
- Which calls must be deterministic or recorded as activities?
- How do human approval and resumed execution interact with resources and capabilities?
- What is the smallest useful durable workflow that can run after a process restart?

### 5. What does the compiler need to answer during generation?

Measure the value of existing and proposed queries, in this order:

- diagnostics for incomplete programs
- expected type and allowed effects at a position
- ranked hole fits
- visible symbols and members
- capability requirements and provenance
- prefix typability or possible next tokens
- data-flow and workflow-state explanations

For every proposed query, specify its input, output, latency target, invalidation behavior,
and a non-AI client that benefits from it too.

### 6. What should remain outside Wizzy?

Explicitly test whether a need belongs in:

- a Wizzy language construct
- a standard-library type or function
- the compiler query service
- the runtime or scheduler
- a package/component contract
- an external model, codec, database, or orchestration engine

Favor ordinary typed libraries and generated metadata over special syntax when they solve
the problem without weakening the core language.

## Prior-art research

Research primary documentation, papers, implementation notes, and failure reports. Do not
copy a feature because it is fashionable; record the problem, mechanism, tradeoffs, and
what evidence transfers to Wizzy.

At minimum compare:

- durable execution and workflow recovery
- capability security and sandboxed tool execution
- WebAssembly components and WASI interfaces
- typed structured generation and constrained decoding
- typed holes and incremental/partial-program checking
- agent tool schemas and MCP
- durable streams, acknowledgements, replay, and backpressure
- provenance, citation tracking, and data lineage
- local inference, model routing, GPU leases, and resource accounting
- human-in-the-loop approval and audit systems

For each area, record at least two alternatives, the complexity added at each stack
layer, and the failure modes observed in real systems.

## Prototype sequence

Do not add syntax before these small programs have been written in the current language or
in a clearly marked research branch.

1. **Typed tool call:** a local model receives a typed prompt, calls one capability-scoped
   tool, returns a validated value, and records a structured failure.
2. **Agent edit loop:** an agent opens a partial Wizzy program, asks compiler queries,
   applies only machine-applicable fixes, and stops when a human decision is required.
3. **Durable job:** a job survives a process restart, retries one failed activity, and
   never repeats a non-idempotent side effect without a recorded decision.
4. **Conclave workflow:** multiple model vendors are routed through budgets and jail
   boundaries; tests, review, and merge remain deterministic.
5. **Brush workflow:** a GPU/session resource is acquired, progress is streamed, a job is
   cancelled, cleanup runs, and the result plus metadata are retained.
6. **Research workflow:** documents are ingested, transformations are replayable, claims
   retain source references, and a human can approve publication.
7. **Limbserver workflow:** a service manifest declares dependencies and authority; health,
   backup, restore, and shutdown are observable and testable.

Each prototype must include a failure scenario and a comparison against the simplest
existing implementation in the source project. A prototype that only demonstrates happy-
path model output is not evidence.

## Deliverables

Produce these artifacts in order:

- `docs/research/ai-era-native.md`: evidence report with sources and findings.
- A matrix mapping each candidate feature to language, compiler, runtime, stdlib, or
  ecosystem ownership.
- A threat model for model output, tool authority, data exfiltration, prompt injection,
  replay, and supply-chain changes.
- A benchmark and failure corpus covering latency, cost, retries, cancellation, memory,
  context size, and restart behavior.
- Minimal Wizzy examples for every surviving design candidate.
- A deletion list for attractive ideas that fail the complexity, evidence, or usability
  gates.
- Superseding ADRs only for decisions that survive the research and prototype gates.

## Acceptance gates

The investigation is complete only when it can answer all of these with evidence:

- A model cannot exercise an effect or capability it was not granted.
- Unvalidated model output cannot silently become trusted domain state.
- A failed or interrupted workflow has a specified recovery behavior.
- Tool schemas, compiler queries, diagnostics, and MCP responses do not drift apart.
- Human review can see authority changes, provenance, retries, and irreversible actions.
- The design remains useful when no AI is present.
- At least one existing project becomes simpler, safer, or more observable in Wizzy.
- No proposed feature requires weakening an accepted ADR without a superseding decision.

## Non-goals for this investigation

- Making an LLM necessary to compile, run, or understand Wizzy.
- Adding an `ai` keyword before ordinary types, effects, and capabilities have been tested.
- Reimplementing GPU kernels, codecs, hosted model infrastructure, or mature databases in
  Wizzy.
- Claiming formal guarantees before the corresponding semantics and proofs exist.
- Measuring success by generated lines of code, benchmark theater, or a single happy-path
  demo.

## Working rule

The desired result is not "Wizzy has AI features." The desired result is a documented,
measured answer to this question:

> Which parts of an AI-era application become safer, clearer, more recoverable, or easier
> to operate because Wizzy's compiler understands them?
