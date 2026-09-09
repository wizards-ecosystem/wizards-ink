# Adoption system

The other documents in this directory own launch events: what unlocks Beat 1, what may
be claimed, who gets pitched, and what gets posted. This one owns the system that runs
between beats: how a curious visitor becomes a user, how a user becomes a contributor,
how the project stays financially and operationally alive around one maintainer, and
how coding agents learn to write Wizzy at all. Nothing here authorizes public action before the
[launch-readiness gate](readiness.md) passes.

External evidence was verified on 2026-09-02 and follows the same 30-day recheck rule
as [outlets](outlets.md). Statements about other projects are mechanism studies, not
maturity comparisons.

## What growing young languages run between releases

The comparable-launch table in [earned media](earned-media.md) studies launch events.
This table studies the machinery those projects run between events, because the pattern
across the healthy ones is consistent: the maintainer's scarce hours go into the
compiler and the release post, and everything else is architected so the community can
own it.

| Project | Between-release system | Lesson for Wizzy |
| --- | --- | --- |
| Gleam | Feature-led release posts every 6 to 8 weeks on an RSS news feed ([gleam.run/news](https://gleam.run/news/)), a zero-install browser tour that was the single call to action of the v1.0 announcement ([tour announcement](https://gleam.run/news/gleams-new-interactive-language-tour/)), a community-run weekly newsletter ([Gleam Weekly](https://gleamweekly.com/)), an annual developer survey with honestly published numbers ([2024 results](https://gleam.run/news/developer-survey-2024-results/)), and roughly 300 contributors named individually at v1.0. | The release post is a small launch event. Headline the benefit, never the version number. Publish honest numbers; Gleam's "8% production use" survey result did not hurt it. |
| Zig | A curated RSS devlog of main-branch changes between infrequent releases ([devlog](https://ziglang.org/devlog/2026/)), a "Contributor Friendly" issue label with explicit warnings about unaccepted proposals ([contributing wiki](https://github.com/ziglang/zig/wiki/Contributing)), no official chat at all with community venues explicitly blessed ([community page](https://ziglang.org/community/)), and foundation financials published annually with 92% of spending paid to contributors ([2025 financials](https://ziglang.org/news/2025-financials/)). | A devlog keeps the audience warm at about an hour a week. Decentralized community surfaces remove moderation load from the maintainer. Transparency about money is itself trusted content. |
| Odin | A monthly newsletter assembled from release highlights, package news, one community interview, and the Discord showcase channel ([newsletter archive](https://odin-lang.org/categories/newsletter/)). Its strongest adoption asset is one flagship production user, JangaFX's EmberGen. | A repeatable half-day-per-month newsletter format gives contributors public credit. One real production user outweighs any curated gallery. |
| MoonBit | A salaried team runs a corporate blog, its own registry, a browser IDE, and an official awesome list. It also published a misleading "30% faster than Rust" benchmark; correctly optimized Rust was 3.2x to 3.4x faster, and the resulting takedown ([Lobsters thread](https://lobste.rs/s/vioikp/moonbit_developers_are_lying_you)) dominated its discourse. | Registry-first ecosystems need salaried seeding labor. One inflated benchmark can cost more trust than years of engineering earn; the retained-record discipline in [claims](claims.md) is the defense. |
| Elixir | Growth was carried by external owned media: the Elixir Radar weekly newsletter and Dave Thomas's book and talks, credited by the core team itself ([Dashbit retrospective](https://dashbit.co/blog/ten-years-ish-of-elixir)). | The most valuable evangelist is one credible outsider. That cannot be built, only earned and supported when it appears. |
| Vale | Big idea-driven HN launches, then development "currently on hold" at v0.2 alpha ([roadmap](https://vale.dev/roadmap)). The audience was built around ideas posts, not a usable toolchain, and there was no community engine when research interest moved. | An audience for essays is not an adoption funnel. Every audience-building artifact should terminate in something runnable. |
| Koka | Monthly releases and award-winning research, a handful of contributors, near-zero adoption ([LWN profile](https://lwn.net/Articles/1033050/)). | Technical brilliance without a funnel, venue, or ladder stays at a handful of users indefinitely. |

## The funnel

The funnel has four stages. Each stage's exit is measurable, and the
[readiness gate](readiness.md) already owns the launch-blocking parts.

### First touch, zero install

Gleam's browser tour was the sole call to action of its v1.0 post, and it reached the
Hacker News front page twice on its own. MoonBit's browser IDE runs with no server
dependency. The readiness list already marks a browser playground or hermetic container
as strongly preferred, and this evidence raises its value: the highest-leverage single
artifact a small language can ship is a first touch that requires nothing.

Until the v0.3 WebAssembly backend makes a real browser path possible, the
no-infrastructure substitute is a Ziglings-style exercise set: a repository of tiny
broken Wizzy programs the learner fixes one at a time
([Ziglings](https://codeberg.org/ziglings/exercises)). This fits Wizzy unusually well,
because the compiler's diagnostics and `wzi explain` are already designed to teach, and
the acceptance corpus culture means every exercise is a tested program. The exercise
repository is community-forkable from day one, which is the transfer surface the
cautionary examples lack. A browser playground, when it exists, must run the same
release it claims to demonstrate, per the readiness rule.

### First hour

The ten-minute path in [readiness](readiness.md) gets a visitor to the first meaningful
result. The first hour extends it in one straight line: the tour, then one complete
believable program (the CLI or service walkthrough from the
[press kit's demonstration set](press-kit.md)), then the authority demo. Do not fan the
new user out into reference material; the reference is for the second visit. Editor
setup with LSP belongs at the end of the first hour, not the start, so a broken editor
integration cannot end the evaluation before the language is seen.

### First week

The first-week user needs the package and authority workflow, the examples corpus as a
gallery of real programs, and a place to ask one question. The question destination at
Beat 1 is Issues plus at most one durable discussion venue, exactly as ATTN-12 already
decides; chat comes later, if ever, under the same decision.

### First contribution

Owned below in the contributor ladder.

## Release cadence and owned audience

- **Feature-led release posts.** After Beat 1, every release gets a short post on the
  site's own feed whose headline names a benefit or a result, never a version number.
  Gleam sustains nine such posts a year and each functions as a small news event. The
  post links the release, the changelog, and one runnable demonstration. RSS is
  mandatory; it is free distribution to the exact audience that subscribes to language
  news, and aggregators and newsletter curators read it.
- **Devlog between releases.** A low-ceremony, RSS-enabled devlog in the Zig style,
  roughly weekly and assembled from what actually landed, keeps the audience warm
  between releases for about an hour a week. Entries are engineering notes, not
  announcements, and follow the same claims discipline as everything else.
- **Newsletter: do not run one.** A maintainer-run newsletter is a standing cost with
  no transfer surface. The evidence pattern (Gleam Weekly, Elixir Radar) is that a
  community member starts one when the project deserves it. When that happens, feed
  that person material and give them credit; do not compete with them.
- **Annual survey, once there are users.** From the first year after Beat 1, run one
  short annual developer survey and publish the results with honest numbers, including
  the unflattering ones. Gleam's survey produced channel-effectiveness data, a
  prioritized feature list, and press-able facts at once.

The cadence rules in [social](social.md) govern how these items are amplified; this
section governs that they exist.

## Community architecture

ATTN-12 already decides the launch surface: Issues, a private security route, and at
most one durable discussion venue, with chat only after named moderation capacity
exists. The between-beat evidence adds two constraints:

1. **One venue, and only one, until the community outgrows it.** Every healthy small
   language runs exactly one official home (Gleam and Odin on Discord, Roc on Zulip,
   Hare on mailing lists). Zulip-style threading suits a compiler project's async,
   recoverable conversations and a solo maintainer's schedule better than presence-based
   chat; whichever is chosen, the official surface is singular and everything else is
   community-run by design, as Zig's community page states outright and as Ziggit, the
   community-run Zig forum, demonstrates.
2. **Architect every non-compiler surface to be community-ownable.** The exercise
   repository, any newsletter, any awesome list, and any showcase page should be
   forkable or transferable without the maintainer. The failure mode to avoid is
   defensive centralization; V's practice of treating criticism as bashing became a
   durable credibility story ([account](https://justinas.org/the-bizarre-world-of-v)).

## Contributor ladder

- Label a small set of scoped, test-backed starter issues before Beat 1; the readiness
  list already requires this. Keep the label maintained afterward, because an empty
  starter-issue list reads as "contributions unwelcome."
- Keep [CONTRIBUTING.md](../../CONTRIBUTING.md) clear about welcome work, decided law,
  and agreement on an approach before substantial implementation. Its opening and
  decision process own that guidance.
- Name every external contributor in the release post that ships their work. This costs
  nothing and is the most consistently reported retention mechanism in the studied
  projects.
- When sponsorship income exists, pay regular contributors before buying anything else.
  Gleam routes sponsor money to regulars; the Zig Software Foundation pays 92% of its
  budget to contributors. This is a future condition, recorded now so the first money
  has a destination policy.
- Non-code contribution is real contribution: writing about Wizzy, teaching it, and
  filing well-motivated bug reports from real programs all count and should be said to
  count.

## Ecosystem seeding

The cheapest proven seeding strategy, piggybacking a host ecosystem's registry the way
Gleam ships on Hex, is not available to Wizzy: the install-time authority diff and
approval flow are the product, so the package boundary must be Wizzy's own. That makes
the warning from the studied projects sharper, because a registry without salaried
seeding labor stays empty. Consequences:

- Keep the launch-era package surface as small as honesty allows. The v0.3 exit gate
  needs one real third-party package path that works end to end, not a populated
  registry.
- Seed the first packages personally and label them as maintainer-authored. Do not
  present the seed set as an ecosystem; Beat 4's rules in [news beats](news-beats.md)
  already forbid counting the maintainer's own work as adoption.
- Treat every real external package as a showcase event: it earns a place in the
  release post, the newsletter when one exists, and eventually the Beat 4 story.
- A curated example gallery matters mainly as newsletter fodder and social proof. One
  verifiable external project outweighs any awesome list, so spend effort on making
  external projects succeed rather than on curation.

## Funding and sustainability

This is infrastructure for surviving between beats, not a revenue plan.

- **GitHub Sponsors from day one of the public repository.** Turning it on costs
  nothing and signals the support route. Do not gate any feature or attention on it.
- **The realistic model is one corporate anchor plus individuals.** Every surviving
  solo language has one disproportionate backer: Fly.io provides about half of Gleam's
  funding, 84codes nearly all of Crystal's, and JangaFX effectively subsidizes Odin by
  employing its creator. Individual sponsors alone have not reached sustainability in
  any studied case, and Gleam's survey found 51 of 52 companies using it in production
  sponsored nothing. An anchor is earned through the project being useful to a company,
  so the actionable version is: when a company shows real usage, have a sponsorship
  conversation instead of hoping.
- **Transparency about money is content.** Publish what funding exists and what it
  pays for, in plain terms, once there is anything to report. The Zig Software
  Foundation's financial reports are among its most-shared artifacts.
- **State the bus factor honestly.** The governance answers in
  [earned media](earned-media.md) already require this; the between-beat version is
  keeping the statement current rather than aspirational.

## Agent-facing adoption

A new language in 2026 has two audiences reading its documentation, and the larger one
is not human. On the largest measured documentation-hosting dataset, coding agents grew
from 15% of docs traffic in January 2026 to 66% by July, with Claude Code and Cursor
producing about 95% of the agent share
([Mintlify traffic report](https://www.mintlify.com/blog/state-of-docs-traffic),
vendor data but directionally unambiguous). Meanwhile a language absent from training
data starts from zero: research on low-resource languages finds models cannot write
them without either pre-training-scale investment or strong inference-time context
([no-resource languages study](https://arxiv.org/abs/2606.16827)). Wizzy cannot buy
the former. It is unusually well equipped for the latter, because the compiler was
built to answer questions: typed holes, `expected_type`, `allowed_effects`, `fits`,
`wzi explain`, and the MCP surface already exist at their tested scope.

Two evidence-backed constraints frame everything below:

1. **Agents consume machine-facing docs only when linked to them.** Ahrefs' 137,000-domain
   study found agents essentially never guess at `llms.txt`; fetches follow links
   ([study](https://ahrefs.com/blog/llmstxt-study/), confirmed by
   [Vercel's measurements](https://vercel.com/academy/agent-friendly-apis/add-llms-txt)).
   Publishing the file is half the work; linking it from the README, the docs footer,
   and tool output is the other half.
2. **"AI-native" positioning without demonstrable artifacts invites hostility.**
   MoonBit led with the label and its discourse was dominated by a benchmark scandal;
   Zig's community is explicitly anti-LLM; and ATTN-7 already forbids AI-led
   positioning. The safe form of the claim is a working setup plus a published
   measurement, never an adjective.

### Actions

| Action | State and effort | Evidence strength |
| --- | --- | --- |
| Curated `llms.txt` on the site, linked from the README and docs footer, plus a full-content companion (`llms-full.txt` or per-page Markdown routes) for bulk ingestion. | Implemented in the [site's machine documentation](../../site/README.md#machine-readable-documentation), including the full-content companion. Public availability waits for Gate 2. | Strong for agent consumption when linked; zero for search. |
| Serve every docs page as clean Markdown at a stable URL. | The site build emits and validates same-route Markdown twins; promoted builds also retain immutable version snapshots ([site README](../../site/README.md#machine-readable-documentation)). | Strong: the majority of measured agent requests use machine routes, and few sites serve them, so it differentiates. |
| Ship an `AGENTS.md` in every project template `wzi new` generates, covering build, test, format, and check commands plus core idioms. | Implemented by `wzi new` ([first-project tutorial](../../site/src/content/docs/learn/first-project.md)). AGENTS.md is a Linux Foundation standard read natively by every major agent ([announcement](https://openai.com/index/agentic-ai-foundation/)); the effect measurements are small-n but positive ([AAIF benchmark](https://aaif.io/blog/measuring-agents-md-what-five-runs-show-that-one-doesn-t)). | Medium-strong. |
| Publish one single-file language primer for agents: current syntax, idioms, anti-patterns, and the commands that verify a program, sized to paste into a context window and regenerated each release. | The [portable skill](../../skills/wizzy-language/SKILL.md) includes a generated language reference. The [agent guide](../../site/src/content/docs/guides/agents.mdx) owns setup; release checks reject stale reference content. | Medium: this is what practitioners actually load; Modular ships the equivalent as installable "skills" that exist to correct stale model patterns ([Mojo skills](https://mojolang.org/docs/tools/skills/)). |
| Treat `wzi mcp` as an adoption channel, not only a demo: document the "point your agent at the Wizzy compiler" setup as a first-class guide, so an agent that has never seen Wizzy can query expected types, allowed effects, and hole fits instead of hallucinating them. | The [agent guide](../../site/src/content/docs/guides/agents.mdx) exists. The [retained rehearsal](../../evals/agents/README.md) specifies release-bound transcripts; passing those remains a release gate. After the repository is public, submit the docs to the dominant docs-MCP index ([Context7](https://context7mcp.com/)). | Medium, and it is the most Wizzy-shaped item on this list: the compiler-as-teacher loop is exactly how models overcome missing training data. |
| Publish a small eval set of Wizzy tasks and report frontier-model pass rates each release. | The [rehearsal tasks and protocol](../../evals/agents/README.md) exist; a task definition is not a measured pass rate. Publish only completed, reviewed release evidence. MoonBit's equivalent ([SWE-AGI](https://arxiv.org/abs/2602.09447)) earned research credibility precisely because low training-data presence prevents benchmark leakage. | Medium, and it is the only honest basis for ever claiming agents write Wizzy well; the [claims matrix](claims.md) gates that wording on this artifact existing. |
| Keep diagnostics agent-legible: deterministic wording and, where a diagnostic has a canonical explanation, a stable reference the agent can follow. | `wzi explain` exists; stable doc references are an engineering decision to take through the normal process, recorded here as attention-relevant, not as a roadmap requirement. | Medium: the write, compile, read, fix loop is the primary lever for low-resource languages. |
| Keep the public corpus growing under permissive licenses so future training crawls include real Wizzy. | Free and ongoing once public. | Medium, slow, compounding. |

### Sequencing

At Beat 1, the linked `llms.txt`, Markdown routes, template `AGENTS.md`, and the agent
primer should exist, because "can my assistant write this?" is now part of a first
evaluation and a day-one failure there reads like a broken install. The MCP guide
ships at Beat 1 if its transcript passes the same release-gate testing as every other
demo. The eval set and any public statement about agent writability come later, in
their own release post, with the measurement attached; that is a candidate small beat
between Beat 1 and Beat 2, and it must never lead the durable story, per ATTN-7.

## Measurement between beats

[Earned media](earned-media.md) owns launch measurement. Between beats, watch the
funnel rather than the applause:

- time to first meaningful result, from real onboarding attempts and issue reports;
- tour or exercise completion and the exact step where people stop;
- agent share of docs traffic and fetches of the machine-facing routes;
- eval pass rates per release, once the eval set exists;
- external packages, projects, and contributors, counted honestly;
- sponsor coverage relative to maintenance cost; and
- the recurring questions that indicate a docs or design gap.

The same rules apply as everywhere else: stars, impressions, and follower counts are
descriptive only, and no metric justifies a claim the [claims matrix](claims.md) does
not already permit.

## Ownership and refresh

This document follows the ownership rule in the [launch README](README.md):
[STATUS.md](../../STATUS.md) owns implementation state, the
[roadmap](../../ROADMAP.md) owns accepted work, and this directory owns attention and
adoption practice. The maintainer revisits this document at every beat and at least every six
months between beats, because the agent-facing landscape in particular is moving
quickly enough that a year-old practice list is stale.
