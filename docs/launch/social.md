# Social and personal-brand strategy

Social work begins when there is public evidence worth amplifying. It does not create a
separate story, simulate a community, or turn the maintainer into a full-time content
team. The between-beat cadence it amplifies (release posts, the devlog, the newsletter
policy, the annual survey) is owned by the [adoption system](adoption.md).

External platform guidance was verified on 2026-09-01 and must be rechecked before
execution.

## Timing

Do not run a pre-launch teaser campaign while the repository is private. A countdown,
cropped screenshots and unexplained slogans would create claims nobody can inspect and
spend scarce attention before installation works. Quiet preparation is appropriate:
record demos, build a social preview, establish the author's profiles, and continue
genuine participation unrelated to promotion.

Social starts at Beat 1 only after the repository, exact release, website, limitations
and demo are live. The first item is a personal explanation and a complete runnable
authority example. Every later item maps to a release, a retained record, a fixed bug, a
design decision, or an independently verifiable user outcome.

## Channel assignments

| Channel | Identity and role | Beat 1 action | Sustainable cadence | Effort | Decision |
| --- | --- | --- | --- | --- | --- |
| LinkedIn | Author's personal profile. Practitioner explanation and honest solo-maintainer build log. LinkedIn's [2026 guidance](https://www.linkedin.com/business/marketing/blog/trends-tips/b2b-marketing-insights-creators-thought-leadership) emphasizes people and practitioners over faceless brands; its [post guidance](https://www.linkedin.com/business/marketing/blog/ai-search/how-to-maximize-ai-visibility-for-your-linkedin-posts) favors useful educational context. | One 200 to 300 word post: the problem, a short authority demo, maturity caveat, release link. | One substantial post per release or every two weeks while there is evidence. A 800 to 1,200 word article only for a lasting technical result. | 2 to 4 hours per post including reproduction and replies. | Primary social channel. No separate Wizzy company page initially. |
| YouTube | A simple Wizzy channel or the author's established technical channel. Durable demonstrations and talks, not personality content. | One 6 to 10 minute uncut install and package-authority demo, with commands, release SHA, chapters and captions. | One video for each major beat; optional 3 to 6 minute release proof when a change is visually meaningful. | 1 to 2 days for the launch video; 4 to 8 hours for a proof update. | Primary evidence channel, kept deliberately low cadence. |
| X | Author's personal account only if already used. Distribution and conversation with compiler/open-source peers. X's [authenticity rules](https://help.x.com/en/rules-and-policies/authenticity) prohibit engagement manipulation and repetitive unsolicited activity. | One concise release link plus one code image or terminal clip. Reply only where invited. | Zero to two original posts per release; ordinary genuine participation otherwise. | 30 to 90 minutes plus replies. | Optional. Skip if it would create a new audience-building job. No branded account at Beat 1. |
| Short-form video and TikTok | Repurposed clips only. YouTube's [Shorts guidance](https://support.google.com/youtube/answer/12934772) and [analytics guidance](https://support.google.com/youtube/answer/12942217) support testing clips against actual viewer response. TikTok's [Trends tool guidance](https://ads.tiktok.com/resources/help/article/how-to-use-trends?lang=en) is trend and platform intensive. | Cut one 20 to 45 second cancellation or authority-denial moment from the verified long demo. Put exact reproduction link in caption/profile. | At most one or two clips per major beat. Stop after three clips if they do not produce meaningful documentation or demo visits. | 1 to 2 hours per clip after the long video exists. | YouTube Shorts experiment first. No standalone TikTok programme at launch. Never bend technical claims to a trend. |
| Reddit | Community-specific discussion only where current rules and the author's participation allow it. Reddit's [spam policy](https://support.reddithelp.com/hc/en-us/articles/360043504051-Spam) requires authentic, relevant participation. | No r/ProgrammingLanguages submission under its current LLM-project rule. No cross-post sweep. | None as a scheduled channel. Respond to organic discussion transparently. | Variable and unschedulable. | Not an owned social channel. Re-evaluate each community rule per artifact. |
| Hacker News and Lobsters | Earned community discussion, not social distribution. Strict current eligibility and human-authorship constraints are in [outlets](outlets.md#conditional-community-routes). | Conditional human-written submission only. | Never cadence-driven. A genuinely distinct major beat may justify a later post under current rules. | Reserve a full day for direct human discussion. | Treat as communities, not traffic sources. Never announce a thread elsewhere to drive votes. |
| Discord or similar chat | Support and contributor home only after activity requires synchronous space. The repository, issues and durable discussions come first. | None. Use public issues and discussions if the maintainer can moderate them. | Open only after recurring contributors need it and moderation coverage exists. | 3 to 7 hours weekly once opened, often more during incidents. | Skip at Beat 1 unless a real community already exists and named moderators commit. |

## Content pillars

Every item includes an exact release link and is reproduced against that release before
posting. Snippets come from tested files, not parallel presentation code.

### Readable systems work

Show one believable CLI, server, build-tool or service task end to end. The hook is not
line count. Explain which bookkeeping the compiler inferred, which contracts remain in
source, and one cost of the design.

Possible formats:

- a before-and-after design decision with full runnable sources;
- a five-minute CLI build with error handling, resources and a package;
- a diagnostic that explains a real ownership or authority mistake; or
- a build log describing a rejected language feature and the simpler surviving
  mechanism.

### Cancellation that visibly works

Use a real structured-concurrency example: a child fails or the parent leaves, sibling
work is cancelled, resources clean up, and the scope does not return early. Show the
trace and runtime boundary. Do not call the schedule deterministic or imply network/OS
cancellation beyond the demonstrated adapter.

### Authority and the supply chain

This is the Beat 1 series:

1. `wzi effects` reveals behavior and provenance;
2. `wzi capabilities` rolls it into an authority view;
3. a dependency update changes that view;
4. package approval records or refuses the change; and
5. `wzi run --allow` plus the capability runtime enforces a narrower launch.

Before v0.3 completes steps 3 through 5 end to end, content may explain their design but
must label it future. Do not stage a manifest diff or simulate enforcement for video.

### Honest engineering evidence

Publish how a bug was found, the minimal failing program, root cause, fix, adversarial
test and gate. Retained benchmark content shows every row, machine and method. A slower
workload can be more credible content than a selected win.

### Compiler service

Demonstrate a partial program with `???`, expected type, permitted effects and ranked
fits through the same compiler queries used by LSP or MCP. The useful point is compiler
knowledge available to tools. AI is optional context, not the premise.

### AI-era hook, sparingly

Use **The model proposes. The compiler decides.** only when showing a model-generated
candidate being accepted or rejected by real compiler constraints. Explain that passing
the compiler does not establish intent or total correctness. **Vibe code. Verify
everything.** stays in short social copy and never becomes the project definition,
README lead, press subject, or community title.

## Beat 1 content sequence

| Time | Artifact | Purpose |
| --- | --- | --- |
| Release hour | Personal LinkedIn post and optional X link after all public proof passes | Explain the use-case and point to the release. No thread amplification request. |
| Release day | Long YouTube authority demo | Make evaluation possible without replacing the written reproduction path. |
| Day 2 or 3 | One code-focused explanation of structured cancellation or resource cleanup | Answer a recurring technical question with runnable evidence. Skip if discussion shows a more important problem. |
| Week 1 | One honest build log covering a launch-found defect and fix, or a benchmark-method note | Demonstrate maintenance and evidence discipline. Do not manufacture an item if nothing substantive happened. |
| Weeks 2 to 4 | At most one deep post every two weeks | Convert durable questions into docs. Stop calling this "launch." |

Editorial coverage, if earned, can be shared once with a sentence about the actual
technical focus and a direct link. Do not screenshot praise, quote a headline as an
endorsement, or repost it repeatedly.

## One-person production system

For each major beat, produce one source package in this order:

1. tested `.wzi` demo and transcript;
2. primary technical article or release note;
3. long video captured from the same commands;
4. one LinkedIn explanation;
5. optional X post; and
6. zero to two clips cut from the long video.

This is reuse, not duplicate platform spam. Rewrite the framing for each audience and
link back to the primary artifact. Cap normal social production at four hours per week,
excluding the major-beat video. If support or engineering needs that time, social waits.

## Response policy

- Technical correction: thank the person, reproduce it, update primary evidence, and
  link the fix or issue.
- Security report: move immediately to the published private reporting route, avoid
  discussing exploit detail publicly, and follow the disclosure policy.
- Comparison argument: narrow to mechanisms and tasks; never attack the other language.
- Hostility: answer one good-faith technical core if present, then disengage.
- Adoption praise: ask permission before quoting and record the exact context. Do not
  turn casual comments into testimonials.
- AI-process question: disclose accurately and redirect quality evaluation to decisions,
  source, tests, limitations and retained records.

## What not to do

- no bought followers, stars, views, newsletter placement, or engagement;
- no engagement pods, coordinated upvotes, launch squads, or friend voting;
- no automated replies, reply spam, hashtag stuffing, mass mentions, or copied community
  submissions;
- no manufactured controversy or "language wars" bait;
- no fake users, testimonials, download counts, waitlists, scarcity, or team voice;
- no screenshots or snippets that cannot be found in the public release;
- no demo edited to hide failure or setup that users will encounter;
- no posting schedule that implies a staff or community that does not exist;
- no AI hook as the durable headline;
- no repeated posting to compensate for weak technical evidence; and
- no social deadline overriding a failed release gate.

## Evaluation after 30 days

Keep a channel only if it produces one or more of: completed demo paths, useful issues,
technical discussion, independent writing, contributors, or real projects. Impressions
and followers alone do not qualify. If short-form produces views but no evaluation, stop
it. If LinkedIn produces careful practitioners, keep the low cadence. If a chat venue
would consume more support time than the repository, do not open it.
