# Security Hardening Review: MCP Source Confinement

## Evidence Basis

This review derives from the repository-only scan, its threat model, and direct inspection
of the source loader and every `Service` reload caller. There is no sealed Codex Security
scan: the workbench launcher failed before allocating an ID, and the working tree is dirty.
The source-backed conclusion is still narrow and useful: two findings share one structural
cause, ambient pathname access below a root-confinement promise.

## Constraints

We preserve one project-loading algorithm, existing CLI/serve/LSP behavior, editor buffers,
Windows and Unix support, the `wasm32-unknown-unknown` compiler gate, and the current local
stdio deployment. No measured latency or memory budget was supplied. G-024 remains the
owner for aggregate compiler-service budgets rather than being partially redesigned here.

## Opportunity Portfolio

| Opportunity | Evidence | Options | Recommendation | Proposal |
| --- | --- | --- | --- | --- |
| Make source authority an owned loader input | Confined reload escape (E001) and Windows pre-rejection I/O (E002) | 1. repeated pathname guards; 2. retained directory capability | Option 2 under current constraints | [Source authority proposal](proposals/capability-source-loading.md) |

## Recommendation Summary

I recommend the retained-directory-capability option. It makes the security boundary an
input to the existing loader, so initial opens and every later reload use one enforcement
mechanism. Repeated canonicalization guards are smaller, but they retain time-of-check to
time-of-use races and make each future reload caller responsible for security. The
capability adds a host-only dependency and a small amount of indirection; preserving the
Wasm target boundary and running cross-platform loader tests are therefore required.

## Next Decisions

The remaining decision is whether G-024's later budget design should make each `Service` a
memory-accounted tenant or isolate compiler sessions in disposable worker processes. That
choice needs a measured workload and belongs to the M1 design gate. It does not weaken the
recommendation to remove ambient filesystem authority from MCP loading now.
