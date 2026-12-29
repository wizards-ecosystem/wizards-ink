# ADR-0259: A private name grant admits its resolved addresses

- Status: accepted
- Date: 2026-12-28
- Amends: [ADR-0188](0188-net-is-a-namespace-admitted-at-the-resolved-endpoint.md) and [spec/13](../spec/13-effects.md)

## Problem

A service discovered as `localhost` or by a container DNS name can resolve only to loopback or private addresses. ADR-0188 refuses these addresses for every grant spelled by name. A literal address grant works, but cannot name a service whose address changes.

## Program

An HTTP client calls `net.host(caps, "database")`, then `net.connect(host, 5432)`. A grant for `database` identifies the service name, while the resolver may answer a different private address on each call.

## Decision

`--allow net.connect:private@<host>[:<port>]` grants connections to a named host, including its loopback or private resolved addresses. `<host>` must be a name, not a literal address. The optional port bounds the connection as it does for ordinary scoped grants. `net.host` carries the private admission right only when that exact name matches the grant. Port narrowing preserves the right. The driver checks every resolved candidate before connecting and checks the connected peer again. It still refuses unspecified, link-local, shared carrier-grade, multicast, reserved and local-use NAT64 addresses. A private grant does not authorize listening.

Ordinary name grants continue to admit public addresses only. Literal grants continue to admit only their literal address. An unscoped `net.connect` grant remains public only; combining it with a private name grant adds private admission for that name without narrowing its existing public destinations. Open launches have the same public-only default.

## Rejected

- Treating every name grant as private-capable would let a DNS rebinding reach an internal service without its owner's consent.
- Admitting `localhost` specially would leave container service names unusable and turn a spelling into authority.
- Resolving at `net.host` would move the check away from the connection and miss later DNS answers.

## Interactions

- Effects and authority: this is a scoped form of `net.connect`, not a new effect. The capability carries the private right to the host operation.
- Memory and concurrency: the resource and host wait rules do not change.
- Tooling: the simulation driver applies the same address admission to each scripted answer.
- Native and component boundaries: the native host operation carries the same right as the VM operation.
- Self-hosting: the compiler's authority representation retains the scoped grant.

## Migration status

This adds a grant form before the Foundation Baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Existing grant spellings keep their meaning.

## Acceptance

The existing host network check shows a private name grant connecting through `localhost`, an ordinary name grant refusing its loopback answer, and a private grant refusing an unrelated name or port. A scripted name that changes answers is checked on every connection. The host and simulation paths use the same admission rule.

## Rationale

The grant identifies the name and the exceptional address class together. Keeping candidate and peer checks at the driver preserves ADR-0188's rebinding defense. Explicit scope lets service discovery work without expanding ordinary name grants.

## Revisit if

A service needs a narrower set of private address ranges than this form allows; that would require an address range bound checked at the same resolved and connected endpoints.
