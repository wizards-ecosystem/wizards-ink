# Press and technical-evaluation package

This specifies the package to publish with Beat 1 and refresh for later beats. It is not
a prewritten press release. Every generated page must be assembled from the same tagged
source and tested release evidence.

## Package structure

### Start here

`evaluation/README` should fit on one screen and contain:

- one paragraph explaining Wizzy in the vocabulary of [positioning](positioning.md): an
  experimental, frontier-first language for durable backend and userland software;
- why it exists, centered on the connected effects, authority, package and runtime path;
- exact release version, full SHA and publication date;
- two supported evaluation choices: a no-signup browser or hermetic path if available,
  and a clean local binary install;
- the ten-minute demo command;
- the strongest current limitation; and
- source, security, corrections and maintainer-contact links.

### Architecture

One diagram and no marketing architecture. Show:

1. source and package graph;
2. parser, checker and query database;
3. typed IR with effects, captures, ownership and cleanup facts;
4. compiler-derived authority and package approval;
5. VM, native and implemented portable backends;
6. runtime capability adapters and their enforcement boundary; and
7. CLI, LSP, service and MCP frontends over the query API.

Each box names whether it is current at the release, partial, or future. Link to
[compiler architecture](../design/compiler-architecture.md),
[authority](../design/authority.md), [memory](../design/memory.md), and
[portable bytecode](../design/portable-bytecode.md) instead of duplicating design law.

### Code and runnable demonstrations

Publish complete tested sources, expected output and commands for:

- a small CLI or build tool showing value semantics, `Result`, resource cleanup and
  direct source;
- a service or concurrency example where cancellation visibly joins children and cleans
  resources;
- a third-party package whose inferred effects produce an authority summary;
- an update that adds authority and therefore requires a new decision;
- permit and deny executions under attenuated authority; and
- a partial program with `???` queried through CLI/service, LSP and MCP.

Snippets are extracted from these files in CI. Do not maintain hand-copied variants for
the website, README and kit.

### Agent evaluation path

Many evaluators will hand the release to a coding agent before reading anything
themselves. Give that path its own entry point:

- a link to the site's `llms.txt` and the Markdown routes for docs pages;
- the single-file agent primer regenerated at the release SHA;
- the `wzi mcp` setup guide with its captured, release-tested transcript; and
- a note on what agents cannot yet be claimed to do, matching the
  [claims matrix](claims.md) agent-writability row.

### Install and platform record

For every advertised target include artifact name, target triple, build workflow,
checksum, attestation/signature, smoke-test status, OS version, upgrade and uninstall
path. Separate "built," "executed in CI," and "externally rehearsed." Include Rust build
instructions as a contributor path, not the default evaluation path.

### Security and correctness

Publish:

- threat model and trust boundaries;
- effect, capture, declared-authority, package-approval and runtime-capability flow;
- unknown/top behavior and deny defaults;
- FFI, native, host adapter, dynamic loading and OS-sandbox boundaries;
- resource and structured-concurrency cleanup matrix;
- fuzz, adversarial, differential and corpus tests with commands;
- all known soundness issues and unsupported scopes;
- formal-law maturity using only `specified`, `argued` and `mechanized` labels; and
- vulnerability reporting and disclosure process.

### Performance record

Link the retained [memory results](../../benchmarks/memory/RESULTS.md), raw schema-3
JSON, full sources and runner. A release summary names the record measured at the release
SHA, its machine and its sample count, and lists all seven ratios, including rows that miss
the 1.5x gate and results where Wizzy is slower than the paired Go workload. The latest
retained records, at `80cf76c` on the laptop reference machine, do not hold that gate
([claims matrix](claims.md)). If additional platforms are measured, keep
separate raw records and never average unlike machines into a headline.

### Comparison guide

Explain choices and non-goals rather than assigning winners. Cover Rust, Go, Koka,
Austral, Vale and other direct prior art by mechanism. Each comparison uses full runnable
programs, exact tool versions, behavioral differences and omitted features. Invite
corrections. Follow [positioning's comparison discipline](positioning.md#comparison-discipline).

### Project context

Include:

- roadmap with current and future states;
- true self-hosting status and rehearsal link;
- changelog and compatibility/versioning policy;
- contributor and governance model;
- code of conduct and community venue;
- license and dependency-license summary;
- the AI-assistance disclosure statement and accountability rule, matching the
  README's wording ([disclosure practice](earned-media.md#ai-provenance-disclosure));
- maintainer biography limited to verifiable relevant background;
- funding, sponsorship or employer relationships, including "none" when accurate; and
- public contact and security contact.

## Claims and evidence manifest

Generate a machine-readable manifest alongside the human [claims matrix](claims.md).
Each entry contains:

```json
{
  "claim_id": "authority-launch-narrowing",
  "wording": "wzi run --allow rejects authority outside the whole-effect launch grant",
  "release": "REPLACE_AT_RELEASE",
  "commit": "REPLACE_AT_RELEASE",
  "status": "current",
  "evidence": [
    "docs/design/authority.md",
    "crates/wzi/tests/cli.rs"
  ],
  "limitations": [
    "scoped host and path grants are not accepted",
    "this is not an operating-system sandbox"
  ]
}
```

The release build rejects placeholders and paths absent from the tagged tree. Human copy
may summarize the manifest but cannot elevate a future or partial status to current.

## FAQ and hard questions

The public FAQ answers, with source links:

- Why another language, and who should not use it?
- Why not Rust, Go, Koka, Austral, Vale or an existing capability sandbox?
- Which safety properties are language rules, tested properties, or formal results?
- What can escape authority enforcement?
- Does `uses` describe behavior, authority, purity, or all three?
- How are package authority changes computed and approved?
- Is the scheduler deterministic and is code data-race free?
- What does the Go benchmark establish and not establish?
- Which backends and platforms execute the full demonstrated surface?
- Does Wizzy self-host? What exactly is the rehearsal?
- What did AI contribute and who is responsible for the result?
- Who governs the project and what happens if the maintainer leaves?
- What compatibility should a pre-1.0 user expect?

The [HN answer outlines](earned-media.md#likely-questions-and-honest-answer-outlines) can
inform facts, but any HN prose must be newly written by the human author under current
HN rules.

## Media assets

Keep assets functional:

- project wordmark and icon in SVG plus accessible raster sizes;
- 1280 by 640 GitHub repository preview and a separate 1200 by 630 website social card,
  as specified in the [site operations runbook](site-operations.md#finish-the-launch);
- one architecture diagram with text alternative;
- two terminal recordings with raw command transcripts;
- syntax-highlighted code images whose complete source is linked;
- maintainer photo only if the maintainer wants personal attribution; and
- explicit license and credit instructions for every asset.

Do not create stock imagery, fake team photographs, quote cards, fabricated logos from
publications, user-count graphics, or benchmark charts without axes and raw data.

## Reporter and evaluator handoff

Offer a single downloadable archive and a normal web index. It contains sources and
small records, not platform-specific executables when release assets already own those.
Include a `VERIFY.md` with exact commands and expected hashes. A reviewer should be able
to report a mismatch through a public corrections route or privately through security
contact as appropriate.

Private pre-brief evaluators receive the candidate SHA, artifacts, limitations and
planned publication time. Record access and revoke unpublished artifact credentials
after release. Never quote private feedback without explicit consent.

## Release validation

Before publication, verify:

- every command from a clean machine;
- every link and referenced file at the tagged commit;
- every snippet against source;
- every artifact checksum;
- every current/future status against the claims manifest;
- media alt text and captions;
- contact routes and license; and
- absence of placeholders, private URLs, credentials, unpublished adoption claims and
  em dash characters in public copy.
