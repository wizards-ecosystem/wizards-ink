# Ref disposition and retirement checkpoint evidence

This archive preserves all 26 files of the read-only branch/PR disposition packet,
plus the completed retirement checkpoint runner and its five attempt files. Every
one of the 32 logical payload files retains its original bytes. The earlier
`prelaunch-retirement-2026-09-05` archive remains separate and unchanged.

The ref packet records 18 obsolete worktrees, 15 local branch candidates, six
remote component branches, and the separate Salsa dependency branch. Its GitHub
observations found the repository private and PR 10 open and draft. Those are dated
observations, not a new remote readback performed by this archive or its verifier.
The disposition preserves main, active `codex/g027-runtime`, remote main, and the
Foundation PR source. It proposes closing PR 6 as superseded by the reviewed Salsa
migration already included in the Foundation branch.

The PR 6 commit body, complete diff, and both Cargo pre/postimages are retained.
The packet correctly records that the dependency-only commit `dcf65dcb` was not
an ancestor of its fixed `1cfabc2` source anchor. A later history-only merge can
preserve that original commit without changing accepted source; this archive does
not perform or claim that merge, and it never rewrites the historical labels.

The Rust gate ran against existing compiler source at
`1cfabc219910fc4018c60b3183c3614e3ea57eeb`, from 2026-09-06 00:47:28 to 00:50:31
UTC. Its 1,608 compiler inputs have aggregate SHA-256
`4a963e77487e07260925ef9abf6514c2641b718cba071bae3f9887d56ac1b5f1`.
Formatting, locked all-target Clippy with warnings denied, and locked Cargo tests
passed. The raw test log reports **1,595 passed, zero failed, three existing ignored
tests across 74 result groups**. Every command records unchanged compiler inputs.

This is the existing Windows compiler check for a documentation/evidence retirement
checkpoint. It does not validate current G-024 implementation work, concurrent main
branding changes, site changes, new platform qualification, or publication. The
retained runner and shared helper identity describe that original execution; the
archive verifier does not run either helper or execute Rust/compiler/guest code.

Run portable verification from any copied archive directory:

```sh
python -B verify.py
```

It checks the exact file sets, deterministic gzip/USTAR storage, every raw payload,
the complete ref packet inventory and observation hashes, the PR 6 commit identity
and Cargo patch reconstruction, gate runner/log identities, all command results,
the compiler-map aggregate, and a fresh recount of the retained test log. Original
worktree paths and Git are not required. This verifies records and internal joins;
it does not independently reproduce the historical executions or network state.

To also check the named Git objects and all 1,608 compiler-source joins:

```sh
python -B verify.py --repository /path/to/wizards-ink
```

This mode reads the immutable `1cfabc2` tree, the historical Salsa integration and
the retained original dependency commit. It checks complete compiler input path
membership and exact blob hashes, the shared evidence helper, component ancestry,
and Salsa source identities. It does not read current source overlays, fetch a
remote, change Git state, or run archived producers. The original dependency commit
must remain available through the root's deliberate history-retention step.

Source origins, capture times and hashes are in `archive.json`. Cache/build outputs
and standalone executable payloads are not added here. The earlier retirement audit
retains their explicit exclusions, binary identities and loss-of-exact-replay
tradeoffs. This archive performs no worktree/ref deletion, PR closure, merge, push,
message, release, publication or visibility change. Fresh cleanup readback and the
actual retirement remain separate root actions.
