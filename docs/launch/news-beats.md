# News beats

Each beat is a distinct externally verifiable event. If its gate is not held, it is not
news yet. A version bump, elapsed time, or desire for attention cannot substitute for
the event.

## Beat 1: public introduction

**Roadmap trigger:** the v0.3 end-to-end package and attenuated-authority gate plus every
hard blocker in [launch readiness](readiness.md).

**What must be true:** A clean-machine user can install a signed or attested release,
run representative systems programs, inspect compiler-derived authority for a real
third-party package, review an authority-changing update, approve or deny it, and see
runtime attenuation enforce the decision. Repository, security model, limitations,
docs, website, artifacts and contributor path are public together.

**Headline-level story:** "Wizzy is a readable systems language that makes package
authority visible and enforceable." Keep "experimental" prominent.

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
- exact retained schema-3 benchmark record, presented as a scoped engineering gate; and
- LSP/MCP/typed-hole demonstration as supporting tooling.

**Likely skepticism:** Why another language? Is authority only a manifest? Can native or
FFI code escape? Is this an OS sandbox? How small is the ecosystem? Are packages real or
fixtures? Is the language sound? What did AI contribute? Is the benchmark selected?
Answers must follow the [claims matrix](claims.md) and include the worst limitation.

**Do not announce yet:** self-hosting, 1.0 stability, production readiness, broad
ecosystem, general Go performance, `mechanized` safety, universal portability, or
first-ever novelty.

## Beat 2: real self-hosting

**Roadmap trigger:** the v0.4+ bootstrap gate, with a meaningful Wizzy compiler capable
of building the defined compiler stage and a reproducible chain from trusted stage 0.

**What must be true:** The project defines what portion is written in Wizzy, which Rust
components remain trusted, how the first compiler is produced, how successive builds
are compared, and which artifacts are reproducible. The process works from a clean
checkout on supported systems. `generated/selfhost/` remains separately labelled as the
earlier toy-compiler rehearsal.

**Headline-level story:** "Wizzy can now build its compiler, with a documented and
reproducible Rust-to-Wizzy bootstrap boundary."

**Audience and targets:** compiler implementers, bootstrap/reproducible-build
communities, Zig and systems-language readers, LWN, Changelog, CoRecursive, Developer
Voices, technical meetups, and eligible developer communities.

**Evidence and demo:** bootstrap graph, source proportions without misleading line-count
claims, stage hashes, diverse double-compilation or the chosen reproducibility check,
clean-machine transcript, performance comparison to the previous compiler, design
retrospective, and failures found by writing the compiler in Wizzy.

**Likely skepticism:** Is this actually the production compiler? Does it merely emit or
interpret a toy subset? Is Rust still required? Does the compiler build itself twice?
Are binaries reproducible across machines? Was syntax bent to make the headline? State
the trusted base and unsupported paths directly.

**Do not announce yet:** zero-Rust implementation, bootstrapped trust elimination,
formal correctness, ecosystem adoption, or 1.0 unless separately true.

## Beat 3: technical proof

**Roadmap trigger:** a retained result that answers one sharp question with a stable
method. Candidate order is capability-security proof first, query/compiler architecture
second, performance third. Choose one, not a mixed victory lap.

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
