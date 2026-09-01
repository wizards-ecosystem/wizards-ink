# ADR-0099: Compiler Protocol Input Is Bounded

- Status: accepted
- Date: 2026-08-30

## Problem

Each persistent frontend trusted a size chosen by its peer. `wzi serve` and `wzi mcp`
called `read_line`, so one unterminated line grew a `String` until the process exhausted
memory. `wzi lsp` accepted any `Content-Length` and immediately allocated a vector of that
size; its header lines and header block were unbounded too. None of those inputs has passed
through the compiler, and none is entitled to take down the compiler service.

Putting an independent guard in each frontend would give the same process three subtly
different resource contracts and three recovery bugs.

## Decision

**All compiler stdio protocols use one bounded byte reader.** An inbound JSON message may
contain at most 64 MiB before its line ending or LSP framing. The limit is measured before
UTF-8 decoding and JSON parsing, so malformed text does not get a less restrictive path.

For the LSP transport, one header line may contain at most 8 KiB and the complete header
block at most 64 KiB. Each header line, including the terminating blank line, ends in
CRLF. `Content-Length` is an unsigned decimal byte count, case-insensitive as a header
name, and may occur exactly once. Headers are ASCII. An explicit
`Content-Type` is unique, names `application/vscode-jsonrpc`, and may select only UTF-8
(`utf8` remains the protocol's compatibility spelling). Allocation is attempted fallibly
only after all those checks pass.

An oversized line is drained through its newline and answered as a parse error. A malformed
LSP frame whose one unambiguous declared length is within the transport ceiling is drained
through that body before the error is answered. The next valid message therefore begins at
the same byte whether that recoverable message was accepted or refused. Conflicting or
missing lengths, a header beyond the transport ceiling, and a body declared beyond 64 MiB
are answered once and then close the stream: consuming a peer-chosen unbounded amount to
recover would defeat the limit. A truncated body, a truncated header block, and an
underlying I/O failure remain distinct outcomes; an I/O failure is not reported as clean
EOF.

The limits are fixed, not command-line tuning knobs. A client that needs to move a larger
source uses ordinary project files and sends paths or edits rather than treating one stdio
request as bulk storage.

## Rationale

64 MiB leaves ample room for a whole-document edit and its JSON escaping while placing a
deterministic ceiling below process exhaustion. Headers are metadata rather than content;
8 KiB per line and 64 KiB in aggregate are deliberately generous for the two headers LSP
uses. Fixed limits keep CLI tests, editors, and agents on one behavior across platforms.

Draining instead of merely rejecting is part of the decision. A length-delimited or
newline-delimited stream has no second chance to recover alignment after returning early.
Closing every connection on a malformed request was rejected because the existing service
contract answers bad requests and continues.

## Revisit if

A real editor or agent produces a legitimate message above the limit, with a minimized
trace showing why file-backed or incremental transfer cannot express it. A future network
transport may add connection-level timeouts, but it uses the same message bounds.
