# ADR-0112: Completed Request IDs Are Not Session State

- Status: accepted
- Date: 2026-08-30
- Supersedes: the session-unique request-ID clause in
  [ADR-0110](0110-tool-protocol-state-and-query-schemas-are-one-contract.md)
- Extends: [ADR-0099](0099-compiler-protocol-input-is-bounded.md)

## Problem

ADR-0110 made every MCP request ID unique for the lifetime of a stdio session. The server
enforced that rule by retaining a string for every ID it had ever answered. A peer could
therefore grow the compiler process without bound using individually bounded `ping`
messages. The rule also exceeded JSON-RPC: an ID correlates one request with its response;
the protocol does not turn every completed correlation token into permanent server state.

This MCP server processes one message completely and writes its response before reading the
next. At that boundary it has no outstanding client request with which a later ID could be
confused.

## Decision

**A request ID lives until its response is written, not until the session ends.**

- Client request IDs remain non-null strings or integers and are echoed exactly in their
  response.
- A later request may reuse an ID after the earlier request has been answered. The stdio
  server retains no history of completed IDs.
- Notifications still have no ID and receive no response. Task IDs, progress tokens, and
  server-to-client requests are separate protocol identities and are unaffected.
- If dispatch becomes concurrent, the server may track IDs that are currently outstanding.
  That set ends entries on response and must have an explicit concurrency bound; it never
  becomes an append-only session ledger.

The governing external contract is JSON-RPC 2.0's
[request object](https://www.jsonrpc.org/specification#request_object): the client
establishes the ID and the server returns the same value to correlate the response.

## Rationale

Correlation requires uniqueness only where two live requests could otherwise be confused.
Synchronous dispatch has one such request at most, and the request value itself already
holds its ID. Removing the historical ledger restores ADR-0099's bounded-memory contract
without weakening envelope validation.

## Rejected

- **Keep every completed ID to diagnose a client.** A diagnostic preference cannot grant a
  peer unbounded process memory or invent a stronger wire rule than JSON-RPC.
- **Bound the history with an LRU.** Eviction would make acceptance depend on unrelated
  earlier traffic while serving no correlation need.
- **Reject an immediately repeated ID without retaining older ones.** Once its response is
  written, the earlier request is no longer outstanding; adjacency does not change that.

## Revisit if

The stdio server dispatches requests concurrently or implements MCP tasks. Track only the
live identities needed by that feature, with an advertised and tested bound.
