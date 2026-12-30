# ADR-0218: The integrator holds a milestone on retained evidence, and fresh agents stand in for outside readers

- Status: accepted
- Date: 2026-11-21
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) (proposals, delegation, releases and publication,
  under its amendments section), [ADR-0126](0126-stability-is-earned-in-stages.md) in who declares
  the Foundation language level, [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md)
  in who declares rows and when, and in its tooling,
  [ADR-0149](0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md) in what checks a held
  row's edges, [ADR-0166](0166-the-reader-study-gates-the-public-preview.md) in who reads the study,
  [ADR-0167](0167-the-integrator-declares-m1-rows-as-release-delegate.md) and
  [ADR-0200](0200-the-integrator-declares-m2-on-what-a-tier-runs.md) in their lines that later
  milestones need their own naming,
  [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md) in who
  its declarer is and in its tooling, the held-row paragraph and rows G-111 and G-136 of
  [ROADMAP.md](../../ROADMAP.md), and the opening, the external-review box and four Gate 2 and Beat 1
  items of [readiness](../launch/readiness.md)
- Reaffirms: [ADR-0174](0174-evidence-lives-outside-the-tree-and-a-declaration-is-a-page-plus-a-tag.md)
  (a holding is a page plus a tag)

### Amendment, 2026-12-29

[ADR-0266](0266-private-studies-publish-a-validated-summary.md) amends decision 6's public
retention requirement for private studies: the complete material and independent review stay
private, with a validated summary and hash commitments published at E. Session independence,
failure reporting and complete retention remain required. The original decision below records
the earlier arrangement.

## Problem

Through M2 a milestone was held only once the owner, or a release delegate named for that one
milestone, declared it ([GOVERNANCE.md](../../GOVERNANCE.md#releases-and-publication), ADR-0167,
ADR-0200). ADR-0200's delegation ended with M2, and [docs/lanes.md](../lanes.md) said of the M3
integrator that "no record names it a release delegate, and only the owner declares Gate 1". Gate 1
would therefore wait for an owner sitting after its evidence was retained. A new delegation would
have to be written again at every milestone, and it still could not hold Gate 1, because ADR-0167's
delegate "does not decide ... baselines". The tool behind declarations, `scripts/declare_rows.py`,
writes "Compatibility promise: None", which is false for the first baseline. It has no field for the
toolchain, the language level, the corpus or the migration policy, and it names delegates for M1 and
M2 only. On 2026-11-21 the owner wrote: "I'm not sure this whole 'declare' idea is helpful, I feel
like it is slowing us down. You need to own completion and verification of all our steps and keep
things clean and moving forward."

Several gates and rows require people from outside the project:
- Gate 1's box "External private reviewers complete install and use tasks without maintainer rescue";
- G-136's six independent experienced programmers ([ADR-0166](0166-the-reader-study-gates-the-public-preview.md));
- [STATUS.md](../../STATUS.md#keeping-this-page-true)'s "human claim review" at every candidate SHA;
- the [agent rehearsal](../../evals/agents/README.md)'s human transcript review, which G-137's
  violation counts rest on;
- two external technical readers before Beat 1;
- the candidate gate record's external rehearsal "only with reviewer consent".

The project has none of these people. On the same day the owner wrote: "assume we will not have
outside reviewers and will have to do everything ourselves with this pc, wsl, the laptop (maybe
something in the cloud much later) and AI." A box that only outsiders can tick never closes.

## Program

The worked case is Gate 1. Like the other process records, this one has the gate itself as its
program. Before this record, Gate 1 had two blockers. Its box "External private reviewers complete
install and use tasks without maintainer rescue" had no reviewers to run it, and
[docs/lanes.md](../lanes.md)'s M3 paragraph left the gate to an owner declaration that no evidence
could bring forward.

## Decision

**From M3 on, the integrator the owner names in [docs/lanes.md](../lanes.md) holds a milestone or
gate on retained evidence, with no separate owner declaration. A requirement for people from outside
the project is met by fresh agents, and every place that relies on one says it is weaker evidence.**

1. **Who holds.** From M3 on, the integrator named in docs/lanes.md holds roadmap rows, delivery
   stages, milestones and gates. No owner declaration precedes a holding, and no per-milestone
   delegation either. Holding Gate 1 creates the Foundation and Bootstrap Baseline and the first
   supported internal language level, which the gate record names. M0, M1 and M2 stay as their records
   state. Wherever an older record says "declared", it now reads as "held". No older record's text is
   rewritten for it.
2. **When it is held.** A milestone or gate is held when three things are true:
   - every clause of its acceptance has run green at one revision on the reference host
     [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) names, with "run green"
     meaning what ADR-0200 decision 2 says meets a clause;
   - the evidence is retained at an annotated `evidence-*` tag on a commit outside `main`;
   - its page in `docs/declarations/` names the revision, the rows, the record and the tag.

   ADR-0174 stands: the page and the tag are the cheap parts, and they remain. A row holds on its
   acceptance as written. Only a record can change an acceptance, and the holder's reading of it
   never does.
3. **Holding includes verification.** The integrator owns completion and verification. Three things
   are part of holding, not options beside it:
   - an adversarial audit of what the record claims, which a second reader then reads again. The
     second reader is a fresh agent (item 6) that did not write the audited work;
   - a review of the cumulative diff since the last evidence tag;
   - the record's list of known limitations, including the decisions kept by review
     ([ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) item 3).

   A record that lacks any of the three holds nothing.
4. **What the owner keeps.** The owner keeps everything GOVERNANCE.md reserves beyond declarations:
   - language design and roadmap scope;
   - releases and `v*` tags;
   - publishing an artifact and making a release claim;
   - repository visibility;
   - the project's names and trademark;
   - changes to governance itself.

   Holding Gate 2 makes a candidate eligible for release, but the release and the visibility change
   remain the owner's acts. The owner may overturn any holding by a record, which reopens the rows it
   names.
5. **The record is written by hand.** The integrator writes each milestone record by hand from the
   retained manifests that `scripts/check.py --report` and `scripts/nightly.py` write.
   `scripts/declare_rows.py` leaves the tree, and the tag `evidence-2026-11-15-m2` keeps it.
6. **No outside reviewers.** Wherever a gate, row or record requires people other than the owner, the
   requirement is met by fresh agents. That covers a reviewer, a reader, a participant, a rater or a
   "human review". A fresh agent is a new agent session with these properties:
   - It has no project context beyond what its task gives it. For install and use tasks that is the
     documentation at the candidate revision. For the reader study it is the reader sheet and the
     snippets.
   - It has no memory of the project and no exchange with the session that built the work.
   - It works in a clean environment the project has, with nothing of the project installed: a
     clean home directory on the laptop, or a clean distribution or clean user in WSL on the
     desktop. Nothing is ever built on the desktop, so a WSL session only installs and uses a
     binary the laptop built.

   "Without maintainer rescue" means that nothing reaches the session after its task prompt: no
   hint, no file, no correction, and no rerun with a changed prompt. A task the agent cannot finish
   is a recorded failure, with its friction. The prompt, the complete transcript, every command with
   its exit code, and the final project are retained at the evidence tag.

   Fresh agents are weaker evidence than independent people, and every place that relies on them
   says so:
   - A fresh agent shares its model's training and blind spots, so several sessions of one model are
     not independent of each other.
   - Its success can come from what it already knows of Rust, Cargo and similar languages rather
     than from Wizzy's documentation.
   - It does not measure whether people can learn, read or install Wizzy.

   The acts the owner reserves are not covered by this item: the GitHub `production` approval, the
   approval to publish retained transcripts, and the owner's Gate 2 approval stay the owner's.
7. **Gate 1's box.** The box reads, with a link to this record after its first sentence:

   > Fresh agents complete install and use tasks without maintainer rescue. On the laptop, in a
   > clean home directory, an agent session given only the candidate's published setup
   > instructions makes a clean checkout of the candidate SHA and builds `wzi` from source as
   > CONTRIBUTING.md says. In WSL on the desktop, in a clean distribution or as a clean user, a
   > second session installs the release `wzi` binary the laptop reference host built at the
   > candidate revision, checks it against its recorded SHA-256, and builds nothing. Each session
   > then creates, checks, tests and runs a project, installs a package from a local directory
   > registry, reads its authority diff, and runs the program with an ungranted operation denied.
   > Nothing reaches a session after its prompt, a task it cannot finish is a recorded failure,
   > and the prompts, transcripts, exit codes and final projects are retained at the evidence
   > tag. The WSL session shows that the artifact runs away from the machine that built it; it
   > does not show a build from source on a second machine. This is weaker than independent
   > people: an agent shares its model's blind spots, and it does not show that people can
   > install or learn Wizzy.

   The second environment exists to run the laptop's artifact on a machine that did not build it.
   It does not build, because nothing is ever built on the desktop, so a build from source is
   shown on the laptop alone. The box carries its procedure and its limits together, so a reader
   who sees the tick also sees what it does not show.
8. **The reader study.** G-136 keeps ADR-0166's study except its readers. Six fresh agent sessions
   read only the snippets and the reader sheet, first from source and then with normal tools. Their
   answers are graded against the fixed executable keys, and the repair rule is unchanged. A result
   shows whether agents predict Wizzy, not whether programmers do, and no claim that programmers
   predict Wizzy follows from it. Before the first counted session, Gate 2 decides three things:
   - how many distinct models make the six sessions independent;
   - how [protocol.md](../../evals/predictability/protocol.md)'s experienced-programmer, independence
     and timing rules read for an agent;
   - what public wording, if any, the result supports.
9. **The other places.**
   - STATUS.md's claim review is made by a fresh agent.
   - The agent rehearsal's transcripts are read by a reviewing fresh agent that did not run the
     session, so the violation counts of G-137 rest on that review. G-137's own acceptance names no
     rater and is unchanged.
   - Gate 2's retained "human review" becomes that transcript review.
   - Before Beat 1, two fresh agents replace the two external technical readers.
   - The candidate gate record's external rehearsal becomes the fresh-agent rehearsal.

   Some sentences name people but are unchanged, because they are not reviewers a gate waits on:
   - Gate 3 and M7's "external users and library authors" name public adoption after the preview.
   - The positioning page's "independent onboarding and code-review studies" name evidence that
     would strengthen a claim.
   - The claims matrix's "human review" is advice to users about their own generated code.

## Rejected

- **Naming the integrator release delegate for M3, as ADR-0167 and ADR-0200 did.** The naming would
  have to be repeated at every milestone, and ADR-0167's scope still leaves out baselines. The owner
  named the declaration step itself as what slows the work.
- **Keeping an owner sign-off on the page alone.** The owner's time stays on the critical path, which
  is the cost ADR-0167 already found.
- **Dropping the page and the tag as well.** They bind the revision, the rows and the evidence
  together, and they cost almost nothing.
- **Deleting the reviewer box, or waiving G-136.** That removes the only evidence that a newcomer's
  path works, and ADR-0166 refused the waiver because readability is a constraint of ADR-0125.
- **Waiting for outside people.** The owner says there will be none, so the gates would never close.
- **Repairing `declare_rows.py`.** It would need baseline fields, a section for gate boxes and a new
  delegation table. A record written by hand from the manifests is the shape the M1 record already
  had, and the repository keeps little non-Rust tooling.

## Interactions

- **Memory, effects, authority, concurrency, native and component boundaries:** none. No Wizzy program
  changes meaning.
- **Tooling:** `scripts/declare_rows.py` leaves the tree. The manifests of `scripts/check.py` and
  `scripts/nightly.py` are unchanged and are now cited by hand. No other script imports the deleted
  one. Until now `declare_rows.py` refused a held row with an open edge (ADR-0149). From here on the
  holder checks that rule while writing the record, and the milestone's review reads it again.
- **Self-hosting:** Gate 1, which the production compiler waits on, is held by the integrator.
- **Claims:** no public sentence about people learning, reading or installing Wizzy rests on a
  fresh-agent result. The claims matrix already labels readability `assumed`.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected. The Foundation Baseline and its promise are unchanged, and only who holds it changes.

## Acceptance

The M3 page in `docs/declarations/` names the integrator as holder, the revision, the rows, the record
and the tag. The Gate 1 record at that tag carries:
- the audit with its second reader;
- the review of the diff since `evidence-2026-11-15-m2`;
- the known limitations;
- the fresh-agent transcripts behind the reworded box.

The rest is a process law, kept by review at each milestone
([ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) item 3).

## Rationale

ADR-0167 already found that a declaration is worth its evidence bar, not its signature. Once the bar
is met, a separate declaration adds only a wait. Placing the audit, the diff review and the
limitations inside holding keeps the bar where the wait used to be. Fresh agents are the readers the
project can actually run. Saying exactly what they cannot show keeps every claim within its evidence.

## Revisit if

- A holding is overturned because its evidence did not hold, which would show that the bar needs an
  owner check again.
- People from outside the project, or a clean cloud machine, become available. The boxes can then be
  met by them, and G-136 can run as ADR-0166 wrote it.
- The first public users at Gate 2 contradict a fresh-agent result.

**Amended 2026-12-07 (owner).** A milestone is held on the integrator's judgment with the last night's results as evidence (`scripts/verify.py night`, its manifest and findings); no separate candidate run is required. Decision 5's records cite that manifest, which replaces those of `scripts/check.py --report` and `scripts/nightly.py`.

**Amended 2026-12-19 by [ADR-0239](0239-seven-corrections-close-the-gate-1-audit.md).** A correctness run counts on either Linux build host and its record names the host; a timing still counts only on the quiet laptop. Item 7's box no longer names which machine builds and which installs: one session builds from source in a clean home directory on a Linux build host, and a second installs that host's release binary on a machine that built nothing at the candidate revision. While the repository is private a session clones a bundle of the candidate.

**Amended 2026-12-22.** Item 8's repair rule changes in its follow-up alone, which now has a step with the repaired language tour between source and tools. The same misconception in either of those last two steps, in either reader, on any question of the study, reopens the repair, whatever it was made of; the source step is excused only for a repair made entirely of tour, hover or tool text, and its repeats are always published. [ADR-0166](0166-the-reader-study-gates-the-public-preview.md) records why.
