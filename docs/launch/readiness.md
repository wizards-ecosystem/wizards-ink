# Launch readiness and timing

## Timing decision

The first broad public launch should follow the v0.3 end-to-end authority/package exit
gate, not the current private pre-release state. The version label is secondary. Launch
only when a person on a clean supported machine can:

1. install a pinned Wizzy toolchain from a verifiable artifact;
2. inspect a real third-party package and its computed authority;
3. see an authority change presented as a review decision;
4. approve or deny it through the package workflow;
5. run the program with explicit attenuated authority; and
6. observe a denied operation fail safely while cleanup and diagnostics remain correct.

This gate makes the most distinctive claim tangible and connects language semantics to
the supply-chain problem. Launching earlier would expose substantial compiler work but
leave the central story as a promise. Waiting for self-hosting would delay useful
external scrutiny and consume two separate news events at once.

[ROADMAP.md](../../ROADMAP.md) owns the exact v0.3 scope and may change through the ADR
process. This document does not add an engineering requirement to that roadmap. It says
which completed engineering state is eligible for public attention.

## Hard blockers

Every item must be true at one immutable candidate SHA. A waiver requires a written,
publicly visible limitation and cannot waive correctness, artifact integrity, licensing,
or a false core claim.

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
  sandboxing. It states which of these are and are not provided.
- [ ] The public security model states that a trap is not catchable
  ([errors](../spec/07-errors.md)): overflow, division by zero, an out-of-range index or
  call-depth exhaustion ends the process, so a program that does arithmetic on untrusted
  input can be terminated by that input. Acceptable for a CLI, and a denial-of-service
  property for any service the `net` effect will later make possible. Trap containment is
  a [ROADMAP](../../ROADMAP.md) item for the `net` tranche, not a launch blocker.
- [ ] The claims matrix is re-audited against the candidate SHA, including every known
  limitation and future feature.

### Installation, releases, and platforms

- [ ] The release workflow produces immutable, checksummed, attested artifacts for each
  advertised target, and a rehearsal verifies those artifacts rather than a local
  developer build.
- [ ] A clean-machine install succeeds without repository-specific state. Uninstall and
  upgrade instructions exist.
- [ ] The supported platform table reflects systems exercised by CI and release smoke
  tests. Targets built but not executed are labelled as such.
- [ ] Versioning and compatibility policy explain the pre-1.0 stability boundary,
  bytecode/image compatibility, package metadata compatibility, and security-fix path.
- [ ] The project has an explicit open-source license, dependency license inventory,
  reporting route for vulnerabilities, and release signing/identity policy.

#### Making the repository public

The repository is private today, and several surfaces already show public-repository
affordances (a clone URL, a "View on GitHub" link, a live Issues link). They are
consistent only because nothing is published yet, and they diverge the moment either side
moves alone. Flipping visibility is therefore one change, not a setting:

- [ ] `README.md` drops the note that the clone works for people with access.
- [ ] `site/src/content/docs/learn/installation.md` drops "the repository is private" and
  the contributors-with-access framing.
- [ ] `docs/launch/README.md` drops "do not make the repository public yet".
- [ ] `site/src/content/docs/learn/index.md` drops the repository-access qualifier.
- [ ] `site/src/content/docs/community/index.md` drops "not public yet".
- [ ] `site/src/pages/index.astro` drops "not public yet".
- [ ] `STATUS.md` drops "the repository is private".
- [ ] The repository description, topics, and homepage are set in the same session
  ([outlets.md](outlets.md)).

### Package and authority path

- [ ] A package manifest, lock or resolution record, artifact-integrity check, and local
  reproducibility story work together.
- [ ] Install/update shows a stable authority diff computed from the actual dependency
  graph and does not silently broaden prior approval.
- [ ] Approval state is scoped and reviewable; denial is the default when requested
  authority exceeds it.
- [ ] Runtime attenuation enforces the approved boundary for the demonstrated effects.
  Unsupported scopes such as host or path narrowing are described precisely.
- [ ] The outer-library example uses real package APIs and cannot bypass authority
  through an untracked host escape hatch.

### Documentation and evaluation

- [ ] README, website, language tour, reference, install guide, package guide, security
  model, limitations, roadmap, FAQ, and comparison policy agree at the same SHA.
- [ ] At least three coherent programs cover a CLI, network or service path, and a
  package-authority denial. Every snippet is extracted from tested source.
- [ ] The evaluation path takes no more than ten minutes to first meaningful result and
  has a no-signup option. If a browser playground exists, it runs the same release.
- [ ] Benchmark pages retain raw records, environment, commands, sample count, commit,
  thresholds, all rows including regressions, and a reproducibility script.
- [ ] Typed-hole, query, LSP, and MCP demos name exact support and have captured protocol
  transcripts tested against the candidate.
- [ ] The press kit and claims matrix are complete and link to evidence, not screenshots
  alone.

### Contributor and community readiness

- [ ] CONTRIBUTING, code of conduct, governance and decision process, issue templates,
  support boundaries, release ownership, and maintainer contact are public and coherent.
- [ ] A first contribution can pass CI with documented tool versions and no private
  service dependency.
- [ ] Security reports have a private route with an acknowledgement expectation.
- [ ] The project publishes its own policy for AI-assisted incoming contributions:
  what is accepted, what review and disclosure it requires, and how low-effort
  generated submissions are handled. AI-heavy projects attract AI-generated pull
  requests and reports at elevated rates, and major projects now state such policies
  explicitly.
- [ ] Discussion moderation and community venue ownership are explicit. Do not open a
  chat server until the maintainer can moderate it and answer support questions.
- [ ] The maintainer has time reserved to staff launch discussion and the next 72 hours
  without automated or delegated impersonation.

## Strongly preferred before Beat 1

These improve conversion and trust but may ship shortly after launch if the absence is
prominent and the core path is still excellent:

- [ ] Native artifacts are exercised on Linux, macOS, and Windows rather than merely
  compiled.
- [ ] The source-bound benchmark record is repeated on at least Linux and macOS, with no
  cross-machine aggregation and all raw records retained.
- [ ] A browser playground or hermetic container runs the language tour without local
  setup.
- [ ] The Beat 1 agent-enablement set exists at the candidate SHA: `llms.txt` linked
  from the README and docs, Markdown routes for docs pages, an `AGENTS.md` in the
  `wzi new` template, and the regenerated agent primer
  ([adoption](adoption.md#agent-facing-adoption)).
- [ ] Two external technical readers complete installation and the authority demo
  without maintainer intervention, and their friction results are fixed or documented.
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
experimental launch:

- real compiler self-hosting, provided the rehearsal is labelled honestly;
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
| Repository gate | commands, exit status, platform, and complete logs |
| Corpus gate | enumerated `examples/` roots, formatter result, checker result with warnings denied |
| Release artifacts | artifact names, target triples, checksums, attestations, signing identity |
| Authority demo | package graph, before/after summaries, approval record, permit/deny transcripts |
| Runtime tests | VM/native/backend matrix and unsupported paths |
| Benchmarks | retained raw records and links, with no headline aggregate |
| Docs | link check, snippet extraction test, claims review approver |
| External rehearsal | anonymized task results and friction issues, only with reviewer consent |
| Known limitations | open soundness and correctness issues, absent scopes, experimental boundaries |

## Release-day stop conditions

Stop rather than announce if any core demo requires local uncommitted changes, the
published artifact differs from the tested artifact, authority can be bypassed in the
documented path, a supported target fails installation, an important claim lacks a
source, or the maintainer cannot personally staff community discussion. A date, embargo,
or scheduled post never overrides a failed gate.

## Synchronization

The roadmap is updated when engineering phases land. In that same pull request or
commit, the owner of the milestone must review:

1. the relevant readiness boxes;
2. the matching row in [claims.md](claims.md);
3. the corresponding plan in [news-beats.md](news-beats.md); and
4. any route in [outlets.md](outlets.md) whose evidence has aged past 30 days.

Before Beat 1, the public-docs owner refreshes all HEAD-sensitive statements after the
final engineering batch. Before any later beat, the release owner records a new
candidate gate rather than reusing Beat 1 evidence.
