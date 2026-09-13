# 06. Public functions abort where the contract promises refusal

Severity: medium, and it is the one place in the change where shipped behaviour
and a published guarantee disagree outright. The resolution may be to narrow the
guarantee rather than change the code, which is why this is an owner decision and
not a straightforward repair.

## The guarantee

`STATUS.md` states that a compiler operation

> stops with a typed `compiler-budget-exceeded`, `compiler-cancelled` or
> `compiler-allocation-failed` outcome instead of an abort.

That sentence is the reason the budget work exists, and it is what an embedder
reads before linking `wizc`.

## The behaviour

`crates/wizc/src/diagnostics.rs` exposes infallible convenience wrappers that run
under `CompilerProfile::INTERNAL_UNBOUNDED`. That profile sets every limit to
`u64::MAX` (`crates/wizc/src/compiler_control.rs:90`), so the authors treat
failure as impossible:

```rust
pub fn apply(source: &str, edits: &[TextEdit]) -> Option<String> {
    let request = CompilerRequest::new(CompilerProfile::INTERNAL_UNBOUNDED);
    let output = apply_with_request(&request, source, edits)
        .expect("unbounded diagnostic edit application failed");
    request
        .try_publish()
        .expect("unbounded diagnostic edit application did not publish");
    output
}
```

The reasoning holds for two of the three outcomes. No budget can be exceeded
because every limit is saturated, and no cancellation can arrive because no
signal is attached.

The third outcome survives. `CompilerError::AllocationFailed` is raised from the
`try_reserve` paths on real allocation failure, and no profile can prevent it. On
that path these `pub` functions panic.

Seven sites in one file:

| Line | Operation |
| --- | --- |
| `diagnostics.rs:48`, `:51` | edit application and publication |
| `diagnostics.rs:519`, `:523`, `:526` | source construction, retirement, publication |
| `diagnostics.rs:556`, `:559`, `:570`, `:574` | rendering and rendered-diagnostic retirement |

So for an embedder calling the convenience forms, the third named outcome is
precisely an abort. The `try_reserve` discipline that earns the typed error is
present and correct everywhere underneath; it is discarded at the boundary.

## Three ways out

1. **Return `Result` from the convenience functions.** Honest and smallest in
   concept, largest in callers. `apply` already returns `Option<String>`, so this
   becomes `Result<Option<String>, CompilerError>` and every frontend caller
   grows a `?`. This is the option that keeps the guarantee as written.
2. **Narrow the guarantee.** Amend `STATUS.md` to scope the typed-refusal promise
   to the request-taking forms, and document on each convenience wrapper that it
   panics on allocation failure. Legitimate, cheap, and it makes the existing
   code correct as documented. The cost is that the promise gets an exception,
   and exceptions to that promise are exactly what the budget work was meant to
   remove.
3. **Keep both and say so.** Leave the convenience forms panicking, but state the
   rule once in the module documentation rather than seven times in `expect`
   strings: convenience forms abort on allocation failure, request forms refuse.

The audit's reading is that option 1 is right for a library whose whole thesis is
typed refusal, and that option 2 is defensible if the owner judges allocation
failure to be a process-fatal condition anyway. Option 3 is the minimum.

What is not defensible is the current state, where the guarantee is stated
without qualification in `STATUS.md` and contradicted in `diagnostics.rs`.

## Related, and deliberately not escalated

`STATUS.md` also says the retained infallible library convenience methods "use
the same query implementations under an internal unbounded profile; embedders
that need typed refusal use the request-taking forms." That sentence is close to
option 2 already, but it explains the budget behaviour, not the panic. A reader
learns that the convenience forms are unbudgeted, not that they abort.

Acceptance: `STATUS.md` and `diagnostics.rs` agree, by whichever of the three
routes the owner picks, and the choice is recorded.
