# ADR-0109: Editor Protocol State Is Lossless and Negotiated

- Status: accepted; non-local file-authority clause superseded by [ADR-0154](0154-persistent-frontends-bound-state-before-publication.md)
- Date: 2026-08-30
- Extends: [ADR-0099](0099-compiler-protocol-input-is-bounded.md),
  [ADR-0102](0102-editor-buffers-are-program-inputs.md)

## Problem

A bounded message can still be interpreted as the wrong request. The LSP frontend
accepted malformed JSON-RPC envelopes, truncated oversized positions, silently opened
invalid percent-encoded paths, reconstructed a different URI spelling in replies, and
returned workspace edits the client had not said it could apply. Closing an unsaved
import refreshed compiler sessions without republishing their diagnostics. A loose entry
could also disappear while another tab it imported was still open.

Each failure leaves a plausible-looking editor response attached to stale or different
state. That is more dangerous than a clear protocol error.

## Decision

**The editor boundary preserves client identity exactly and negotiates every representation
that can vary.**

- JSON-RPC envelopes, LSP initialization order, unsigned 32-bit positions, ranges, and
  full-document change events are validated before a compiler query runs. Invalid input
  is rejected; it is never defaulted to position zero or narrowed by a cast.
- Compiler query results are validated before they become editor results. Missing fields,
  unknown enum values, unrepresentable byte spans, and failed queries produce a request
  failure rather than a plausible empty answer or a range at zero. A diagnostic snapshot
  is translated completely before any file is published, so schema drift cannot clear or
  partially replace the editor's existing diagnostics.
- Request ids are non-null strings or integers, request-only methods require an id, and
  notification-only methods forbid one. After the `initialize` reply, ordinary traffic
  waits for the client's `initialized` notification; shutdown admits only `exit`.
- `didOpen` supplies the complete text-document item and cannot reopen an open identity.
  Changes require a strictly newer signed 32-bit version, and save, change, and close
  notifications require an open document. When `didSave` includes text, that complete
  snapshot replaces the open buffer before diagnostics are published. A rejected
  notification leaves both source and recorded version untouched.
- File URI components are separated before percent decoding. Escapes and UTF-8 must be
  valid, encoded path separators are refused, `localhost` is matched case-insensitively,
  and non-local authorities map to UNC paths only on Windows. Non-file document URIs
  remain the opaque identities of ADR-0102.
- A file path is the compiler's lookup identity, while the exact URI string supplied by
  `didOpen` is its transport identity for that open lifetime. Diagnostics, definitions,
  code actions, edits, and the final close publication reuse that immutable spelling;
  change and close notifications cannot replace it. The spelling is forgotten after
  close. A newly created path receives a newly encoded URI rather than inheriting an old
  identity.
- UTF-16 is the one supported LSP position encoding. An older client that omits the
  capability gets the protocol default; a client that supplies an encoding list must
  include UTF-16.
- Completion items omit optional fields instead of encoding absence as `null`.
  `preselect` and post-baseline item kinds are emitted only when the client advertises
  them; baseline clients receive the closest original-protocol kind. The completion-kind
  capability is an extensible LSP enumeration: well-formed vendor values do not abort
  initialization, and values the server does not emit are ignored.
- Text-only renames use `WorkspaceEdit.changes` for baseline clients and versioned
  `documentChanges` only when advertised. A module rename is refused unless the client
  advertises the `rename` resource operation. Translating the compiler's revision-stamped
  change is all-or-nothing: every file, revision, replacement, span, and file operation
  must be present and representable in the owning session, or the request fails without a
  partial edit. Published diagnostics carry the open document version.
- `initialized`, changes, and closes publish every affected program. Shared diagnostics
  are deduplicated in the common query service. An opened import under loose-file
  programs retains a fallback program target, so closing its first importer cannot make
  the still-open tab unqueryable; project targets already provide that lifetime.

## Rationale

URI normalization is useful for filesystem lookup and wrong for protocol correlation.
Keeping those identities separately satisfies both jobs without teaching the compiler
about client spellings. Capability negotiation similarly avoids a lowest-common-
denominator rename while never asking a client to apply an operation it cannot represent.

The common service owns buffer lifetime and diagnostic identity because LSP, JSON-RPC,
and MCP must observe the same program set. LSP owns framing, URI transport spelling,
position encoding, and client capabilities because those are protocol facts.

## Rejected

- **Lossy or permissive URI decoding.** It can redirect a request to a different file.
- **Always returning `documentChanges`.** The field and resource operations are optional
  client capabilities.
- **Clearing only the closed file.** Restoring its disk source can change diagnostics in
  every importer.
- **One loose target per project file.** The project already owns their lifetime and is
  the richer semantic context.

## Revisit if

The compiler gains a second position encoding or the LSP frontend implements dynamic
multi-root workspace changes. Either addition must remain an explicit negotiated state,
not an inference from message shape.
