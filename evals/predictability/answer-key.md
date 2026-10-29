# Answer key

This key grades the [reader sheet](reader-sheet.md). Readers never see it. Every answer
names its evidence in the retained run of its snippet, `expected/<snippet>.txt`:

| Evidence | Meaning |
| --- | --- |
| `out N` | Line N of the `--- stdout` section: what `wzi run` printed |
| `err 1` | The first line of the `--- stderr` section |
| `exit` | The `exit` line: the process exit status |
| `effects f` | The line for function `f` in the `--- effects` section, projected from `wzi effects --json`: `uses` is the inferred authority, `behavior` the derived facts such as `suspend`, `forwards` the parameters whose effects the function passes on |

Three tests keep these files true. `every_predictability_snippet_runs_as_its_answer_key_says`
in `crates/wzi/tests/cli.rs` runs each snippet with `wzi run` and `wzi effects --json` from
the `snippets/` directory and compares the whole file byte for byte.
`predictability_keys_hold_on_every_backend` in `crates/wizc/tests/determinism.rs`
compares each key with the snippet's run on the VM, the native tier and the tree walker,
which must refuse exactly the seven snippets that spawn tasks.
`predictability_keys_hold_under_every_seeded_schedule` in the same file runs each snippet
on the VM under eight seeded schedules and requires the same stdout, exit status and first
failure line, so no answer below depends on the order the current scheduler happens to
pick. The third test is a soak (`#[ignore]`, run by the nightly soak job) because a seeded schedule can keep
S15's busy task running for minutes before `main` is scheduled.

Q0 on every snippet is the whole retained stdout and exit status, plus `err 1` when the
exit status is 1. A Q0 answer is scored line by line. The **trap** line under each snippet
records the wrong prediction a reader from another language is expected to make; the
protocol's codebook starts from these.

Families: **C** calls, **M** copies and moves, **E** effects, **S** suspension, **X**
cancellation, **L** cleanup, **T** transfer between tasks.

## S01 roster (M)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | No. `let snapshot = home` is a copy; later changes to `home` never show through it. It still has one player whose best score is 9. | `out 2` |
| 2 | No. `first` is its own copy of the element; the push changes only `first`. `home`'s best is 12, not 40. | `out 1`, `out 3` |
| 3 | Twice. `for` iterates the value `home.players` had when the loop began (two players); pushes inside the body change `home` but not the iteration, so `home` ends with four players. | `out 1` |

Trap: Python and Java readers expect `snapshot` and `first` to alias `home`; Go readers
expect `first.scores` to share a backing array; Rust readers expect line 22 to move
`home` and line 23 to be rejected. Some readers expect line 26 to loop forever.

## S02 reserve (C, M)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `count` is 0 and `log` has two entries. An `inout` argument is written back on every return, an `Err` return included. | `out 2`, `out 3` |
| 2 | The original values, 5 and no requests: `before` is a copy made before either call. | `out 4` |
| 3 | Reading `sizes.len()`. A call evaluates its arguments before taking exclusive access to the receiver, so the list becomes `[1, 2, 2, 3]`. | `out 5` |

Trap: readers who model `inout` as a transaction expect the `Err` path to leave `bolts`
unchanged (count 3, one request).

## S03 cart (C)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `cart.total` reads the field (1); `cart.total()` calls the function `total` (1150). A field that is not a function never hides a function of the same name. | `out 1` |
| 2 | `cart.len()` runs this module's `len(Cart)` (200); `cart.lines.len()` runs the prelude's `len` on the list (2). | `out 2` |
| 3 | `get("ink")` runs this module's `get(List<Line>, String)`. `get(0)` runs the prelude's `get`: this module's `get` accepts the receiver but not an `Int`, so the call falls through to the prelude. | `out 3` |
| 4 | No. The prelude `get` answers `None` for an index out of range; indexing with `[]` would panic. | `out 4` |

Trap: Rust and Python readers expect `cart.total()` to be an error (calling an `Int`);
readers who expect a name to shadow wholesale predict a type error for `get(0)`.

## S04 window (C)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | In the order written: `high`, then `low`. | `out 1` |
| 2 | `a`, `b`, `c`, `d`, `e`. A chain evaluates each operand once, left to right, and stops at the first false comparison, so `f` never runs. | `out 2` |
| 3 | Line 26: `by` 3, `floor` 1, from labels in any order. Line 27: the defaults, `by` 1 and `floor` 0. | `out 3` |

Trap: Go, Rust and C readers expect `a < b <= c` to be a type error or to compare a
`Bool`; C readers may expect struct fields to be evaluated in declaration order.

## S05 retry (E, C, S)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `main` and `report`. `noisy` and `quiet_parity` exercise none; `attempt` exercises none of its own and forwards whatever `step` does. | `effects main`, `effects report`, `effects noisy`, `effects attempt` |
| 2 | The returned function type's. A clause after a function result type is that type's row; `noisy` itself has no clause, and calling it prints nothing. | `effects noisy`, `out 2` |
| 3 | During line 30: the closure prints when `attempt` calls it, not when `noisy` builds it. | `out 2`, `out 3` |
| 4 | Yes, according to the summary: both carry `suspend` and every other behavior fact. The closure reaches `attempt` through `noisy`'s declared result type, and a function value seen through a structural type with a row is given every behavior fact. Nothing in this run parks. | `effects report`, `effects main` |

Trap: readers expect `noisy` to be the function that prints, or expect `attempt` to need a
clause; readers answering Q4 from the source alone answer "no".

## S06 lease (E, L, M)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | The lease is cleaned up when `quote` returns, and that implicit `close` prints; the implicit call's authority is `quote`'s. | `effects quote`, `out 1` |
| 2 | A frame that borrows a resource `inout` closes it if it panics, because a panicking call never writes back; so `extend` carries `close`'s authority. | `effects extend` |
| 3 | Before: `quote`'s lease is released as `quote` returns, before `main` prints `quote 60`. | `out 1`, `out 2` |
| 4 | `let _ = lease` gives the lease up at that point and closes it immediately, before `renewed bo`. Reading `lease.minutes` on line 28 did not move it. | `out 3`, `out 4` |

Trap: Rust readers expect `let _ = lease` to leave the lease alive until the end of
`renew`; garbage-collected readers expect no release line at all.

## S07 snapshot (T, M, S)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | The values at line 15: `eu`, 1 and `first`. `spawn` copies what it uses when the task is created. | `out 2` |
| 2 | No. A task works on copies and cannot reach back into its parent; the parent keeps its own changes. | `out 4` |
| 3 | It returns the same value again. A task whose result is copyable can be joined any number of times. | `out 2`, `out 3` |
| 4 | The `join` calls on lines 20 to 22, and the end of the scope on line 23, which waits for every task it started. `spawn` itself does not wait, and `describe` cannot suspend. Hover on each `join` shows its `suspend` fact. | `effects main`, `effects describe` |

Trap: Python readers (threads passing object references) and Go readers who picture a
closure over the variables expect `early` to see `us x4` or `changed`.

## S08 crates (T, L, M, E)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | The channel. `send` moves the crate; `pack`'s binding is gone, so nothing is closed while `pack` runs. | `out 1` |
| 2 | A `send` that fails leaves the crate with the sender, and the sender closes it; that `close` prints. | `effects pack` |
| 3 | At the end of its `if let` block, before `leaving the dock`. | `out 3`, `out 4`, `out 5` |
| 4 | It stays buffered after `dock.close()`, because closing a channel stops sends but keeps what is in it. It is closed when the last handle to the channel goes, at the end of `main`, after `done`. | `out 6`, `out 7` |
| 5 | No. The channel has room for all three crates, so every `send` completes at once; had one waited, `main` (still in `packer.join()`, receiving nothing) would never have reached `unload`. The summary still marks `pack` as able to suspend, because a `send` can. | `exit`, `out 1`, `effects pack` |

Trap: Go and Python readers expect `cloth` to vanish without a close; readers expect
`second` to live until the end of `unload`.

## S09 backlog (S)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | No. The channel has room for two messages. | `out 1`, `out 2` |
| 2 | Only once the `reader` task is waiting to receive: capacity 0 is a rendezvous. | `out 4`, `out 5` |
| 3 | No. Joining a finished task returns at once, and a copyable result can be joined twice: 5 and 5. | `out 5` |
| 4 | The first two sends fill the empty channel; the third waits for room, and no task can ever receive. The runtime detects that every task is blocked and panics at line 3; `drained` never prints. | `out 6`, `out 7`, `err 1`, `exit` |
| 5 | `checksum` cannot suspend: it has no `suspend` fact. It can still be preempted at fuel checks (every loop back-edge and call), which is scheduling, not suspension. | `effects checksum` |

Trap: Python and Rust readers expect line 30 to hang forever; readers new to rendezvous
channels expect `tight.send(7)` to return before the reader runs.

## S10 failover (X, L, S)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | It is cancelled before it receives again (it is waiting in the `receive` on line 14, a suspension point), and its `session` is closed in that task. | `out 4` |
| 2 | None. `main` observes the failure at `checker.join()`, waits for the listener to retire, and the panic propagates out of the `scope`. | `out 1` to `out 5`, `err 1`, `exit` |
| 3 | `listener` first, by the listener task as it is cancelled; then `audit`, by `main` as the panic unwinds it. The scope does not propagate until its children have retired. | `out 4`, `out 5` |

Trap: Go readers expect a goroutine panic to kill the process without running anyone's
cleanup; Rust and Python readers expect the listener to keep running, so `main` hangs on
`listener.join()`.

## S11 mirrors (X, C)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | No. A `Result` is an ordinary value; returning `Err` cancels nobody, and `south` completes. | `out 1`, `out 4` |
| 2 | `try` calls the conformance's `convert` on the `ParseError`, and `fetch_text` returns `Err(BadSize)`. `convert` runs only on the `Err` path. | `out 3` |
| 3 | First. `main` prints only after the `scope` has finished, so `south sent 21` is always before every line `main` prints. | `out 1` |

Trap: readers who know Go's `errgroup.WithContext` expect the first `Err` to cancel the
siblings.

## S12 teardown (L, M)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `fill light`, `key light`, `camera`. A failing `try` cleans up the newest owner first, and a list is cleaned back to front. | `out 1`, `out 2`, `out 3` |
| 2 | `len` reads its receiver (`read`), so line 42 leaves the lights with `rig`. `tally` takes its list by value, so line 43 moves the lights into it, and they are closed back to front when `tally` returns, before `tallied 2` prints. | `out 6`, `out 7`, `out 8`, `out 9` |
| 3 | `lapel`, then `camera`. A struct is cleaned field by field back to front; `lights` was already moved into `tally`, so it is skipped. | `out 10`, `out 11` |

Trap: Rust readers expect struct fields and vector elements to be dropped front to back.
Go and Python readers expect a helper that only counts its argument to leave it alone:
a by-value parameter takes a list of resources even when the body only reads it, and only
a `read` parameter, as on the prelude's `len`, leaves it with the caller.

## S13 batches (L, M)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `continue` closes it (`flush 1`), because a jump closes what the body created. | `out 2` |
| 2 | `break` closes batch 3 after `too big, stopping`. Batch 4 is never created. | `out 4`, `out 5`, `out 6` |
| 3 | `commit 12`: the interpolation runs `commit` before `print` receives its text. | `out 8`, `out 9` |
| 4 | They are closed at the end of `main`, back to front: 11, then 10. `pop` moved 12 out. | `out 10`, `out 11`, `out 12` |

Trap: Rust readers expect the vector's elements to be dropped front to back (10, then 11).

## S14 renders (L, T)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | The scope owns it. When the scope exits, after its last statement and before `first scope closed`, it closes the result no `join` took, in `main`'s task. | `out 3`, `out 4` |
| 2 | When each iteration's `scope` exits: after `started` and before `after`. | `out 5` to `out 10` |
| 3 | No. `render` builds the frame and hands it back; it never closes one. The closes run in the scope's task, inside `keep_noon` and `preview`. | `effects render` |

Trap: Go readers expect an unread result to be dropped silently; Rust readers expect a
dropped handle to detach the task. The order in which a scope closes several unjoined
results is deliberately not asked: see
[Leftover results close in spawn order](README.md#leftover-results-close-in-spawn-order).

## S15 spinner (X, L, S)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | It is cancelled. Cancellation reaches a task at every fuel check as well as at suspension points, so a loop that never waits still stops. | `out 2` |
| 2 | Yes. Cleanup is shielded from cancellation, so `close` runs to the end; its `send` can suspend (`close` has the `suspend` fact), and here the channel has room. | `out 2`, `effects close` |
| 3 | None. The panic leaves the `scope` after the spinner has retired; `spinner stopped` and the `log` line never print. | `out 1`, `out 2`, `err 1`, `exit` |

Trap: Go, Rust and Python readers expect a task in a busy loop to be uncancellable, so the
program hangs or the lock is never released.

## S16 postings (L, C, E)

| Q | Answer | Evidence |
| --- | --- | --- |
| 1 | `[5, 7]`: the first call returned normally and wrote back. | `out 1` |
| 2 | `[5, 7, 1]`, closed by `post`'s frame. A panicking call never writes back, so the frame that took the value closes it. | `out 2` |
| 3 | `books`. `main` would close `backup` (its newer binding) first; `books` comes first because `post` closed it before `main` began to unwind, and `main` does not close it again. | `out 2`, `out 3` |
| 4 | It borrows a resource `inout`, so a panic in `total` would leave it closing the ledger, and that `close` prints. | `effects total` |

Trap: Rust readers expect unwinding to drop `backup` and then `books` in `main`, with the
same entries; readers who model `inout` as a pointer expect `main` to close `books`.
