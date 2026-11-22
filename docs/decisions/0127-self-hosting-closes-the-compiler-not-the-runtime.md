# ADR-0127: Self-hosting closes the compiler, not the runtime

- Status: accepted
- Amended on 2026-11-15 by [ADR-0205](0205-the-corpus-runner-holds-the-rehearsal-and-the-fixes.md): the rehearsal gate is the corpus runner's project-root run of `generated/selfhost`, not the deleted `selfhost.rs`; its `test` blocks run on the VM, and native agreement is checked for `main`
- Extended by: [ADR-0207](0207-the-m4-compiler-uses-typed-ids-until-arenas-land-at-m6.md) and [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) (once the compiler adopts a feature the frozen seed lacks, the bootstrap chain gains a hop: the seed builds the last compiler written without it, and that compiler builds the next; the seed is never refrozen to add a feature)
- Amended on 2026-11-22 by [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md): the fixed point is held on executables with an empty normalization list, and the checks held with it are G-113's gate; the seed is source, toolchain and vendored crates; stage 0 is frozen for features and keeps running in two scheduled jobs; diverse double compilation with stage 0 as the trusted compiler is part of G-114, and only diversity against rustc follows the preview
- Date: 2026-09-04
- Amends: [ADR-0001](0001-rust-stage0.md), [ADR-0062](0062-bootstrap-subset.md)

## Problem

Owner decision D04 in the [source program](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) reads:
"Progressive self-hosting: Rust stage 0; production compiler and tools in Wizzy; small
foreign runtime substrate may remain." Constitution item 12 says the same thing with the
substrate named: "A small Rust, assembly, platform, allocator, scheduler, or
code-generation substrate may remain until replacing a component creates concrete value."

The current law agrees in outline and leaves every edge open. [ADR-0001](0001-rust-stage0.md)
decides that "The low-level runtime (green-thread scheduler, RC primitives) may remain Rust
indefinitely; self-hosting means the compiler, not zero Rust." It does not say which
components "the compiler" covers, whether the formatter, the query service, the package
driver, or the editor and agent protocols are part of the closure, what a self-hosted
compiler is compared against, or what happens to the Rust source once Wizzy builds Wizzy.
Its Revisit-if says the self-hosting milestone "supersedes it naturally", which is the
absence of a rule.

[ADR-0062](0062-bootstrap-subset.md) fixes the bootstrap subset as everything
v0.1 and v0.2 carry plus generics, `resource`, and `uses`, and rules structured concurrency
and effect rows out. Its Revisit-if at lines 96-100 names the condition under which that
changes: "The concurrency model and effect rows are stable and shipped before v0.4 opens.
Then the subset should widen to include them, since the argument for excluding them is
entirely about freezing immature designs and not about the compiler's needs."
[ADR-0126](0126-stability-is-earned-in-stages.md) makes the declared Foundation Baseline
the freeze point, and the baseline carries effect rows in stored function types (G-047)
and the ordinary concurrency model
([ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md)). The
condition holds at the baseline, so the record's own trigger fires and this record answers
it.

[design/compiler-architecture.md](../design/compiler-architecture.md), under "Stage 0 and
self-hosting", states the fixed point as "A builds B builds C with B ≡ C" and gates it "on
the memory model surviving one full stable version". [ROADMAP.md](../../ROADMAP.md) widens
that to "both the memory model and syntax being closed and stable through one full
version". ADR-0126 replaces the one-version interval with the baseline, so the gate those
two documents state is no longer the gate; another edit in this slice brings the
architecture document into line, and this record is the law it cites.

Three things are undecided by every document above and decided here: the closure (what
must be Wizzy), the substrate (what is allowed to stay foreign, and for how long), and the
proof (what the fixed point compares and what a reader is asked to trust at the bottom).

## Program

[generated/selfhost/](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11-15-m2/generated/selfhost) is a compiler for a small language written
in Wizzy: 2,298 lines of source in nine modules, lexer through evaluator, plus a 78-line
test module, 47 tests, passing on both backends. It is the largest Wizzy program in the
repository. `crates/wizc/tests/selfhost.rs` keeps it
checking clean and in canonical form on every run, and runs its own tests on both backends
in the nightly gate.

The [module ergonomics record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/module-ergonomics-at-scale-2026-09-02.md)
measured the rehearsal at that scale: 254 of 343 cross-module qualifications, 74 percent,
were removable under [ADR-0093](0093-an-import-may-name-a-type.md), and nowhere in the
program did the decided rules fail to express what a compiler needs. The
[retained rehearsal evidence](../../generated/README.md#rehearsal-evidence) found no missing
bootstrap primitive and no backend divergence, and recommended that the real compiler wait
for the language to stop moving. That is the shape of the problem: the language carries a
compiler, the rehearsal is not one, and nothing said what the real one had to close.

```text
stage 0 (Rust)  builds  A  (the compiler, in Wizzy)
A               builds  B
B               builds  C
B == C, byte for byte, after the normalization list is applied
```

## Decision

**Self-hosting is closed when the production compiler and the first-party tools are
ordinary Wizzy and reproduce themselves at a fixed point; the runtime substrate is not part
of the closure.** The closure covers the lexer, parser, lowering, checker, effect and
authority analysis, formatter, package driver, diagnostics, query service, and the CLI,
LSP, MCP, and documentation tools that are clients of it. The substrate that is allowed to
stay foreign is exactly Rust, assembly, platform code, the allocator, the scheduler, and
code generation; each such component stays foreign until replacing it creates concrete
value, and "we have not got to it" is a reason to keep it, not a defect. The fixed point
is A builds B builds C: stage 0 builds A, A builds B, B builds C, and B and C are
byte-identical after a written normalization list that names each metadata field it
strips and nothing else. The seed is auditable: the last required stage-0 source and
toolchain are frozen and documented at the fixed point, or a smaller portable seed replaces
them, and at no point is the bootstrap story a binary a reader is asked to trust. The
compiler written at M4 is written in the language level the Foundation Baseline declares,
not in ADR-0062's subset: its Revisit-if fired, and the subset widens to include
structured concurrency and effect rows. The Wizzy compiler is not a transliteration of the
Rust one; it uses the language it is written in and preserves the query contracts
[ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md) fixes, so that
every frontend stays the thin client [AGENTS.md](../../AGENTS.md) requires.

## Rejected

- **Zero-Rust closure as the definition of self-hosting.** Rewriting the scheduler, the
  reference-counting primitives, the allocator, and the Cranelift lowering in Wizzy
  produces no program that runs better and no claim that becomes stronger; it costs a
  version of work at the one layer where Rust's memory discipline is doing exactly the
  job it was chosen for. ADR-0001 refused this at stage 0, and D04 keeps the refusal. A
  component crosses from substrate to closure when a concrete value is named for the
  crossing, not by a definition.
- **Maintaining two production compilers forever.** Keeping stage 0 feature-complete
  beside the Wizzy compiler doubles every language change and makes neither the compiler
  of record. Once the fixed point is held, stage 0 is a frozen seed with a documented
  toolchain, not a maintained sibling; G-114 says so directly.
- **Diverse double compilation as a public-preview blocker.** Compiling the seed through
  an independent minimal implementation and checking that both routes reach the same
  fixed point is the strongest answer to a trusting-trust attack, and it is a trust
  milestone, not an entry condition. It lands after the first public preview, in the
  after-preview section of the roadmap. Blocking the preview on it delays the language
  for a property that no preview user is in a position to depend on yet.
- **Self-hosting as the 1.0 criterion.** The source program's 1.0 direction is
  explicit that 1.0 "is not 'the compiler compiled itself.'" A held fixed point is a
  precondition of the public preview; it is not evidence about services, packages, or
  concurrency, and it earns no stability claim on its own.

## Interactions

- **Memory.** The compiler is an ordinary Wizzy program under the value-semantics contract
  of [ADR-0003](0003-value-semantics-inout.md); the reference-counting engine beneath it is
  substrate. Symbol tables and syntax trees are index-linked today, as the rehearsal shows;
  once [ADR-0131](0131-identity-lives-in-an-owned-graph-domain.md) delivers owned graph
  domains, a compiler-shaped program is the first crucible for them, and the fixed point
  must hold either way.
- **Effects.** The compiler's own `uses` are inferred and honest like any program's. It
  needs the three additions ADR-0062 made for it, `fs.list_dir`, `io.eprint`, and exit
  codes under `proc`, and those stand. Effect rows in stored function types are in the
  language the compiler is written in, so the exclusion ADR-0062 §1 made is lifted.
- **Authority.** A Wizzy compiler runs as a permitted launch under
  [ADR-0123](0123-a-root-grant-is-what-was-checked-and-permitted.md) and reads only what
  its checked entry needs. Build-time code it invokes is governed by
  [ADR-0129](0129-a-conventional-host-runs-open-and-a-build-runs-sealed.md); a compiler
  that builds itself is a build, and it runs sealed.
- **Concurrency.** The fixed point is a property of output, not of schedule. A parallel
  checker is an optimization the baseline language permits, and B and C are byte-identical
  whether the build ran on one host thread or several; a build whose bytes depend on
  scheduling has not reached the fixed point. The scheduler itself is substrate.
- **Tooling.** The query contracts, the editor and agent protocols, and the portable
  bytecode contract of [ADR-0114](0114-portable-bytecode-is-a-closed-runtime-contract.md)
  are preserved across the rewrite; the Wizzy compiler passes the same corpus, protocol,
  package, native, and component gates as stage 0 before it is the compiler of record.
- **Native and component boundaries.** Code generation is substrate, and the Wizzy
  compiler reaches it through the trusted native boundary
  [ADR-0128](0128-there-are-two-foreign-boundaries.md) defines, with a generated
  contract-checked binding and the `trusted-native` evidence class. The compiler is the
  first first-party consumer of that boundary, which is why the boundary precedes it.
- **Self-hosting.** This record.

## Migration status

M4, after the Foundation Baseline is declared under ADR-0126. Rewriting the compiler
changes no program's meaning, so it needs no migration epoch
([ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md)). A project pinned to the
baseline's language level experiences a different compiler binary that produces identical
results on every gate stage 0 passed; a difference is a defect in the Wizzy compiler until
a record says otherwise. The widening of the bootstrap subset is not a migration either:
it names which Wizzy the compiler is written in, and no user program is written in the
subset.

## Acceptance

Research gate: the fixed point A builds B builds C (G-113), at milestone M4, retained as
fixed-point artifacts and reproducibility logs that reproduce from a clean machine. Today's
rehearsal gate is `crates/wizc/tests/selfhost.rs`,
which holds the rehearsal checking clean, canonical, and passing its own 47 tests on both
backends.

## Rationale

The closure is drawn around the compiler and the tools because that is where being written
in Wizzy pays. A compiler in its own language is the largest honest program the language
has, every friction it meets is a language finding, and the query service written in Wizzy
is what makes the compiler's facts available to Wizzy programs and tools without a foreign
detour. None of that is true of a scheduler. Rust was chosen for stage 0 because it is a
memory-safe systems language with the ergonomics compiler work wants
([ADR-0001](0001-rust-stage0.md)); the same properties make it the right substrate for the
parts of the runtime that manipulate raw memory, and moving those parts into Wizzy would
be doing the least valuable work at the most dangerous layer. This is the position OCaml
has held for decades, with a compiler in OCaml over a runtime in C, and it is the position
Rust itself holds with respect to LLVM.

The fixed point is stated as bytes after a written normalization list because anything
looser is not a fixed point. "B ≡ C" in the architecture document did not say what was
compared. A list of stripped metadata fields, each named, is checkable by anyone with the
two artifacts, and a field that is not on the list and differs is a reproducibility defect.
G-113's required evidence, a deterministic resolver, source and artifact hashes, toolchain
identity, and a target matrix, is what makes the comparison meaningful across machines.

The seed is frozen source and toolchain rather than a binary because a binary asks for
trust and source asks for reading. The trusting-trust argument is real, and the answer to
it that this record adopts is the auditable seed now and diverse double compilation later.
The order matters: a seed that cannot be read cannot be double-compiled either.

ADR-0062's subset widens because its own record said it should. The subset was a freeze
budget, and its rationale is explicit that excluding concurrency and effect rows was
"entirely about freezing immature designs and not about the compiler's needs". Under
ADR-0126 the baseline is the freeze, and a compiler written in a language level is written
in all of it. Writing the M4 compiler in a subset of the baseline would make the compiler
the one first-party program that does not exercise the language it is supposed to be
evidence for.

## Revisit if

- A component on the substrate list blocks a correctness or security claim the compiler
  needs to make. The candidate is code generation: if a property of native lowering has to
  be argued from the lowering's source, a foreign lowering is a foreign argument, and that
  is the concrete value that moves the component into the closure.
- The fixed point cannot be reproduced from a clean machine at the artifacts and logs G-113
  retains. That is a defect in the fixed point, not a reason to loosen the comparison, and
  the superseding record names what the comparison must become.
- Diverse double compilation, when it lands, finds that the frozen seed and the independent
  implementation do not agree. The seed is then wrong or the compiler is, and the record
  that resolves it says which.

**Amended 2026-11-22 by [ADR-0225](0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md).** Four changes.

- The Decision's "byte-identical after a written normalization list that names each metadata field it strips and nothing else" reads: B and C are executables, compared on the Linux reference host with an empty normalization list; a non-empty list is a recorded exception naming each entry and why it cannot be removed. B and C equal shows that the compiler reproduces itself, not that the substrate is right or that a defect copied from stage 0 is absent; G-113 is held on the machine-run checks ADR-0225 lists.
- The Decision's "the last required stage-0 source and toolchain are frozen and documented at the fixed point, or a smaller portable seed replaces them" reads: the seed is the stage-0 source, the pinned Rust toolchain with its archives' hashes and the vendored crate sources; no image seed replaces them.
- The Rejected item "Maintaining two production compilers forever": "a frozen seed with a documented toolchain, not a maintained sibling" means that no new language feature lands in stage 0. Stage 0 keeps building and running: the seed replay rebuilds the compiler of record from the seed and compares bytes, and the two-frontend differential runs stage 0 and the compiler of record over the corpus, both on a schedule. A language change after the freeze is a new hop.
- The Rejected item "Diverse double compilation as a public-preview blocker": the seed replay is diverse double compilation with stage 0 as the trusted compiler, and it is part of G-114. Only diversity against rustc itself, through mrustc or another Rust implementation, follows the preview.
