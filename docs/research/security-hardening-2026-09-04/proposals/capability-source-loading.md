# Security Hardening Proposal: Make Source Authority an Owned Loader Input

## Decision

Choose whether MCP confinement remains a sequence of pathname checks or becomes a retained
directory capability consumed by the compiler's ordinary loader.

## Executive Recommendation

We have two serious options. Option 1, **Repeated Pathname Guards**, adds admission around
every current load and reload. Option 2, **Retained Directory Capability**, roots the shared
loader in an open directory handle and removes ambient filesystem lookup from confined
loads. I recommend Option 2 because the findings cross caller and platform boundaries, and
the capability expresses the invariant once at the read boundary.

## Evidence

I inspected the MCP dispatch, `Service` lifecycle, `Session` construction, project loader,
and current platform gates. The most influential evidence is that the reload path bypassed
the only confinement check while the loader itself had no representation of its authority.

| Evidence | Finding or document | What it establishes |
| --- | --- | --- |
| E001 | [Confined reload follows a replaced path](../../security-scan-2026-09-04.md#sec-2026-001-confined-project-reload-could-follow-a-replaced-path) | A stable pathname was treated as stable authority across requests, allowing an outside link to feed a reload. |
| E002 | [Windows namespace lookup precedes rejection](../../security-scan-2026-09-04.md#sec-2026-002-windows-namespaces-reached-filesystem-resolution-before-rejection) | Admission invoked ambient filesystem resolution before deciding whether the path was allowed. |
| E003 | [Repository threat model](../../security-threat-model-2026-09-04.md) | MCP has a stronger root-confined contract than the local serve and LSP frontends. |

Observed: `Service` admitted only the original target and post-checked only the initial
session, while later `target.load` calls were ambient. Observed: Windows admission called
`canonicalize` on client text and accepted resolution failures. Inferred: as long as the
loader receives only a path, security remains a convention owned by its callers and will
drift again when a new lifecycle edge is added.

## Current Design And Failure Mode

The model-controlled stdio request selected a path. `Service` canonicalized that name,
then passed the original name to a loader that used `std::fs::read_dir` and
`std::fs::read_to_string`. A later edit or close could call the same ambient loader without
admission. The pathname therefore served two incompatible roles: client-facing identity
and filesystem authority. Renaming and replacing it changed the latter without changing
the former.

Windows made the ordering problem visible even on the first request. Resolving a UNC or
device name is already an effect; checking the result afterward cannot make that lookup
safe. We need an enforcement primitive that does not ask the ambient filesystem to
interpret attacker-controlled absolute names.

## Desired Invariants

- Every confined source enumeration and read is relative to one retained root handle.
- Absolute, UNC, device, verbatim, and drive-relative client syntax cannot introduce a
  second authority source.
- Initial load, edit reload, close refresh, transitive import, and buffer fallback all use
  the same project-loading semantics.
- Unconfined CLI, serve, and LSP behavior remains explicit and unchanged.
- Host filesystem support does not enter the WebAssembly compiler target.

## Constraints And Non-Goals

We keep file and module identities stable for clients, retain unsaved buffers, and avoid a
second project-graph implementation. The MCP process remains local stdio; this proposal
does not add authentication or claim an OS sandbox. It does not solve aggregate memory or
CPU exhaustion, which remains G-024. We have not measured loader overhead, so performance
statements below are source-derived hypotheses with explicit validation plans.

## Before Architecture

The current structure makes `Service` the checker while the privileged filesystem calls
live below it without a remembered authority.

```mermaid
flowchart LR
    Peer[Model-controlled MCP peer] --> Service[Service pathname admission]
    Service --> Loader[Shared project loader]
    Loader --> Ambient[Ambient filesystem]
    Mutator[In-root rename or link replacement] --> Ambient
    Ambient --> Outside[Outside-root source]
```

Source: [before diagram](../diagrams/capability-source-loading-before.mmd).

## Options

### Option 1: Repeated Pathname Guards

We can keep ambient loader APIs and require every caller to canonicalize the target,
preflight each search directory, and post-check every loaded source. This is attractive for
its small dependency footprint and minimal API change. It would reject the demonstrated
between-request replacement when the replacement is already present at preflight, and a
lexical Windows prefix filter can prevent the known network/device forms.

The weakness is structural. There is still a gap between checking a pathname and opening
it, and the post-check occurs after a sensitive read. Every new reload path must remember
the entire sequence. Reliability also suffers because a mid-load replacement can turn a
valid request into a late transactional failure after unnecessary I/O. Rollback is simple,
but the residual security argument depends on auditing dispersed callers indefinitely.

```mermaid
flowchart LR
    Peer[Model-controlled MCP peer] --> Guard[Lexical and canonical guards]
    Guard --> Loader[Shared project loader]
    Loader --> Ambient[Ambient filesystem]
    Loader --> Post[Post-load path audit]
    Post --> Result[Publish or discard session]
```

Source: [Option 1 diagram](../diagrams/capability-source-loading-path-guards-after.mmd).

| Change | Before | After | Security consequence | Cost |
| --- | --- | --- | --- | --- |
| Admission | initial target only | every load and reload | blocks the demonstrated stable replacement | repeated caller discipline |
| Windows syntax | resolved before decision | namespace filter first | blocks known UNC/device probes | platform policy table |
| Read authority | ambient path | still ambient path | check/use race remains | no dependency change |
| Publication | initial post-check only | every session post-checked | limits returned disclosure | sensitive read can precede refusal |

Validation would replay the replaced-project case under concurrent mutation, enumerate all
load callers, and instrument filesystem access so a forbidden path cannot be opened. A
failure of that final criterion is why I would not accept this option under the current
“refused rather than opened” contract.

### Option 2: Retained Directory Capability

We can open the operator-selected root once and pass that retained directory capability to
the existing loader as its `SourceAccess`. Client names are converted lexically to relative
names; enumeration and reads are then handle-relative and cannot escape through `..` or an
outside-pointing link. The same loader algorithm receives either explicit ambient access
for ordinary frontends or confined access for MCP, so module discovery and buffer behavior
do not fork.

This option moves authority ownership to the privileged boundary. A project pathname can
be renamed or replaced, but it cannot retarget the retained root. A link below that root is
resolved by the capability implementation and denied if it escapes. Windows namespaces are
rejected before relative conversion, so they never reach a filesystem resolver. The
remaining trusted components are the small adapter and the capability library's
cross-platform handle logic.

The price is a host-only dependency and API surface on the compiler library. We preserve
the WebAssembly gate by excluding that dependency and API on target-family Wasm. Expected
runtime cost is an extra relative-path conversion plus the capability library's secure
open sequence; that is source-derived, not measured. We should compare project-open and
reload latency on large `src`/`tests` directories before treating it as neutral. Rollback
is mechanically easy, but should occur only with a replacement that preserves the same
invariant.

```mermaid
flowchart LR
    Peer[Model-controlled MCP peer] --> Relative[Lexical relative-name policy]
    Operator[Operator-selected root] --> Capability[Retained directory capability]
    Relative --> Loader[Shared project loader]
    Capability --> Loader
    Loader --> Inside[Inside-root enumeration and reads]
    Escape[Outside link or namespace] -. denied .-> Capability
```

Source: [Option 2 diagram](../diagrams/capability-source-loading-directory-capability-after.mmd).

| Change | Before | After | Security consequence | Cost |
| --- | --- | --- | --- | --- |
| Authority | reconstruct from each absolute path | retained root handle | replacement cannot expand authority | one live directory handle per service |
| Loader input | path only | path plus explicit access object | future callers cannot omit the control | small compiler API change |
| Symlink handling | canonicalize/check then ambient open | secure handle-relative open | escape fails at the privileged operation | capability dependency |
| Target support | filesystem code compiled with host library | host-only capability API | Wasm compiler boundary remains clean | conditional boundary coverage |

We can introduce this option in one compatibility-preserving step because MCP constructs
its service before accepting requests. Existing ambient APIs remain available. Validation
must include Windows prefix policy, Unix outside-link replay, direct outside-root MCP
tests, ordinary reload controls, warning-free native builds, and the exact Wasm target
gate. A rollback reverts the adapter and dependency together; no persistent data changes.

## Comparison

The comparison favors Option 2 on the property that matters most: who owns filesystem
authority. Option 1 is cheaper only if we accept a weaker contract or can prove a platform
primitive closes every check/use gap without changing the loader.

| Dimension | Option 1: guards | Option 2: capability |
| --- | --- | --- |
| Security | improves; known stable swaps blocked, race remains (high confidence, source-derived) | improves; reads are rooted at retained authority (high confidence, source-derived) |
| Performance | likely neutral; repeated canonicalization adds metadata I/O (medium confidence) | unknown small secure-open overhead (medium confidence) |
| Memory | neutral; temporary canonical paths (high confidence) | near-neutral; one handle and adapter state per service (high confidence) |
| Reliability | late post-read rejection remains (high confidence) | earlier deterministic capability denial (medium confidence) |
| Operability | no new dependency, but caller audits remain (high confidence) | dependency review and rejection telemetry advisable (medium confidence) |
| Migration | smallest patch, highest future drift risk (high confidence) | contained API/dependency change with Wasm gate work (high confidence) |

Performance validation should open and repeatedly reload a representative large project,
record wall time, filesystem calls, and peak RSS for the baseline and both options, and
require no material regression without an explicit design decision. Reliability testing
should inject rename/link changes at each directory and file transition and require either
an inside-root result or a stable error with no outside sentinel in the session.

## Recommendation

I recommend Option 2 under the balanced constraints. Its extra dependency is proportionate
because it replaces a security convention with a type carrying actual authority, while
preserving one loader. Option 1 becomes preferable only if supported targets cannot use a
reviewed capability implementation and the project is willing to weaken the documented
pre-read confinement property. Evidence of a material, irreducible capability-loader
regression could also change the decision, but it should be measured against realistic
projects rather than assumed.

## Evidence Coverage And Residual Risk

| Evidence | Option 1 | Option 2 | Tactical protection |
| --- | --- | --- | --- |
| E001 — replaced project reload | mitigates; stable replacement blocked, race remains | addresses through handle-relative loading | adversarial reload regression remains required |
| E002 — Windows pre-rejection I/O | addresses known prefixes with lexical filter | addresses prefixes and removes ambient query resolution | pure prefix-policy test remains required |
| E003 — MCP root objective | partially satisfies | directly represents root authority | keep serve/LSP non-confinement explicit |

Residual risk remains in the capability dependency, hard links that are legitimate
directory entries, host filesystem semantics not represented by CI, and compiler-service
resource exhaustion. None of these restores ambient outside-root path authority. G-024 is
unaffected and remains necessary.

## Migration And Rollout

The capability path can ship behind the existing `Service::confined` constructor with no
wire change. Keep ambient APIs intact for local operator-selected frontends. Land the
dependency, adapter, lifecycle conversion, and regressions together so no intermediate
revision claims confinement while retaining an ambient reload. Cross-platform CI and the
Wasm compiler gate are the rollout controls. Rollback removes the full unit; there is no
state migration.

## Validation Plan

- Replay initial and between-request outside symlink/junction cases and assert no outside
  module can be queried or formatted.
- Test every forbidden Windows prefix without performing a real network or device probe.
- Exercise normal file, project, transitive import, unsaved module, edit, close, and refresh
  behavior through confined and ambient services.
- Run native formatting, all-target Clippy and tests, MCP process tests, and
  `wasm32-unknown-unknown` Clippy with the lockfile.
- Benchmark repeated large-project loads before making a performance claim.

## Implementation Work Packages

- Add one source-access abstraction to the existing project loader.
- Add a host-only retained directory-capability implementation and lexical path policy.
- Route all confined `Service` loads through that implementation.
- Add adversarial and compatibility tests, then run native and Wasm gates.
- Update the security scan and hardening evidence after independent bypass review.

## Open Questions

- Which macOS, Windows reparse-point, and network-filesystem cases should become scheduled
  platform tests beyond the required Unix link and Windows prefix coverage?
- What project size should define the loader performance gate?
- Should capability-denial counts become structured MCP telemetry when the service gains an
  operational logging contract?
