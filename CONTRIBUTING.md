# Contributing to Wizzy

Contribute compiler fixes, specification defect reports, executable examples, or work
on an accepted [roadmap](ROADMAP.md#program-map) item. For anything larger than a small
fix, agree on the approach before implementing it. A useful design report includes a
Wizzy program that exposes the ambiguity or contradiction.

To start, take one of the [starter tasks](docs/contributing/tasks.md): each names its files,
its check and when it is done, and you claim it with the task issue form.

The roadmap tables are the work record under
[ADR-0126](docs/decisions/0126-stability-is-earned-in-stages.md). For help, see
[SUPPORT.md](SUPPORT.md); for vulnerabilities, follow [SECURITY.md](SECURITY.md).

## Getting set up

### Build hosts

x86-64 Linux is the reference host: it runs every check, and `wzi build`, AddressSanitizer,
Miri, fuzzing and `verify.py night` run there. Windows 11 builds and tests the workspace on the
`x86_64-pc-windows-gnu` Rust host below; run the Linux checks inside WSL.
The [hosted platform checks](https://github.com/wizards-ecosystem/wizards-ink/actions/runs/52476079132)
use `x86_64-pc-windows-msvc` on Windows Server 2025 and `aarch64-apple-darwin` on macOS 26.
[STATUS.md](STATUS.md#implemented-and-tested) records what has run where.

### Tools and the first build

You need five things:

- Git.
- [rustup](https://rustup.rs/). The checked-in
  [rust-toolchain.toml](rust-toolchain.toml) selects the exact compiler, components and
  targets used by CI and releases. Cargo metadata declares Rust 1.97, that release's line,
  as the floor.
- A system linker, which rustup does not install except on the Windows GNU host. Read your
  system's line before you run the rustup installer, because on Windows it asks about the linker:
  - **Linux:** `cc` from your distribution's `build-essential` or `gcc` package. Without it,
    `cargo build --locked` stops with ``error: linker `cc` not found``; install it and run the
    command again.
  - **Windows:** use `x86_64-pc-windows-msvc` with the Visual Studio C++ build tools or
    `x86_64-pc-windows-gnu` with its bundled linker.
    On a machine with no Visual Studio, `rustup-init` first offers the Visual C++ prerequisites:
    choose option 3, "Don't install the prerequisites". At its next menu choose "Customize
    installation" and give `x86_64-pc-windows-gnu` as the default host. If rustup is already
    installed, run `rustup set default-host x86_64-pc-windows-gnu`. That host's toolchain ships
    its own linker, so nothing else is needed. If a build stops with
    ``linking with `link.exe` failed``, rustup is on the MSVC host: switch it to the GNU host above.
    The native binding tests also need `gcc` on `PATH`, from a MinGW-w64 distribution.
  - **macOS:** `xcode-select --install`, which opens an installer that must finish before you
    build. Without the Command Line Tools, expect
    ``linking with `cc` failed`` with `xcrun: error: invalid active developer path`, or an
    install dialog.
- Python 3.13, which CI pins at 3.13.7, for `scripts/verify.py`.
- Node 24.20.0 and pnpm 11.25.0 for the agent reference and the site build that
  CI runs; [site/README.md](site/README.md#local-development) has the setup.
- For CI's other jobs, also `actionlint` 1.7.12 and `cargo-audit` 0.22.2, the versions
  [CI](.github/workflows/ci.yml) installs.

On Windows, choose a shallow checkout path. For a deeper path, enable Git's long-path
support before cloning with `git config --global core.longpaths true`; this changes
your user-wide Git setting.

```sh
git clone https://github.com/wizards-ecosystem/wizards-ink
cd wizards-ink
cargo build --locked
cargo test --locked
```

[AGENTS.md](AGENTS.md) contains the working standards for every contributor; where it names
the core team's own machines, the [build hosts](#build-hosts) above apply to you instead.
For documentation, read [docs/writing.md](docs/writing.md) and follow
[how to change a fact](docs/README.md#changing-a-fact); docs are reviewed against the code
after a milestone or release, not checked per change.

## Checks run in tiers

A check runs at the least frequent moment that still gives its signal in time
([ADR-0148](docs/decisions/0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)), and
never everything at every merge. A lane is a set of repository paths one contributor may write
([docs/lanes.md](docs/lanes.md)).

`scripts/verify.py` decides when each check runs. `verify.py changed [--since REV] [PATH...]`
maps the paths a change touched (since the merge base with `main` by default) to the deep checks
in the table and runs only those; the map is the `PATHS` table at its top, and a changed Rust file
with `unsafe` code also takes the sanitizers. `verify.py land` is the landing check.
`verify.py night` runs on Linux at a clean `HEAD`, skips a revision that already passed, and writes
`<out>/<revision>/manifest.json`, with the digest of every retained report, and `findings.md`,
one short page compared with the previous night. Each takes `--dry` to print its plan. The
sanitizer and Miri jobs use `nightly-2026-09-01`, pinned in `verify.py`.
Run `python scripts/verify.py ci --job <name>` to reproduce one CI job.

| Trigger | What runs | Budget | Blocks |
| --- | --- | --- | --- |
| A lane's change | `cargo check`, Clippy, and the named tests and corpus programs the change touches | Minutes | The lane's hand-back |
| A batch landing on `main` | `verify.py land`: formatting, instruction generation check, workspace and `wasm32-unknown-unknown` Clippy with warnings fatal, agent reference check and workspace tests under the `fuzz` profile, including seed and regression replay | About 20 minutes | Moving `main` |
| What the change touched | `verify.py changed`: unsafe or native code takes AddressSanitizer and Miri; the image, verifier and lowering take the malformed-image tests and the image sweeps; the scheduler, channels and tasks take the PCT schedule sweeps; `wizcore` takes the oracle sweeps; the lexer, parser, formatter, checker or `compiler/` take the every-input differential of that stage against stage 0, and the checker the rule-violation sweep; packages take the package tests; Rust and Cargo files take the type check for Windows; the Wizzy compiler and the toolchain hosts take the staged toolchain and its package interop; Markdown and `site/` take the site build | 10 to 60 minutes, overnight if larger | Nothing: findings come back as fixes |
| Overnight on a clean Linux checkout or on hosted runners | `verify.py night`: the fuzz campaign from images the Wizzy compiler wrote, ignored sweeps, the executable, generated-program and tool checks again with that compiler, random mutants of its images on both engines, compiler bootstrap and comparison across generations, a rebuild of that bootstrap from its source and dependency archives, AddressSanitizer, Miri, the compiler-memory gate and [benchmark](benchmarks/README.md) counters compared with the previous night (wall time only on a quiet host) | Overnight | Nothing: one findings file per run |
| A milestone | The last night's results are the evidence, with `verify.py fixed-point`, which reads the parts of a night at one revision and says which of the eleven checks of [ADR-0225](docs/decisions/0225-the-fixed-point-is-held-with-the-checks-it-cannot-replace-and-the-frozen-seed-keeps-running.md) hold, and needs the replay of a clean machine; the runs a gate's own boxes name and the night does not make are run once at the candidate ([ADR-0218](docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md), [ADR-0239](docs/decisions/0239-seven-corrections-close-the-gate-1-audit.md)) | None | Nothing |

The suite is minimal and mostly data. Corpus programs hold the expected output of
each program, rewritten with `WIZZY_BLESS=1`; the runner runs every `test` block a program declares on the VM, and
checks that the VM and the program's native code, loaded in process, agree on each `main`. A sample of the run programs, and all of them in the
ignored soak run, must also agree with frame reuse off and as unoptimized native code, the configuration differential
of Csmith (Yang et al., PLDI 2011) and wasmtime's fuzzing. Each sampled concurrent program also runs under PCT
schedules (Burckhardt et al., ASPLOS 2010), which may change its output but must end with no internal error and no
deadlock its recorded run lacks, leave no file open, host operation outstanding or heap node live, and replay. A sampled program with a statement its recorded
run never reaches, as a probe that would panic there shows, must give the same output with that statement deleted
(equivalence modulo inputs, Le, Afshari and Su, PLDI 2014). Each accepted program also gets one violation of an
effect, a capability crossing, an exclusivity or a linearity rule written in at a site it has, which the checker must
refuse with that rule's code (Hephaestus, Chaliasos et al., PLDI 2022). Debug builds run Cranelift's
register-allocation checker over every native body.
A directory with a `wzi.toml` is run as one project, and a `// fix` program pins what `wzi fix` makes of an old form,
which must then check clean. Programs under `crates/wizc/tests/programs/levels/<level>/` are read at that language
level, and a fix project whose `src/main.wzi` opens `// to: <level>` pins what `wzi fix --to` moves it to. A program's opening comments may seed the files its run sees and claim the Core rules it
exercises, and the runner fails while any Core rule is claimed by no passing program.
Generated programs feed a differential check between backends and a metamorphic check,
sampled in the commit tier and swept in the ignored soak run. Those, and richer ones with tasks, channels, resources,
errors and supervision, probed after every statement as JIT-Picking probes (Bernhard et al., CCS 2022), must agree on
the VM, native code, unoptimized native code and, where it covers them, the reference oracle; a failure shrinks by its choice sequence, as Hypothesis shrinks (MacIver and
Donaldson, ECOOP 2020). Every fuzz target in `fuzz/Cargo.toml` replays its kept seeds and regressions in the commit
tier, and AFL++ (Fioraldi et al., WOOT 2020) drives its nightly campaign. About a dozen property tests pin user contracts such as formatter
idempotence, lockfile round trips and SHA-256 and HMAC vectors, and thin boundary tests
cover the CLI, the language server, capabilities and each host boundary. No test binds
prose to code. A change adds at most one focused test, and only when it fixes a real bug;
delete a test that restates the implementation.

A named starter card supplies its task's explicit fixture and acceptance; keep that
work within the card's scope.

[Pull request checks](.github/workflows/pr.yml) run only for a public repository.
They run `verify.py land` and check sign-offs on contributions from outside the project,
with a read-only token and no secret.

Every job of every workflow runs on GitHub's standard runners, which are free only for a
public repository, so in a private one the jobs are skipped and a release stops in its first job.
[CI](.github/workflows/ci.yml) runs the Linux checks on request or from the release workflow.
[Platforms](.github/workflows/platforms.yml) runs on request and reruns the workspace tests, the
standalone package and the runtime benchmarks on Windows and macOS, and keeps their records as
artifacts; [G-139](ROADMAP.md#v05-first-public-preview-m5) holds on one such run, and a release does not wait for it.
The [site build](.github/workflows/site.yml) runs on request.
[Verify](.github/workflows/verify.yml) runs the landing check, the deep checks and the night on request, one runner
for each check. It checks the head of the branch it starts on or the commit `ref` names.
On the public repository, the hosted night also runs on `main` at 08:23 UTC each day.
It includes the seed replay and the comparison between compiler generations. The benchmark
job stays on the reference host.

```sh
gh workflow run verify.yml --ref <branch> -f checks="land changed"
gh workflow run verify.yml --ref main -f checks="algorithms migration" -f ref=<full commit SHA>
gh workflow run verify.yml --ref main -f checks=night -f ref=<full commit SHA>
gh workflow run verify.yml --ref main -f checks=fixed-point -f ref=<full commit SHA>
```

`checks` also takes single names, which `python scripts/verify.py plan --help` lists. Each part of a night uploads
its own manifest and findings, and a night counts when every part passed. `fixed-point` is the parts of a night that
decide the eleven checks; `verify.py fixed-point` [reads them](docs/design/compiler-architecture.md#reproducing-the-compiler). The benchmarks need a quiet named machine
([ADR-0171](docs/decisions/0171-quiet-host-measurements-run-on-the-laptop-runner.md)), so they are not among them.
[STATUS.md](STATUS.md#implemented-and-tested) records which platforms have actually run.

A landing-check failure blocks moving `main`. A night's or a deep check's finding is fixed by the lane whose
change caused it, and the integrator weighs open findings when holding a milestone. No task runs, waits on, or
polls a night.

### Compiler migration rehearsal

The `rehearsal-level` CI job checks the compatibility fixtures. To exercise the synthetic
transition on every package of the repository, use the reviewed
[byte-count decisions](scripts/byte-count.patch).
When a call changes, check whether it measures a byte length or indexes a string.
Wire lengths, byte spans and storage limits use UTF-8 bytes. Slices that remove
known text can use character positions at both ends. Keep patch paths relative to
the repository root and use a fresh evidence directory outside the checkout.

```sh
cargo build --locked --release -p wzi --features rehearsal-level
python3 scripts/rehearse_migration.py --wzi target/release/wzi \
  --resolutions scripts/byte-count.patch --out ../compiler-migration
```

The runner copies the tracked tree and rehearses each directory with a `wzi.toml` from that
copy. A package that does not check at the current level is recorded with its first
diagnostic code and not migrated. For every other package it previews `wzi fix --to rehearsal`;
where the preview is refused, it verifies that the refused migration preserves every file and
applies the package's reviewed resolutions before previewing again. It then migrates and
checks the package, and fails if any package stops along the way. The compiler must show the
refusal, and its syntax and formatting dump for a UTF-8 program must not change. Sources with
no package file have no level to migrate and are not rehearsed. The evidence directory holds
the source copy, each package's command results and migrated tree, and a manifest with every
package's outcome and hashes for the toolchain, patch, source trees and probe output.

## Handing work to main

Work lands on `main` continuously ([ADR-0235](docs/decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md)).
The integrator is the owner, or the contributor the owner names in
[docs/lanes.md](docs/lanes.md), and is the only contributor who updates `main`
([GOVERNANCE.md](GOVERNANCE.md#delegation)).

1. **Work in your own checkout.** Each contributor has their own worktree or clone on their
   own branch, with their own build directory. A build directory is never shared between
   contributors or between copies of the tree, because Cargo reuses another build's
   binaries when the build identity matches.
2. **Hand it over.** When your branch reaches a complete step (its lane checks passed, no
   configuration is inert, and the affected documentation is updated), a lane tells the
   integrator and an outside contributor opens a pull request against `main`. Fill in the
   [pull-request template](.github/pull_request_template.md), and state the task's
   objective, base, paths and acceptance. Merge `main` into your branch before you hand it over.
3. **Get it reviewed.** Someone other than the author reviews the cumulative diff from the
   task base against the task's objective and acceptance, and records each finding and
   its disposition. Commits made in answer to a review are reviewed again. This applies to
   every change, the owner's included. A review does not accept a change.
4. **The integrator merges.** The integrator merges reviewed work onto `main` as it is
   ready. `python scripts/verify.py land` runs once per batch, not at every merge; if it
   fails, the integrator returns the branch whose change caused the failure to its author.

A question the change cannot settle goes in the pull request, with the choice, the evidence
and a recommendation. The integrator decides it against the north star in
[AGENTS.md](AGENTS.md) and records the answer in the file that owns it
([GOVERNANCE.md](GOVERNANCE.md#proposals)); the owner may overturn any decision by a record.

## Task boundaries

A task is sized to a roadmap row or one of its delivery stages, not to a patch, and commits
as often as it likes under one contract. Keep the original objective, base commit, allowed
paths, and acceptance fixed throughout the task. Review the cumulative diff from that base. Fix an observed failure where it
occurred; a local fix becomes repository policy only with owner authorization and evidence.

The task's owner writes its objective, base commit, exact repository-relative paths and
acceptance with the original request. An unlisted path is out of scope, a move names both its
paths, and a reserved path ([docs/lanes.md](docs/lanes.md#reserved-paths)) is never named.
Review reads the cumulative diff from the base against them; no tool checks the paths, so the
review is the check.

When you resume a task after any break in the work, reread the original objective, base, paths, and acceptance
before editing. Only an explicit owner revision changes them; a contributor does not widen
a task's paths, rewrite its objective, or advance its base.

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
   removes, and shipped constructs answer the same question at each milestone.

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

A fact with a canonical source is never restated in an authored page. It is staged or
generated. `site/scripts/stage-docs.mjs` stages repository
Markdown one way and requires every Markdown file to be routed or explicitly excluded.
Authored site pages teach and navigate; generated pages are never edited by hand.

Edit the owner, update the acceptance or evidence its roadmap row names, and regenerate
the views. A change needs no new audit, handoff, or plan file. Evidence goes to the bundle
outside the tree, and narrative goes to the commit or pull request.

## Doc style

Read [docs/writing.md](docs/writing.md) before changing a reader-facing page. Preserve
normative words and exact numbers. Every sample must follow the accepted ADRs. Use
relative Markdown links. No test binds prose to code; the site build checks generation
and packaging. Read documentation against the code at a release
([AGENTS.md](AGENTS.md#docs)).

After editing the owner and regenerating views, review twice:

1. **Technical:** changed meaning, dropped conditions, unsupported claims, and examples
   that disagree with their explanation.
2. **Editorial:** whether the intended reader can find the answer, understand the terms,
   follow the example, and use the feature without knowing the project's process.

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
without one is not merged: a pull request check fails on any commit lacking one, machine-assisted
work included, where the submitter is the one certifying.

The rule binds every contribution the repository owner did not write, and any commit the
owner submits carrying someone else's work. The owner's own commits, machine-assisted work
the owner directs included, do not carry the trailer: the owner is the sole copyright
holder and the inbound-equals-outbound term is the owner's own, so there is no provenance
question for it to answer
([ADR-0142](docs/decisions/0142-sign-off-certifies-what-the-owner-did-not-write.md)).

[TRADEMARK.md](TRADEMARK.md) governs use of the names and logo separately.

## Contributions made with AI tools

You may use any tool to write a contribution, AI assistants and code generators included.
Whatever you used, you are the author: your sign-off certifies the change as yours to submit,
and you answer for every line. This applies to every contribution the sign-off rule covers,
and to issues and security reports.

- **Understand it.** Read every line before you submit it, and answer review questions about
  it yourself. "The tool wrote it" does not answer why a line is there.
- **Run it.** Run the checks the change needs, a task card's check or the lane checks in
  [Checks run in tiers](#checks-run-in-tiers), and quote their real output under "How it was
  checked" in the pull request.
- **No disclosure is asked.** Every change gets the same review, whatever wrote it, as
  [handing work to main](#handing-work-to-main) describes. Your sign-off is the statement that
  counts.
- **Reproduce reports.** A bug or security report states what you ran and what you saw. A
  report a tool produced that nobody ran against Wizzy is not a report.

A pull request or report that shows it was generated and not checked is closed without a
detailed review, with a link to this section: code that does not build, a check it claims and
did not run, output that no run produced, a description that does not match the diff, or a
file, function, rule or decision record that does not exist. After a second such closure, that
contributor's pull requests and reports are reviewed after everyone else's. A pull request
whose review is answered by an unattended agent instead of its author is closed.
