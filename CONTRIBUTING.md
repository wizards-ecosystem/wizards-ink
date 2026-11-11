# Contributing to Wizzy

Contribute compiler fixes, specification defect reports, executable examples, or work
on an accepted [roadmap](ROADMAP.md#program-map) item. For anything larger than a small
fix, agree on the approach before implementing it. A useful design report includes a
Wizzy program that exposes the ambiguity or contradiction.

Before publication, use the private repository-access channel; local roadmap tables
remain the work record under
[ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md). Issue and pull-request
instructions describe the public contribution path. For help, see [SUPPORT.md](SUPPORT.md);
for vulnerabilities, follow [SECURITY.md](SECURITY.md).

## Getting set up

You need five things:

- Git.
- [rustup](https://rustup.rs/). The checked-in
  [rust-toolchain.toml](rust-toolchain.toml) selects the exact compiler, components and
  targets used by CI and releases. Cargo metadata declares Rust 1.95 as the consumer floor;
  CI checks the complete target set on that version separately.
- A system linker, which rustup does not install except on the Windows GNU host;
  [getting started](README.md#getting-started) gives each system's route and its failure.
- Python 3.13, which CI pins at 3.13.7, for `scripts/check.py` and the script tests.
- Node 24.20.0 and pnpm 11.25.0 for the agent reference and site checks that
  `scripts/check.py` runs; [site/README.md](site/README.md#local-development) has the setup.

On Windows, choose a shallow checkout path. For a deeper path, enable Git's long-path
support before cloning with `git config --global core.longpaths true`; this changes
your user-wide Git setting.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo test --locked
```

[AGENTS.md](AGENTS.md) contains the working standards for every contributor.
For documentation, read [docs/writing.md](docs/writing.md) and run the
[documentation checks](docs/README.md#changing-a-fact) before the change merges.

## Checks run in tiers

A check runs at the least frequent moment that still gives its signal in time
([ADR-0148](docs/decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)).
Cheap checks run constantly so that a lot of code can land between the expensive ones, and
nobody waits on the expensive ones. A lane, named in the table below, is a set of repository
paths one contributor may write ([docs/lanes.md](docs/lanes.md)).

`python scripts/check.py` runs the commit tier for the paths changed since `main`;
`--tier merge` runs the merge tier for those paths
([ADR-0173](docs/decisions/0173-the-merge-tier-runs-the-checks-the-changed-paths-need.md));
`--dry-run` prints either without running it. A tier
that passed is stamped against the exact tree state and is not run again until the tree
changes. On Linux, `python scripts/nightly.py` runs the nightly tier at a clean `HEAD` and
writes a manifest with the digest of every retained report, which a declaration cites. That
script is the authority for the nightly tier: it runs unattended on the laptop Linux runner,
outside Actions, and `scripts/test_nightly.py` holds its jobs to the scheduled jobs in `ci.yml`.
The Miri and sanitizer jobs use the nightly toolchain `nightly-2026-09-01`, named in
`ci.yml` and `scripts/nightly.py`; moving it is a change of its own, and the next nightly
run is its evidence.

| Tier | When | What | Takes |
| --- | --- | --- | --- |
| Writing | After each batch of edits | `cargo check` on the crate, and the unit tests of the module being changed, for example `cargo test -p wizc --lib check::infer` | Seconds |
| Commit | Every commit | `cargo fmt --all -- --check`; `cargo clippy -p <crate> --all-targets --locked -- -D warnings` for each touched crate; the touched modules' unit tests and the integration test files that cover the change or that its acceptance names, for example `cargo test -p wizc --test vm`; a changed fixture runs only the test files that include it, `README.md`, `STATUS.md` and `docs/` changes run the documentation tests, and the whole populations in `native_agreement` and `core_oracle` run at the merge tier only | Minutes |
| Merge | Once, before a lane's work merges to `main` | What the changed tracked paths need: the full suite below for a source change or any path no class names; the site workflow's blocking steps for a documentation or site change, with the documentation tests when the full suite does not run; the script tests, the lane check and the agent reference check every time | Minutes for a scoped run, about an hour for the full suite |
| Nightly | Unattended on the laptop Linux runner | `scripts/nightly.py`, which runs the scheduled jobs in [CI](.github/workflows/ci.yml): compiler-memory, fuzz, Miri, AddressSanitizer, and soak, plus coverage | Overnight |

The full suite, from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --locked -- -D warnings
cargo clippy --all-targets --features stack-profile --locked -- -D warnings
cargo clippy -p wizc --target wasm32-unknown-unknown --locked -- -D warnings
cargo test --locked
```

Each must succeed; `cargo fmt --all` without `-- --check` rewrites the files instead of
reporting them. The feature-enabled Clippy command checks the G-020 measurement
runner, which `--all-targets` alone does not build; the WebAssembly Clippy command checks
the code paths that compile only without the native backend. For a source change,
`python scripts/check.py --tier merge` runs these five, the script tests, the audit harness
tests with their evidence restored from its tag, the lane check, the release `wzi` build, the site's example verification, and the
[documentation checks](docs/README.md#changing-a-fact).
[CI](.github/workflows/ci.yml) also defines Linux, macOS, and Windows tests, crate
packaging, WebAssembly compilation, dependency advisory checks, and CLI
acceptance examples. Its ordinary Linux jobs and the [site build](.github/workflows/site.yml)
select `[self-hosted, Linux, X64, wizzy-ci]`, currently `The-Wizards-Wand` on Debian 12.
The test matrix names this member `linux-x64`. Windows and macOS tests and coverage use
GitHub-hosted runners and run only on a public repository, so this private repository does
not start them. The nightly jobs in `ci.yml` run on request, and the laptop runner runs the
same jobs for each new `main`. No hosted runner has executed them, so they supply no evidence
([M1 declaration](docs/declarations/m1.md)).
[STATUS.md](STATUS.md#implemented-and-tested) records which platforms have actually run.

A merge-tier failure blocks the merge. A nightly failure blocks the next declaration and is
fixed by the lane whose change caused it. No task runs, waits on, or polls a nightly job.
A check's result binds a revision, and a check that passed at a revision is not run again
there.

## Handing work to main

Work reaches `main` once a day, as reviewed pull requests the integrator merges
([ADR-0150](docs/decisions/0150-work-reaches-main-daily-by-reviewed-pull-request.md)).
The integrator is the owner, or the contributor the owner names in
[docs/lanes.md](docs/lanes.md), and is the only contributor who updates `main`
([GOVERNANCE.md](GOVERNANCE.md#delegation)).

1. **Work in your own checkout.** Each contributor has their own worktree or clone on their
   own branch, with their own build directory. A build directory is never shared between
   contributors or between copies of the tree, because Cargo reuses another build's
   binaries when the build identity matches.
2. **Hand over a pull request.** Open a pull request against `main` when your branch
   reaches a complete step: the commit tier passed, no configuration is inert, and the
   affected documentation is updated. Fill in the
   [pull-request template](.github/pull_request_template.md), and attach the task
   contract's digest and the contract checker's report from the task base. Merge `main`
   into your branch at least once a day.
3. **Get it reviewed.** Someone other than the author reviews the cumulative diff from the
   task base against the contract's objective and acceptance, and records each finding and
   its disposition on the pull request. Commits made in answer to a review are reviewed
   again. This applies to every change, the owner's included. A review does not accept a
   change; only the owner accepts.
4. **The integrator merges.** Once a day the integrator merges every reviewed pull request
   that is ready onto one candidate and runs `python scripts/check.py --tier merge --report
   <dir>` on it. If the tier fails, the integrator drops the branch whose change caused the
   failure, returns it to its author, and runs the tier again without it. On a pass, `main`
   moves to the candidate and the report is retained for that revision.

A question only the owner can answer goes in the pull request's "Remaining risks and owner
decisions" section, with the choice, the evidence, a recommendation, and what waits on it.
The owner answers these at the weekly sitting
([GOVERNANCE.md](GOVERNANCE.md#proposals)); until then, work on another ready row or stage.

## Task boundaries

A task is sized to a roadmap row or one of its delivery stages, not to a patch, and commits
as often as it likes under one contract. Keep the original objective, base commit, allowed
paths, and acceptance fixed throughout the task. Review the cumulative diff from that base. Fix an observed failure where it
occurred; a local fix becomes repository policy only with owner authorization and evidence.

The contract is a small JSON file. The task's owner writes it, keeps it outside the
candidate's working tree, and records its SHA-256 with the original request:

```json
{
  "schemaVersion": 1,
  "baseCommit": "0123456789abcdef0123456789abcdef01234567",
  "objective": "One sentence naming the outcome the task exists to produce.",
  "allowedPaths": ["crates/wizrun/src/main.rs", "crates/wizrun/README.md"],
  "acceptance": ["One observable contract the change must satisfy, per string."]
}
```

`baseCommit` is the task's original commit. `allowedPaths` contains exact, case-sensitive,
repository-relative file paths: no directory grants, wildcards, or prefixes. An unlisted
path is out of scope. A move requires both its old and new paths; mode changes count.

Every path in `allowedPaths` is one the task's lane may name
([docs/lanes.md](docs/lanes.md)): inside the lane's prefixes, or a path in no lane that the
owner grants in the contract. A path another lane owns, or holds as a shared surface, or a
reserved path, is never granted. `python scripts/lanes.py --covers <lane> <path>` answers
for one path, including a file the task will create, and `--lane <name>` lists the tracked
files already inside the lane. The registry bounds what a contract may name; the contract
grants what one task may change. A lane that needs a path it may not name stops and asks
the owner for a hold or a reassignment; it does not widen its own contract.

Run a previously accepted copy of
[`scripts/check_change_contract.py`](scripts/check_change_contract.py) from outside the
candidate checkout:

```sh
python /outside/the/tree/check_change_contract.py \
  --repo /path/to/candidate \
  --contract /outside/the/tree/contract.json \
  --expected-contract-sha256 <digest recorded with the request> \
  --head <full 40-character candidate commit> \
  --json
```

The candidate must be committed and clean, with HEAD at the requested commit and the
base as its ancestor. The checker reads Git data only and runs nothing from the candidate.
Every Git read is bound to the work tree and Git directory that `--repo` resolves to, with
replacement refs and inherited `GIT_*` variables other than the configuration-file selectors
ignored, so a hook's or a shell's `GIT_DIR` cannot point the check at another repository; the
`git` on `PATH`, its configuration files, and the checkout's own `.git` directory are the
reviewer's and are trusted, not verified.

| Exit | Meaning |
| --- | --- |
| 0 | Every path changed between base and head is allowed |
| 1 | At least one changed path is outside the contract |
| 2 | Comparison failed: digest mismatch, malformed contract, missing or abbreviated commit, non-ancestor base, wrong checkout HEAD, or staged, unstaged, or untracked files |

A pass establishes path scope only. It does not evaluate acceptance, correctness, or owner
approval; the report says `acceptanceStatus: not-evaluated`. Ignored build products are
outside the check, so it is not a hermetic-build result. Tests and review establish
correctness; only the owner accepts.

The expected digest comes from the retained request. A candidate that writes both the
contract and its digest has authorized nothing. The report's `validatorSha256` identifies
the checker used. The checker's first version and its own tests are bootstrap
self-verification, not an independent gate. CI runs those tests, but does not evaluate
task contracts or attach branch-protection or approval rules. When hosted CI is
unavailable, run the same commands locally and report their outcomes.

When you resume a task after any break in the work, reread the original objective, base, paths, and acceptance
before editing. Only an explicit owner revision, with a new digest, changes the contract;
a contributor does not widen a task's paths, rewrite its objective, or advance its base.

### Change receipt

A change that adapts behavior beyond a local fix carries a receipt in its commit message,
pull-request description, or task closeout:

- observed failure or reproducer and diagnosed cause;
- smallest justified change and why its scope is right;
- governing decision or task contract, when applicable;
- exact checks and outcomes, including applicable checks not run;
- limitations and, for an intentional temporary exception, its removal condition.

A receipt does not license a workaround. Implementation details that preserve all
observable contracts need no ADR ([governance](GOVERNANCE.md#proposals)).
The [pull-request template](.github/pull_request_template.md) also asks for changed
documentation sources, example verification, and regenerated views. It prompts review
and enforces nothing.

## How decisions get made

Every design fork is **decided**, or deferred with a named event that decides it. The
rules:

1. **A document records a decision.** A design with an unresolved fork does not ship in the
   docs. A choice deferred on purpose goes in the roadmap's
   [decision points](ROADMAP.md#decision-points), with the event that decides it and the
   record that owns it.
2. **Every decision gets a record** in [docs/decisions/](docs/decisions/), numbered,
   dated, `Status: accepted`, stating the problem, the decision, the rationale, and
   what evidence would justify revisiting it.
3. **A decision changes only through a superseding or amending record.** To change one, open
   an ADR that supersedes or amends it and cites *new evidence* (a benchmark, a prototype, real programs that hurt).
   Taste alone doesn't reopen a decision.
4. **Design from programs inward.** A proposal that changes syntax or semantics must
   include example programs before it includes implementation notes. If the examples
   don't read better, the feature doesn't land.
5. **The feature subtraction rubric** ([docs/vision.md](docs/vision.md#feature-subtraction-rubric))
   scores every proposal on thesis contribution, real-program demand, soundness surface,
   compiler complexity, runtime trusted-base growth, interaction count, tooling burden,
   migration cost, and the deletion alternative. Favor deletion.
6. **The subtraction gate.** A proposal answers "If Wizzy never ships this, does its
   reason to exist materially weaken?" A feature with no accepted program cannot enter an
   active milestone. The active scope is the milestone map in
   [ROADMAP.md](ROADMAP.md#program-map); work not named in the active milestones waits. The gate
   [runs both ways](docs/vision.md#feature-subtraction-rubric): a new construct names what it
   removes, and shipped constructs answer the same question at each weekly sitting.

Who decides, how a decision is escalated, and how a record is superseded before 1.0 is
written down in [GOVERNANCE.md](GOVERNANCE.md).

### Decision record template

Every record carries the sections below. A record that changes what a program means
also names its migration stage under the staged stability policy
([ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md)). Records numbered
below 0125 predate the template and are exempt; every record from ADR-0125 on carries all
nine sections.

```markdown
# ADR-NNNN: Title

- Status: accepted | superseded by ADR-MMMM
- Date: YYYY-MM-DD
- Supersedes / Amends / Extends / Reaffirms: the records this one touches (optional)

## Problem
What fork in the road is this, and why does it matter?

## Program
At least one accepted program in this repository that shows the problem, linked.

## Decision
One paragraph. Unambiguous.

## Rejected
At least two alternatives, each with the reason it lost.

## Interactions
Memory, effects, authority, concurrency, tooling, native and component boundaries,
and self-hosting. Write `none` where a row does not apply.

## Migration status
The stability stage the change lands in, and what a pinned project experiences.

## Acceptance
An executable test in this repository, or a named research gate and its milestone.

## Rationale
Why this over the alternatives.

## Revisit if
The concrete evidence that would justify a superseding ADR.
```

## Where a document lives

The repository owns facts; the site presents them. [docs/README.md](docs/README.md) maps
each kind of fact to its canonical file and explains
[how to change it](docs/README.md#changing-a-fact).

A fact with a canonical source is never restated in an authored page. It is staged,
generated, or bound by a drift test. `site/scripts/stage-docs.mjs` stages repository
Markdown one way and requires every Markdown file to be routed or explicitly excluded.
Authored site pages teach and navigate; generated pages are never edited by hand.

Edit the owner, update the acceptance or evidence its roadmap row names, and regenerate
the views. A change needs no new audit, handoff, or plan file. Evidence goes to the bundle
outside the tree, and narrative goes to the commit or pull request.

## Doc style

Read [docs/writing.md](docs/writing.md) before changing a reader-facing page. Preserve
normative words and evidence limits. Every sample must follow the accepted ADRs; every
`wzi` fence in the spec is syntax-checked. Use relative Markdown links.

After editing the owner, regenerating views, and running the
[documentation checks](docs/README.md#changing-a-fact), review twice:

1. **Technical:** changed meaning, dropped conditions, unsupported claims, and examples
   that disagree with their explanation.
2. **Editorial:** whether the intended reader can find the answer, understand the terms,
   follow the example, and see its limits without knowing the project's process.

## License and sign-off

By contributing, you agree that your contributions are dual-licensed under
MIT OR Apache-2.0 (see [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE)),
without any additional terms or conditions. There is no contributor license agreement;
[ADR-0141](docs/decisions/0141-the-license-stays-permissive-and-the-name-carries-the-credit.md)
records that decision.

You keep your copyright. Every contribution certifies its provenance under the
[Developer Certificate of Origin](https://developercertificate.org/) with a sign-off line
naming you and a real address:

```
Signed-off-by: Jane Q. Contributor <jane@example.com>
```

`git commit -s` adds it. Sign-off says you wrote the change, or that you have the right to
submit it under this project's license; it transfers nothing beyond that. A contribution
without one is not merged, and that includes machine-assisted work, where the submitter is
the one certifying.

The rule binds every contribution the repository owner did not write, and any commit the
owner submits carrying someone else's work. The owner's own commits, machine-assisted work
the owner directs included, do not carry the trailer: the owner is the sole copyright
holder and the inbound-equals-outbound term is the owner's own, so there is no provenance
question for it to answer
([ADR-0142](docs/decisions/0142-sign-off-certifies-what-the-owner-did-not-write.md)).

[TRADEMARK.md](TRADEMARK.md) governs use of the names and logo separately.
