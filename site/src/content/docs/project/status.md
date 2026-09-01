---
title: Project status
description: An evidence-linked snapshot of what the current experimental Wizzy tree implements and what remains open.
sidebar:
  order: 1
---

Wizzy is **experimental, pre-0.1, source-only, and not intended for production use**. The
workspace version is `0.0.1`; there are no public release artifacts or installable crates.
This page is a site-owned snapshot because the current repository has no canonical
`STATUS.md`. The [roadmap](../roadmap/), [claims matrix](../launch/claims/), accepted ADRs,
and implementation tests are authoritative over this summary.

## Current implementation

| Area              | Status                                                       | Boundary                                                                      |
| ----------------- | ------------------------------------------------------------ | ----------------------------------------------------------------------------- |
| Core language     | Original v0.1 and v0.2 checkpoints recorded held             | Experimental implementation, not a stability promise                          |
| Tree walker       | Shipped reference interpreter                                | Shared non-concurrent subset only                                             |
| Bytecode VM       | Default runner                                               | Structured concurrency runs here                                              |
| Native tier       | Experimental Cranelift hot-region execution                  | No user-facing native-output command                                          |
| Effects           | Rank-1 call-graph inference and checked `uses`               | Stored function effect rows remain v0.3                                       |
| Authority         | Compiler report and whole-program launch allow-list          | Capability values, package approvals, and scoped attenuation remain v0.3      |
| Resources         | Structural linearity and unified unwind                      | No standard-library resource handles; several data positions remain forbidden |
| Concurrency       | Green tasks, scopes, channels, cancellation, simulation      | Single host thread; tree walker refuses it; no shared mutable state           |
| Tooling           | Formatter, diagnostics, fixes, queries, docs, REPL, LSP, MCP | No released editor integration                                                |
| Portable bytecode | Verified, budgeted scalar-v1 contract and detached runner    | Closed subset, not the full language                                          |
| Packages          | Not implemented                                              | v0.3 package/authority exit gate is open                                      |
| Self-hosting      | Executable compiler-shaped rehearsal                         | Not a self-hosted compiler                                                    |
| Production        | Not ready                                                    | Unpublished, no clean-machine artifact path, no independent audit             |

## Known conformance gap

Task finalization currently drains its remaining deferred-drop queue synchronously. The
accepted memory model requires bounded draining per scheduler turn. This is an unbounded
pause and conformance gap, not evidence of a leak. It must close before the real
self-hosting stability interval begins. See the
[self-hosting readiness audit](../../design/research/self-hosting-readiness-2026-09-01/).

## Retained evidence

- Acceptance programs are compiler-tested on Linux, macOS, and Windows; Ubuntu separately
  checks every supported example through the public CLI.
- Nightly soak runs generated differential and both-backend rehearsal tests.
- The retained [memory record](../../design/evidence/memory-results/) contains five samples
  for seven workloads on one Windows machine at commit `b7b248a` and source tree
  `61d4ba7`, which was clean when measured; it is source-bound evidence, not a claim about
  the later integration tree or general performance.
- Portable bytecode tests verify a closed scalar contract and detached runner.

## What unlocks publication

Preparing this site privately is appropriate now. Public deployment should wait until the
v0.3 end-to-end package and authority gate is held and every hard
[launch-readiness blocker](../launch/readiness/) passes at one immutable candidate SHA. The
version label is secondary to the runnable package inspection, approval, attenuation, and
safe-denial path.

## Synchronization rule

Any change that marks a roadmap phase held must update or review this page, the matching
claims-matrix rows, launch-readiness boxes, sidebar links, and homepage status cards in the
same change. Site tests pin key evidence links and forbidden status language, but a human
claim review is still required at every candidate SHA.
