# ADR-0154: Persistent frontends bound state before publication

- Status: accepted; implemented and tested
- Date: 2026-10-09
- Supersedes: [ADR-0109](0109-editor-protocol-state-is-lossless-and-negotiated.md), only the clause that maps non-local file URI authorities to Windows UNC paths
- Extends: [ADR-0099](0099-compiler-protocol-input-is-bounded.md), [ADR-0102](0102-editor-buffers-are-program-inputs.md), [ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md), [ADR-0113](0113-mcp-eras-and-application-state-are-explicit.md), and [ADR-0143](0143-the-compiler-owns-its-incremental-state.md)

## Problem

Per-message and per-request ceilings did not bound memory retained by a persistent
frontend. The LSP reader parsed messages into an unbounded queue and recorded every
queued request ID, while the serial consumer could be occupied by one compiler request.
The shared query service retained every successfully opened program and buffer across
fresh request budgets. A peer could therefore grow process memory without exceeding any
individual frame or compiler-operation limit.

The same boundary mapped a non-local `file` URI authority to a Windows UNC path. That
translation could make URI syntax initiate network-backed filesystem access through the
ambient LSP service before an operator had granted a network workspace. A validated
security review at source revision `a50de964d2ab6cf5e1180afa6af983fe792cccb0` established
all three paths. This is new security evidence under the supersession rule.

## Program

The accepted [hello program](../../examples/v0.1/hello.wzi) remains a legitimate local
workspace input. An editor may open it, change it, query it, close it, and open it again.
Those operations must remain transactional under the new limits. No accepted program
requires an editor-supplied remote file authority or a Windows network path.

## Decision

**A persistent frontend admits aggregate state before making it observable, and LSP file
identities name local paths only.**

The LSP reader admits at most 64 queued nonterminal frames and at most 64 MiB of aggregate
queued message bodies. These limits are simultaneous: neither substitutes for the other.
One reader-local frame and the frame being handled are the remaining fixed transport
state. A syntactically valid `$/cancelRequest` notification bypasses queue capacity and
may cancel already admitted work. Invalid cancellation envelopes remain ordinary frames.
The first overflow admits no frame or request ID, stops later ordinary admission, drains
already admitted frames, emits one JSON-RPC `-32000` server error, and closes. Parsing,
input I/O, compiler work, and cancellation callbacks occur outside the queue lock.

Every shared query `Service` independently admits this prospective resident state:

| State | Limit |
| --- | ---: |
| Program targets | 128 |
| Module occurrences across every active and spare program version | 4,096 |
| Program target plus active/spare module-name, module-path, and module-source bytes | 256 MiB |
| Open buffers | 4,096 |
| Buffer identity and source bytes | 256 MiB |

The service recomputes these quantities from the staged programs and buffers. Each
session's tally includes both versions that its incremental spine can retain: the active
version and the optional spare. It checks the prospective total before a frontend
callback, response publication, or state commit. A rejected or abandoned service edit
discards its staged spare instead of adopting unapproved resident state. Refusal preserves
the previously published programs, buffers, current target, and frontend metadata; close
or replacement by smaller active and spare versions releases capacity. These
connection-lifetime limits are fixed protocol limits. `--compiler-limits` continues to
select per-operation accounting and does not silently acquire a second meaning.

An LSP `file` URI authority must be empty or `localhost`, matched case-insensitively after
percent decoding. Every other authority is refused on every host. On Windows, a decoded
local-authority path, legacy `rootPath`, or path-to-URI input beginning with any two slash
or backslash characters, including a mixed pair, is refused as a network or device path.
Local absolute paths, Windows drive paths, and opaque non-file document URIs keep their
existing meanings. Plain CLI, service, and MCP path arguments retain their separately
documented authority models; this decision does not claim that ambient LSP paths are
root-confined.

## Rejected

- **Use a bounded synchronous channel.** A full channel would prevent the reader from
  seeing a later cancellation for the request occupying the consumer.
- **Bound only frame count or only queued bytes.** Count alone permits many maximum-size
  bodies; bytes alone permits unbounded tiny frames and request IDs.
- **Evict old programs or buffers.** Silent eviction changes query meaning and violates
  transactional publication.
- **Apply limits only in serve or LSP wrappers.** Direct service users and the sibling MCP
  path would bypass the invariant.
- **Treat per-request compiler limits as resident limits.** That changes an established
  configuration contract and makes retained state depend on the most recent request.
- **Canonicalize paths before deciding authority.** Canonicalization itself performs host
  filesystem work and loses the URI identity distinction ADR-0102 requires.
- **Keep automatic UNC mapping.** It turns untrusted protocol syntax into network I/O
  without an explicit network-workspace grant.

## Interactions

Memory gains fixed aggregate transport and resident-input ceilings; the compiler-owned
incremental spine keeps its existing per-session plateau. Effects and language semantics
do not change. Authority changes only at the LSP syntax-to-path boundary: local ambient
paths remain ambient, while network paths require a future explicit mechanism. The reader
thread keeps cancellation responsive, and queue locks protect only queue state. Tooling
receives a terminal overload error instead of process growth, and every shared service
caller receives the same resident-state refusal. Native, portable-component, package,
runtime, and self-hosting boundaries are unchanged.

## Migration status

This is a pre-Foundation-Baseline host-protocol correction. Local editor projects and
pinned source programs keep their meanings. A client that used a non-local file URI or a
Windows UNC `rootPath` now receives a request error and must present the workspace through
a local path. A client that outruns aggregate queue or resident limits receives a clear
refusal without partial publication. No source migration or language-level epoch applies.

## Acceptance

- Exact queue count and aggregate-byte boundaries succeed; one-over input admits no frame
  or request ID, a later cancellation still reaches admitted work, and exactly one
  overload terminal follows the drained queue.
- Exact resident target, module, program-text, buffer, and buffer-text boundaries succeed;
  one-over state is refused before the callback and leaves the prior program queryable.
  Active and spare versions both count. Close and successive smaller edits release
  capacity. Ordinary refusal, cancellation, and callback panic all discard an uncommitted
  service-owned spare and roll back staged state.
- Non-local, percent-spelled, IPv6, and port-bearing file authorities are refused. Windows
  four-slash file URIs, legacy UNC roots (including mixed separators), and reverse UNC
  conversion are refused without filesystem access. Empty authority, `localhost`, local
  absolute and drive paths, and opaque virtual identities remain controls.
- The LSP, shared-query, serve, MCP, documentation, and merge-tier checks pass at the
  implementing revision.

## Rationale

Admission at the owning boundary makes the limit inseparable from the state it protects.
Prospective recomputation avoids counters that can drift across replacement, close,
rollback, cancellation, or panic. Separate count and byte ceilings cover both large and
tiny-message attacks while the cancellation fast path preserves the reason the reader
thread exists. Refusing network-shaped editor paths is the smallest honest authority rule
until Wizzy has an explicit network-workspace grant.

## Revisit if

Revisit the constants with retained peak-memory measurements from larger real workspaces.
Revisit remote file identities only when an accepted program and frontend protocol name
an explicit operator-controlled network-workspace capability, its target, its lifetime,
and tests proving that URI parsing alone performs no network or device I/O.
