# Completed worktree and ref retirement

The recorded cleanup removed all 18 obsolete worktrees, 15 local branches and
seven remote branches. PR 6 was closed as superseded. Main and the active compiler
worktree remained, together with remote main and the Foundation branch. The final
GitHub readback recorded the repository private and PR 10 open and draft.

Before removal, checkpoint `bba403ba818f27cb7bbb2623b2a74314b608fd92` committed
the two retention archives and the worktree reconciliation record, then was pushed
to the private Foundation branch and fast-forwarded into local main. Its first
parent is `1cfabc219910fc4018c60b3183c3614e3ea57eeb`; its second parent preserves
the original Salsa PR commit `dcf65dcbad020eeed1442335d6f117dc6b8fac22`. Its compiler
source is unchanged from the first parent. The earlier records correctly retain
their original nonancestor and not-yet-pushed labels at their own checkpoints.

This archive freezes every file present in `target/g024-retirement-execution` at
2026-09-06 01:19:15 UTC: **31 original files, 1,128,600 raw bytes**. It includes the
dry-run readback, all 18 immediate per-folder preflights, every removal/ref record,
checkpoint and push evidence, and all initial/follow-up helper text. Five exact
reference copies from the committed predecessor archives supply the final audit,
ref disposition, compiler input map and their two outer manifests. These copies
are labeled references; the 31 execution originals remain byte-for-byte unchanged.

Two bookkeeping checks stopped and were corrected:

- The checkpoint helper expected nine staged paths. Each retention archive also
  contains `.gitattributes`, making the correct total eleven. The follow-up checked
  that exact scope and committed it without changing source or archive content.
- The ref helper expected exit 1 for a missing `show-ref --verify` result. Git
  returned 128 after the seven remote/tracking refs had already been deleted. The
  retained interrupted record remains incomplete; the follow-up confirmed absence
  with explicit ref/remote readbacks and did not repeat PR closure or remote deletion.

These were bookkeeping stops, not compiler, source or test failures. The complete
and interrupted records are both retained. The checkpoint's initial `pushed: false`
record is followed by its separate successful private-push readback.

**The archived Python helpers can mutate Git and remove folders. They are inert
historical data. Never run or import them to verify this archive.** The new verifier
does not extract them, execute recorded commands, or access any removed path.

Run portable verification from any copied archive directory:

```sh
python -B verify.py
```

It checks all 36 payload files and compares the 18 dry-run plus 18 immediate
preflights with the frozen final audit: heads/statuses, exact non-cache record
identities, deleted-path lists, cache scopes and advisory identity. It binds each
removal to its preflight hash and checks the 15/7 ref mappings against the frozen
disposition. It also checks checkpoint/push ordering, preservation of protected
worktrees/refs, PR states, and the interrupted-to-complete ref readback.

To additionally verify immutable Git history and predecessor archive bytes:

```sh
python -B verify.py --repository /path/to/wizards-ink
```

This mode checks the two checkpoint parents, its exact eleven changed paths, all
1,608 unchanged compiler-source joins, the five committed reference copies, and
the eleven previously uncovered contract originals in their committed archive.
It reads Git objects only. Current source overlays, removed worktrees, current
network state and historical mutation helpers are never used.

The original preflights were sequential observations, not atomic filesystem
snapshots. Their ordinary cache exclusions, opaque integrity-control payloads,
binary identities and loss-of-exact-binary-replay limits remain those of the frozen
audit. The push record preserves the owner's file hash and unchanged main status
listing; this retention performs no operation on those files. Current G-024 source,
branding/site work, public visibility and launch declarations are outside scope.

`frozen-originals.json`, `archive.json` and `assembly-readback.json` bind original
names, capture times and exact bytes. The two prior retirement archives remain
unchanged. Verification establishes record integrity and explicit joins; it does
not independently rerun past cleanup or attest present remote/filesystem state.
