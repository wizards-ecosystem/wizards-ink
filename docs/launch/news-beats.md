# News beats

Each beat is a distinct externally verifiable event. If its gate is not held, it is not
news yet. A version bump, elapsed time, or desire for attention cannot substitute for
the event.

## Beat 1: public introduction

**Roadmap trigger:** [Gate 2](readiness.md#gate-2-public-preview) in launch readiness,
which follows Gate 1 and the v0.4 self-hosting fixed point
([ADR-0126](../decisions/0126-stability-is-earned-in-stages.md)).

**What must be true:** A clean-machine user can install a signed or attested release,
run representative backend and userland programs, inspect compiler-derived authority
for a real third-party package, review an authority-changing update, approve or deny
it, see runtime attenuation enforce the decision, and build the self-hosted compiler
through A, B, and C from the release artifact. Repository, security model,
limitations, docs, website, artifacts and contributor path are public together, and
repository visibility and the promoted release are one coordinated change.

**Headline-level story:** "Wizzy moves the hard reasoning into the compiler, builds
itself, and makes package authority visible and enforceable." Keep "experimental"
prominent.

**Audience and targets:** systems programmers, compiler and language implementers,
open-source maintainers, supply-chain/security engineers, Changelog, the author's
technical network, and conditional Show HN/Lobsters under current rules. A narrowly
matched Register or InfoQ tip is optional, not a launch dependency.

**Evidence and demo:**

- immutable release and ten-minute no-signup evaluation path;
- complete source for a CLI/service using a third-party package;
- `wzi effects`, `wzi capabilities`, dependency authority diff, approval/denial, and
  attenuated `wzi run --allow` transcript;
- an attempted excess operation that is rejected safely;
- authority model, escape boundaries, unknown/top behavior and known limitations;
- current platform and backend matrix;
- exact retained schema-3 benchmark record, presented as a scoped engineering gate with
  every row that misses it;
- the bootstrap graph, the A, B, and C hashes, the stage-0 seed, and the clean-machine
  fixed-point transcript, with the Rust substrate that remains named
  ([ADR-0127](../decisions/0127-self-hosting-closes-the-compiler-not-the-runtime.md));
  and
- LSP/MCP/typed-hole demonstration as supporting tooling.

**Likely skepticism:** Why another language? Is authority only a manifest? Can native or
FFI code escape? Is this an OS sandbox? How small is the ecosystem? Are packages real or
fixtures? Is the language sound? Is the self-hosted compiler the production compiler or
a toy subset? Is Rust still required? What did AI contribute? Is the benchmark selected?
Answers must follow the [claims matrix](claims.md) and include the worst limitation.

**Do not announce yet:** a zero-Rust implementation, 1.0 stability, production
readiness, broad ecosystem, general Go performance, `mechanized` safety, universal
portability, or first-ever novelty.

## Beat 2: the first public compatibility transition

**Roadmap trigger:** the first named language-level transition after Gate 2, executed
under the migration law of
[ADR-0126](../decisions/0126-stability-is-earned-in-stages.md). Self-hosting is not a
separate beat: the self-hosted compiler ships inside Beat 1, and the story here is that
the preview's compatibility policy is an executable system.

**What must be true:** A breaking source change to the preview language is published as
a named language level. `wzi fix` applies the migration to every pinned project, the old
form that has no safe migration becomes a targeted error that explains the semantic
choice, no source keeps compiling with a silently different meaning, and the compiler
accepts both the new level and the immediately preceding one. The transition is
rehearsed on the self-hosted compiler and the compatibility corpus before it is
published, and an ordered `wzi migrate` transaction appears only where `wzi fix` cannot
express the change safely.

**Headline-level story:** "Wizzy changed its language and every pinned project moved
with one command, or received an error that says why."

**Audience and targets:** compiler implementers, language-evolution and edition
communities, maintainers who have lived through painful migrations, LWN, Changelog,
CoRecursive, Developer Voices, technical meetups, and eligible developer communities.

**Evidence and demo:** the language-level record, the migration diff of the self-hosted
compiler, `wzi fix` transcripts on external pinned projects, the targeted-error corpus,
the two-level compatibility matrix, the rehearsal record, and the changes the transition
forced in the tooling.

**Likely skepticism:** Was the change worth a transition? Did any program change meaning
silently? How many projects needed hand edits? Is the old level still supported? Does
the migration cover packages across levels? State the unsupported paths and every hand
edit directly.

**Do not announce yet:** long-term source compatibility, editions, ecosystem adoption, or
1.0 unless separately true.

## Beat 3: a reproducible technical result

**Roadmap trigger:** a retained result that answers one sharp question with a stable
method. Candidate order is a capability-security result first, query/compiler architecture
second, performance third. Choose one; do not combine them in one announcement.

**What must be true:** The question, threat or performance model, baseline, corpus,
environment, method, stop rule and limitations are written before or with measurement.
Raw records, sources, runner and candidate SHA are retained. The result survives an
independent reproduction or artifact review.

**Headline-level story candidates:**

- "Testing whether compiler-derived package authority conservatively predicts runtime
  behavior"
- "One compiler query model across the service catalogue, mapped LSP operations and MCP"
- "A source-bound performance record for value semantics across three platforms"

**Audience and targets:** PL and software-security researchers, compiler engineers,
reproducible-build communities, InfoQ, LWN, IEEE Spectrum if broader significance is
supported, technical podcasts, research workshops, and practitioner conferences.

**Evidence and demo:** threat model or experimental protocol, adversarial cases, all
negative results, raw data, reproducibility package, independent review notes, and a
technical article that teaches the method without marketing the language.

**Likely skepticism:** Was the corpus selected after seeing results? Is manifest
soundness proved or tested? Are aliases, reflection, FFI and dynamic loading covered?
Were baselines tuned equally? Are platform results aggregated? Does one query API really
drive every frontend? Address each in the method.

**Do not announce yet:** a universal security or performance conclusion, proof outside
the tested model, or adoption inferred from article interest.

## Beat 4: ecosystem and adoption

**Roadmap trigger:** meaningful work exists outside the maintainer's own repositories.
As a minimum, require multiple independent maintainers or projects, at least one package
used by another project, and one external contribution that changes the implementation
or design through the documented process. Exact counts are reported, not turned into a
permanent threshold or rounded marketing number.

**What must be true:** Projects are public, active enough to inspect, and their owners
consent to being named. Package provenance and compatibility are clear. The maintainer
can distinguish experiments, tutorials, generated examples and real chosen use.

**Headline-level story:** "What external users built with Wizzy, and what their code
forced the language to change."

**Audience and targets:** open-source maintainers, prospective contributors, GitHub
ReadME Project nomination, Changelog, podcasts interested in community-building, and
language communities whose members created the work.

**Evidence and demo:** independent repositories and releases, contributor accounts,
package dependency graph, consented case studies, issues that changed design, upgrade
experience, governance changes, and support load.

**Likely skepticism:** Are these all the author's projects? Were examples generated for
launch? Are downloads unique users? Is one employer the entire ecosystem? Can the
projects upgrade? Provide source and context rather than vanity counters.

**Do not announce yet:** mass adoption, production suitability, community governance
that does not exist, or anonymous testimonials.

## Beat 5: broader industry story

**Roadmap trigger:** evidence that the project changes practice or informs a wider
security, language-design or AI-code-verification question beyond its own users.
Possible triggers include independent adoption in serious systems, a reproduced
supply-chain-security result, standards or policy engagement, a substantial research
record, or sustained ecosystem growth.

**What must be true:** Multiple independent sources can explain the consequence. Claims
are not based solely on maintainer metrics. The language has enough stability and
governance that wider attention will not harm existing users.

**Headline-level story:** determined by the evidence then. A plausible shape is "What
compiler-enforced package authority changes about dependency review," not "Meet the next
big programming language."

**Audience and targets:** broader software industry, security leadership, Ars Technica,
IEEE Spectrum, The Register, TechCrunch only if a genuine company/adoption event fits,
and conferences with a matching evidence track.

**Evidence and demo:** independent sources, deployment or study results, incident or
policy relevance, historical context, disclosed funding and governance, limitations,
and an open reproducibility package where possible.

**Likely skepticism:** Is this one project's advocacy? Does the result generalize? Who
funds and governs it? What breaks in production? Is the AI angle opportunistic? A
reporter should be able to answer with sources other than the maintainer.

**Do not announce yet:** category leadership, inevitability, market share, security
outcomes that have not been measured, or an IPO/startup narrative with no company event.

## Beat ownership

The release owner opens a beat only by attaching its gate evidence to an immutable SHA.
The documentation owner then refreshes positioning, claims, FAQ and limitations. The
maintainer personally approves outreach targets and any embargo or article exclusivity.
After the beat, all unanswered objections become issues or explicit future work, not
silently improved copy.
