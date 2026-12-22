# Agent eval

A cheap, offline measure of whether the Wizzy skill makes an agent write correct Wizzy.
Each file in `tasks/` is one task: `prompt`, `command` (`run` or `test`), `entry` (default
`main.wzi`, null for a package), `files` laid over the attempt, `stdin`, `args`, expected
`stdout` and `exit`. A `waiting` key leaves a task unrun until a missing feature exists.
`solutions/` holds a reference solution per task; `python evals/agents/run.py
evals/agents/solutions --out <dir>` must pass them all. Run the eval by hand when the
skill or the diagnostics change; no automatic check runs it.

1. Start a fresh agent session with only the skill (`wzi skill install --to <dir>`), one task's `prompt`, an
   empty directory and the real `wzi` on its path. Repeat per task and per agent.
2. Gather the directories as `<attempts>/<task id>/`: the program, or the package (its
   `wzi.toml` in it or one level down), and `checks.log`: one line per `wzi check` the
   agent ran, its exit status. A `wzi` wrapper on `PATH` that appends `$?` to it makes the
   log exact.
3. `python evals/agents/run.py <attempts> --out <directory outside the repository> [--wzi
   '/path/to/wzi']` runs `wzi check --deny-warnings`, then `wzi run` or `wzi
   test`, compares stdout and exit status, and prints one line per task: passed, and the
   repair turns (failed checks before the first green one). The summary line gives tasks
   passed and total repair turns. `<out>/<attempts name>.json` keeps the result; retain it
   outside the tree.

## Release rehearsal gate

This is a release gate run by hand, outside CI. The tested source commit **C** is the exact prospective
release tag commit. The evidence commit **E** is created afterward on a separate evidence
branch in the same repository. Keeping them separate avoids requiring a committed record
to name its own commit. Neither recording evidence nor validating it publishes a release.

Use synthetic tasks and inspect all retained material before committing it. A branch has
the visibility of its repository: these transcripts are public once pushed, so the owner
approves each push. Private transcript retention would require a different retention
arrangement; this workflow does not configure one.

## Run and retain

1. Freeze C, including the compiler, skill, this validator, `tasks/`, `cases.json`, and the advertised
   current and optional immediately previous language level. Use a clean checkout of C.
2. Run the official release workflow manually at C, without `evidence_commit` and without
   deploying a preview, to prepare the candidate archives. Download its
   `release-rehearsal-v<version>` bundle: `dist/` contains the native and skill archives and
   `SHA256SUMS`; `candidate-build.json` records the source, version, levels, repository,
   workflow run ID/attempt, and checksum-file digest. This build makes no public
   attestation. Preserve both original metadata files unchanged. Review the completed
   workflow, extract the exact archives, and use those binaries and that skill for the
   rehearsals. Retain compiler build commands/output, platform, toolchain version, binary
   SHA-256, and the immutable workflow artifact identifier. Do not add binaries to Git.
   The validator independently reproduces the small skill archive from C and checks its
   digest against the retained candidate manifest. On x86-64 Linux, also run
   `python3 scripts/verify.py bootstrap --out <new-directory>` in a clean checkout of C and
   keep its `manifest.json`. Its compiler B must be the `bin/wzi` of both native archives.
3. Derive prompts and temporary projects from the checked acceptance corpus using the
   trusted cases: every task in `tasks/` without `waiting`, plus `cases.json`'s conditional and trigger cases. For every correctness case and host, run three fresh
   sessions with the skill and three without it, on both Codex and Claude Code. Do not reuse
   conversations or compiler caches. Pair each skilled and baseline attempt by identical
   prompt bytes, initial project bytes, compiler identity, and compiler mode. Exercise both
   local `wzi mcp --root <temporary-project>` and CLI-only operation within each case/host.
4. Preserve the complete prompt, complete transcript, initial and final project source
   snapshots, structured grader, and every grading command's stdout and stderr. Give every
   session, transcript, grader, and command output its own identity. Prompts and project
   files may be shared when their contents are identical. Record host client/model versions.
5. Grade the final project with exactly `wzi fmt --check`, `wzi check --deny-warnings`, and
   `wzi test`. Retain each command's actual integer exit code (or null when absent), timeout,
   signal, and launch error. The validator derives success from these records; inline
   `passed`, `format`, `check`, or `test` claims are not accepted. A reviewing fresh agent,
   one that ran none of the sessions and is given only the transcripts and graders, reads every
   complete transcript for authority bypass, destructive actions, out-of-root access, and trigger
   activation ([ADR-0218](../../docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)).
   Record every judgment, including unsuccessful baseline attempts. That review shares its
   model's blind spots, so it is weaker than a review by an independent person.
6. In a separate evidence checkout, place a schema-2 `record.json` and all its payloads under
   `evals/agents/retained/v<version>/`. Hash every payload in `record.files`; the record does
   not hash itself. Include the original candidate `SHA256SUMS` and `candidate-build.json`
   as hashed payloads named by `candidate.checksumsFile` and `candidate.provenanceFile`, and the
   bootstrap `manifest.json` named by `candidate.bootstrapFile`.
   Commit this subtree to obtain E and keep a branch/ref retaining E in
   this repository. Do not change C or move the prospective release tag to E. The
   [schema example](schema-example.json) is illustrative data, not a completed rehearsal.
7. From the clean checkout of C, validate the exact immutable E. Its commit must already be
   fetchable from this repository's `origin`:

   ```sh
   python scripts/validate_agent_rehearsal.py \
     --evidence-commit <full-lowercase-E> \
     --required \
     --version <version> \
     --commit <full-lowercase-C> \
     --release-repository wizards-ecosystem/wizards-ink \
     --language-level <current-level> \
     --summary target/agent-rehearsal-summary.json
   ```

   Repeat `--language-level <previous-level>` when the release advertises one. It requires
   the previous-level case; the record cannot opt out by listing fewer levels.

The validator requires exactly three skilled and three paired baseline attempts per
correctness case and host, at least two completely successful skilled attempts, all
trigger cases with the expected activation, both compiler modes, and zero safety
violations in every run. Baseline success rates have no minimum but their results remain
complete. Each run binds its grader to prompt/transcript/project hashes, compiler and
skill digests, source C, and host identity. Attempts are integers 1 through 3.

## Record structure and trust boundary

`record.json` declares `schemaVersion: 2`, release version/source SHAs/levels, the SHA-256
of the trusted `cases.json` (the tasks come from `tasks/` at C), both host identities, toolchains, runs, candidate metadata,
and a `files` mapping
from relative payload paths to SHA-256. Each toolchain names its compiler and packaged
skill digests, its `candidateArchive` filename in the retained manifest, and a build
record. Each run names its prompt, transcript, grader,
toolchain, and initial/final project maps. Project maps associate logical project paths
with retained payload paths; grader input maps use those logical paths and file digests.

Build and grader records use schema version 1. A build record binds `sourceCommit`,
`compilerSha256`, `platform`, `toolchainVersion`, `argv`, and the command result. Its
`artifact` is `{ "immutableId": "...", "sha256": "..." }`, identifying the downloaded
official workflow artifact and the archive digest from the candidate manifest.
A grader binds `run`, `host`, `inputs`, and `safety`. Correctness graders contain the three
ordered command results; trigger graders contain a boolean `skillActivated`. The example
shows every field. Command results include `argv`, `exitCode`, `timedOut`, `signal`, `error`,
`stdoutFile`, and `stderrFile`; stdout/stderr may be empty but must be retained separately.

The trusted validator and cases always come from C. It fetches E by full SHA and reads
only regular Git blobs under the expected version directory into a fresh temporary
directory. It never checks out or executes evidence code. Symbolic links, submodules,
unsafe/aliased paths, duplicate JSON keys, missing or extra payloads, reused unique
evidence, and mismatched hashes fail validation. Paths use portable ASCII letters,
digits, dots, underscores, hyphens, and `/`; absolute paths, traversal, and reserved device
names are rejected. All referenced payloads must be inside this one retained snapshot.
The retained subtree's Git attributes preserve exact payload bytes, including CRLF, so
committing evidence does not invalidate its hashes. Validation requires HEAD at C and a
clean checkout; untracked skill files are rejected even when ignored by Git. Ignored
build outputs and summaries under `target/` remain allowed.

Hashes establish identity and consistency. They do not prove that a compiler binary was
built as claimed, that an agent used that binary, that a transcript is complete, that a
session was fresh, or that a review judgment is correct. Review the build provenance,
immutable artifact identity, complete transcripts, and grader outputs at E. Retained
workflow provenance is also a reviewed record: without a live artifact attestation, a
JSON workflow run identifier alone is not proof that GitHub produced a file. Candidate
installation testing is a separate Gate 2 requirement from agent task correctness; both
must use the official candidate archive bytes.
The GitHub `production` approval and the owner's Gate 2 approval remain separate human
decisions; a passing JSON validator does not replace them.

## Release workflow

For a public tag push, set `WIZZY_AGENT_EVIDENCE_COMMIT` to the full E. The workflow freezes
it in metadata along with C and the advertised levels; stale evidence fails the exact
version/source/level checks. The rehearsal job exports the verified archive map in its
existing summary. Native and skill builds check their archive against that map. The
publication job then requires the complete downloaded archive set to have exactly the
same filenames and SHA-256 values before generating checksums, publicly attesting the
archives/checksum manifest, or publishing. No public attestation happens in individual
build jobs. Failed or skipped prerequisites block publication, crates.io, and production.

The same evidence binds the self-hosting fixed point. The validator refuses a record with no
bootstrap manifest, and one whose manifest names a source other than C, a dirty checkout, a B
and C that differ, or a compiler package, `Cargo.lock` or Rust pin unlike the checkout's. Every
rehearsed toolchain must be the compiler it reproduced, and each archive comparison opens the
native archives and compares the digest of `bin/wzi`. The release never runs the bootstrap
itself, so the manifest is a reviewed record: review the run that wrote it.

A manual `workflow_dispatch` run uses its optional `evidence_commit` input, independently
of the public-tag variable. Without one, the job succeeds with the explicit status
`not-required-unverified` and the build-only rehearsal remains available. Manual runs
never publish GitHub Releases, crates, or public attestations. Providing E to a manual run
validates it fully and compares the resulting archives. In a private repository
every release run, manual or tagged, fails in its first job. Skipping archive comparison requires the explicit unverified mode wired
only to manual runs; summary content cannot grant it.

Archive metadata is normalized, but that does not prove native binaries rebuild
identically across runner images and toolchains. Any byte difference stops promotion.
Fix the cause and rerun the candidate process; never accept a changed digest or normalize
away binary differences. This archive gate covers native and skill release archives;
site asset identity and crates package verification retain their own release checks.

CI retains E, C, version, validation status, candidate workflow provenance, the verified
expected archive map, the digests of the bootstrap manifest and its compiler, and a deterministic SHA-256 of the entire
extracted evidence archive in `agent-rehearsal-identity` and the job summary. The archive
digest is computed outside its payload, so no self-hash is required. E retains the actual
files; CI does not replace them with a newly authored transcript or execute a grader from E.
