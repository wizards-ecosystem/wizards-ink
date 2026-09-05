# Security Threat Model, 2026-09-04

This model describes the current pre-0.1 tree. It is an audit aid, not language law.

## Assets and boundaries

The compiler accepts repository-controlled `.wzi` source, editor buffers, portable `.wzb`
images, stdio protocol messages, paths, URIs, and build inputs. The assets at risk are
source confidentiality, compiler-service availability, checked authority and `RootCaps`
integrity, transaction atomicity, portable-image integrity, JIT memory safety, release
identity, and the accuracy of published claims.

The relevant trust boundaries are:

- project loading crosses from client-selected names and repository contents into host
  filesystem reads;
- MCP crosses from a model-controlled stdio peer into a root-confined compiler service;
- `serve` and LSP are local stdio services without MCP's root-confinement promise;
- execution crosses the checked effect and launch grant into one production host driver;
- portable images cross into a bounded decoder, verifier, and detached runtime;
- JIT execution is opt-in and tied to the checked `Program` identity;
- `wzi fix`, `doc`, scaffold, and merge cross into transactional filesystem writes;
- CI and release workflows cross from repository content into GitHub tokens, OIDC, tags,
  artifacts, and publication.

## Attacker model

The audit assumes malicious source, bytecode, filenames, directory layouts, stdio
messages, URIs, edits, and pull-request content. It does not assume control of the host OS,
the operator's `PATH`, GitHub environment protections, OIDC issuer, or release signing
identity. A repository writer may be able to rename paths or create links within the MCP
root; that must not grant reads outside the root.

## Required properties

- MCP source loading must derive every enumeration and read from its retained root
  authority, including reloads and transitive modules.
- Untrusted path syntax must not trigger network, device, or outside-root I/O before the
  confinement decision.
- Malformed and hostile compiler inputs must fail within designed time and memory budgets
  without corrupting the next protocol message.
- Checked effects, launch grants, and root capability values must not be forgeable or
  confused with an OS sandbox.
- Portable images must be canonical, verified, and budgeted before execution.
- JIT code must execute only for the exact checked program and respect write/execute
  transitions.
- Multi-file writes must either publish the complete validated transaction or retain the
  previous state.
- A release must bind tag, commit, artifacts, provenance, and publication permissions to
  one reviewed candidate.

## Important current limits

Tests and the REPL use the production driver; they are not sandboxes. The effect gate is a
language authority check, not path or OS isolation. Package resolution and build plugins
do not exist. JIT use is optional. External GitHub protection settings were not available
to this repository-only audit. Compiler-wide resource budgets remain planned under
[G-024](../../ROADMAP.md#m1-foundation-repair-and-the-final-pre-baseline-surface).
