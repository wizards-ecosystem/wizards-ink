<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-001: The VM aborts with an internal `unreachable` when the call-depth limit is hit while any frame holds a heap value

- Severity: P0
- Kind: defect
- Area: VM
- Found by: `probes/vm_depth_limit_recursive_enum.wzi`, `probes/vm_depth_limit_list_frames.wzi` (control: `probes/vm_depth_limit_plain.wzi`)
- Law: spec/07 "Errors, Panics, and `assert`": "A guest call stack deeper than 4,000 frames panics with `call depth limit reached`, on every backend ... The panic is still a structured exit: a call that reached admission owns its transferred arguments, closes them without running its body, and then unwinds its callers." STATUS.md: "No known P0 correctness defect, and no known interpreter/VM semantic divergence."
- Status of law: defect
- Planned: none found. ROADMAP G-020 removes the 256 MiB compiler stack contract and G-024 makes resource exhaustion a designed failure, but neither names this unwind path.

## Preparation disposition, 2026-09-05

The historical observation below is retained. This finding now maps to G-026, G-027,
and G-091 through the
[integration record](../../../docs/research/audit-suite-integration-2026-09-05.md).
Static inspection identified entry cleanup treating borrowed argument slots as owners.
The candidate repair builds that plan from installed slot ownership. Borrowed storage
remains with its caller; owned arguments and cells retain reverse-order cleanup.
Focused ownership and slot-consumption tests pass. The full candidate validation and
fixing commit are pending; this is not a claim that the execution-budget milestone holds.

## Repro

```wzi
fn walk(xs: List<Int>, i: Int) -> Int {
    if i >= xs.len() { 0 } else { xs[i] + walk(xs, i + 1) }
}

test "list walk 4100 deep exceeds the limit" {
    let xs = filled(4100, 1)
    assert walk(xs, 0) == 4100
}
```

```sh
wzi test evals/leetcode/probes/vm_depth_limit_list_frames.wzi
```

Output (release build of commit d2e9519, Windows 11):

```text
running 1 test

thread '<unnamed>' (1108) panicked at crates\wizc\src\vm\exec.rs:1010:34:
internal error: entered unreachable code: cleanup owners are not borrowed

thread 'main' (16776) panicked at crates\wizc\src\lib.rs:58:10:
the compiler thread finishes: Any { .. }
```

Exit code 101. With `RUST_BACKTRACE=1` the frames are
`Vm::take_cleanup_reg` called from `Vm::drive_unwind` from `Vm::run_root` from
`Vm::call_test` from `wizc::vm::run_tests`.

The same program under `wzi test --tree-walk` prints the documented panic and exits 1:

```text
test list walk 4100 deep exceeds the limit ... FAILED
    panic: call depth limit reached
test result: FAILED. 0 passed; 1 failed
```

The recursive-enum variant (`length(build(4100))` over `enum Chain { End, Link(Int, Chain) }`)
fails the same way. The control with only `Int` in every frame (`depth(4100)`) panics
cleanly on both backends, so the trigger is a heap value (List, recursive enum payload)
held by frames that the depth-limit unwind has to clean up.

## Expected

A guest panic `call depth limit reached` reported by the test runner, exit code 1, and the
remaining tests in the file still run. Both backends agree.

## Actual

The VM process aborts inside its unwind, exit code 101, and no further test in the file
runs. The tree walker behaves as specified, so this is also a VM/tree-walk divergence,
which STATUS.md states does not exist.

## Impact on the suite

Any recursive solution over a linked structure or array longer than about 4,000 elements
turns a documented panic into a runtime abort. On LeetCode inputs (lists and trees of up
to 10^4 or 10^5 nodes are routine) this is the first failure mode a recursive Wizzy
solution meets. It also means a test suite cannot contain a "this input is too deep"
expectation test on the VM.

## Suggested action

Treat as a P0 for the VM unwind path: the depth-limit panic must take the same structured
exit as any other panic while frames own heap values (`take_cleanup_reg` reaches a register
whose cleanup owner is already borrowed). Add the three probe programs here to the VM
differential suite as regression fixtures once fixed, and correct STATUS.md's "no known
interpreter/VM semantic divergence" until then.

## Preparation disposition, 2026-09-05

Commit `a9cf638a10165aff25e41cc00692e30d01196ba9` repairs the entry cleanup ownership
rule in `vm/exec.rs`. Cleanup derives from installed parameter slots after cell
materialization and excludes borrowed slots, preserving reverse order and caller
ownership. The cleanup assertion remains in place. Focused tests enumerate ownership
combinations and check actual owned-cell consumption and borrowed-slot preservation;
an independent code review found no regression in that rule. The checkpoint passed
formatting, all-target Clippy with warnings denied, and the complete Rust gate
(1,425 passed, three existing ignored).

The historical report and its raw artifacts remain unchanged. This disposition is
implementation and ownership-test evidence, not a new execution of the historical
crash programs. G-026, G-027 and G-091 retain the broader runtime-contract and budget
acceptance work; the final audit still needs results bound to its chosen candidate.

## Source-bound reconciliation at `0f3049a`, 2026-09-13

Verdict: **dissolved.** The VM no longer aborts when the call budget is exhausted while
frames hold heap values. It reports the same typed outcome as the tree walker, exits 1,
and runs the remaining tests in the file. Commit `a9cf638a10165aff25e41cc00692e30d01196ba9`
repaired the cleanup ownership rule in `crates/wizc/src/vm/exec.rs`, and commit
`583a4a28b2727171e64afbf9bd16c7263eb8cb4c` implemented the declared guest-call budget of
[ADR-0137](../../../docs/decisions/0137-call-depth-is-a-declared-execution-budget.md).
ROADMAP row G-027 (held) owns that budget. Under ADR-0137 and spec/07 "Guest call-depth
budget", the expected outcome is now `resource limit reached: guest-call-depth`, not the
`call depth limit reached` panic this record's law line quotes.

Commands ran from the repository root at clean base `0f3049a8c149f1836d155b65c61dc30cc08022ca`,
using the release binary built by the [crucible run](../results/crucible-0f3049a.json)
(`target/release/wzi.exe`, SHA-256
`d9dc0b7721979e3c0547c8201b655c04cb1a66827324d85c056d9f84ceedb2ad`), written `wzi` below.
The default budget is 65,536, so the probes use `--max-call-depth 4000` to reach the
historical limit.

```sh
wzi test --max-call-depth 4000 evals/leetcode/probes/vm_depth_limit_list_frames.wzi
```

```text
running 1 test
test list walk 4100 deep exceeds the limit ... FAILED

---- list walk 4100 deep exceeds the limit ----
    resource limit reached: guest-call-depth (limit 4000, attempted 4001)
      --> evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      ... 3985 more frames ...
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:5:43
      in walk at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:10:12
      in test "list walk 4100 deep exceeds the limit" at evals/leetcode/probes/vm_depth_limit_list_frames.wzi:8:1

test result: FAILED. 0 passed; 1 failed
```

Exit code 1. `wzi test --tree-walk --max-call-depth 4000` on the same file prints the
identical output and exits 1.

```sh
wzi test --max-call-depth 4000 evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi
```

```text
running 2 tests
test 3999 links fits under the limit ... ok
test 4100 links exceeds the limit ... FAILED

---- 4100 links exceeds the limit ----
    resource limit reached: guest-call-depth (limit 4000, attempted 4001)
      --> evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      ... 3985 more frames ...
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:21:30
      in length at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:30:12
      in test "4100 links exceeds the limit" at evals/leetcode/probes/vm_depth_limit_recursive_enum.wzi:29:1

test result: FAILED. 1 passed; 1 failed
```

Exit code 1, with the tree walker identical. The control `vm_depth_limit_plain.wzi` gives
the same outcome at `vm_depth_limit_plain.wzi:5:32` on both backends (1 passed; 1 failed;
exit 1). The `probes/lc98_depth_limit_shape.wzi` match shape, which its header records
as a VM abort, now fails cleanly on the VM too:

```sh
wzi test --max-call-depth 4000 evals/leetcode/probes/lc98_depth_limit_shape.wzi
```

```text
---- match shape: clean panic on tree-walk, VM abort ----
    resource limit reached: guest-call-depth (limit 4000, attempted 4001)
      --> evals/leetcode/probes/lc98_depth_limit_shape.wzi:52:5
      in fits at evals/leetcode/probes/lc98_depth_limit_shape.wzi:52:5
      in within_match at evals/leetcode/probes/lc98_depth_limit_shape.wzi:53:12
```

That excerpt is the second failure report. The complete output reports both tests
failing with `guest-call-depth (limit 4000, attempted 4001)`, ends
`test result: FAILED. 0 passed; 2 failed`, exits 1, and matches `--tree-walk`. No
command printed `unreachable` or exited 101. G-026 still owns the broader runtime TCB
work; this verdict covers only the reported unwind failure.
