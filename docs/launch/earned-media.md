# Earned-media strategy

The campaign is an evaluation sequence, not an announcement blast. Public evidence comes
first; community discussion and editorial attention are consequences of a result that
other people can test.

## Campaign shape

### Before Beat 1

1. Complete the [launch-readiness gate](readiness.md) at an immutable candidate SHA.
2. Assemble the [evaluation package](press-kit.md). As a strongly preferred rehearsal,
   have two consenting, technically capable readers attempt it without maintainer help.
3. Prepare the repository, release artifacts, website, demo transcript, corrections
   route, moderation plan, and known-limitations page, but publish none of them early.
4. Establish genuine participation in any community the author already uses. Do not
   create an account merely to submit Wizzy.
5. Recheck every target's rules and current editorial role. Select at most one fitting
   contact per publication.
6. Reserve release day plus 72 hours for installation failures, security reports,
   discussion, and corrections.

### Beat 1 release sequence

1. Publish the tagged repository, immutable artifacts, website, docs, security policy,
   limitations and runnable demo as one coherent release.
2. Run the published install and authority demo on clean supported machines again.
3. Publish the author's personal technical explanation with exact reproduction links.
4. Submit one concise Changelog item. Make conditional community submissions only when
   their eligibility and authorship rules pass.
5. Send at most one or two individually matched editorial notes. A note contains the
   event, why that publication's audience might care, three proof links, the sharpest
   limitation, and maintainer availability. It does not attach a giant press release.
6. Answer questions where they arise. Correct the primary evidence before arguing with
   a reader. Link a fix or issue when the answer is not yet known.

### After the initial discussion

- Ship onboarding fixes quickly and document them in normal release notes.
- Publish one engineering follow-up only when it adds evidence, such as an authority
  bypass test, platform record, or design tradeoff.
- Do not repost the same announcement across adjacent communities.
- Record which questions recurred. Use them to improve the FAQ and the next technical
  article.
- Stop launch activity after a week. Return for a distinct [news beat](news-beats.md),
  not a manufactured anniversary.

## Comparable launches and applicable lessons

These are mechanism studies, not claims that Wizzy has comparable maturity, backing or
reach. Sources were checked on 2026-09-01.

| Project | What created attention | Lesson for Wizzy | Trap to avoid |
| --- | --- | --- | --- |
| Mojo | Modular's [2023 launch retrospective](https://www.modular.com/blog/mojo-its-finally-here) describes a browser playground, a focused AI and hardware use case, 120,000 signups, then a local SDK. Its [2026 Mojo 1.0 release](https://www.modular.com/blog/modular-26-5-mojo-1-0-is-here) created a later stability event. | Immediate trial and a specific workload convert curiosity. Preserve stability as a later promise rather than pretending the first public release is 1.0. | Broad performance and language-replacement claims invite scrutiny that a young toolchain cannot settle. Wizzy has neither Modular's resources nor its distribution. |
| Gleam | [Gleam 1.0](https://gleam.run/news/gleam-version-1/) followed years of public releases, package infrastructure and community work, then made predictability and stability the news. | A calm, coherent language plus excellent tools can compound. Release cadence and community trust are part of the product. | Treating a version number as news without the accumulated ecosystem beneath it. |
| MoonBit | Its [core open-source announcement](https://www.moonbitlang.com/blog/moonbitlang-core-opensource) followed a cloud IDE, compiler, build system, package manager and docs; the [project history](https://www.moonbitlang.com/about-us) shows coordinated toolchain delivery. | Ship the evaluation path, package story and docs together. A compiler repository alone is not a usable language launch. | Comparing reach or polish to a funded team, or open-sourcing before the local path works. |
| Zig | Zig's [0.10 release notes](https://ziglang.org/download/0.10.0/release-notes.html) made self-hosting a concrete event, while its current [release expectations](https://ziglang.org/news/what-to-expect-from-release-month/) state plainly that it is not yet 1.0. | Honest phase boundaries build trust. Make the retained self-hosting fixed point part of Beat 1; preserve the public compatibility transition as Beat 2 without rushing 1.0. | Calling a generated rehearsal self-hosting or promising stability the implementation cannot maintain. |
| Roc | [Roc's official site](https://www.roc-lang.org/) makes examples and a browser compiler immediately available and ties the language to a distinct platform/application model. | A no-install path plus one coherent architectural idea helps people understand a new language quickly. | A playground that executes a special build or supports less than the copy implies. |
| Koka | [Koka's site](https://koka-lang.github.io/) grounds the effect-language story in papers, releases and explicit non-production limitations. | Prior art must be named. A future effect/authority technical article needs research-quality definitions and evidence. | Claiming novelty for effects or confusing academic maturity with production maturity. |
| Verse | Epic introduced Verse through [a technical language talk](https://www.youtube.com/watch?v=5prkKOIilJg) and an immediate [UEFN product context](https://dev.epicgames.com/documentation/en-us/fortnite/verse). | A real use context is more powerful than a generic language pitch. Wizzy's Beat 1 demos should be believable systems tasks. | Expecting a standalone language repository to reproduce a platform owner's distribution. |
| Fil-C | [Fil-C](https://fil-c.org/) supports a strong C-safety claim with [documented mechanics](https://fil-c.org/how) and compatibility demonstrations against substantial software. | Bold safety stories require hard compatibility, adversarial and performance proof packages. | Publishing the slogan before independent users can reproduce the supporting programs. |
| Vale | [Vale's site](https://vale.dev/) combines an alpha label with ambitious future safety language. | Keep future work visibly future and make current limitations easier to find than aspirations. | Letting readers mistake roadmap copy for released guarantees. |
| Austral | [Austral's repository](https://github.com/austral/austral) is clear prior art for linear types and capability-based security. | Cite capability and linearity predecessors; argue for Wizzy's integration and ergonomics, not invention. | "First capability-safe systems language" or similar wording. |
| Odin | [Odin's release history](https://github.com/odin-lang/Odin/releases) shows recurring development builds and binaries rather than dependence on one launch event. | Useful releases and real users create more durable attention than a splash. | Spending every interesting feature in Beat 1 or going silent afterward. |
| Cangjie | InfoQ's [2026 coverage](https://www.infoq.com/news/2026/05/cangjie-open-source-language/) followed a coordinated open-source language and toolchain event backed by a large organization. | A complete release, specification and institutional context can be news. Wizzy must offer evidence proportionate to a solo project. | Treating a large-vendor launch as a traffic forecast for Wizzy. |
| Vine | [Vine's runnable documentation](https://vine.dev/docs/) gives an experimental language one singular technical idea, interaction nets, that readers can inspect. | Experimental work earns attention when its central mechanism is concrete and runnable. | A feature catalogue without a memorable proof. |
| jank | The [jank build log](https://jank-lang.org/blog/2024-10-14-llvm-ir/) exemplifies repeated deep technical writing tied to an existing language community and talks. | Long-lived engineering logs can earn a later audience once the repository is public. | Calling private teaser posts "build in public" or posting routine progress as news. |

Mojo, Gleam and MoonBit show that trial friction and toolchain completeness matter.
Zig shows that self-hosting and stability require distinct evidence. Koka and
Austral make unsupported novelty claims especially dangerous. Fil-C shows the standard
of proof expected for a safety headline. Across the set, the transferable pattern is a
specific use context, runnable evidence, candid maturity, and repeated real milestones.

## Hacker News

### Eligibility and linked page

Use Show HN only if the current rules in [outlets.md](outlets.md#hacker-news-and-show-hn)
pass. The launch author writes all HN text and replies without generated or AI-edited
language. The linked page should open with one sentence, a 60-second code and command
example, install or browser-run options, exact version, source link, limitations, and
architecture. It must work without signup. A local path should take at most five minutes
to install and ten minutes to the authority-denial result.

Good title structure: `Show HN: Wizzy, an evidence-bound language with enforced package
authority`, the candidate [positioning](positioning.md#headline-candidates) carries. Recheck that "enforced" reflects the actual launch operation; use
"compiler-reported" if that is more exact. Do not use superlatives, emojis, benchmark bait,
"AI-built," or a comparison list.

### Staffing

The author should be available for the full discussion and the following day. Answer
the strongest version of a question, state uncertainty, link evidence, and file issues
for newly discovered problems. Never mention voting, ask another audience to visit the
thread, feed prepared replies through an assistant, or become defensive about blunt
feedback.

### Likely questions and honest answer outlines

These are factual outlines only. Because current HN rules prohibit generated or
AI-edited discussion text, the author must write fresh answers in their own words.

**Why another language?**

The project tests whether value semantics, structured concurrency, inferred effects and
package authority can form one small systems-language surface. Point to the end-to-end
demo. Admit that an experimental language has a large ecosystem and trust deficit, and
that existing languages remain the responsible default for most production work.

**Why not Rust?**

Rust provides a mature ecosystem, strong memory safety and explicit low-level control.
Wizzy chooses a different tradeoff: value-oriented source without lifetime syntax and
compiler-visible effects/authority. Do not claim it replaces Rust or matches its audit,
interop, tooling, performance breadth, or production history.

**Why not Go?**

Go is mature, direct and operationally proven. Wizzy explores stricter scoped task
lifetime, resource linearity and compiler-derived authority. State the costs: smaller
ecosystem, less implementation maturity, more static semantics, and no broad production
record.

**Why not Koka, Austral, Effekt, Vale, Pony, or another research language?**

Credit the mechanism each project pioneered. Explain that Wizzy's hypothesis is about
their integration into readable userland systems work and a package/runtime authority
chain. Offer the prior-art links. Do not claim the components are new.

**Why AI? Was this vibe coded?**

Disclose the actual development process directly. Explain that AI is neither the reason
for the language nor evidence of quality. The repository's decisions, tests, retained
records and human review are the evidence. Invite inspection of specific code and known
limitations. Never imply that compiler acceptance makes model output correct.

**Is anything novel?**

Say that the project does not currently make a first-ever claim. The potentially useful
contribution is the end-to-end composition of inferred program authority, package
approval and runtime attenuation with a small source surface. Cite predecessors and ask
for missing prior art.

**Are the benchmarks credible?**

Lead with the limitations: seven purpose-built memory workloads, five samples per record,
one machine per record, paired Go programs, and source-bound schema-3 records whose ratios
are stated once in [RESULTS.md](../../benchmarks/memory/RESULTS.md) and quoted with their
caveat in the [claims matrix](claims.md). At `80cf76c`, the latest retained revision, the
project's gate is not held on the reference machine. Link raw JSON, both sources, runner,
environment and every row. A record measures the project's gate on one machine, not general
superiority.

**Is the language sound or formally verified?**

No blanket proof is claimed. Explain which laws are specified, which behaviors have
adversarial and differential tests, and which obligations are not yet `specified`,
`argued`, `mechanized` or independently audited. Link the foundation matrix and current
soundness issue list.

**Is it self-hosted?**

Use [STATUS.md](../../STATUS.md) for the current answer. Before the fixed point, call
`generated/selfhost/` a toy-compiler rehearsal. At Beat 1, link the retained A, B, C
artifacts and explain which compiler and runtime parts each stage builds.

**What about governance and bus factor?**

State the actual maintainer count, decision process, contribution path, funding if any,
and continuity limits. Do not invent a community or succession plan. Explain how ADRs,
reproducible releases and a Rust stage 0 reduce knowledge concentration without
eliminating maintainer risk.

**Can a package escape the authority boundary?**

Describe only the adapters and effect categories exercised by the release. Distinguish
language authority from OS sandboxing, explain unknown/top behavior, FFI and host escape
boundaries, and link permit/deny/bypass tests. If a class is not enforced, say so.

## AI-provenance disclosure

How AI assistance is disclosed is a launch-defining decision, not a FAQ entry. The
2025 and 2026 record is consistent about what works. Cloudflare's OAuth library
disclosed AI authorship in its README's first lines, published the prompts in commit
history, named the human review, and its author answered every criticism personally;
it survived intense scrutiny and even real CVEs
([repository](https://github.com/cloudflare/workers-oauth-provider),
[discussion](https://news.ycombinator.com/item?id=44159166)). A Rust XML library that
disclosed "agent-made" in its launch title but not in its registry README had the gap
itself become the story, and recovered only by shipping the fuzzing evidence skeptics
demanded ([thread](https://news.ycombinator.com/item?id=47201816)). An agent-loop
language project whose commit messages claimed work the commits did not contain was
audited within hours and the hallucinated history was treated as dishonesty
([Lobsters audit](https://lobste.rs/s/ydgmi6/i_ran_claude_loop_for_three_months_it)).
Sources verified 2026-09-02.

The practice that follows, binding for Beat 1 and after:

1. **One disclosure statement, written by the maintainer, repeated on every surface.**
   A short human-written paragraph states what AI did, what the human did, and how
   review works. The same substance appears in the README, the site, the press kit,
   and any package registry page. Partial disclosure on one surface but not another
   reads as concealment.
2. **A published accountability rule.** The form that both optimists and skeptics
   accepted across the record is Simon Willison's: nothing ships that the author could
   not explain to another engineer
   ([source](https://simonw.substack.com/p/not-all-ai-assisted-programming-is)). Wizzy's
   version can be stated from existing practice: AI drafts; the maintainer reviews
   against the spec and ADRs; the gates, corpus, and retained records decide.
3. **The ADR trail and acceptance corpus are the answer to "no human has a mental
   model," so put them on stage.** Provenance, named review, and adversarial evidence
   are exactly what skeptical threads demand. The launch post links the decision index
   and the corpus policy directly rather than asserting review happened.
4. **Audit the history before publishing it.** Commit messages, docs, and README lines
   must not contain claims the code cannot back, because third parties will diff them.
   Publish only what has been reviewed.
5. **Ship the adversarial evidence skeptics demand from AI-heavy projects:** fuzzing
   or adversarial parser behavior, malformed-input handling, and honest baseline
   numbers. When a thread demands a specific missing test, the correct response is to
   add it publicly and quickly.
6. **Expect elevated scrutiny and treat the first hostile bug report as the launch
   continuing, not failing.** The security route, disclosure policy, and fast candid
   fixes are prepared in [readiness](readiness.md) before the announcement.
7. **Every launch-surface sentence is written or rewritten by the maintainer before it
   is posted**, per the HN rule; nothing is published as generated, and the launch
   surfaces should not pattern-match to generated defaults in prose or design.

This section owns the disclosure practice;
[positioning](positioning.md#ai-is-an-amplifier) owns the story boundary, and ATTN-7
still holds: AI never leads.

## Press and editorial conduct

### Pitch structure

Use fewer than 180 words:

1. one factual subject line naming the event;
2. why this editor's current audience might care;
3. what can be run now, with release and demo links;
4. the strongest supporting record;
5. the most important limitation; and
6. an offer to answer questions or provide a short factual pre-brief.

Do not attach a press release unless requested. Never paste the same note to multiple
reporters at one publication. Never infer personal addresses; [outlets.md](outlets.md)
contains only published routes.

### Pre-briefs, embargoes and exclusivity

Default to launch-first, public-source pitching. A private pre-brief is justified when a
specific editor confirms interest and needs time to test the candidate. Give every
briefed reporter the same exact release SHA, limitations and planned public time. An
embargo is a mutual agreement, not a label placed on an unsolicited email.

Do not offer exclusivity by default. It narrows technically useful review and is not
needed for a new open-source repository. If an outlet's contributed-article rules, such
as InfoQ's, require a defined exclusivity window, the maintainer explicitly accepts it
before submission and does not syndicate the article during that period.

### Ethical constraints

- no mass mail, fake urgency, inflated user counts, anonymous praise, or claimed demand;
- no payment for editorial coverage and no sponsorship presented as earned attention;
- no hidden AI generation where an outlet requires human authorship or disclosure;
- no embargo breach, private reviewer quotation, or testimonial without permission;
- no competitor attack or unsupported "only language" framing;
- no covering up a launch-day defect to preserve a scheduled story; and
- corrections go to the primary artifact promptly and to any editor whose story relies
  on the old fact.

## GitHub

The repository is the launch document. Before Beat 1, follow the deliberate preparation
list in [outlets.md](outlets.md#github-preparation-versus-organic-outcomes). At release:

- tag the tested SHA and attach verifiable binaries and checksums;
- make the ten-minute path and maturity label obvious before architecture detail;
- link the security model, limitations, roadmap, contribution process and exact
  benchmark record;
- use repository topics that describe current functionality, not desired markets;
- enable a discussion venue only if it will be moderated; and
- publish a corrective point release normally when users find a defect.

Trending, stars, forks and GitHub editorial selection cannot be scheduled. ReadME Project
is a later community story. Linguist recognition is an eligibility outcome, not a launch
task.

## Research, talks and communities

Wizzy overlaps effect-system, ownership, capability-security, structured-concurrency,
incremental-compilation and programming-tools communities. Participate by contributing
an artifact or result useful to that community:

- a capture/authority model with clearly stated soundness boundaries;
- a reproducible dependency-authority change study;
- an adversarial cleanup and cancellation corpus;
- a query-protocol evaluation on partial programs; or
- a cross-platform retained performance methodology.

SIGPLAN venues require research contributions and peer-review discipline. Community
conferences and meetups may accept a practical design talk, but it should teach a
mechanism and its failed alternatives rather than announce a product. Monitor current
CFPs after Beat 1. Never claim conference interest before acceptance.

## Measurement

Measure whether attention produces independent evaluation, not vanity totals:

- successful clean installs by target and time to first result;
- authority demo completions and failure points;
- documentation searches and pages preceding issue creation;
- unique external contributors, packages and real projects;
- correction reports and security findings;
- technical discussion quality and recurring objections; and
- downstream citations or independently written explanations.

Stars, raw impressions, follower count and day-one traffic are descriptive only. They do
not trigger roadmap changes or justify adoption claims. Between beats, the funnel
measures in [adoption](adoption.md#measurement-between-beats) take over from launch
measurement.
