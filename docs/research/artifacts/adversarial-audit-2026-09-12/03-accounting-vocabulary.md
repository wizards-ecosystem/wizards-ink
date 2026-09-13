# 03. The retirement vocabulary is implemented five times

Severity: high. This is the clearest drift from "one mechanism per job" in the
change, and it is not only a style problem: the copies have diverged in ways that
change cancellation behaviour and cost.

## What exists

The budgeted-retirement vocabulary has been reinvented independently in at least
five modules. These are not callers of a shared helper; each is a separate
definition.

| Name | Definitions |
| --- | --- |
| `COLLECTION_SHELL_RETIREMENT_WORK` | `api/projection.rs:13`, `api/rename.rs:27`, `api/sarif.rs:12`, `check/hole_fits.rs:11`, `inventory.rs:16` |
| `retire_text` | `api/projection.rs:2843`, `api/sarif.rs:547`, `check/effect_check/report.rs:94` |
| `retire_collection_shell` | `api/projection.rs:3123`, `api/sarif.rs:534` |
| `push_prepaid` | `api/projection.rs:3037`, `api/rename.rs:3122`, `inventory.rs:790` |
| `admit_collection_growth` | `api/projection.rs:3026`, `api/rename.rs:3148`, `inventory.rs:849` |
| `u64_len` | `api/projection.rs:2779`, `api/rename.rs:3190` |
| `copy_owned_text` | `api/projection.rs:2815`, `inventory.rs:768` |
| `append_owned_text` | `api/projection.rs:2803`, `project/identity.rs:99` |
| `admit_aggregate_owner`, `retire_aggregate_owner` | `api/projection.rs`, `api/sarif.rs` (byte-identical) |

## The copies have diverged

This is the part that makes it a defect rather than a cleanup. Three functions
named `retire_text` charge three different amounts and differ on whether the
operation is cancellable.

```rust
// api/projection.rs:2843
pub(super) fn retire_text(meter: &dyn Budget, text: &str) -> Result<(), CompilerError> {
    if !text.is_empty() {
        meter.work(TEXT_RETIREMENT_WORK)?;
    }
    meter.poll()                      // cancellable
}

// api/sarif.rs:547
fn retire_text(meter: &dyn Budget, text: &str) -> Result<(), CompilerError> {
    meter.work(u64::from(!text.is_empty()) * TEXT_RETIREMENT_WORK)
}                                     // no poll: not cancellable

// check/effect_check/report.rs:94
pub(super) fn retire_text(budget: &dyn Budget, value: String) -> Result<(), CompilerError> {
    budget.work(2)?;                  // magic 2, charged even when empty
    drop(value);
    Ok(())
}                                     // no poll: not cancellable
```

`retire_collection_shell` diverged the same way: `api/projection.rs:3123` takes a
capacity and charges nothing when it is zero, then polls;
`api/sarif.rs:534` takes no capacity, always charges, and never polls.

`COLLECTION_SHELL_RETIREMENT_WORK` is `u64` in four modules and `usize` in
`check/hole_fits.rs:11`.

## Why it matters here specifically

Two of this project's stated guarantees ride directly on these functions.

1. **Cancellation.** `meter.poll()` is the interrupt point. Whether retiring a
   string can observe a withdrawn request currently depends on which module
   retires it. The language server promises to honour `$/cancelRequest`, and
   `AGENTS.md` requires every failure boundary to be tested on the abnormal exit
   as well as the ordinary one. A retirement path with no poll cannot take that
   exit at all, and no test can find that out from outside.
2. **Deterministic, exact accounting.** `STATUS.md` claims a property pinning
   "exact typed refusal one unit of work short of the need". That claim is
   made per operation, but the cost of retiring the same string is 1 unit in two
   modules and 2 units in a third. The same logical work costs a different amount
   depending on which module performed it, so the exactness is per call site
   rather than per operation.

Neither of these is hypothetical drift. Both are visible in the code above.

## Also: three identical wrappers in one file

Inside `api/projection.rs` the same body appears three times, differing only in
which element retirement it calls:

```rust
fn finish_scalar_collection<T, U>(meter, values: Vec<U>, result) // -> retire_scalar_collection
fn finish_text_collection<T>   (meter, values: Vec<String>, result) // -> retire_text_collection
fn finish_ty_collection<T>     (meter, values: Vec<Ty>, result)     // -> retire_ty_collection
```

Each is

```rust
let retirement = meter.poll().and_then(|()| retire_X_collection(meter, &values));
drop(values);
retirement?;
result
```

and `retire_text_collection` and `retire_ty_collection` differ only in calling
`retire_text` against `retire_ty`.

## Suggested shape

One trait, one generic driver, in one place that every module imports. Something
close to:

```rust
pub(crate) trait Retire {
    fn retire(&self, meter: &dyn Budget) -> Result<(), CompilerError>;
}

pub(crate) fn finish_collection<T, U: Retire>(
    meter: &dyn Budget,
    values: Vec<U>,
    result: Result<T, CompilerError>,
) -> Result<T, CompilerError>;
```

with `impl Retire for String`, `impl Retire for Ty`, and a scalar blanket path.
That collapses the three wrappers and the three collection retirements into one
driver and three small impls, and it makes the poll placement a single decision
rather than five independent ones.

This is the right shape for the stated goal of one mechanism per job, and it is
also the only way to make the accounting reviewable: today, checking that two
modules agree means diffing them by hand.

## What to do

1. Decide the canonical semantics for each operation, in particular **whether
   retirement polls**. Argue it once, in one place. The audit's reading is that
   it should, because a cancelled request should not be forced to finish retiring
   a large structure, but that is the owner's call.
2. Move the vocabulary into one module and delete the copies. `api/projection.rs`
   holds the most complete version and is the natural source.
3. Give the constants one definition and one type.
4. Expect the exact-count metering tests to move. They are pinning the current
   per-module numbers, so some will change when the semantics unify. That is the
   change being real, not a regression, but every moved constant needs its new
   value justified by the unified rule rather than by what makes the test pass.

Acceptance: one definition per name in the table above; one decision recorded
about polling during retirement; the metering tests updated with their new
constants derived from the unified rule.
