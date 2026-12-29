# ADR-0262: HTTP exchanges bound framing and keep request headers on one hop

- Status: accepted
- Date: 2026-12-29
- Extends: [ADR-0188](0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md)

## Problem

The [HTTP service](../../examples/v0.3/http_service.wzi) answers 501 when Python's
HTTP client sends a body from an iterator. Its preview route needs a header that
Wizzy's own client cannot send. The text client also treats a redirect as a request
to make another call, which a caller sending a token may never intend.

## Program

The service's `/preview` accepts `x-preview-token`. A client that has the endpoint
and the token can make exactly one call.

```wzi
fn preview(api: http.Endpoint, token: String) -> Result<http.Response, http.Error>
    uses net.connect
{
    let proof = http.Header(name: "x-preview-token", value: token)
    let request = http.Request(method: "GET", target: "/preview", headers: [proof], body: Bytes())
    http.send(api, request)
}
```

## Decision

`http.send` sends a request to one endpoint and returns the response, redirects
included. The library owns the host, framing and connection headers. The text helpers
keep their redirect rules. Both peers accept a single chunked coding, refuse ambiguous
framing and bound the decoded body at 1 MiB and chunk metadata at 8 KiB in total.
They discard extensions and trailers. Each connection still carries one exchange.

## Rejected

- Asking the application to reassemble chunks would give each handler its own
  interpretation of the message boundary.
- Copying headers on a redirect would send a credential to a second path before
  the caller could approve it.

## Interactions

The same Wizzy code runs on both engines and in either compiler's standard library.
The existing host, port and path checks precede connection. No new effect, task,
native binding, component interface or tooling is involved. The body and framing
limits bound buffering even for a stream of tiny chunks.

## Migration status

Before the preview. Existing source keeps its signatures. Valid chunked messages
can now reach a handler. Conflicting lengths are errors.

## Acceptance

[The HTTP corpus](../../crates/wizc/tests/programs/http/a_head_two_parsers_could_read_differently_is_refused.wzi)
reads fragmented chunks, refuses ambiguous and incomplete bodies and returns a redirect
to a caller with a header. The service accepts a streamed request on `/health`.

## Rationale

[RFC 9112 sections 6 and 7](https://www.rfc-editor.org/rfc/rfc9112.html#section-6)
give the message boundary and require an HTTP/1.1 recipient to decode chunks.
[RFC 9110 section 15.4](https://www.rfc-editor.org/rfc/rfc9110.html#section-15.4)
calls out sensitive headers on redirects. Returning the response leaves the choice
with the code that holds the credential.

## Revisit if

A service needs trailers, persistent connections or bodies larger than the buffer.
