# ADR-0258: A program graph hash binds declarations and resolved targets

- Status: accepted
- Date: 2026-12-28
- Extends: [ADR-0034](0034-effect-versioning.md) and [ADR-0193](0193-interface-queries-carry-every-public-clause.md)

## Problem

`def_hash` identifies one declaration's formatted source. Editing a function it calls leaves that value alone. A cache of a whole program's test result or behavior needs a key that changes with any checked declaration or resolved target in the program.

## Program

[The in-place sort example](../../examples/v0.1/inout.wzi) calls a local function. Editing the body of that function must change the key for the program that runs its test, even when the call site stays the same.

## Decision

`graphHash(file)` returns one `graph-1` SHA-256 for the checked program containing `file`. Its canonical input is the sorted set of every non-host module's canonically formatted source hash and every declaration's module, kind, name and `fmt-1` hash, followed by the sorted set of resolved function references and calls, keyed by the caller and the qualified target's declaration hash when it belongs to the program. Every string is byte-length prefixed. Module source covers imports, tests and forms outside declarations. The target hash distinguishes overloads. The query rejects a program with error diagnostics. Consumers combine this key with the toolchain identity and any external inputs before reusing a test result. `def_hash` and its `fmt-1` scheme keep their meaning.

## Rejected

- Changing `def_hash` to include callees would make its existing declaration key unstable and contradict ADR-0193.
- Hashing the source tree alone misses a resolution change when the source and dependency graph stay fixed under a different compiler.
- Hashing only functions reachable from `main` misses test blocks, exported functions and dynamic calls. Including every module source and checked declaration gives a conservative whole-program key.

## Interactions

- Memory, effects, authority and concurrency: the key covers the checked program; it is not a proof of behavior or authority.
- Tooling: the query catalogue exposes the same answer through `serve`, MCP and `wzi query`.
- Native and component boundaries: host implementation and foreign libraries require their own identity in a cache key.
- Self-hosting: the Wizzy compiler computes the same canonical input and digest.

## Migration status

This adds a query before the Foundation Baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Existing `def_hash` answers do not change.

## Acceptance

The frontends comparison for `graphHash` agrees between the Rust and Wizzy compilers. A focused query check shows that changing a callee body changes `graphHash`, while changing only formatting does not change it.

## Rationale

One whole-program key is sufficient for cached whole-program results. Sorting and length-prefixing make the input independent of traversal order and unambiguous. The toolchain remains an explicit part of the caller's cache identity.

## Revisit if

A measured cache workload needs stable per-definition transitive keys and can account for indirect calls and foreign code without losing soundness.
