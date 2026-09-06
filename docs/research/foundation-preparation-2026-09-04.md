# Foundation preparation, 2026-09-04

This is a dated work and evidence record, not language law, a milestone declaration, or
a second backlog. [ROADMAP.md](../../ROADMAP.md#program-map) retains every work item and
dependency; [STATUS.md](../../STATUS.md) retains the current implementation state.

The work began at `d2e9519048a959c9e98b9372203d8a56c1daac48`. Results below describe the
working-tree preparation and are not evidence from an immutable release candidate.

## Latest preparation evidence

The [editor-publication record](editor-publication-2026-09-05.md) is the latest compiler
checkpoint in this record. It combines transactional editor updates and the Salsa
dependency migration with the preceding
[semantic checks](semantic-oracles-2026-09-05.md): independent Core/scalar expectations,
ownership-pass relations and structural bytecode validation. The
[audit report](../../evals/leetcode/REPORT.md#latest-complete-preparation-run) identifies
the latest complete algorithm run and its exact compiler inputs. Earlier observations
below remain dated evidence; no historical result is relabeled as current.

## Authorized scope

The owner requested a complete foundation for serious Wizzy and Wizard's OS development,
then explicitly deferred writing the production compiler in Wizzy until real development
has exercised the language. The current work therefore targets M0 through M3, including
the G-082 platform seam and the existing compiler-shaped rehearsal. It does not implement
M4 self-hosting or publish anything.

The owner also requested commits and pushes at useful implementation checkpoints,
followed by consolidation of local and remote branches, worktrees and pull requests
into a clean main state after implementation and testing. Cleanup must preserve unique
work and the commit objects required by archived verification. A private preparation
branch or passing local gate does not authorize a baseline declaration or publication.

On 2026-09-05 the owner added the interrupted "Wizzy testing and audit suite" work to
this same goal. Its [integration record](audit-suite-integration-2026-09-05.md) maps
the recovered `evals/leetcode/` evidence, unfinished coverage, research, reports, and
regressions into the existing roadmap. Completing that audit is part of Foundation
preparation; keeping its historical measurements separate from later repairs preserves
its independent grading role.

The [Courier and Conclave mapping](consumer-foundation-handoff-2026-09-05.md) checks
this roadmap against the owner's downstream requirements and identifies future test
opportunities. The owner will write both applications. Ink's scope is its own language,
runtime, libraries and bounded fixtures; their implementation and delivery are not
assigned to this goal.

This ordering fits [ADR-0126](../decisions/0126-stability-is-earned-in-stages.md): the
Foundation and Bootstrap Baseline permits durable first-party development, while the
production compiler is subsequent work. It does not alter the eventual public-preview
rule: the retained fixed point remains required by
[ADR-0127](../decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md) and
[Gate 2](../launch/readiness.md#gate-2-public-preview).

## Documentation reconciliation

| Observed inconsistency | Resolution and retained source |
| --- | --- |
| The OS page was staged as current design navigation while its body described a nonnormative proposal: unsigned numerics still followed an old FFI milestone, `Bytes` remained an open fork, and the one-version bootstrap rule remained active | Preserve the original [OS study](archive/os-userland-study-2026-09-04.md), with its original commit dates and adjusted links. The [current guide](../os-userland.md) now points to accepted records, G-082, the runtime's actual contract, and Gate 1 |
| The AI-era investigation plan still called itself queued despite the canonical roadmap and revised identity | Retain it as a [historical proposal](archive/ai-era-native-plan.md), with re-entry through the existing subtraction gate |
| Launch strategy called external review optional even though Gate 1 requires it | Bind ATTN-10 and the timing map to the [Gate 1 crucible](../launch/readiness.md#crucibles); the repeated two-reader preview rehearsal remains preferred |
| Claims, media lessons, and outlet timing still assigned self-hosting to Beat 2 | Align them to the accepted [news beats](../launch/news-beats.md): retained fixed point at Beat 1, first public compatibility transition at Beat 2 |
| Reader copy described frozen syntax after six further forms had been accepted | Describe accepted syntax without asserting a baseline has been declared |
| The contribution and community pages directed private users to an issue workflow that ADR-0126 prohibits before publication | Explain the current private reporting path in [SUPPORT.md](../../SUPPORT.md) and [SECURITY.md](../../SECURITY.md), link it from the contribution and community pages, and stage the same canonical files into the site |

No archived sibling-OS assertion was promoted to a current compatibility claim. The OS
driver's evidence must identify the actual OS revision and host/target checks when G-082
lands. Public reporting contacts, response-time promises, and moderation capacity were
not inferred from repository access.

## Completion boundary

The [Foundation gate](../launch/readiness.md#gate-1-foundation-and-bootstrap-baseline)
continues to require all M1/M2 acceptances, reconciled law and executable Core, four
crucibles, migration evidence, and the immutable baseline record. A passing documentation
gate establishes consistency of that evidence trail; it does not establish any missing
compiler, package, authority, interop, or target-runtime behavior.

External private reviewers must actually perform the required install/use tasks; an agent
cannot replace their independent experience with its own run. The owner or named delegate
declares the baseline at one immutable revision under
[GOVERNANCE.md](../../GOVERNANCE.md#releases-and-publication), after its evidence holds.
Neither action prevents implementation or local preparation from continuing.

Gate 1's migration exercise uses a disposable candidate corpus and real transactional
fixes; it does not create an earlier supported language level. The declaration records
the first internal level. G-116 then uses that baseline for persistent compatibility
modes and cross-level package policy, before a supported transition or the preview.
The roadmap and readiness checklist now state this sequence explicitly, so their
rehearsal prerequisite does not imply a dependency on a completed G-116 gate.

The public support identity, acknowledgement expectation, contributor conduct policy,
moderation and launch staffing, repository settings, promoted artifacts, and publication
remain governed by Gate 2. They are not prerequisites for the present foundation work and
are not silently marked complete by adding local support documentation.

## Verification

The following checks passed on the local Windows working tree during this documentation
slice:

| Check | Result |
| --- | --- |
| `cargo test -p wizc --test law --test thesis --test program --locked` | 9 passed: decision/matrix/research index, interaction tables, thesis/status sources, and evidence vocabulary |
| `pnpm docs:test` in `site/` | 13 passed: route coverage, canonical examples, Markdown transformation, and existing site contracts |
| `pnpm docs:stage` in `site/` | 221 canonical documents staged, with local source links resolved |
| Archived OS body compared with `git show d2e9519048a959c9e98b9372203d8a56c1daac48:docs/os-userland.md` | Identical after the reviewed relative-link adjustments |
| `git diff --check` | Clean |

The subsequent compiler checkpoint `a9cf638a10165aff25e41cc00692e30d01196ba9` passed
formatting, all-target Clippy with warnings denied, and the complete Rust test gate
(1,425 passed, three existing ignored), and was pushed to `prelaunch-foundation`.
The [compiler repair record](compiler-stack-repair-2026-09-05.md) identifies component
evidence and later working-tree changes; the [audit integration record](audit-suite-integration-2026-09-05.md)
identifies recovered and newly verified algorithm evidence. At that earlier checkpoint the expanded local site
tests passed 21 checks and stage 225 canonical documents. The audit harness passes
30 Python tests; its CI tidy step is prepared with the recovered suite.

Checkpoint `4c6a2140964c5502f8a63ffa424dbc64fd76a3cd` completes the next compiler slice
and merges the five accepted upstream action-pin and unicode-width updates. Its
[retained verification](artifacts/compiler-stack-4c6a214/gate.json) records the full Rust
gate (1,454 passed, three existing ignored), default/profiling Clippy, Rust 1.95, ordinary
main/default-thread compiler and protocol checks, and packaged CLI profiling examples.
The checkpoint is pushed to `prelaunch-foundation` with
[draft PR 10](https://github.com/wizards-ecosystem/wizards-ink/pull/10). GitHub refused
the platform jobs before any step ran because of the account billing/spending gate;
G-020 remains open for that evidence.

Four further [local gates at the same clean revision](artifacts/compiler-local-gates-4c6a214/summary.json)
pass: WebAssembly compiler Clippy, the bare-target runtime check, default-feature Rust
1.95 checking, and a freshly fetched dependency audit with no reported vulnerabilities,
warnings or ignored advisories. Their retained commands and source hashes establish the
local results; Linux, macOS and Windows MSVC execution remain pending.

The independently reviewed obligation-owner checkpoint
`0cd0e95f900394a92a9ee53980b1761e4f083caf` is retained on `codex/g022-obligations`.
Its [gate and comparison payload](artifacts/inference-obligations-0cd0e95/archive.json)
record clean formatting and all-target Clippy, 1,460 passing tests, three existing
ignored tests, and identical module tables for 947 embedded fixtures. The
[ownership record](inference-transactions-2026-09-05.md#module-ownership-after-the-transaction-repair)
defines that bounded G-022 slice and its remaining work.

The next independently reviewed ownership checkpoint, `f31e56c459b662aff5f837209ac2a5c08fe95c12`,
is pushed to `codex/g022-exclusivity` and integrated with `0cd0e95` into the working branch.
Its [retained full gate](artifacts/inference-exclusivity-f31e56c/archive.json) has clean
formatting and Clippy, 1,469 passing tests, three existing ignored tests, and unchanged
complete module tables for the same 947-fixture population. It gives exclusivity analysis
one owner without changing the argument or iteration contract. The live audit manifest
invalidates results from the older compiler inputs; its dated snapshot remains retained.

The protected local site build passes with `SITE_PUBLIC=0`: 250 HTML pages and 746
static files pass internal-link and machine-documentation validation. This creates no
deployment. The [59-file algorithm run](../../evals/leetcode/results/reviewed59-2026-09-05.json)
retains 51 passes, three author-source checking failures, two formatting failures and
three timeouts at 120 seconds, with no recorded panic. Five
[reviewed source/formatting repairs](../../evals/leetcode/results/review-batch8-2026-09-05.json)
then pass complete follow-up runs on both backends. Seven further implementations pass
independent [review](../../evals/leetcode/results/review-batch7-2026-09-05.json) and whole-file
runs, bringing the 120-second result to 63 passes and three timeouts across 66 files.
Separate 600-second runs pass Valid Parentheses and Reverse Polish Notation; Min Stack
still times out on both backends. The retained [preparation reconciliation](../../evals/leetcode/results/preparation-4c6a214-reconciliation.md) records each budget,
with 65 passes, one timeout and 84 tasks not run. The original failed runs
remain unchanged, and a longer-budget pass gives no shorter-budget or performance credit.
Every run attests the same stable preparation-tree executable and compiler inputs,
including the separate CLI scaffold change; these are not clean `4c6a214` binary results.
The [retained input archive](../../evals/leetcode/results/compiler-preparation-4c6a214/inputs.json)
preserves the exact semantic and line-ending overlays, harness and input hashes. That snapshot records matching source reviews for all 66
implementations. The 150-task denominator, remaining original
contract gaps and final-candidate gate remain open.

The runtime ownership checkpoint `1c23e98b3729a5fd8c2f6cec34758ba69c297fe4` is now
pushed to the same draft PR. Its
[retained evidence](artifacts/runtime-owner-bounds-f31e56c/README.md) records generic
bound-aware cleanup, temporary place-alias lifetime repair, positive counter and true
resource tests, and a combined Rust gate with 1,475 passes and three existing ignored
tests. The combined gate includes the separately identified CLI scaffold overlay.

The new [72-file algorithm run](../../evals/leetcode/results/runtime-owner-reviewed72-2026-09-05.json)
passes all 351 blocks per backend within a 120-second subprocess budget. Its
[dated reconciliation](../../evals/leetcode/results/preparation-1c23e98-reconciliation.md)
records 72 source reviews and passes, with 78 tasks absent at that checkpoint. The
repaired compiler also completes all three formerly timed-out workloads; original
failed observations and original-contract gaps remain retained. These are attested
preparation-tree results, including the CLI overlay, and are not a baseline declaration.

The later preparation checks pass 62 Python packaging/rehearsal/workflow tests, 30 audit
harness tests and 28 site tests. The protected site build validates 250 HTML pages and
746 static files. Those site results used local Node 22.13.1; the final pinned-runtime
check follows the deployment-probe repairs. A verified portable Node 24.20.0 is retained
outside Git for that check. GitHub's `1c23e98` platform jobs again ran zero steps because
of the same billing/spending gate; this infrastructure failure is not a compiler-test
result.

The integrated checker checkpoint `4304c3d8e593e76b7ab1c9238d0c062f1ed5cba8` gives
hole-fit filtering and ranking one owner. Its
[retained comparison](artifacts/inference-holefits-4304c3d/README.md) preserves exactly
953 query cases, the seven committed source files and the successful 1,485-test gate.
The operation retains early candidate filtering before expensive lookup and type cloning;
query equality makes no performance claim. Probe/recovery and pattern ownership remain
open in the existing G-022 record.

The combined preparation tree at that checkpoint passes formatting, all-target Clippy,
and 1,485 Rust tests with three existing ignored tests. The
[tooling archive](artifacts/preparation-tooling-4304c3d/README.md) retains the source maps,
commands and logs for that gate, 62 Python packaging/rehearsal/workflow tests, 30 audit
harness tests, and actionlint 1.7.12 on all three workflows. The protected site build on
verified portable Node 24.20.0 passes 40 documentation tests, Astro checks and validation
of 250 HTML pages and 746 static files. These are local checks; the deployment probe's
mock tests do not establish live hosting, TLS, Access policy or production readiness.

All 72 reviewed algorithm files also pass the
[new complete run](../../evals/leetcode/results/holefits-4304-portfolio-2026-09-05.json),
with 351 blocks per backend and a 120-second subprocess budget. Its
[dated reconciliation](../../evals/leetcode/results/preparation-4304c3d-reconciliation.md)
retains source reviews, earlier results, current hashes and the unchanged 150-task
catalog. The executable includes the recorded CLI scaffold overlay; this is preparation
evidence, not a final candidate build.

GitHub CI run `33965954297` at `4304c3d` again refused the inspected security, packaging
and Windows jobs before any step ran, citing the account billing/spending gate. The
repository remains private, the existing PR remains a draft, and no publication was
performed. Hosted platform evidence and the owner-controlled launch gates remain open.

The preparation work is committed in `0bdc0120bb1484202d9e76a7c979a6a64cfabc42` on
the same draft PR. A fresh local Rust gate passes formatting, all-target Clippy and
1,485 tests, with three existing ignored tests. All 1,533 compiler input files now match
the commit's exact bytes, including the CLI scaffold; the retained normalization record
accounts for three previous CRLF working copies without a semantic change. The
[canonical checkpoint archive](artifacts/preparation-0bdc012/README.md) binds the source
proof, build and gate evidence.

The expanded [82-file algorithm run](../../evals/leetcode/results/preparation-0bdc012-reviewed82-2026-09-05.json)
passes 390 test blocks on each backend at 120 seconds per subprocess, with stable source
and executable identities. Ten newly authored files have separate
[independent review](../../evals/leetcode/results/review-batch11-2026-09-05.json), including
their original maximum-size workloads. The
[dated reconciliation](../../evals/leetcode/results/preparation-0bdc012-reconciliation.md)
records 82 matching reviews and passes and 68 absent implementations. Original task
fidelity, comparative grades, the remaining compiler owners and Foundation acceptance
remain open. No release or visibility change accompanies this preparation checkpoint.

The `0bdc012` hosted CI run `33968089505` and site run `33968089507` are recorded
separately: the inspected packaging, security, Windows and site-build jobs again ran
zero steps because of the account billing/spending gate. Local passes do not supply
the missing hosted platform evidence.

The next [combined checker checkpoint](artifacts/inference-owner-combined-1294c4d/README.md)
integrates the independently reviewed probe/recovery and pattern owners. Formatting,
all-target Clippy and 1,503 Rust tests pass, with three existing ignored tests. Its
956-case canonical comparison matches the reviewed pattern-final tables exactly.
The [ownership record](inference-transactions-2026-09-05.md#module-ownership-after-the-transaction-repair)
now records G-022's implemented decomposition and the remaining acceptance boundaries.
The [complete algorithm follow-up](../../evals/leetcode/results/owners-combined-reviewed82-2026-09-05.json)
passes all 82 files and 390 blocks on each backend at 120 seconds per subprocess.
Its 1,540 compiler inputs match the combined Rust gate; the
[readback](../../evals/leetcode/results/owners-combined-readback-2026-09-05.json) retains
the exact preparation overlay and stable executable identity.

The M1 roadmap sequence is reconciled with ADR-0133's existing migration rule:
G-020/G-021 open the compiler repairs; G-020 through G-028 must hold before interfaces
land first in the corpus-driven surface batch. This corrects the dependency record
without changing an ADR, adding a feature or promoting a gate. The other hardening
rows include unfinished source work as well as missing hosted evidence.

Repository-wide compiler validation belongs to the implementation change and its retained
gate evidence. These documentation results neither declare M0 held nor close G-020 or
G-021.
