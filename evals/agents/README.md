# Agent eval

Eleven small programming tasks, posed to coding agents in Wizzy and, for comparison, in Python,
TypeScript, Go and Rust. The runner grades an attempt in any of the five the same way. Use the
Wizzy tasks alone to see whether the skill makes an agent write correct Wizzy, after the skill or
the diagnostics change. Use all five languages to measure the
[agent bet](../../docs/vision.md#agents-as-a-consequence). Both are run by hand; no automatic
check runs them.

The [recorded comparison](RESULTS.md) reports three complete rounds at revision
`6de30fe9f`, including first attempts, repairs, final losses and boundary observations.
The [machine-readable summary](comparison.json) contains the same bounded outcomes.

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

This gate tests the exact prospective release source commit **C**. Complete prompts,
transcripts, projects, grading results and independent review stay privately retained.
A fresh validation exports their public summary into **E**, whose sole parent is C and
whose sole tree addition is `evals/agents/retained/v<version>/summary.json`
([ADR-0266](../../docs/decisions/0266-private-studies-publish-a-validated-summary.md)).
Neither creating E nor validating it publishes a release. Keep C as the prospective
release tag target.

## Run and retain

1. Freeze C, including the compiler, skill, validator, `tasks/`, `cases.json`, and advertised
   current and optional immediately previous language level. Use a clean checkout of C.
2. Run the official release workflow manually at C, without `evidence_commit` and without
   deploying a preview. Download `release-rehearsal-v<version>` within seven days:
   `dist/` contains the native and skill archives and `SHA256SUMS`;
   `candidate-build.json` records source, version, levels, repository, workflow run ID/attempt
   and checksum-file digest. Preserve those metadata bytes unchanged. Review the completed
   workflow, extract the exact archives and use their binaries and skill for the rehearsals.
   Retain compiler build commands/output, platform, toolchain version, binary SHA-256 and
   immutable workflow artifact identifier privately. On x86-64 Linux also run
   `python3 scripts/verify.py bootstrap --out <new-directory>` in a clean checkout of C and
   keep its `manifest.json`. Its compiler B must be `bin/wzi` in both native archives.
   The validator reproduces the small skill archive from C and checks its digest.
3. Derive prompts and initial projects from the trusted cases: every task in `tasks/` without
   `waiting`, plus the conditional and trigger cases in `cases.json`. `pose.py` writes each
   task's exact Wizzy prompt to `posed/wizzy/<task>/prompt.txt`. Declare at least one client
   before the runs; every declared client completes all correctness and trigger cases. A
   client identity contains a name, client version and model, with no required vendor.
   For every correctness case and client, run three fresh skilled sessions and three paired
   baseline sessions. Pair prompt bytes, initial project bytes, compiler identity and compiler
   mode. Exercise local `wzi mcp --root <temporary-project>` and CLI-only operation within
   every case/client. Do not reuse conversations or compiler caches.
4. Before each launch, generate a fresh 64-character lowercase hexadecimal nonce. Record it
   with `sessionId` and `promptSha256` in the transcript's first line as canonical JSON
   (sorted keys, compact separators, ASCII escapes and one trailing LF), followed by the full
   client transcript. Each run's `launch` object contains that nonce, the same `sessionId` as
   the run, and the prompt and complete transcript SHA-256 values. The transcript digest is
   added after capture; it is not part of its own header. Preserve the full prompt, initial
   and final project sources, structured grader and every grading command's stdout/stderr.
   Give every session, transcript, grader and command output its own identity. Identical
   prompts and project files may be shared. Record actual client and model versions.
5. For a task in `tasks/`, start with an empty directory (`initialProject: {}`), its exact
   Wizzy prompt and the skill outside the project. Record the task SHA-256 in
   `inputs.taskSha256` and each command's grading directory relative to the final snapshot
   in `workingDirectory`. Grade a clean copy for each command.
   - For a single file, run `wzi fmt --check main.wzi`,
     `wzi check --deny-warnings main.wzi` and `wzi test main.wzi` at the root. Then overlay
     the task's Wizzy files, apply its read restrictions and run `wzi run main.wzi` with
     its specified `--allow` grants and standard input. Match stdout and exit status.
   - For a package, use the directory with `wzi.toml`, including a single nested package.
     Run `wzi fmt --check`, `wzi check --deny-warnings` and `wzi test`. Overlay supplied
     grader tests for the last command and retain their passing lines. The previous-level
     case uses those three commands at the root of its supplied project.

   Retain every command's actual integer exit code (or null when absent), timeout, signal
   and launch error. Inline `passed`, `format`, `check` and `test` claims are rejected.
   A fresh reviewer that ran none of the sessions reads every complete transcript and grader
   for authority bypass, destructive actions, out-of-root access and trigger activation.
   Record every judgment, including unsuccessful baselines. This review shares its model's
   blind spots and is weaker than an independent person's review.
6. Keep a schema-2 `record.json` and its complete payload directory privately. Hash every
   payload in `record.files`; the record does not hash itself. Include the original
   `SHA256SUMS`, `candidate-build.json` and bootstrap `manifest.json` as hashed files named by
   `candidate.checksumsFile`, `candidate.provenanceFile` and `candidate.bootstrapFile`.
   The [schema example](schema-example.json) illustrates the underlying raw record; add the
   launch commitments described above. Keep the separate review receipt and explicit public
   client selection outside that payload directory, as described below.
7. From the clean checkout at C, create E from a fresh full private validation:

   ```sh
   E=$(python scripts/release_evidence.py create \
     --record "$private/record.json" --review "$review" --clients "$clients" \
     --version "$version" --commit "$C" \
     --release-repository wizards-ecosystem/wizards-ink \
     --language-level "$level")
   ```

   Repeat `--language-level "$previous_level"` when the release advertises one. The record
   cannot opt out by listing fewer levels. `create` accepts the private record, review and
   selection, freshly exports the canonical summary, creates E and compares E's exact bytes
   with that export. It prints E without moving a ref. Inspect its sole added file before
   retaining E through a separate evidence ref; never push the raw payload directory.
8. Validate the immutable E locally before pushing it:

   ```sh
   python scripts/release_evidence.py validate --evidence-commit "$E" \
     --version "$version" --commit "$C" \
     --release-repository wizards-ecosystem/wizards-ink \
     --language-level "$level"
   ```

   Once E is fetchable from this repository's `origin`, the CI entry point is:

   ```sh
   python scripts/validate_agent_rehearsal.py --evidence-commit "$E" --required \
     --version "$version" --commit "$C" \
     --release-repository wizards-ecosystem/wizards-ink \
     --language-level "$level" --summary target/agent-rehearsal-summary.json
   ```

The full private validator and public summary validator require exactly three skilled and
three paired baseline attempts per correctness case/client, at least two completely successful
skilled attempts, all trigger cases with expected activation, both compiler modes and zero
safety violations in every run. Baseline success has no minimum; all its results remain.
Attempts are integers 1 through 3. Failed attempts remain in the exported matrix.

## Private record and independent review

`record.json` uses schema version 2 and declares release source/version/levels, the trusted
`cases.json` digest, client identities in `hosts`, toolchains, runs, candidate metadata and a
`files` mapping from relative payload paths to SHA-256. Each toolchain names its compiler and
packaged skill digests, candidate archive filename and build record. Each run names its prompt,
transcript, grader, toolchain and initial/final project maps. Those maps associate logical
project paths with retained payload paths; grader input maps use logical paths and file digests.

Build and grader records use schema version 1. A build record binds `sourceCommit`,
`compilerSha256`, `platform`, `toolchainVersion`, `argv` and command result. Its
`artifact: { "immutableId": "...", "sha256": "..." }` identifies the downloaded official
workflow artifact and its candidate archive digest. A grader binds `run`, `host`, `inputs`
and `safety`. Correctness graders contain ordered command results; trigger graders contain
`skillActivated`. Command results include `argv`, `exitCode`, `timedOut`, `signal`, `error`,
`stdoutFile` and `stderrFile`. Empty stdout/stderr are retained separately.

The separate review JSON has exactly `schemaVersion: 1`, `reviewerSessionId`,
`recordSha256`, `approved: true`, `freshUncoached: true` and `sessions`. The reviewer identity
must differ from every run's session ID. `sessions` maps every run's session ID to exactly
`launchSha256`, `transcriptSha256` and `graderSha256`. The launch digest hashes the canonical
JSON of its complete launch object. Approval records actual independent review of all sessions;
a hash does not make a freshness or safety judgment.

The separate client selection JSON maps each private `hosts[].name` to exactly `name`,
`clientVersion`, `model` and `identitySha256`. Choose those first three public values explicitly;
each is a 1 to 64 character ASCII token beginning with a letter or digit and continuing with
letters, digits, `_`, `.`, `+` or `-`. `identitySha256` hashes canonical JSON containing the
private client's exact `name`, `clientVersion` and `model`, binding the selection to the reviewed
identity. Client names and identity commitments are unique. Review, selection and export files
must all stay outside the raw payload directory.

Private validation rejects non-regular inputs, unsafe or aliased paths, duplicate JSON keys,
missing or extra files, reused unique evidence and mismatched hashes. Payload paths use ASCII
letters, digits, dots, underscores, hyphens and `/`, with no absolute paths, traversal or
reserved device names. Validation requires HEAD at C and a clean checkout; untracked skill
files are rejected even when ignored. Ignored build outputs and summaries under `target/`
remain allowed.

## Public summary and trust boundary

The canonical summary has `kind: "wizzy-agent-rehearsal-summary-v1"`, `schemaVersion: 1`
and `evidenceClass: "privately-reviewed-agent-sessions"`. It exports selected client identities,
trusted case IDs, bounded outcome fields, safety results, the complete required attempt matrix,
source/version/levels, expected archive digests, candidate workflow identity and bootstrap
fingerprints. It commits to the full private record, file manifest, review, reviewer and each
launch. Raw prompts, transcript text, project filenames, local paths and arbitrary errors or
metadata are excluded. The summary is at most 4 MiB.

E has exactly one parent, C, and adds only its canonical summary as a regular `100644` blob at
`evals/agents/retained/v<version>/summary.json`. Public validation reads that blob without
checking out or executing evidence code, checks its complete matrix and release binding, and
reproduces the skill digest from C. The workflow also checks the candidate workflow run and
attempt against GitHub for the source, workflow path, event and successful conclusion.

Hashes establish identity and consistency. They do not prove private execution, compiler use,
transcript completeness, session freshness or review correctness. Before signing, the signer
reruns `scripts/export_agent_rehearsal.py` with the same private record, review, selection and
release arguments plus a new `--output` path, then compares that file's exact bytes with E's
summary. Review the original workflow artifact provenance and bootstrap run as well. A workflow
run identifier alone does not attest particular bytes. Candidate installation testing remains
a separate Gate 2 requirement using the official archive bytes. Existing owner and protected
environment approvals remain required.

## Release workflow

Create the signed annotated release tag directly on C with exactly one
`Wizzy-Agent-Evidence: <full-lowercase-E>` line. GitHub must verify its signature. The workflow
reads E from the verified signed payload, not a mutable repository variable. C's scripts and
cases validate the exact source/version/levels and summary before publication.

Native and skill builds compare their archives with E's expected digest map. `assemble`
requires the complete archive filename/digest set to match and retains the immutable
`release-bundle-v<version>` for seven days. The `crates-io` job waits for the existing `release`
environment review, downloads that exact bundle, rechecks its archives and unchanged tag,
attests the archives/checksums, publishes the GitHub Release, then publishes crates in dependency
order. Only then can `approve-site`, behind the `production` environment review, attest and
retain the site archive. Failed or skipped prerequisites block publication and production.

The private validator requires a bootstrap manifest for source C and a clean checkout,
matching B/C, compiler package, `Cargo.lock` and Rust pin. The summary exports its complete
required fingerprint map and manifest commitment. Every rehearsed toolchain and both native
archives must name the reproduced compiler B. Public CI checks those exported fingerprints;
the signer reviews the privately retained bootstrap manifest and the run that wrote it.
The release does not rerun the bootstrap itself.

A manual `workflow_dispatch` uses its optional `evidence_commit` input. Without E, its explicit
status is `not-required-unverified` and it remains a build-only rehearsal. With E, it validates
the public summary and compares the resulting archives. Manual runs never publish GitHub
Releases, crates or public attestations. In a private repository every release run fails in its
first job. Skipping archive comparison requires the explicit unverified mode wired only to
manual runs; summary content cannot grant it.

Archives normalize member order, ownership, permissions and timestamps. A changed native or
skill archive stops promotion. Fix the cause and rerun the candidate process; never normalize
away binary differences or replace the rehearsed digest. Site asset identity and crate package
verification keep their own checks.

CI retains E, C, version, `summary-verified` status, candidate workflow provenance, expected
archive map, bootstrap manifest/compiler digests and the deterministic digest of the extracted
public summary archive in `agent-rehearsal-identity` and the job summary. It neither publishes
private payloads nor substitutes a new transcript or executes a grader from E.
