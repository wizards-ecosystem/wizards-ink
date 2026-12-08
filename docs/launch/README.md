# Wizzy launch strategy

This directory holds the rules for earning technically credible attention when Wizzy is
ready to become public: positioning, claims, readiness and site operations. It is not a
launch announcement. It does not authorize contacting anyone or claiming roadmap work as
complete; [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md) governs publishing the repository. The six execution playbooks (adoption, earned media,
news beats, outlets, press kit and social) are plans, not claims, and the maintainer keeps
them in the project's private record; a name below without a link refers to one of them.

Status-sensitive statements here were checked against the repository on
2026-11-01. [STATUS.md](../../STATUS.md) owns implementation state and
[ROADMAP.md](../../ROADMAP.md#program-map) owns sequence and acceptance. The
public-documentation pass must refresh HEAD-sensitive facts before
publication, and the release owner must repeat the checks in
[launch readiness](readiness.md) at the candidate release SHA.

## Launch approach

Lead with the connected authority model and a runnable demonstration. The thesis belongs
to [vision.md](../vision.md); [positioning](positioning.md) owns public vocabulary and
[claims.md](claims.md) limits every claim to its retained evidence.

The repository is public once the checklist of [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md) holds. The first release follows
[Gate 2](readiness.md#gate-2-public-preview), after the Foundation and Bootstrap Baseline and
the self-hosting fixed point: at that gate, publish the verified artifacts, documentation, and
demonstration together. Version numbers alone do not establish readiness. Public attention then follows beats, each one an
externally verifiable event; news beats names five, starting with Beat 1
at Gate 2.

The [maintainer decisions](#maintainer-decisions) below record channel, timing, disclosure,
and funding recommendations with their evidence. Between announcements, follow the
adoption plan for onboarding, releases, and contributor support. These are
plans; they authorize no publication or outreach.

## Shared timing map

| Milestone | Attention work | Public action |
| --- | --- | --- |
| Pre-baseline (M0 to M2) | Build the site, docs, evaluation kit, demo script, release process, and genuine community familiarity. Recheck claims after every gate. | None. No teaser campaign. |
| Gate 1 held (M3) | Retain the baseline gate record and the completed private-review evidence. Durable first-party development is eligible to begin; the owner sequences the production compiler afterward. | None. The baseline is internal. |
| Fixed point held (M4) | Retain the A, B, C artifacts and logs. Rehearse the language-level machinery on the self-hosted compiler. | None. Do not relabel the rehearsal and do not pre-announce the compiler. |
| Gate 2 candidate (M5) | Run the readiness gate at one immutable release SHA. Publish artifacts, docs, website, security limitations, runnable authority demo, and the self-hosted compiler together. | Beat 1: personal launch post, appropriate community submissions, Changelog submission. Conditional Show HN. |
| Stabilization | Fix onboarding friction, publish measured build notes, answer technical questions, and collect only real usage evidence. | Follow up where discussion already exists. No repetitive reposting. |
| First public language-level transition | A named language level, `wzi fix` migrations, targeted errors, and the two-level compatibility matrix, rehearsed before publication. | Beat 2. |
| Reproducible technical result | A security, compiler, or performance result with retained inputs, environment, raw record, and limitations. | Beat 3, aimed at technical outlets and talks. |
| External ecosystem | Independent packages, contributors, and non-demo projects can be named and verified. | Beat 4. GitHub ReadME nomination becomes plausible. |
| Broader evidence | Adoption or research establishes a story beyond one repository. | Beat 5 and only then broader industry press. |

## Documents

- [Positioning](positioning.md) is the canonical story and vocabulary used by the
  later README, website, launch copy, talks, and social posts.
- [Launch readiness](readiness.md) owns the three gates and the roadmap
  synchronization rule.
- [Website operations](site-operations.md) owns launch completion, rollback, and take-down
  procedures.
- [Claims matrix](claims.md) maps possible language to evidence, caveats, and surfaces.

## Ownership and refresh rule

[STATUS.md](../../STATUS.md) owns implementation state; the roadmap owns sequence and
acceptance. This directory owns launch eligibility, messaging constraints, and outreach
evidence. When the roadmap marks
Gate 1, the fixed point, Gate 2, a public language-level transition, a retained technical
result, or external adoption as held, the release owner updates the corresponding news
beat and claims rows in the same change. Before any public action, that owner also
re-verifies community rules and submission routes whose verification date is older than
30 days.

## Maintainer decisions

The strategy makes the following recommendations. They remain explicit decisions for
the maintainer rather than hidden assumptions:

| ID | Decision | Recommendation | Evidence |
| --- | --- | --- | --- |
| ATTN-1 | What unlocks the first public launch? | Gate 2, which follows Gate 1 and the v0.4 fixed point, plus every hard blocker listed under it. Repository visibility needs only the checklist of [ADR-0235](../decisions/0235-the-repository-goes-public-when-a-checklist-holds-and-work-lands-on-main-continuously.md). | [Readiness rationale](readiness.md#timing-decision), [Gate 2](readiness.md#gate-2-public-preview), and [roadmap](../../ROADMAP.md#program-map) |
| ATTN-2 | Should Wizzy build in public before then? | No teaser track. The repository is public once the checklist holds, but public engineering logs begin at Beat 1. | Social timing |
| ATTN-3 | Is Hacker News a launch target? | Conditional only. Use it if the author has genuine community familiarity and can personally write and staff the discussion. | HN plan and current rules |
| ATTN-4 | Is r/ProgrammingLanguages a launch target? | No under its current LLM-project rule. Do not evade the rule. Reconsider only after a transparent moderator decision. | Community matrix |
| ATTN-5 | Which public identities should exist? | Repository identity plus the author's personal LinkedIn and video presence. No full branded-network suite at launch; X is optional. | Channel assignments |
| ATTN-6 | Should media receive an exclusive? | No default exclusive. Offer a short factual pre-brief to one technically matched editor only when they request reporting time. | Press conduct |
| ATTN-7 | Should AI involvement lead the story? | No. Disclose it accurately when relevant, use the compiler-verification hook sparingly, and keep the permanent use-case story unchanged. | [Positioning](positioning.md#ai-is-an-amplifier) and [claims](claims.md) |
| ATTN-8 | When should `.wzi` enter GitHub Linguist? | Only after public, distributed usage meets Linguist's documented evidence threshold. | GitHub plan |
| ATTN-9 | What is the first follow-up headline? | The first public compatibility transition: a named language level moved with `wzi fix` and a rehearsed migration. | Beat 2 |
| ATTN-10 | Is private external review required before Beat 1? | No. The project has no outside reviewers ([ADR-0218](../decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)). Gate 1 requires fresh agents on clean environments to complete install and use tasks without maintainer rescue. Repeating installation and the authority demo with two fresh agents on the preview candidate is strongly preferred. Neither shows that people can install or learn Wizzy. | [Gate 1 crucibles](readiness.md#crucibles) and [preview rehearsal](readiness.md#strongly-preferred-before-beat-1) |
| ATTN-11 | What authenticates Beat 1 artifacts? | Checksums plus the existing release attestation are acceptable if clean-machine verification passes. Add a separate signing identity only through an explicit release-policy decision; do not claim signatures that do not exist. | [Release gate](readiness.md#installation-releases-and-platforms) |
| ATTN-12 | What community and governance surface launches? | Publish the real single-maintainer decision process, a private security-report route, issues, and at most one durable discussion venue. Do not open chat until named moderation capacity exists. | [Contributor readiness](readiness.md#contributor-and-community-readiness) |
| ATTN-13 | Which result becomes Beat 3? | Prefer a capability-security result if its model and independent reproduction are ready; otherwise choose the query-compiler result. Never announce a mixed or incomplete result package. | Beat 3 |
| ATTN-14 | Does the press kit use personal attribution or a photo? | Use a factual maintainer biography. A photo is optional and included only with the maintainer's affirmative choice. | Media assets |
| ATTN-15 | What runs between beats? | The adoption system: feature-led release posts on a steady cadence, an RSS devlog, one community venue, a maintained contributor ladder, and honest annual numbers. | Adoption system |
| ATTN-16 | What is the zero-install first touch if the browser playground is not ready at Beat 1? | A tested broken-program exercise repository in the Ziglings style. The playground remains strongly preferred and must run the release it claims to demonstrate. | Funnel |
| ATTN-17 | What agent enablement ships at Beat 1? | The linked `llms.txt`, Markdown doc routes, template `AGENTS.md`, and the agent primer; the MCP guide ships only if its transcript passes the release gate. | Agent-facing adoption |
| ATTN-18 | May Wizzy claim that coding agents write it well? | Only with a published eval set and per-release pass rates, as a supporting story in its own later post. Never "AI-native" positioning. | [Claims](claims.md) and sequencing |
| ATTN-19 | What funding surface exists at launch? | GitHub Sponsors from the first public day, plain-terms funding transparency, and a corporate anchor treated as an earned goal, not a claim. | Funding |
| ATTN-20 | How is AI assistance disclosed? | One maintainer-written disclosure statement repeated on every public surface, a published accountability rule, a pre-publication audit of history and docs for unbacked claims, and provenance published only after review. | Disclosure practice |
