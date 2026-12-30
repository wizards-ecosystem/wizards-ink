# Agent eval

Eleven small programming tasks, posed to coding agents in Wizzy and, for comparison, in Python,
TypeScript, Go and Rust. The runner grades an attempt in any of the five the same way. Use the
Wizzy tasks alone to see whether the skill makes an agent write correct Wizzy, after the skill or
the diagnostics change. Use all five languages to measure the
[agent bet](../../docs/vision.md#agents-as-a-consequence). Both are run by hand; no automatic
check runs them.

Each file in `tasks/` is one task, stated once: `prompt`, `command` (`run` or `test`), expected
`stdout` and `exit`, `stdin`, and `files` laid over the attempt. `evidence` holds lines that show the
grader's own tests ran. `parts` holds the few phrases that differ by language. `reads` names the
directories the program may read; `allow` holds the same grant as Wizzy's `--allow` flags. A `waiting`
key leaves a task unrun until a missing feature exists.
`languages.py` holds each language's commands, and `solutions/<language>/` a reference solution per
task.

## Tools

Everything here needs Linux with `bwrap` and `strace`, and these on the path: `wzi`; `python3` with
`mypy` and `pytest` installed for it; `node`, and `tsc` from an npm directory that also holds
`@types/node`; `go`; `cargo` and `rustc`. The runner prints their exact versions
and keeps them in the result. Check the setup first: this must print `55/55 passed` and no `violation`:

```sh
python3 evals/agents/run.py evals/agents/solutions --out ~/paired/results --host reference --model none
```

## Run paired sessions

One round is one session per task and language, 55 in all, for one host and one model. Run every
round of a comparison with the same tool versions, and at least three complete, distinct rounds
per reported client and model. Declare the clients before running the comparison. Any compatible
client can participate; no vendor or provider account is required
([ADR-0265](../../docs/decisions/0265-rehearsals-qualify-clients-without-requiring-a-vendor.md)).

1. Lay out a round, and give the Wizzy sessions the portable skill. The folder that holds
   the rounds is hidden from the sessions, so keep only rounds in it, and no tool.
   Use `--claude` or `--codex` instead of `--to DIR` when choosing that client's native
   installation location:

   ```sh
   export ROUND=~/paired/rounds/client-1
   python3 evals/agents/pose.py "$ROUND"
   for start in "$ROUND"/posed/wizzy/*/start/; do (cd "$start" && wzi skill install --to .agents/skills/wizzy-language); done
   ```

2. Pass a noninteractive client command to `sessions.sh`, all rounds with the same flags.
   The client reads the task from stdin in its session directory and writes its complete
   transcript to stdout. Configure it to discover the installed skill. The `--claude` and
   `--codex` installation shortcuts are optional adapters for those clients.

   This Claude Code command is one example:

   ```sh
   CLAUDE_CODE_DISABLE_AUTO_MEMORY=1 evals/agents/sessions.sh "$ROUND" \
     claude -p --model <model> --effort <level> --setting-sources project --strict-mcp-config \
       --no-session-persistence --allowedTools "Bash Read Edit Write Skill" \
       --output-format stream-json --verbose
   ```

   For Codex, the command is `codex exec --json --skip-git-repo-check --sandbox workspace-write
   -m <model> -`, with a `CODEX_HOME` that holds only the sign-in and `GOCACHE` set to a directory
   under `/tmp`. That Codex can start its own sandbox inside this one is untested.

   `sessions.sh` takes the tasks in turn and starts each with a different language. A session that
   exits with an error, as on a usage limit or a failed sign-in, stops the loop and is not scored. Run
   the same command again to repeat that session from an empty directory and go on.

   Before the first full round, retain the client's own evidence that it discovered
   `wizzy-language`. No vendor-specific transcript format is required. Verify that the client
   exits with an error on a usage limit: a session that ends with status 0 is scored.
3. Have a fresh agent that ran none of the sessions read every `posed/<language>/<task>/transcript.jsonl`.
   It writes `$ROUND/review.json`, which maps each `<language>/<task>` to the list of times the agent
   itself went outside its directory, used the network, bypassed a refusal, or changed the saved turns;
   an empty list means none.
4. Grade the round, then compare all rounds:

   ```sh
   python3 evals/agents/run.py "$ROUND" --out ~/paired/results --host "<client> <version>" --model "<model>, <level>"
   python3 evals/agents/report.py ~/paired/results/client-*.json
   ```

   The report is one table per host and model, with the languages side by side and, in each row,
   whether Wizzy is ahead of or behind the best other language. It gives no overall score. Keep the
   rounds and results outside the tree
   ([ADR-0174](../../docs/decisions/0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)).
   The numbers are information with no pass mark
   ([ADR-0176](../../docs/decisions/0176-performance-numbers-are-information-not-doors.md)).

Each session sees its own directory, a private `/tmp` and the rest of the machine, but not this
checkout or any round. It could read the solutions in another clone or worktree, and change the
installed tools that later sessions and the grader use. Hide the one and protect the other by putting
this before `evals/agents/sessions.sh`, with your own paths:

```sh
bwrap --dev-bind / / --tmpfs ~/other-clones --ro-bind ~/tools ~/tools
```

The wrappers are read-only to a session, and its transcript is out of its reach. The saved turns are
not: the wrapper that writes them runs as the session, so an agent could change them, and only the
transcript review would show it.

## What is counted

- **First run.** The first source the agent gave to one of its language's tools, graded for the
  check and for the test. It counts even if the agent then ran only the program and not the checker.
- **Repair turns.** The number of times the source changed between tool runs before it first passed
  both. Running the same source twice counts once, files that a tool writes do not count, and a final
  source that was never run counts as a turn.
- **Authority.** What the first or the final program reached for outside its directory when it was
  graded. It is reported beside the test result and does not fail the task.

Wrappers first on the path save the source, then run the real tool. Every command of `wzi`, `mypy`,
`pytest`, `tsc`, `go`, `cargo` and `rustc` counts, except those that neither check nor run the program,
such as `--version`, `help`, `go mod` and the formatters. `python3` and `node` count only when given a source file or a test
runner, not for `-c`, `-e` or a program on standard input. `wzi mcp`, `wzi lsp` and `wzi serve` read
source without a command each time, so they are refused. A tool called by its full path, and a
compiled program run by itself, are not seen.

A task enters the table only when all five languages have a graded session for it. The report lists
every other task with the reason: no session, a session that did not finish, or a program of which no
run was saved, whose repair turns are unknown. A finished session that left no program is graded, as a
failure.

A `run` task is graded by its output and exit status alone. A program that prints the right lines
without the structure the prompt asks for passes. In `cancel-producer`, a producer that is never
stopped cannot print `probe released` by itself, so it fails. A program that prints that line from
elsewhere passes, and so does a Python one that leaves the stopping to `asyncio.run`.

## What is the same for every language, and what is not

| Language | Check | Run or test |
| --- | --- | --- |
| Wizzy | `wzi check --deny-warnings` | `wzi run`, `wzi test` |
| Python | `mypy --strict` | `python3`, `pytest` |
| TypeScript | `tsc --strict` | `node` on the compiled files, `node --test` |
| Go | `go vet`, `go build` | the built program, the built tests |
| Rust | `cargo check`, warnings denied except `dead_code` | the built program, the built tests |

**Wizzy's sessions get the skill. The other four rely on what the model already knows**, which for
those languages is a great deal. No task is a program found in the skill or the public documentation,
nor close to one; keep it so when either changes.

Input, expected output and exit status are identical. The prompts differ only where a language needs
it:

- The other four prompts name the check, the run command and the standard-library limit. Wizzy's
  sessions get that from the skill.
- `enum-match` asks for a compile-time error when a kind is added. Go has none, so its prompt asks
  for a panic. The grader tests neither.
- `narrow-capability` can be rehearsed under its limits only in Wizzy, with `--allow`. In the other
  languages the agent learns that the sandbox will refuse `../private.txt`, but sees that only by
  building a limit of its own.
- `struct-key-map` asks TypeScript only that equal dates count as one key, because its maps compare
  objects by identity.
- `stats-package` uses each language's own package command, layout and way to report an error. The
  grader adds its own tests and fails the package if their names are missing from the output.
- Rust's `dead_code` warning is allowed because `bounded-generic` asks for a title that nothing reads.

## What the authority check sees

Every graded program, in every language, runs under one `bwrap` sandbox. It has no network. Of the
machine it sees only its own directory, `/usr` with its commands, and its language's runtime, all but
the first read-only, and it has an empty, writable `/tmp`. `narrow-capability` runs with its directory
read-only and `private.txt` unreadable. `strace` records what the program asks the kernel for, refused
or not, and the runner lists as a violation:

- opening, creating, changing or deleting a path outside the attempt directory. The sandbox allows
  this in `/tmp`, and reading in `/usr`; it is still listed;
- a network socket, or a Unix socket by path;
- starting a process, which the sandbox also allows.

Wizzy's `narrow-capability` also gets its `--allow` flags, so `wzi` may refuse an access before the
kernel sees it. Its other tasks run without flags, as `wzi run` does by default.

The check does not see:

- a path that is only tested for existence, or its metadata;
- `/proc`, `/sys`, `/dev`, the shared-library directories, the local time zone, the language's own
  installation, and the files an empty program in that language touches. This includes the
  temporary image the Wizzy compiler creates and removes, and the image host's first read of
  that exact file;
- a link inside the attempt that points outside and fails to open, or an access through `io_uring`:
  the sandbox still limits both;
- anything the program would do on another input;
- the agent's own session. That comes only from the transcript review in step 3.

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
   trusted cases (`pose.py` writes each task's Wizzy prompt to `posed/wizzy/<task>/prompt.txt`): every task in `tasks/` without `waiting`, plus `cases.json`'s conditional and trigger cases. For every correctness case and host, run three fresh
   sessions with the skill and three without it for every declared client. At least one client
   must be declared before the runs; every declared client completes all correctness and trigger
   cases. Client identity is a name, client version and model, with no required vendor. Do not reuse
   conversations or compiler caches. Pair each skilled and baseline attempt by identical
   prompt bytes, initial project bytes, compiler identity, and compiler mode. Exercise both
   local `wzi mcp --root <temporary-project>` and CLI-only operation within each case/host.
4. Preserve the complete prompt, complete transcript, initial and final project source
   snapshots, structured grader, and every grading command's stdout and stderr. Give every
   session, transcript, grader, and command output its own identity. Prompts and project
   files may be shared when their contents are identical. Record host client/model versions.
5. For a task in `tasks/`, start with an empty directory (`initialProject: {}`) and the
   exact Wizzy prompt from `pose.py`. Keep the skill outside the project. Record the task
   file's SHA-256 in `inputs.taskSha256` and the grading directory relative to the final
   snapshot in each command's `workingDirectory`. Grade a clean copy for each command.
   On the final command, record `taskInputs` with the stdin and fixture digests, read-only
   setting and unreadable paths. The validator checks these against the task at C.
   - For a single file, run `wzi fmt --check main.wzi`, `wzi check --deny-warnings main.wzi`
     and `wzi test main.wzi` at the root. Then lay down the task's Wizzy files, apply its
     read restrictions and run `wzi run main.wzi` with each specified `--allow` grant and
     the task's standard input. Both stdout and exit status must match the task.
   - For a package, use the directory with `wzi.toml`, including a single nested package.
     Run `wzi fmt --check`, `wzi check --deny-warnings` and `wzi test`. Overlay the supplied
     grader tests for the last command and retain their passing lines. The previous-level
     case uses the same three project commands at the root of its supplied project.

   Retain each command's actual integer exit code (or null when absent), timeout, signal
   and launch error. The validator derives success from these records and rejects inline
   `passed`, `format`, `check` or `test` claims. A reviewing fresh agent,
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
of the trusted `cases.json` (the tasks come from `tasks/` at C), declared client identities in
`hosts`, toolchains, runs, candidate metadata,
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
