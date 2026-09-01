# ADR-0110: Tool Protocol State and Query Schemas Are One Contract

- Status: accepted; request-ID lifetime superseded by
  [ADR-0112](0112-completed-request-ids-are-not-session-state.md), and current-version and
  lifecycle clauses superseded by
  [ADR-0113](0113-mcp-eras-and-application-state-are-explicit.md)
- Date: 2026-08-30
- Extends: [ADR-0099](0099-compiler-protocol-input-is-bounded.md),
  [ADR-0102](0102-editor-buffers-are-program-inputs.md),
  [ADR-0109](0109-editor-protocol-state-is-lossless-and-negotiated.md)

## Problem

A bounded MCP message can still bypass the contract an agent was shown. The server
advertised an older protocol revision, accepted tool calls before initialization, and
treated malformed JSON-RPC shapes as ordinary calls. Its generated
tool schemas rejected unknown arguments and described `open(file|root)` as exclusive, but
the shared query service ignored unknown arguments and silently preferred `file` when both
were supplied. Parameter types were inferred from the names `line` and `column` while the
dispatcher repeated the real types elsewhere.

That combination makes the advertised schema documentation rather than an executable
boundary. An agent can receive a plausible answer to a request the server said was invalid,
and another frontend can observe different behavior from MCP.

## Decision

**Protocol state is validated before dispatch, and one typed query table drives discovery,
validation, and dispatch.**

- The legacy stdio path implements the `2025-11-25` lifecycle and negotiates supported
  older revisions. A valid `initialize` must precede every non-ping legacy operation; its
  required version, capabilities, and client identity are validated, and ordinary legacy
  operations begin only after `notifications/initialized`. ADR-0113 governs the modern
  era and the boundary between the two.
- Every incoming envelope is a JSON-RPC 2.0 request or notification with object parameters.
  Request IDs are non-null strings or integers. Responses preserve readable IDs; errors
  whose ID cannot be read omit it. Notifications never receive responses. ADR-0112 governs
  the lifetime of a completed request ID.
- The query catalogue records each parameter's name, scalar kind, and presence rule.
  Required parameters, exclusive groups, types, and unknown names are checked by
  `Service::call` before a query runs. The MCP JSON Schema and the plain stdio service banner
  are generated from the same records. MCP schemas explicitly use JSON Schema 2020-12,
  prohibit additional properties, and encode exclusive groups with `oneOf`.
- Each catalogue entry carries a closed dispatcher kind. Dispatch matches that kind
  exhaustively; adding a query cannot fall through a string match or reach a production
  `unreachable!`. Catalogue tests also reject duplicate names, parameters, dispatcher
  kinds, and one-member exclusive groups.
- Unknown tools and malformed `tools/call` requests are JSON-RPC protocol errors. A known
  tool whose inputs or compiler operation fail returns an MCP tool result with
  `isError: true`, structured error data, and a text twin. The fixed-size tool list does not
  issue or accept continuation cursors, and task-augmented calls are rejected because the
  server does not advertise that capability.

The normative external contracts are the MCP
[base protocol](https://modelcontextprotocol.io/specification/2025-11-25/basic),
[lifecycle](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle), and
[tool error model](https://modelcontextprotocol.io/specification/2025-11-25/server/tools).

## Rationale

Schema generation prevents discovery drift only if runtime validation consumes the same
facts. A typed table makes type and presence semantics explicit without adding a second
validator per frontend. A closed dispatcher kind gives Rust's exhaustiveness check the job
that a wildcard string arm and a test could only approximate.

MCP distinguishes errors an agent can repair by changing tool inputs from errors in the
protocol envelope itself. Preserving that distinction makes retries useful while keeping
malformed requests out of compiler state.

## Rejected

- **Trust clients to validate the advertised JSON Schema.** Agents and hand-written clients
  make mistakes; the server owns its input boundary.
- **Validate only in the MCP wrapper.** `wzi serve`, LSP, and future frontends would retain a
  different query contract.
- **Infer parameter types from conventional names.** A new numeric parameter or a renamed
  position silently makes the schema false.
- **Return every failure as `isError`.** MCP reserves JSON-RPC errors for unknown tools and
  malformed calls.
- **Keep a wildcard dispatcher with an unreachable fallback.** Catalogue drift would turn
  client input into a server panic.

## Revisit if

The MCP server adds pagination, task-augmented execution, server-to-client requests, or a
protocol revision with incompatible tool semantics. Each addition must be advertised as a
capability and represented in explicit session state before it is accepted on the wire.
