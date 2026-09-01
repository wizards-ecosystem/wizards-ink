# ADR-0113: MCP Eras and Application State Are Explicit

- Status: accepted
- Date: 2026-08-30
- Supersedes: the current-version and lifecycle clauses in
  [ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md)
- Extends: [ADR-0099](0099-compiler-protocol-input-is-bounded.md),
  [ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md), and
  [ADR-0112](0112-completed-request-ids-are-not-session-state.md)

## Problem

ADR-0110 called `2025-11-25` the current stable MCP revision on the day after
`2026-07-28` became the current stable revision. This was not a harmless version-string
mistake. The new revision removes the `initialize`/`initialized` handshake and protocol
sessions, makes every request carry its version and client capabilities, adds
`server/discover`, types every result with `resultType`, and makes list results cacheable.
Modern `ping` is removed.

The compiler service also kept an implicit current program: `open` mutated one service and
later tools read it because they arrived on the same stdio process. Under the modern
protocol a process is neither a client session nor a conversation. Unrelated requests may
be interleaved, and state that spans requests must be named explicitly. Advertising the
new version while retaining that hidden dependency would be a false conformance claim.

## Decision

**The MCP frontend is dual-era, and every modern request names all application state it
uses.**

- `2026-07-28` requests use the modern per-request envelope. Every request requires
  `_meta.io.modelcontextprotocol/protocolVersion` and
  `_meta.io.modelcontextprotocol/clientCapabilities`; client identity is validated when
  supplied. Invalid metadata is `-32602`. An unsupported version is `-32022` with the
  requested version and the modern versions this path can accept.
- `server/discover` advertises only modern revisions. Every modern result has
  `resultType: "complete"` and server identity in result `_meta`. Discovery and the fixed,
  deterministic tool list carry explicit public cache hints. A modern `ping` is method not
  found because that connection-liveness operation belongs to the legacy era.
- The opening exchange pins a stdio process to one wire era, matching the binding's
  fallback rules. A successful modern request or a recognized modern version error selects
  modern; a valid `initialize` selects legacy. Pinning wire decoding never supplies program
  context: modern requests must still carry their metadata and explicit application handle.
- `2025-11-25` and the older revisions already implemented remain available through the
  legacy `initialize`/`notifications/initialized` lifecycle. `initialize` never negotiates
  a modern revision; an unsupported offer receives the newest legacy revision. Legacy
  response shapes and implicit single-service tool behavior remain compatible.
- Modern `open(file|root)` creates a compiler service and returns an opaque 128-bit
  operating-system-random `workspace` handle. Every program-dependent compiler query and
  `edit` requires that handle. `explain` and `explained` remain state-free. This lets
  unrelated workspaces interleave without treating process identity as application state.
- `closeWorkspace(workspace)` releases the handle and all compiler state it owns. A process
  holds at most 32 workspaces and fails clearly at the boundary before creating a
  thirty-third. Handles live only until explicit close or process exit; closed and unknown
  handles fail as tool results.
- The compiler questions still come only from the typed query catalogue. Modern discovery
  derives each query schema from that catalogue and adds the transport's `workspace`
  requirement mechanically. `closeWorkspace` is the sole protocol-local lifecycle tool;
  it is not presented as a compiler query to the CLI, LSP, or plain JSON service.
- Completed request IDs remain unretained under both eras. Modern workspace storage is a
  fixed-capacity application registry keyed only by the explicit handle, never an
  append-only record of transport traffic.

The normative external contracts are MCP's
[versioning and compatibility](https://modelcontextprotocol.io/specification/2026-07-28/basic/versioning),
[base protocol](https://modelcontextprotocol.io/specification/2026-07-28/basic),
[stdio binding](https://modelcontextprotocol.io/specification/2026-07-28/basic/transports/stdio),
[discovery operation](https://modelcontextprotocol.io/specification/2026-07-28/server/discover),
and [tool contract](https://modelcontextprotocol.io/specification/2026-07-28/server/tools).

## Rationale

The era split is semantic. A version bump that kept a handshake would reject new clients;
a stateless envelope that kept implicit connection state would give plausible answers for
the wrong program. An explicit handle preserves incremental compiler state without asking
the protocol transport to pretend it is a session.

Random handles avoid making a process-local bearer identifier guessable. A hard registry
limit and an explicit release operation make its memory cost inspectable and testable.
Deriving wrapped schemas from the query catalogue preserves ADR-0110's single source of
truth while acknowledging that protocol lifecycle data is not a language query.

## Rejected

- **Change only `protocolVersion`.** The 2026 wire contract is deliberately incompatible
  with the initialization era.
- **Keep one implicit modern service per stdio process.** Process reuse and request
  interleaving would silently select the wrong program.
- **Reopen a project from paths on every query.** This discards live edits and incremental
  state, multiplies filesystem races, and makes the MCP frontend weaker than the other
  frontends.
- **Send complete source snapshots as handles.** It expands every request, exposes source
  unnecessarily, and moves bounded server state into unbounded repeated input.
- **Retain workspaces without a cap or release tool.** Individually bounded messages could
  still grow process memory without bound.
- **Remove the legacy era immediately.** Current editors and agent hosts still speak the
  initialization lifecycle, and a correct dual-era server can support them without
  weakening the modern path.

## Revisit if

MCP publishes another dated revision, the frontend gains an HTTP binding or concurrent
dispatch, or compiler workspaces need to survive process exit. Persistence would require
an explicit authorization, expiry, storage, and invalidation design; it must not lengthen
the current process-local handle by accident.
