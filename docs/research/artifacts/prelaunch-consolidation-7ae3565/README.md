# Worktree consolidation evidence

This archive preserves the three September 5 reconciliation packets, unchanged:
the dated worktree/ref inventory, the older v004 implementation dispositions, and
the final consolidation proposal against `7ae3565d3df32b781980f3793d98694a20127b96`.
Their original wording describes the state when captured. In particular,
"target-only" and "not committed" are historical descriptions of those originals.
This archive makes the retained bytes durable; it does not retroactively change
their source scope, execute their tests, or certify completed cleanup.

`inventory.json` binds every member of `records.tar.gz`, the two support files,
and the original packet identities. The inventory's 8,378,282-byte root patch is
the one omitted duplicate: the retained plan gives its exact Git reconstruction
from `493b199` to `7ae3565` and its ordered 123-path selection. All other original
payloads are retained. The original inventory still names that patch; its meaning
has not been edited to match this compact storage layout.

Run portable byte and packet verification with:

```sh
python -B docs/research/artifacts/prelaunch-consolidation-7ae3565/verify.py
```

Also verify the omitted patch, original implementation commits, and integration
joins against a repository containing the named history with:

```sh
python -B docs/research/artifacts/prelaunch-consolidation-7ae3565/verify.py --git-root .
```

Both modes read evidence without executing compiler inputs or historical helper
scripts. The Git mode verifies fixed historical identities, not the current
working tree or remote reachability. Archive hashes provide integrity checks;
they are not signatures or independent attestations of the original executions.

The plan requires preserving the Ty destruction, pattern and probe commits in
pushed history before retiring their refs. The probe archive's documented Git
verification depends on its isolated commit. The seven retained preliminary Ty
records include an unresolved draft and must never be mistaken for final source.
Remaining ignored evidence in each worktree still needs a disposal review, and
active editor, dependency and execution-budget work has its own integration gates.
No worktree, branch or PR was removed by this archive, and no release or public
visibility change is authorized by it.
