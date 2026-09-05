# ADR-0005: Colorless Go-Style Concurrency

- Status: accepted (amended by ADR-0018)
- Date: 2026-08-23
- Reaffirmed by: [ADR-0125](0125-wizzy-is-frontier-first-human-first-and-evidence-bound.md) (colorless suspension with no `async`, `await`, or source
  `nosuspend`, D08)
- Amended by: [ADR-0135](0135-ordinary-concurrency-is-tasks-values-moves-and-actors.md) (ordinary concurrency is tasks, values, moves, and actors;
  multicore and `Shared<T>` follow the first public preview)

## Problem
The draft showed `task`/`await` syntax while simultaneously saying "avoid async color" —
a direct contradiction.

## Decision
**No coloring.** No `async`/`await` keywords, no async function types. Any function may
suspend; the runtime schedules green threads; parallelism is explicit via `spawn` inside
structured `scope` blocks (no task outlives its scope). The compiler tracks suspension as
the inferred `suspend` effect, surfaced by Dial-3 machinery (ADR-0008) — machines get the
information without human ceremony.

## Rationale
Resolves the contradiction in favor of the spec's stated wish. Coloring's viral-refactor
cost is the single most-cited async pain across Rust/JS/Python; Go and BEAM prove
colorless scales. Effect tracking recovers everything explicit `async` types provided.
Actors arrive later (v0.3) for isolated shared state, not as the primary abstraction.

## Revisit if
Green-thread performance on Wasm proves untenable (no stack-switching support in a target
that matters) — the fallback is compiler-CPS-transformation, still colorless at source
level, never surface `async`.
