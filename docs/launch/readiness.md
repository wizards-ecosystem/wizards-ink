# Launch readiness and timing

These three gates define the Foundation baseline, the first public preview, and 1.0
stability. Each requires its stated evidence at the candidate revision. The integrator named
in [docs/lanes.md](../lanes.md) holds it under [governance](../../GOVERNANCE.md#releases-and-publication)
and [ADR-0218](../decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).
Holding a gate releases nothing: a release and a `v*` tag are separate acts, and repository
visibility follows the checklist of [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md), not a gate. The project has no outside reviewers. Where a box below names a reader or a
review, fresh agents on the project's clean environments meet it. That is weaker evidence than
independent people, and each such box says what it cannot show.

Source-and-evidence snapshots under
[ADR-0160](../decisions/0160-private-progress-snapshots-preserve-incubation.md)
record progress without declaring a gate, distributing a supported
toolchain or creating a compatibility baseline. Their manifests preserve missing
qualification; all three gates below remain unchanged.

## Timing decision

The first public launch, the announcement and the first release, follows Gate 2; repository visibility
follows [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)'s checklist, not this gate. Gate 2 follows Gate 1, the Foundation and
Bootstrap Baseline, and the v0.4 self-hosting fixed point: the staged-stability decision
D18 in the [retired planning record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/archive/godfile-2026-09-03.md) and
[ADR-0126](../decisions/0126-stability-is-earned-in-stages.md). The version label is
secondary. Launch only when a person on a clean supported machine can:

1. install a pinned Wizzy toolchain from a verifiable artifact;
2. inspect a real third-party package and its computed authority;
3. see an authority change presented as a review decision;
4. approve or deny it through the package workflow;
5. run the program with explicit attenuated authority;
6. observe a denied operation fail safely while cleanup and diagnostics remain correct;
   and
7. build the self-hosted compiler through A, B, and C from the release artifact and
   confirm that B and C match.

At this gate a reader can run the whole authority path on a real package, from inferred
effects through approval to a denied operation. The release delivers its parts together:
installable artifacts, the self-hosted compiler, the package and authority demonstration, a
backend system, the algorithm corpus, and the governance surface (G-115).

[ROADMAP.md](../../ROADMAP.md#program-map) owns the milestone scope and may change
through the ADR process. This document does not add an engineering requirement to that
roadmap. It says which completed engineering state is eligible for public attention.

## Gate 1: Foundation and Bootstrap Baseline

Gate 1 is internal. It closes milestone M3 and creates the first compatibility baseline
([ADR-0126](../decisions/0126-stability-is-earned-in-stages.md)). From its record on,
first-party Wizzy code, including the production self-hosted compiler and durable libraries,
is owed supported migration
([ADR-0239](../decisions/0239-seven-corrections-close-the-gate-1-audit.md)). The integrator
holds the baseline, and with it the first supported internal language level, only when every
box below is held at one immutable commit
([ADR-0218](../decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
Nothing about Gate 1 is a public action.

### Law and surface

D01 to D18 are the eighteen owner decisions of the retired planning record. The
[reconciliation record](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/docs/research/godfile-reconciliation-2026-09-04.md) maps each decision
to its current ADR or reaffirmation, which is the evidence for the first box.

- [x] Every decision D01 to D18 is represented by a current ADR or an explicit
  reaffirmation.
- [ ] Spec, design documents, Core, examples, generated corpus, and formatter agree.
- [x] The six changes of decision D17
  ([ADR-0136](../decisions/0136-six-ergonomic-changes-close-the-syntax-faucet.md)) are
  implemented and migration-tested: G-040 to G-045 and G-055 are held at `80cf76c`
  ([declaration](../declarations/m1.md)), `compiler/` uses all six, and the one automatic
  rewrite the record asks for, removing a redundant import alias, is the corpus program
  [`fixits/redundant_alias.wzi`](../../crates/wizc/tests/programs/fixits/redundant_alias.wzi).
- [ ] Interfaces, effect rows, systems numerics, `Bytes`, and `Transfer` are usable in
  real programs.
- [ ] No unresolved foundational question is hidden in a shipping feature.

### Compiler

- [x] No 256 MiB stack wrapper remains.
- [x] Speculative inference has one auditable transaction invariant.
- [x] Fuzzing and resource-exhaustion gates are green: G-024 and G-025 are held
  ([declaration](../declarations/m1.md)).
- [x] Unsafe runtime paths pass the expanded evidence matrix: G-026 is held at `80cf76c`
  ([declaration](../declarations/m1.md)). [ADR-0200](../decisions/0200-the-integrator-declares-m2-on-what-a-tier-runs.md)
  retired its Miri job and Miri returned on 2026-11-21 over the native tier's direct helper and view
  unit tests; at the candidate the AddressSanitizer nightly and, once it has run, the Miri nightly are
  the current evidence, and the Gate 1 record cites those runs.
- [ ] Compiler service scale at 1M lines is measured and reported on a named machine, with
  peak resident memory and concurrent clients, beside the reference values in
  [benchmarks/scale/README.md](../../benchmarks/scale/README.md#thresholds). The record is the
  item; no number in it opens or closes this gate
  ([ADR-0176](../decisions/0176-performance-numbers-are-information-not-doors.md)).
- [x] Independent semantic-preservation checks cover every active lowering boundary
  under the pass contracts G-023 names: G-023 is held at `80cf76c`
  ([declaration](../declarations/m1.md)). Its small-step Core reference and oracle tests left the
  tree on 2026-11-14, and at the candidate the checks are the narrower set
  [ADR-0213](../decisions/0213-ten-corrections-close-the-m3-records-audit.md) names: the WIR-M
  verifier on every compiled program, the corpus on both engines and the
  [generated differential and metamorphic samples](../../crates/wizc/tests/differential.rs).
  The `backend_differential` fuzz target it also names left the tree on 2026-12-12. The Gate 1
  record lists this reading for the owner. A small-step Core reference returned on 2026-11-21: the oracle in
  `crates/wizcore` runs Core's rules and the corpus requires the VM's output from every program
  inside its coverage. That checks the sequential, cleanup and concurrent rules independently, on at least 582
  corpus `run` programs, the floor the oracle's full sweep holds, and on every distinct PCT schedule of at least 48 concurrent programs; native code stays checked by the VM-versus-native differential and the
  engine-settings sweep, and this reading widens as the oracle's coverage does
  ([ADR-0224](../decisions/0224-a-core-machine-is-the-oracle-the-engines-are-checked-against.md)).

### Authority packages and interop

Held with M2 at `6af4707` on the Linux reference host ([declaration](../declarations/m2.md)), and
re-held at the candidate only by the Gate 1 record; the Windows and macOS runs are G-139.

- [x] Runtime capabilities are attenuated and checked at operations, and the M2
  integration witness, stage M2-S5 of the
  [M2 delivery stages](../../ROADMAP.md#m2-delivery-stages), passes in open and
  restricted mode with its permit, deny, cancellation and cleanup cases.
- [x] Open, audit, and restricted host modes are implemented and documented.
- [x] The resolver and lockfile are deterministic and integrity-bound.
- [x] Build plugins are declared, sandboxed, and reproducible.
- [x] Package updates expose authority, native, build, and provenance changes.
- [x] Native SQLite-class, zstd-class, and callback-heavy integration passes.
- [x] An untrusted Wasm component is denied an ungranted operation.
- [x] The security model names unchanged-permission compromise as out of scope for
  authority diffs and addresses it through integrity and provenance policy.

### Crucibles

A crucible is a real program or corpus that presses on the language's claims. G-110 names four
permanent ones, which judge every feature and keep judging after this gate: the
algorithm corpus, a package and interop application, a backend artifact store, and the compiler
itself.

- [ ] The algorithm corpus holds at the candidate SHA: the corpus checks the 130 problems and
  runs each Wizzy driver against its pin, and the
  [comparison suite](../../evals/leetcode/README.md) gives equal output in Python, Go and Rust
  (the text [ADR-0213](../decisions/0213-ten-corrections-close-the-m3-records-audit.md) adopts).
- [x] The package and interop reference application holds: held as G-110's M2 stage at `6af4707`
  ([declaration](../declarations/m2.md)), and re-held at the candidate only by the Gate 1 record.
- [x] The backend-shaped system holds under failure injection: held as G-110's M2 stage at
  `6af4707` ([declaration](../declarations/m2.md)), and re-held at the candidate only by the Gate 1
  record.
- [ ] The compiler crucible holds: the lexer and parser of the Wizzy-written compiler in
  [`compiler/`](../../compiler/) match stage 0 on every corpus input, and the corpus runner checks,
  formats and tests it.
- [ ] Fresh agents complete install and use tasks without maintainer rescue
  ([ADR-0218](../decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md),
  [ADR-0239](../decisions/0239-seven-corrections-close-the-gate-1-audit.md)).
  In a clean home directory on a Linux build host, an agent session given only the candidate's
  published setup instructions makes a clean checkout of the candidate SHA, from a bundle while
  the repository is private, and builds `wzi` from source as CONTRIBUTING.md says. On a machine
  that built nothing at the candidate revision, a second session installs the release `wzi`
  binary the first host built, checks it against its recorded SHA-256, and builds nothing. Each
  session then creates, checks, tests and runs a project, installs a package from a local
  directory registry, reads its authority diff, and runs the program with an ungranted operation
  denied. Nothing reaches a session after its prompt, a task it cannot finish is a recorded
  failure. The complete prompts, transcripts, exit codes and final projects stay privately
  retained; the evidence tag carries their reviewed summary and hash commitments
  ([ADR-0266](../decisions/0266-private-studies-publish-a-validated-summary.md)).
  The second session shows that the artifact runs away from the machine that built
  it; it does not show a build from source on a second machine. This is weaker than independent
  people: an agent shares its model's blind spots, and it does not show that people can install
  or learn Wizzy.

### Stability

- [ ] A language level and a pinned toolchain are recorded.
- [ ] A real migration rehearsal on a disposable copy of every package of the candidate that
  checks at the current level succeeds transactionally, with before/after checks and rollback
  evidence ([ADR-0239](../decisions/0239-seven-corrections-close-the-gate-1-audit.md)).
- [ ] The baseline gate record names every known limitation and evidence class.
- [ ] First-party Wizzy code is owed supported migration from this record on. `compiler/`,
  written before it as the compiler crucible, is pinned to level `2026` and is owed migration
  like any other project ([ADR-0239](../decisions/0239-seven-corrections-close-the-gate-1-audit.md)).

The artifact is the immutable gate record G-111 names: commit, toolchain, language
level, corpus, evidence status, known limitations, and migration policy. It is retained
beside the milestone in the roadmap and is the first point at which first-party source
is owed supported evolution.

The rehearsal precedes the declaration and creates no compatibility epoch. The gate
record declares the first supported internal level. G-116 then uses that baseline to
exercise persistent old/current compatibility modes and cross-level package policy before
a supported language transition or the public preview. This is the staged sequence in
[ROADMAP.md](../../ROADMAP.md#m3-foundation-and-bootstrap-baseline); a test-only candidate
level is not a supported level.

## Gate 2: public preview

Gate 2 governs the first public preview (G-115). M5 also requires the paired agent
comparison (G-137) and hosted platform qualification (G-139). Every item below must
hold for one immutable candidate source SHA.
The [agent rehearsal](../../evals/agents/README.md) tests that source and publishes its
validated summary in E, whose sole parent is the candidate C. Its full private record and
independent review remain retained. The signed release tag at C names E; E does not replace
the release source. A waiver requires a written, publicly visible limitation and cannot waive
correctness, artifact integrity, licensing, or a false core claim.

[The Bedrock binding and compatibility run (G-138)](../../ROADMAP.md#bedrock-integration)
are separate from M0 to M5 and do not gate this release.

- [ ] The production compiler and the first-party tools are written in Wizzy
  ([ADR-0127](../decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md)).
- [ ] Stage 0 builds A, A builds B, B builds C, and B and C match after only explicitly
  normalized metadata, from a clean machine. The `manifest.json` that `verify.py bootstrap` wrote
  at the candidate is retained with the [agent evidence](../../evals/agents/README.md), and the tag
  workflow refuses a release without it, with one for another commit, or with a compiler it does
  not name.
- [ ] Patch-level source compatibility and the preview language-transition policy are
  executable: a manifest language level, a toolchain pin, the old-level parser and
  checker mode, and `wzi fix` migrations, rehearsed on the self-hosted compiler
  ([ADR-0126](../decisions/0126-stability-is-earned-in-stages.md)).
- [ ] Repository governance, branch protection, security reporting, contribution lanes,
  licenses, and support boundaries are active ([GOVERNANCE.md](../../GOVERNANCE.md)).
- [ ] One memorable backend demo, one authority, package, and interop demo, one
  algorithm corpus, and the self-hosted compiler are easy to evaluate.
- [ ] Every performance claim stays workload-specific and machine-specific.
- [ ] Public copy presents the release as finished and state of the art, in the present tense, with no
  status label or disclaimer ([writing guide](../writing.md#finished-with-no-disclaimers)).
- [ ] Platforms, scheduling, graph domains, OS userland and proof evidence are stated as plain facts
  that match [STATUS.md](../../STATUS.md).
- [ ] The release announcement and the first promoted release happen as one coordinated change.
- [ ] The [website operations runbook](site-operations.md) is current at the candidate
  SHA, and its protected-preview, domain, promotion, rollback, and cleanup checks have an
  assigned release owner.

### Correctness and security

- [ ] All repository gates pass from a clean checkout: formatting, Clippy with warnings
  denied, full tests, acceptance corpus formatting, and acceptance corpus checking with
  warnings denied.
- [ ] No known unsoundness issue permits memory corruption, escaping a structured task,
  double cleanup, resource leak across a handled trap, or authority beyond the launch
  declaration.
- [ ] The package/authority demonstration includes permit and deny cases, dependency
  authority change, cancellation, and cleanup on every failure path.
- [ ] The public security model distinguishes effect reporting, declared authority,
  runtime enforcement, package approval, artifact integrity, and operating-system
  sandboxing. It states what enforces each.
- [ ] The public security model states that a trap is not catchable by ordinary code
  ([errors](../spec/07-errors.md)), and the preview advertises a long-running network
  service, so it ships the supervised fault boundary of G-090 (decided 2026-09-06 under
  ADR-0130), so that one
  request's arithmetic on untrusted input ends a fault domain and not the process
  ([ADR-0130](../decisions/0130-a-bug-kills-a-fault-domain-and-a-supervisor-reports-it.md)).
- [ ] The claims matrix is re-audited against the candidate SHA, including every known
  limitation and future feature.

### Installation, releases, and platforms

- [ ] The official manual release workflow produces immutable, checksummed candidate
  archives for each advertised target at the tested source commit. Installation rehearsals
  use those exact archives. The tag workflow requires byte-for-byte equality with the
  complete retained candidate archive manifest before public attestation and publication;
  a local developer build or a changed rebuild cannot substitute for the tested bytes.
- [ ] A clean-machine install succeeds without repository-specific state. Uninstall and
  upgrade instructions exist.
- [ ] The supported platform table reflects systems exercised by CI and release smoke
  tests. The first release offers x86-64 Linux, GNU and musl
  ([ADR-0244](../decisions/0244-the-first-preview-offers-x86-64-linux-only.md)).
- [ ] Versioning and compatibility policy explain the pre-1.0 stability boundary, the
  language level, bytecode/image compatibility, package metadata compatibility, and
  security-fix path.
- [ ] The project has an explicit open-source license, dependency license inventory,
  reporting route for vulnerabilities, and release signing/identity policy.

System package-manager integration is deliberately **not** a Gate 2 prerequisite. Gate 2
first proves that the official archives install, upgrade, and uninstall on clean machines;
G-118 adds Homebrew, WinGet, Scoop, and Nix afterwards as hash-pinned consumers of those
same GitHub Release assets.

#### Making the repository public

Visibility follows the checklist of [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md), held by the integrator at the commit that is published.

The repository opened on 2026-12-22 at [`c5849fc2c`](https://github.com/wizards-ecosystem/wizards-ink/tree/c5849fc2ca0137048afd0e473051203c7f1d4172).
The [first public CI run](https://github.com/wizards-ecosystem/wizards-ink/actions/runs/51159896765)
identifies that revision. No tag retains the checklist there. The two ticked items
can be verified from the tree. The README's build advice failed on macOS. STATUS continued
to warn about constants and nested failures after the fixes landed. Both warnings have
since been removed.

- [ ] No secret and no personal data are in the tree.
- [ ] Licences and notices are complete.
- [x] README, CONTRIBUTING, SECURITY, SUPPORT, the code of conduct and the templates are present.
- [ ] Every claim in `README.md`, `STATUS.md` and the site is true at that commit, and none says the
  repository is private or that publication waits on a gate.
- [x] A pull request runs only on GitHub's own runners, with a read-only token and no secret.
- [ ] The complete synthetic agent tasks, prompts, transcripts, project snapshots and graders
  have independent private review. The owner-approved public summary contains only selected
  client identities, required outcomes and hash commitments; raw study material stays private
  ([ADR-0266](../decisions/0266-private-studies-publish-a-validated-summary.md)).
- [ ] The repository description, topics, and homepage are set in the same session.

### Package and authority path

- [ ] A package manifest, lock or resolution record, artifact-integrity check, and local
  reproducibility story work together.
- [ ] Install/update shows a stable authority diff computed from the actual dependency
  graph and does not silently broaden prior approval.
- [ ] Package authority expansion warns by default. A configured `deny` requires an
  acknowledgment bound to the package, version, fact and current fact digest.
- [ ] Runtime attenuation enforces the approved boundary for the demonstrated effects.
  Unsupported scopes such as host or path narrowing are described precisely.
- [ ] The outer-library example uses real package APIs and cannot bypass authority
  through an untracked host escape hatch.

### Documentation and evaluation

- [ ] README, website, language tour, reference, install guide, package guide, security
  model, operating notes, roadmap, FAQ, and comparison policy agree at the same SHA.
- [ ] At least three coherent programs cover a CLI, network or service path, and a
  package-authority denial. Every snippet is extracted from tested source.
- [ ] The evaluation path takes no more than ten minutes to first meaningful result and
  has a no-signup option. If a browser playground exists, it runs the same release.
- [ ] Benchmark pages retain raw records, environment, commands, sample count, commit,
  all rows including regressions, and a reproducibility script.
- [ ] Typed-hole, query, LSP, and MCP demos name exact support and have captured protocol
  transcripts tested against the candidate.
- [ ] The [client rehearsal](../../evals/agents/README.md) passes for the
  candidate source and advertised levels with at least one declared compatible client
  ([ADR-0265](../decisions/0265-rehearsals-qualify-clients-without-requiring-a-vendor.md)).
  Every declared client completes the full matrix. The signed release tag contains exactly one
  `Wizzy-Agent-Evidence: E` line naming its full evidence commit SHA. E publishes the validated
  summary and release binding; the complete transcripts, graders and review remain private.
  Before signing, the signer reruns the private export and compares its exact bytes with E.
  A reviewing fresh agent makes that review, which shares its model's blind spots. Public
  summary validation checks the matrix and binding; private execution, session freshness and
  reviewer independence require signer review.
- [ ] The [press and evidence page](press.md) and the [claims matrix](claims.md) are complete and link to evidence, not screenshots
  alone.
- [ ] G-136: six fresh agent sessions complete the
  [predictability study](../../evals/predictability/protocol.md), and its required repairs
  and follow-up are recorded
  ([ADR-0166](../decisions/0166-the-reader-study-gates-the-public-preview.md),
  [ADR-0218](../decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
  Six sessions ran on 2026-12-19 under the [agent reader rules](../../evals/predictability/protocol.md#agent-readers).
  Report counts by model and complete the [follow-up](../../evals/predictability/protocol.md#follow-up-in-three-steps)
  before sign-off. These results describe the named models only.

### Contributor and community readiness

- [ ] CONTRIBUTING, code of conduct, governance and decision process, issue templates,
  support boundaries, release ownership, and the contact route are public and coherent. The
  route is public issues, and GitHub's private reporting form for a security report or a private
  conduct concern; no contact address is published.
- [ ] A first contribution can pass CI with documented tool versions and no private
  service dependency.
- [ ] Security reports have a private route, GitHub's private vulnerability reporting, and
  [SECURITY.md](../../SECURITY.md) says how a report is handled and that fixes land on `main` and
  in the latest release.
- [ ] The project publishes its own policy for AI-assisted incoming contributions:
  what is accepted, what review and disclosure it requires, and how low-effort
  generated submissions are handled. AI-heavy projects attract AI-generated pull
  requests and reports at elevated rates, and major projects now state such policies
  explicitly.
- [ ] Discussion moderation and community venue ownership are explicit. Do not open a
  chat server until the maintainer can moderate it and answer support questions.
- [ ] The maintainer has time reserved to staff launch discussion and the next 72 hours
  without automated or delegated impersonation.

## Gate 3: 1.0 stability

Gate 3 closes milestone M7. A self-hosted compiler does not establish it: Wizzy 1.0 is the
point where the language has survived:

- [ ] multiple substantial backend systems and long-running operations;
- [ ] package compromise and build-system threat modeling;
- [ ] native and component ecosystems;
- [ ] multicore tasks, actors, supervision, backpressure, and graceful shutdown;
- [ ] graph-heavy and identity-heavy applications;
- [ ] Wizard's OS userland work;
- [ ] a broad standard library and independent packages;
- [ ] external users and library authors;
- [ ] a compatibility transition in public;
- [ ] mature compiler performance and tooling; and
- [ ] evidence strong enough for the guarantees actually claimed.

At 1.0:

- a supported language edition remains accepted across future 1.x compilers;
- incompatible source evolution is opt-in or major-versioned;
- package, bytecode, query protocol, lockfile, component, and native ABI compatibility
  are versioned separately rather than tied to source 1.0 by accident;
- central safety and security claims have evidence appropriate to their wording; and
- the project may still replace any implementation detail that preserves observable
  contracts.

## Strongly preferred before Beat 1

Beat 1 is the first public announcement, made at Gate 2
([timing map](README.md#shared-timing-map)). These items improve conversion and trust but may ship shortly after launch when the core path is
excellent:

- [ ] Native artifacts exist for macOS and Windows and are exercised there. The first preview has
  none ([ADR-0244](../decisions/0244-the-first-preview-offers-x86-64-linux-only.md)).
- [ ] The source-bound benchmark record is repeated on at least Linux and macOS, with no
  cross-machine aggregation and all raw records retained.
- [ ] A browser playground or hermetic container runs the language tour without local
  setup.
- [ ] The Beat 1 agent-enablement set exists at the candidate SHA: `llms.txt` linked
  from the README and docs, Markdown routes for docs pages, an `AGENTS.md` in the
  `wzi new` template, and the regenerated agent primer.
- [ ] Two fresh agents complete installation and the authority demo on clean environments
  without maintainer intervention, as Gate 1's install box runs them, and their friction results
  are fixed or documented. Agents do not show that people can do the same.
- [ ] Editor installation is one command or one marketplace action on the supported
  editor, with LSP failure behavior documented.
- [ ] Package publishing, yanking, provenance, and compromise response are rehearsed.
- [ ] The project has a small set of labelled, scoped first issues backed by tests.
- [ ] A concise architecture diagram connects source, query compiler, effects,
  authority, package approval, VM/native execution, and tooling.
- [ ] The social preview, repository topics, release notes, changelog, and demo video are
  ready but unpublished until release.

## Safe after Beat 1

These are valuable future beats or ecosystem improvements and must not block a focused
launch:

- GitHub Linguist recognition for `.wzi`;
- broad standard-library coverage;
- additional editors and IDEs beyond the supported reference integration;
- a permanent Discord, forum, or foundation;
- production stability or a 1.0 compatibility promise;
- `mechanized` proofs beyond accurately labelled `specified` and `argued` laws;
- broad OS-thread parallelism and shared mutable state;
- full package ecosystem scale, mirrors, and federation;
- mainstream press, conference keynotes, and brand accounts on every network.

## Candidate gate record

Create a retained launch record beside the release notes. It must contain:

| Field | Required evidence |
| --- | --- |
| Identity | release version, full commit SHA, source tree state, build toolchain, lockfiles |
| Language level | the declared language level, the record that declared it, the toolchain pin, and the levels the compiler accepts |
| Fixed point | stage 0 identity, the A, B, and C artifact hashes, the B and C comparison, and the list of normalized metadata |
| Repository gate | commands, exit status, platform, and complete logs |
| Corpus gate | enumerated `examples/` roots, formatter result, checker result with warnings denied |
| Release artifacts | artifact names, target triples, checksums, attestations, signing identity |
| Security | private reporting route, supported versions, disclosure process and response owner under [SECURITY.md](../../SECURITY.md) |
| Authority demo | package graph, before/after summaries, approval record, permit/deny transcripts |
| Runtime tests | VM/native/backend matrix and unsupported paths |
| Benchmarks | retained raw records and links, with no headline aggregate |
| Docs | link check, snippet extraction test, claims review approver |
| Agent rehearsal | tested source SHA, signed-tag evidence SHA, public summary and hash commitments, complete private validation, and independent private review of transcripts and graders |
| Fresh-agent rehearsal | privately retained environment, prompt, transcript, task results and friction issues; reviewed public summary and commitments |
| Known limitations | open soundness and correctness issues, and the scope of each capability |

## Release-day stop conditions

Stop rather than announce if any core demo requires local uncommitted changes, the
published artifact differs from the tested artifact, authority can be bypassed in the
documented path, a supported target fails installation, an important claim lacks a
source, or the maintainer cannot personally staff community discussion. A failed gate stops the
announcement, and no date, embargo, or scheduled post overrides it.

## Synchronization

The roadmap is updated when engineering phases land. In that same pull request or
commit, the owner of the milestone must review:

1. the relevant readiness boxes;
2. the matching row in [claims.md](claims.md) and the [press and evidence page](press.md); and
3. the matching line of the [timing map](README.md#shared-timing-map).

Before Beat 1, the public-docs owner refreshes all HEAD-sensitive statements after the
final engineering batch. Before any later beat, the release owner records a new
candidate gate rather than reusing Beat 1 evidence.
