# Wizzy launch strategy

This directory is the execution playbook for earning technically credible attention
when Wizzy is ready to become public. It is not a launch announcement. It does not
authorize publishing the repository, contacting anyone, or claiming roadmap work as
complete.

Status-sensitive statements here were checked against the private repository on
2026-09-04. [ROADMAP.md](../../ROADMAP.md#program-map) remains the engineering source of
truth. The public-documentation pass must refresh HEAD-sensitive facts before
publication, and the release owner must repeat the checks in
[launch readiness](readiness.md) at the candidate release SHA.

## Executive recommendation

1. **Core story.** The thesis is owned by [docs/vision.md](../vision.md) and copied
   byte for byte into the README and [positioning](positioning.md); no launch document
   restates it. The strongest differentiator is the connected authority story, not a
   collage of favorite features from other languages. The durable design line is
   **Simple source. Sophisticated compiler.**
2. **First public launch.** Do not launch at the current private pre-release state.
   Target [Gate 2](readiness.md#gate-2-public-preview), which follows Gate 1 (the
   Foundation and Bootstrap Baseline) and the v0.4 self-hosting fixed point. Call the
   release whatever version engineering warrants; the gate, not the number, triggers
   launch eligibility.
3. **Hard blockers.** Close known soundness issues; complete the end-to-end package and
   runtime-authority path; reach the A, B, C fixed point; ship reproducible, checksummed
   and attested artifacts; document supported and unsupported platforms; publish
   runnable examples, a credible website, a security model, license, governance,
   conduct and contribution paths; rehearse a clean install; and pass the full
   cross-platform release gate. The complete list is under
   [Gate 2](readiness.md#gate-2-public-preview).
4. **Five priority channels.** They are: (1) the repository and release page as the proof
   surface, (2) the author's personal technical network, (3) Changelog as the first
   editorial submission, (4) LWN for a matched technical proof, and (5) InfoQ for a
   later practitioner article. Hacker News sits outside the five and is conditional:
   Show HN is valuable only if the author is already a genuine community participant
   and writes every HN submission and reply personally. Channel constraints and exact
   routes are in
   [outlets and communities](outlets.md).
5. **Social timing.** Begin public social activity only when the repository is public
   and the Beat 1 candidate can be installed and run. The first post is a short personal
   demonstration of the authority path with exact release and reproduction links, not
   a countdown or teaser. Use LinkedIn plus one long-form video home; treat X as
   optional distribution. See [social strategy](social.md).
6. **First follow-up beat.** Self-hosting ships inside Beat 1; Beat 2 is the first
   public compatibility transition, a named language-level change executed with
   `wzi fix` and a rehearsed migration. Until Beat 1, the checked-in bootstrap
   rehearsal is evidence of preparation, not self-hosting.
7. **Credibility risks.** The largest risks are overstating capability isolation before
   Gate 1 holds, implying formal proof where laws are only specified or tested,
   generalizing a seven-row Windows benchmark, implying deterministic scheduling is a
   language guarantee, calling the rehearsal self-hosting, and making AI authorship the
   story. The [claims matrix](claims.md) defines safe wording.
8. **Deliberate non-actions.** Do not make the repository public yet; do not solicit
   votes, stars, or testimonials; do not buy attention; do not pitch mainstream press;
   do not open a branded account on every network; do not seek GitHub Linguist
   recognition before organic eligibility; do not pitch r/ProgrammingLanguages while
   its current rule rejects LLM-reliant projects; and do not submit AI-written or
   AI-edited prose to Hacker News.
9. **Between beats.** Launch events do not create adoption on their own. After Beat 1
   the project runs the [adoption system](adoption.md): feature-led release posts on a
   steady cadence, a zero-install first touch, one community venue, a contributor
   ladder, honest funding transparency, and the agent-enablement set that gives coding
   assistants a working path into a language absent from their training data.

## Shared timing map

| Milestone | Attention work | Public action |
| --- | --- | --- |
| Private pre-baseline (M0 to M2) | Build the site, docs, evaluation kit, demo script, release process, and genuine community familiarity. Recheck claims after every gate. | None. No teaser campaign. |
| Gate 1 held (M3) | Retain the baseline gate record and the completed private-review evidence. Durable first-party development is eligible to begin; the owner sequences the production compiler afterward. | None. The baseline is internal. |
| Fixed point held (M4) | Retain the A, B, C artifacts and logs. Rehearse the language-level machinery on the self-hosted compiler. | None. Do not relabel the rehearsal and do not pre-announce the compiler. |
| Gate 2 candidate (M5) | Run the readiness gate at one immutable release SHA. Publish repository, artifacts, docs, website, security limitations, runnable authority demo, and the self-hosted compiler together. | Beat 1: personal launch post, appropriate community submissions, Changelog submission. Conditional Show HN. |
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
- [Website operations](site-operations.md) records the staged Cloudflare/GitHub state and
  owns launch completion, rollback, and exact cleanup procedures.
- [Earned media](earned-media.md) defines the campaign, HN plan, press conduct,
  comparable-launch lessons, GitHub preparation, and evaluation sequence.
- [Outlets and communities](outlets.md) ranks destinations and records current routes,
  restrictions, sources, and verification dates.
- [Social strategy](social.md) assigns channels, cadence, formats, effort, and timing
  to one maintainer.
- [News beats](news-beats.md) preserves five distinct reasons to return to the story.
- [Claims matrix](claims.md) maps possible language to evidence, caveats, and surfaces.
- [Press-kit specification](press-kit.md) lists the exact verification package to
  assemble at a candidate SHA.
- [Adoption system](adoption.md) owns the machinery between beats: the onboarding
  funnel, release cadence and owned audience, community architecture, contributor
  ladder, ecosystem seeding, funding, and agent-facing enablement.

## Ownership and refresh rule

The engineering roadmap owns feature state, gates, and phase order. This directory owns
launch eligibility, messaging constraints, and outreach evidence. When the roadmap marks
Gate 1, the fixed point, Gate 2, a public language-level transition, a retained technical
proof, or external adoption as held, the release owner updates the corresponding news
beat and claims rows in the same change. Before any public action, that owner also
re-verifies community rules and submission routes whose verification date is older than
30 days.

## Maintainer decisions

The strategy makes the following recommendations. They remain explicit decisions for
the maintainer rather than hidden assumptions:

| ID | Decision | Recommendation | Evidence |
| --- | --- | --- | --- |
| ATTN-1 | What unlocks the first public launch? | Gate 2, which follows Gate 1 and the v0.4 fixed point, plus every hard blocker listed under it. | [Readiness rationale](readiness.md#timing-decision), [Gate 2](readiness.md#gate-2-public-preview), and [roadmap](../../ROADMAP.md#program-map) |
| ATTN-2 | Should Wizzy build in public before then? | No teaser track while the repository is private. Prepare quietly and begin public engineering logs at Beat 1. | [Social timing](social.md#timing) |
| ATTN-3 | Is Hacker News a launch target? | Conditional only. Use it if the author has genuine community familiarity and can personally write and staff the discussion. | [HN plan](earned-media.md#hacker-news) and [current rules](outlets.md#conditional-community-routes) |
| ATTN-4 | Is r/ProgrammingLanguages a launch target? | No under its current LLM-project rule. Do not evade the rule. Reconsider only after a transparent moderator decision. | [Community matrix](outlets.md#conditional-community-routes) |
| ATTN-5 | Which public identities should exist? | Repository identity plus the author's personal LinkedIn and video presence. No full branded-network suite at launch; X is optional. | [Channel assignments](social.md#channel-assignments) |
| ATTN-6 | Should media receive an exclusive? | No default exclusive. Offer a short factual pre-brief to one technically matched editor only when they request reporting time. | [Press conduct](earned-media.md#press-and-editorial-conduct) |
| ATTN-7 | Should AI involvement lead the story? | No. Disclose it accurately when relevant, use the compiler-verification hook sparingly, and keep the permanent use-case story unchanged. | [Positioning](positioning.md#ai-is-an-amplifier) and [claims](claims.md) |
| ATTN-8 | When should `.wzi` enter GitHub Linguist? | Only after public, distributed usage meets Linguist's documented evidence threshold. | [GitHub plan](earned-media.md#github) |
| ATTN-9 | What is the first follow-up headline? | The first public compatibility transition: a named language level moved with `wzi fix` and a rehearsed migration. | [Beat 2](news-beats.md#beat-2-the-first-public-compatibility-transition) |
| ATTN-10 | Is private external review required before Beat 1? | Gate 1 requires external private reviewers to complete install and use tasks without maintainer rescue. Repeating the authority demo with two consenting readers on the preview candidate is strongly preferred. | [Gate 1 crucibles](readiness.md#crucibles) and [preview rehearsal](readiness.md#strongly-preferred-before-beat-1) |
| ATTN-11 | What authenticates Beat 1 artifacts? | Checksums plus the existing release attestation are acceptable if clean-machine verification passes. Add a separate signing identity only through an explicit release-policy decision; do not claim signatures that do not exist. | [Release gate](readiness.md#installation-releases-and-platforms) |
| ATTN-12 | What community and governance surface launches? | Publish the real single-maintainer decision process, a private security-report route, issues, and at most one durable discussion venue. Do not open chat until named moderation capacity exists. | [Contributor readiness](readiness.md#contributor-and-community-readiness) |
| ATTN-13 | Which result becomes Beat 3? | Prefer a capability-security result if its model and independent reproduction are ready; otherwise choose the query-compiler result. Never announce a mixed or incomplete proof package. | [Beat 3](news-beats.md#beat-3-technical-proof) |
| ATTN-14 | Does the press kit use personal attribution or a photo? | Use a factual maintainer biography. A photo is optional and included only with the maintainer's affirmative choice. | [Media assets](press-kit.md#media-assets) |
| ATTN-15 | What runs between beats? | The adoption system: feature-led release posts on a steady cadence, an RSS devlog, one community venue, a maintained contributor ladder, and honest annual numbers. | [Adoption system](adoption.md) |
| ATTN-16 | What is the zero-install first touch if the browser playground is not ready at Beat 1? | A tested broken-program exercise repository in the Ziglings style. The playground remains strongly preferred and must run the release it claims to demonstrate. | [Funnel](adoption.md#the-funnel) |
| ATTN-17 | What agent enablement ships at Beat 1? | The linked `llms.txt`, Markdown doc routes, template `AGENTS.md`, and the agent primer; the MCP guide ships only if its transcript passes the release gate. | [Agent-facing adoption](adoption.md#agent-facing-adoption) |
| ATTN-18 | May Wizzy claim that coding agents write it well? | Only with a published eval set and per-release pass rates, as a supporting story in its own later post. Never "AI-native" positioning. | [Claims](claims.md) and [sequencing](adoption.md#sequencing) |
| ATTN-19 | What funding surface exists at launch? | GitHub Sponsors from the first public day, plain-terms funding transparency, and a corporate anchor treated as an earned goal, not a claim. | [Funding](adoption.md#funding-and-sustainability) |
| ATTN-20 | How is AI assistance disclosed? | One maintainer-written disclosure statement repeated on every public surface, a published accountability rule, a pre-publication audit of history and docs for unbacked claims, and provenance published only after review. | [Disclosure practice](earned-media.md#ai-provenance-disclosure) |
