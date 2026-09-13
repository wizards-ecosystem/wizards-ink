# 09. Second-pass code review

Severity: one high finding, one to decide, and a set of surfaces cleared.

The first pass through this audit scoped several new modules as "not read line by
line". This packet closes that gap. It covers `api/fix.rs`, `api/sarif.rs`,
`check/output.rs`, `db/lifecycle.rs`, `db/check_output.rs`,
`project/discovery.rs`, `crates/wzi/src/compiler.rs`, the LSP and MCP concurrency
surfaces, the dependency change, the fuzz harness helpers, and the five most
recent commits.

## F9.1 A panic inside `Drop`, in the Salsa mirror (high)

`crates/wizc/src/db/lifecycle.rs:203`:

```rust
fn decrement(counter: &AtomicUsize, amount: usize) {
    counter
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
            current.checked_sub(amount)
        })
        .unwrap_or_else(|_| panic!("Salsa lifecycle count underflow"));
}
```

`decrement` is called only from `impl Drop for Owner` (`lifecycle.rs:183-192`),
once per counter plus once for `revision_slots`.

A panic raised during unwinding is not a panic. It is an immediate
`abort`, with no unwinding, no cleanup, and no typed outcome. The conditions are
reachable in combination:

- This module is the mirror described in [packet 04](04-salsa-ownership.md). Its
  counters track objects Salsa owns and does not expose, so a counter going out
  of balance is a plausible failure mode rather than an impossible one. That is
  the entire reason packet 04 exists.
- `Owner` values are dropped during teardown, and teardown is exactly where the
  compiler already unwinds after a refusal, a cancellation or a panic. The
  project tests panicking exits deliberately (`AssertUnwindSafe` and
  `catch_unwind` appear in this module's own tests), so a drop during unwind is a
  path the design expects to exercise.

So the module whose stated purpose is bounded, typed retirement can convert an
accounting discrepancy into a process abort, which is the one outcome the whole
budget effort exists to eliminate. The `increment` counterpart has the same shape
but is not called from `Drop`, so it is a normal panic and much less severe.

**What to do.** A `Drop` impl must not panic. Saturate instead and surface the
discrepancy where it can be reported:

```rust
fn decrement(counter: &AtomicUsize, amount: usize) {
    counter.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |current| {
        Some(current.saturating_sub(amount))
    }).ok();
}
```

with the imbalance recorded in `Snapshot` so the retention tests can assert it is
zero. A test asserting balance is a better detector than an abort, and it is the
detector this codebase already uses everywhere else.

Whichever repair is chosen, add the abnormal-exit test `AGENTS.md` requires:
drop an `Owner` while a panic is unwinding and assert the process survives.

Acceptance: no panic reachable from a `Drop` impl; counter imbalance observable
through `Snapshot`; an abnormal-exit test covering drop-during-unwind.

## F9.2 Five `unreachable!` calls on the error path (decide)

`crates/wizc/src/check/output.rs:133, 212, 588, 632, 674`, all of this shape:

```rust
return match values.finish_in::<()>(budget, Err(error)) {
    Err(error) => Err(error),
    Ok(()) => unreachable!("rejected module references cannot succeed"),
};
```

The assertion is that a `finish_in` handed `Err` cannot return `Ok`. Reading
`finish_in`, that holds today. The concern is placement rather than truth: these
sit on the failure path, so if the invariant is ever broken by a change to
`finish_in`, the observable result is a panic during error handling, at the exact
moment the compiler is supposed to be producing a typed refusal.

This is materially less serious than F9.1 because none of these is in a `Drop`.
Two defensible answers:

- Encode the invariant in the type so the case cannot be written: have the
  rejecting helper return `CompilerError` rather than `Result<(), _>`, which
  removes all five `unreachable!` calls and is the cleaner fix.
- Keep them, and accept that a broken internal invariant aborts the request.

Prefer the first. The signature change is small and it deletes five panic sites
rather than documenting them.

Acceptance: recorded decision; if the signature changes, all five sites go away.

## F9.3 The fuzz harness cannot produce invalid UTF-8 (see packet 07)

`fuzz/src/lib.rs:49`:

```rust
pub fn source(data: &[u8], skip: usize, maximum: usize) -> String {
    String::from_utf8_lossy(&data[start..data.len().min(start + maximum)]).into_owned()
}
```

Every target that builds its input through `source()` (`lexer`, `parser`,
`formatter_idempotence`, `compiler_budgets`) therefore receives only valid UTF-8.
The lossy conversion happens before the compiler sees anything, so no amount of
fuzzing will ever drive the compiler's own encoding-error handling.

That handling is real, non-trivial code: the bounded source reader distinguishes
a budget refusal from an encoding error, and `crates/wzi/tests/cli.rs` has a
fixture with invalid UTF-8 beyond a one-byte limit specifically to tell those two
apart. A hand-written fixture covers one case; the fuzzer covers none.

This is recorded here and cross-referenced from
[packet 07](07-fuzzing-readiness.md). It is a coverage gap in an otherwise strong
harness, not a defect in the code under test.

Acceptance: either a target that feeds raw bytes to the bounded reader, or a
recorded decision that encoding errors are covered by fixtures only.

## Surfaces reviewed and cleared

None of the following needs work. Listed so the next reviewer does not repeat it.

- **`project/discovery.rs`** is the most security-sensitive new module and it is
  well built. The walk is iterative over a pending-directory queue rather than
  recursive, so a deep tree cannot blow the stack. Symlinks are handled
  explicitly with paired `open_directory_follow` / `open_directory_nofollow` and
  `open_file_follow` / `open_file_nofollow` entry points rather than by accident,
  a `TargetKey` (device and inode on unix, file id on windows) gives cycle
  detection, and there are direct tests named
  `recursive_directory_links_are_not_followed`, plus file-link and
  directory-link cases that skip cleanly where the platform forbids link
  creation. Every step charges work and polls. Its test module is correctly gated
  `#[cfg(all(test, not(target_family = "wasm"), any(unix, windows)))]`, so no
  fixture code reaches the shipping library.
- **LSP cancellation obeys the lock rule.** `crates/wzi/src/lsp.rs:2379-2403`
  takes the `Cancellations` mutex, copies the `CancellationHandle` out into a
  local, drops the guard at the end of the block, and only then acts on the
  handle. That is precisely "copy what the work needs, unlock, then do the work".
  The only mutex in `lsp.rs`, `mcp.rs` and `serve.rs` is this one.
- **`api/fix.rs`** (207 lines) is a thin, focused surface: two `_with_request`
  entry points, two private collectors, one retirement helper. No hidden state.
- **`api/sarif.rs`** is wired end to end rather than being inert: `main.rs:165`
  and `:991` for the CLI, `queries.rs:754` and `:1393` for the query registry,
  with zero-answer-limit refusal tests in both `mcp.rs:1646` and `serve.rs:306`.
  Its only defect is the duplicated retirement vocabulary in
  [packet 03](03-accounting-vocabulary.md).
- **No supply-chain expansion.** `Cargo.lock` gains exactly one package, the new
  workspace member `wizrt-target-witness`. `libc`, `rustix` and `windows-sys`
  were promoted from transitive to direct dependencies in `Cargo.toml`, so they
  now sit inside the `cargo deny` and `cargo audit` surface rather than outside
  it, which is an improvement. `salsa` was pinned from `"0.28"` to `"=0.28.2"`,
  which is appropriate given packet 04.
- **`fuzz/` has its own lockfile and CI audits it** (`cargo audit --file
  fuzz/Cargo.lock`, `cargo deny --manifest-path fuzz/Cargo.toml`), so the second
  dependency graph is not an unwatched one.
- **The five most recent commits** (`ec8b8c2`, `7b97cee`, `c52e6a6`, `de5f660`,
  `1d199a1`) touch only site content, decision records, benchmark results and two
  reformatted `.wzi` fixtures. No compiler code. Nothing to raise.
- **`docs/launch/claims.md` and `ROADMAP.md` are honest.** The new scalar-handoff
  claim is explicitly marked unavailable "until every pending evidence field in
  the handoff record is replaced by a passing source-bound result", with
  `No / No / No / No / Context` availability and an explicit list of what it does
  not establish. The G-024 roadmap row states plainly that the row is not held
  and names both implementation blockers. This is the standard the two records in
  [packet 02](02-evidence-integrity.md) fall short of, and it shows the project
  knows how to do it.
