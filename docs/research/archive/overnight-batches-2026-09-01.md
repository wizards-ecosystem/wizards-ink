# Overnight prompt-batch run: 2026-09-01

> **Archived 2026-09-06.** A closed historical handoff, kept for the trail. Its findings,
> schedules and next steps describe the state it examined and are not live instructions;
> the facts it settled are owned by the records it names, by [STATUS.md](../../../STATUS.md)
> and by the [roadmap](../../../ROADMAP.md). It was written into the git-excluded
> `inbox_notes/`, which the sentence below still refers to; it was moved here when that
> directory was cleared. Start from the [documentation map](../../README.md).

This report records the ordered execution of all twelve prompts requested from
`inbox_notes/`. It is intentionally kept in the git-excluded inbox. Repository changes
were admitted only after a root-run gate; a failing prompt received one repair pass and
was restored out of the tree if that repair still did not hold.

## Final state

- Final commit: `f92a1ffba2fc9ad18bf1f3a14a3d55269cb1bcb2`
- Final worktree: clean (`git status --short` produced no entries); this report remains
  intentionally excluded by `.git/info/exclude`.
- Final gate: pass. The locked Rust gate, release example gate, final site production
  gate, documentation-law tests, and staged-diff checks are green.
- Known P0 correctness issues: none after the independent focused semantic audit. The
  unbounded task-finalization deferred drain remains a P1 accepted-law/latency gap.
- Boundary: enter the v0.3 capability/package tranche without claiming its exit gate;
  do not begin the real v0.4 self-hosted compiler yet.

## Landing ledger

| Prompt | Outcome | Commit or exclusion evidence |
| --- | --- | --- |
| Batch 1a — resources and unwind | Landed | `0b8b7edf09586b1bc30426141b8ca27fc49da27a` |
| Batch 1b — strings and text | Landed | `0b8b7edf09586b1bc30426141b8ca27fc49da27a` |
| Batch 1c — tooling and package boundary | Landed | `0b8b7edf09586b1bc30426141b8ca27fc49da27a` |
| Batch 1d — attention strategy | Landed | `0b8b7edf09586b1bc30426141b8ca27fc49da27a` |
| Batch 2a — bootstrap readiness | Landed | `16148c51a29517b26dec72cd6ff171d63a8389a6` |
| Batch 2b — memory and native | Excluded after one repair | The repaired patch still made `TaskContext::finish` synchronously drain the entire deferred queue, violating ADR-0018's per-turn budget. Current evidence: `crates/wizc/src/interp/heap.rs`, `crates/wizc/src/interp/value.rs`, and `docs/research/self-hosting-readiness-2026-09-01.md`. |
| Batch 2c — effects and authority | Excluded after one repair | The repaired patch still contradicted the accepted authority/spec distinction. No part of that patch was retained. The authoritative wording is in ADR-0080 and `docs/spec/13-effects.md`: authority-free is not referentially pure. |
| Batch 3a — collections | Excluded after one repair | The repaired patch claimed O(k) structural-key work while canonical Map/Set key construction still sorts nested entries, and claimed O(1) `first_entry` without implementation evidence. No part of the patch was retained. Current structural-key evidence is in `crates/wizc/src/interp/key.rs`. |
| Batch 3b — modules and ergonomics | Excluded after one repair | The repaired patch retained compiler-authority, default-argument, and semantic-query correctness failures. No part of the patch was retained. |
| Batch 4 — public docs | Excluded after one repair | Two living-doc blockers remained: ROADMAP said every corpus program ran on both backends despite VM-only concurrency, and it claimed current reproducible builds plus an incomplete list of runtime nondeterminism. All 56 touched paths were restored. Batch 6 later fixed these claims independently as integration defects. |
| Batch 5 — website | Landed | `b7b248ae86e93b9fd33917fdcb9c88740abd4fc3` |
| Batch 6 — integration gate | Landed | `f92a1ffba2fc9ad18bf1f3a14a3d55269cb1bcb2`; full evidence in `docs/research/batch-6-integration-gate-2026-09-01.md` |

## Batch-gate record

### Batch 1

Root accepted the combined disjoint lanes only after Rust formatting, clippy with warnings
denied, workspace tests, and the supported example formatting/warning gate passed. The
landing includes resource/unwind hardening, text/string work, compiler-service and local
package-boundary preparation, and the launch/attention evidence set.

### Batch 2

Only the bootstrap-readiness lane survived. Its both-backend rehearsal and hostile-source
checks passed. The memory and authority lanes each failed their root gate, received one
repair pass, failed again for the reasons in the ledger, and were restored out before the
batch gate was rerun.

### Batch 3

Both lanes failed their root gate and their single repair pass. Their changes were
restored completely. The retained repository and supported examples remained green, so
the overnight run continued without a Batch 3 landing commit.

### Batch 4

The public-doc rewrite failed its first root audit and its repair on the two concrete
truth blockers in the ledger. The whole patch was restored. The later Batch 5 site did
not treat that excluded rewrite as canonical; it built from the retained repository docs
and labels its own status page as a snapshot.

### Batch 5

The static site pins Astro 7.2.10, Starlight 0.41.10, Node 24.20.0 LTS, pnpm 11.25.0,
and TypeScript 6.0.3. It landed after a frozen pnpm install, formatting, 11 site checks,
Astro's zero-error/zero-warning check, a GitHub-Pages-shaped production build,
206-page Pagefind indexing, 424-file internal-link/metadata/base-path validation, release
CLI verification of site examples, browser/mobile/no-JavaScript inspection, and the full
Rust/example gate. Root Lighthouse reports for the homepage and tour scored 100 in all
four categories; the Windows launcher returned nonzero only after report creation because
Chrome temp cleanup hit `EPERM`. External-link probing was advisory and reported mostly
private-repository and historical-link failures rather than being normalized into a pass.

### Batch 6

The integration lane repaired checker/query/LSP inconsistencies as one semantic boundary,
including the P0 Map-entry identity path that could accept an invalid `V` read and panic
in the VM. The retained fixtures cover all 29 discovered completion, namespace, generic,
place, visibility, and call-context defects. An independent frozen audit passed 236
focused tests plus live service/LSP and both-backend probes, with no remaining P0,
backend divergence, or law/query/checker contradiction.

Root then passed locked formatting, warnings-as-errors clippy, all-target tests, doc tests,
and the full workspace test suite. A release `wzi` formatted all supported example roots
and warning-checked all 17 accepted v0.1/v0.2 programs. The first final site gate found
one stale authority golden string; its single repair updated the artifact to the compiler's
correct “no compiler-reported authority” wording. The repair gate passed the frozen pnpm
install, Prettier, 11 content checks, zero-warning Astro check, all site examples, and the
207-page/425-file GitHub-Pages-shaped production build and internal-link check.

The extended gate also passed the 20,000-program differential soak, both-backend
self-hosting rehearsal, generated catalogue, MSRV/Wasm/bare-runtime checks, retained
memory benchmark, Python tooling tests, and targeted nightly Miri evidence described in
the durable integration report. The memory result remains source-bound to baseline commit
`b7b248a`; it was not relabelled for the final integration commit. The only accepted-law
blocker carried forward is the unbounded `TaskContext::finish` deferred drain.

## Final validation

Final root-run commands and outcomes:

- `cargo fmt --all -- --check`
- `cargo clippy --all-targets --locked -- -D warnings`
- `cargo test --all-targets --locked`
- `cargo test --doc --locked`
- `cargo test --locked`
- `cargo build --release --locked -p wzi`
- release `wzi fmt --check` over `examples/v0.1`, `examples/v0.2`, and `examples/site`
- release `wzi check --deny-warnings` over all 17 accepted v0.1/v0.2 examples; the site
  verifier separately format-checked and warning-checked its five runnable examples and
  one intentional diagnostic fixture
- `pnpm --dir site install --frozen-lockfile`, `format:check`, `check`,
  `examples:verify`, and a production `build` with GitHub Pages origin/base settings
- `cargo test -p wizc --test docs --test links --locked` after the final documentation
  repair
- `git diff --check` and `git diff --cached --check`

All passed. The final site build staged 181 canonical documents, built 207 pages, and
validated 425 static files. The final commit left the tracked worktree clean.

Supplementary Miri boundary: nightly Miri is installed even though the pinned stable
toolchain has no Miri component. The five raw heap allocator/reuse/deferred tests passed
with `-Zmiri-ignore-leaks`; without that flag, their test assertions passed and Miri then
reported the two allocations deliberately retained by immortal interned strings. Twenty-one
portable-runtime artifact tests passed under Miri. Four high-cardinality artifact tests
pass natively but were excluded from the completed Miri command after separate CPU-bound
runs were stopped: the 100,000-image verifier property, every single-byte mutation, and
the two million-count aggregate-budget fixtures. No full Miri-suite claim is made.

## Boundary recommendation

### Enter v0.3: yes, without claiming the exit gate

The next engineering tranche may assume checked rank-1 capture/`uses` analysis, compiler
authority reporting, whole-program `wzi run --allow` narrowing, the shared query and
runtime-driver foundation, closed scalar portable bytecode, and a source-bound native
memory performance record. It must not assume capability values, scoped grants, a package
resolver or approval store, runtime/OS sandboxing, stored function effect rows, or the
outer library ring. Close the unbounded task-finalization deferred drain early in v0.3.
Evidence: `ROADMAP.md` under “v0.3: Authority + reach,” `docs/design/authority.md`, and
`docs/research/self-hosting-readiness-2026-09-01.md`.

### Start v0.4 self-hosting: no

The rehearsal is useful and passes both backends, but it is not a self-hosted compiler.
Start the real compiler only after the task-finalization memory-law gap closes, the v0.3
package/capability exit gate holds end to end, and syntax plus the memory model remain
closed for one complete version. Any accepted syntax/parsing/spelling change or ownership,
aliasing, unwind, representation, or memory-model reopening restarts that stability
interval. Evidence: `docs/research/self-hosting-readiness-2026-09-01.md` and ROADMAP's
v0.4 entry gate.

## Maintainer decision register

These are the decisions the prompts asked the maintainer or executing agent to make. A
recommendation being documented does not mean an external launch, account change, or
publication action occurred.

### Language and engineering

1. **Character surface:** do not add `Char`, character views, grapheme iteration, or a
   bulk conversion primitive without new measured/corpus evidence. One-code-point
   `String` behavior remains the law. Revisit evidence is recorded in
   `docs/spec/08-strings.md`, ADR-0057, and ADR-0089.
2. **Grouped Map insertion:** defer an entry/grouped-insert object and `inout Option`
   spelling until repeated checked-in programs justify one. Evidence: ADR-0094 and
   `generated/problems/group_anagrams.json`.
3. **User-defined abstraction:** retain the deferral of user-defined traits. If later
   evidence demands named abstraction beyond the six derived bounds, investigate
   method-free structural signature sets rather than a `trait`/`impl` object model.
   Evidence: ADR-0024 and `docs/spec/10-traits.md`.
4. **Self-hosting entry:** use v0.3 as the proving version and do not start the real v0.4
   compiler under the current stability clock. Evidence: the boundary section above.
5. **v0.3 entry:** proceed into the tranche now, but leave its end-to-end package and
   attenuated-authority exit gate explicitly open. Evidence: the boundary section above.
6. **`CONSIDERATIONS.md`:** treat it as a nonnormative recovery ledger and historical
   design-review hypotheses; accepted ADRs and the spec override it. The README now says
   this directly, and the site intentionally excludes it from canonical public staging.
7. **Version identity:** keep the private workspace at `0.0.x`; a crate release number
   names the corresponding completed language-roadmap exit gate (`0.1.0` means v0.1,
   `0.2.0` means v0.2, and so on), rather than marketing maturity or package-language
   compatibility. Never spend or renumber a milestone version before its gate; bump the
   workspace version and literal inter-crate requirements together. Evidence:
   `docs/design/tooling.md` under “Distribution.”

### First-public-launch and attention strategy

The canonical decision table is `docs/launch/README.md` under “Maintainer decision
register”; supporting evidence is linked from each row.

1. **ATTN-1:** first public launch only after the v0.3 package/attenuated-authority gate
   and every hard readiness blocker.
2. **ATTN-2:** no private teaser campaign; begin public engineering logs at Beat 1.
3. **ATTN-3:** use Hacker News only with genuine community familiarity and entirely
   human-written, human-staffed discussion.
4. **ATTN-4:** do not submit to r/ProgrammingLanguages under its current rule; reconsider
   only after a transparent moderator decision.
5. **ATTN-5:** use repository identity plus personal LinkedIn/video presence; X is
   optional, and a full branded-network suite is not recommended.
6. **ATTN-6:** no default media exclusive; offer a factual prebrief only when a matched
   editor requests time.
7. **ATTN-7:** AI does not lead positioning; disclose its role accurately and use “The
   model proposes. The compiler decides.” only where the compiler-verification contrast
   is directly relevant.
8. **ATTN-8:** submit `.wzi` to GitHub Linguist only after distributed public usage meets
   Linguist's evidence threshold.
9. **ATTN-9:** the first major follow-up story is genuine, reproducible self-hosting,
   never the current rehearsal.
10. **ATTN-10:** two consenting private technical reviewers are strongly preferred but
    are not a hard launch blocker.
11. **ATTN-11:** checksums plus the existing attestation are enough if clean-machine
    verification passes; creating a separate signing identity requires an explicit
    release-policy choice.
12. **ATTN-12:** launch with honest single-maintainer governance, private security
    reporting, Issues, and at most one durable discussion venue; add no chat without named
    moderators.
13. **ATTN-13:** Beat 3 is the capability-security proof if independently reproducible;
    otherwise use the query/compiler proof. Never combine incomplete proofs.
14. **ATTN-14:** use a factual maintainer biography and include a photo only by affirmative
    opt-in.

The priority channel order is repository/release, the maintainer's existing network,
Changelog, LWN, and InfoQ. Evidence and deliberate non-actions are in
`docs/launch/README.md`, `docs/launch/positioning.md`, `docs/launch/earned-media.md`,
`docs/launch/outlets.md`, and `docs/launch/social.md`.

### Website and external publication

1. **Publication timing:** keep the built site unpublished until the v0.3 package and
   authority exit gate plus `docs/launch/readiness.md` permit publication. Do not wait for
   real self-hosting merely to publish the first useful release.
2. **Status synchronization:** update the site-owned `/project/status/` snapshot in the
   same change as any phase transition; canonical repository docs stage automatically.
3. **Section boundary:** treat Learn, Reference, Concepts, Design, Project, and Community
   as complete repository-backed foundations. Installation, packages, release downloads,
   and deployment remain gated until those artifacts and external decisions exist; do not
   add placeholder “coming soon” product sections.
4. **Production host:** choose exactly one. Cloudflare Pages is recommended; GitHub Pages
   is the supported fallback. Do not enable two production deploys.
5. **Manual host setup:** authorize and connect the chosen host and preview builds, then
   choose the public domain, `SITE_URL`, and any `BASE_PATH`.
6. **Repository settings:** choose a public description and topics that name current
   functionality rather than desired markets, and set the repository homepage only after
   the site is public.
7. **Social assets:** rasterize the canonical artwork to a 1200×630 PNG for Open Graph
   metadata and a separate 1280×640 PNG for GitHub's repository preview; update the two
   destinations explicitly.
8. **Community venue:** decide whether GitHub Discussions will be enabled and staffed
   before adding a link. Current Community pages use Contributions and Issues only.
9. **First registry publication:** if and when publication is authorized, publish in
   dependency order (`wizrt` → `wizc` → `wizrun` → `wzi`), perform each crate's first
   crates.io publication manually, then configure crates.io Trusted Publishing for this
   repository and `release.yml`. Keep the GitHub `release` environment's required human
   approval in front of subsequent irreversible publishes; use no long-lived token.
   A manual `workflow_dispatch` is rehearsal-only and spends no version, while a tag is
   public. The unreserved crate names remain an explicitly accepted risk. No release,
   tag, registry reservation, or trust relationship was created overnight. Evidence:
   `docs/design/tooling.md` under “Distribution” and `.github/workflows/release.yml`.

Evidence: `site/README.md` under “Publication timing and remaining manual work,” plus
`docs/launch/outlets.md`, `docs/launch/press-kit.md`, and `docs/launch/readiness.md`.

## Deliberate limitations at final HEAD

- Task finalization can synchronously drain an unbounded deferred-drop queue. It is a
  conformance/latency gap and a v0.4 blocker, not a known leak or P0 correctness bug.
- Structured concurrency is VM-only; the reference tree walker refuses it explicitly.
- Capability values, package resolution/approval, scoped attenuation, OS sandboxing,
  stored function effect rows, and the outer library ring remain v0.3 work.
- Portable bytecode is a closed scalar subset, not the entire language.
- The checked rehearsal is not self-hosting.
- No public release artifacts, installable crates, deployed site, or released editor
  integration exist.
- The 2026-09-01 memory result is a five-sample, one-machine, source-bound record at
  commit `b7b248a`; its worst row is 1.492× against a 1.5× project gate. It is not a
  general “faster than Go” claim and does not prove the deferred-drop latency law.
