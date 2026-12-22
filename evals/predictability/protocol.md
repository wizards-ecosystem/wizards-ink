# Predictability study protocol

This protocol runs the semantic-predictability study of roadmap row G-136: six
independent experienced programmers predict what sixteen unfamiliar Wizzy snippets do,
first from source alone and then with normal tools, and the predictions are graded
against fixed executable answer keys. It fixes who may take part, how sessions run, what
is recorded, when a wrong answer counts as a material misconception, and what a
misconception obliges the project to do before the row is signed off.

The project has no outside readers. Under
[ADR-0218](../../docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md),
the six readers are fresh agent sessions. Each session works in a clean environment with only
the snippets and the reader sheet. Its result shows whether agents predict Wizzy, not whether
programmers do. The reader, independence and timing rules below are written for people;
[Agent readers](#agent-readers) says how each reads for a session.

The row cannot start until G-030 holds
([ADR-0149](../../docs/decisions/0149-a-row-starts-on-its-design-and-holds-on-its-evidence.md)).
These materials may be prepared and piloted before then; no counted session runs before
then.

## What the study measures

A **fact** is one observable consequence of the language's rules in one snippet: which
function a call runs, whether a binding is a copy or a move, which authority a function
exercises, where a task can suspend, which task is cancelled, the order of cleanup, or
what crosses between tasks. Each question on the [reader sheet](reader-sheet.md) asks for
one fact, and Q0 asks for the whole output. The [answer key](answer-key.md) gives each fact
with its evidence in a retained `wzi run` and `wzi effects` result.

Families, as the answer key abbreviates them:

| Family | Code | Snippets |
| --- | --- | --- |
| Calls: resolution, labels, defaults, evaluation order, `inout` writeback | C | S02, S03, S04, S05, S11, S16 |
| Copies and moves | M | S01, S02, S06, S07, S08, S12, S13 |
| Effects: authority a function exercises | E | S05, S06, S08, S16 |
| Suspension | S | S05, S07, S09, S10, S15 |
| Cancellation | X | S10, S11, S15 |
| Cleanup order | L | S06, S08, S10, S12, S13, S14, S15, S16 |
| Transfer between tasks | T | S07, S08, S14 |

## Readers

Six readers take part. A reader is an **experienced programmer** when all of these hold:

- at least three years of paid or sustained open-source work writing and reviewing code in
  a general-purpose language;
- has written and debugged concurrent code (threads, goroutines, async tasks or actors) in
  production or in a maintained project;
- reads at least one of Go, Rust or Python fluently, and names a primary language.

Aim for two readers whose primary language is Go, two Rust and two Python, because the
traps in the answer key are written against those languages' rules. A seventh language
may replace one slot if no candidate is available; record it.

A candidate is excluded if they have contributed to Wizzy, read its specification, design
records or source, used `wzi` before, or seen these snippets. A pilot reader (below) is
excluded from the counted six.

## Agent readers

Decided on 2026-12-19, before any counted session
([ADR-0218](../../docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
item 8). Where a rule below is written for a person, it reads as this section says.

- **Readers and models.** R1 to R6 are six sessions over at least three distinct models, at most
  two readers a model. The record names each reader's model and its provider. Readers that share
  a model share its blind spots, so every table is also reported per model, and the report says
  how many models and how many providers the six came from.
- **Experience and primary language.** The three experience rules and the Go, Rust and Python
  split do not apply. A session is not told to answer as a programmer of any language, and the
  background table of the analysis is split by model.
- **Exclusion.** A session starts with no project context. It receives its packet and nothing
  else, and it has no access to the repository, the specification or the answer keys. The repository was
  private until 2026-12-22, so no model trained before that date learned from it. One trained later may
  have, and the record says which readers that touches.
- **Sittings.** A reader's two sittings are two sessions of its model that share nothing.
- **Phases.** A session's packet is a directory outside the repository. In phase 1 a session may
  read the files of its packet and write its answer sheet there, and nothing else: a session
  that reads, lists, searches or runs anything outside its packet directory, in either phase, is
  discarded and recorded, and its transcript is checked for that by program. Its phase 1 sheet is
  copied out before phase 2, which continues the same session with a fresh sheet and a `wzi`
  built at the study commit added to the directory.
- **Timing.** The per-snippet caps do not apply. A session answers each snippet once, in its
  rotated order.
- **Facilitator.** Nothing reaches a session after its packet and the sheet's instructions. The
  retained transcript stands for the consent statement, the independence statement and the screen
  recording.
- **Scoring.** The two scorers are two further sessions that read nothing as readers. The
  integrator reconciles their grades and keeps both originals.
- **Wording.** A result is reported as counts for the named models. It supports no sentence about
  programmers and none about agents in general.

## Independence

- Each reader works alone, in a session of their own, with no other reader present.
- Readers do not talk to each other about the study until the last counted session has
  ended. Each reader confirms this in writing at the start and end of their sessions.
- Readers receive only the snippet files, the reader sheet and, in phase 2, the tools
  listed on the sheet. They never receive repository access: the repository holds the
  answer keys.
- The facilitator answers questions about the procedure only. A question about the
  language gets the scripted reply "Answer from what you have; say what you would need to
  know in the reasoning field." The facilitator gives no hint, confirmation, or reaction.
- Snippet order is rotated: reader *k* starts at snippet *2k - 1* (S01, S03, ... S11) and
  continues in sequence, wrapping after S16. Both phases use the reader's order.

## Sessions and timing

Each reader takes two sittings of about two hours, on different days, eight snippets per
sitting, in their rotated order.

| Step | Time |
| --- | --- |
| Consent, independence statement, primer (on the sheet) | 10 minutes |
| Phase 1, source only: eight snippets | 6 minutes per snippet, 48 minutes |
| Hand in phase 1 sheets; break | 10 minutes |
| Phase 2, normal tools: same eight snippets, fresh sheets | 8 minutes per snippet, 64 minutes |

Per-snippet times are caps, not targets: the facilitator calls time and the reader moves
on, leaving unanswered questions blank. Phase 1 sheets are collected before any tool is
available and are never returned. In phase 2 the facilitator records the screen, with the
reader's consent, so tool use can be checked against the reader's "Tools used" field.

## What is recorded

For every reader, snippet, phase and question: the answer, the confidence score (1 to 5),
the reasoning text, the time taken, and in phase 2 whether the answer changed and which
tools were used. Readers are identified only as R1 to R6, with their primary language
and years of experience.

## Scoring

Two scorers, neither of whom facilitated that reader's session, grade every answer
independently against the answer key, then reconcile; the reconciled grade is final and
both original grades are kept.

- A fact question is **correct** when the answer states the key's fact, **wrong** when it
  states a different one, and **blank** when unanswered. A correct fact with wrong
  incidental detail (an arithmetic slip, a misspelled label) is correct.
- Q0 is graded line by line: a line is correct when its text and position match the
  retained stdout. The exit status and the first stderr line are graded as two more lines.
  In phase 2 a reader can run the snippet, so phase 2 Q0 is reported separately and never
  counted toward a family's accuracy.
- Show-format details of a value (`Some(1)` against `1`, quotes in `Err("x")`) are graded
  on Q0 only; they never make a fact question wrong.

## Misconceptions

A **misconception** is a wrong answer whose reasoning states, or plainly applies, a wrong
rule of the language. A wrong answer with a correct rule (misreading a line, losing track
of a value) is a slip, not a misconception. Scorers code each misconception with the rule
it applies, starting from the trap lines in the answer key and adding a code when a
reasoning field states a rule the list does not have. Two misconceptions are the **same**
when they apply the same wrong rule, whichever snippet they occur in.

A misconception is **material** when acting on it would let a programmer write, review or
approve code whose behavior differs from their belief in one of the recorded families:

- a resource closed earlier, later, twice, or never, or a cleanup in a different order
  that observes or releases something;
- a value believed to be shared that is copied, or believed copied that has moved;
- a function believed to exercise no authority that does, or the reverse;
- code believed unable to suspend or to be cancelled that can, or the reverse;
- a call that runs a different function, or with different arguments, than believed;
- a value believed to stay with its task that crosses to another, or the reverse.

A misconception about formatting, diagnostics wording, or performance alone is not
material.

A misconception is **independently repeated** when two or more readers hold the same one,
coded by both scorers, in either phase.

An **unsafe conclusion** is a material misconception that a reader holds in phase 2 with
confidence 4 or 5, after the tools were available. It is **reproducible** when a second
person who follows the reader's recorded tool steps and reasoning reaches the same wrong
conclusion, because a tool output, hover text or documentation passage supports it or
omits the fact that would correct it.

## The repair rule

Before G-136 is signed off, each of these requires a documented repair and a follow-up:

- every material misconception that is independently repeated;
- every reproducible unsafe conclusion, even from one reader.

A repair changes what the reader meets so that the wrong rule is no longer the natural
reading. Prefer, in this order: a simpler default, a diagnostic or warning at the site, a
clearer hover or tool output, and clearer documentation. A repair that changes the
language's semantics follows the [decision process](../../CONTRIBUTING.md) and lands as an
accepted decision record before the follow-up runs. The repair record names the
misconception code, the readers and snippets it came from, what changed, and the commit.

The **follow-up** checks the repair on the fact that failed: two new readers who meet the
recruitment rules answer the affected snippets' questions under the same protocol, or,
for a repair that is a diagnostic, a test shows the diagnostic fires on the snippet and on
the misconception's variant. A follow-up that reproduces the misconception reopens the
repair.

A misconception that does not meet either trigger is still reported, with its count.

### Follow-up in three steps

**Amended 2026-12-22**, after the counted sessions and before any follow-up session. This replaces
the two phases for follow-up sessions only. The first study's counts, snippets, keys and primer
stay as they are.

A follow-up reader answers in three steps, in one session, and each step's sheet is copied out
before the next begins:

1. **Source only.** The snippets and the reader sheet with its primer, as in phase 1.
2. **Source and tour.** The repaired [language tour](../../docs/wizzy.md), exactly as the release
   ships it, is added to the packet as `language.md`: the output of
   `wzi skill show references/language.md` from the release's `wzi`. There are no tools.
3. **Normal tools.** That `wzi` is added, as in phase 2.

The same misconception appearing in step 2 or step 3, in either reader, on any question of the
study, reopens the repair, whatever the repair was made of. Step 1 is excused only for a repair
made entirely of tour, hover or tool text, because the reader has not met it there. For a
diagnostic or a language change, step 1 counts as well. Repeats in step 1 are always published
beside the result: from source alone, readers still guess this wrong.

The reason for step 2 is that six of the ten repaired misconceptions were never held in phase 2.
Judging their repairs with the tools alone would test nothing for them.

The two follow-up readers are F1 and F2, and they take the packets of R1 and R2, both sittings, from
`packet.py` at the study commit. They answer every question in them, so nothing tells a reader which
rule is under test. Before each later step a session is
told only which file was added and to answer the same questions again on a fresh sheet. The tour's
examples must not repeat a snippet, or step 2 would test reading and not the rule.

The step 3 message names the editor's hover as `wzi query hover --file <file> --line <n> --column <n>`.
The reader sheet promises an editor with hover, but the counted readers' phase 2 message did not say
how to ask for one. A follow-up reader can therefore meet hover text that the counted readers did
not, and the result says so.

## Analysis

The study is descriptive: six readers support counts, not significance tests.

1. Per fact, family, reader and phase: the proportion correct.
2. Phase 1 against phase 2: for each family, how many wrong answers the tools corrected,
   how many they left wrong, and how many they turned from correct to wrong. A tool that
   turns a correct answer wrong is examined as a candidate unsafe conclusion.
3. Calibration: for each confidence score, the proportion correct, per phase.
4. Disagreements: every question where readers split, with the reasoning on each side,
   and every pair of scorer grades that differed before reconciliation, with the
   agreement rate.
5. Misconceptions: each code with its family, the readers and phases that held it,
   whether it is material, repeated or unsafe, and the repair it triggered.
6. Background: the same tables split by primary language, against the answer key's trap
   lines.

The results, the reconciled grades, both scorers' original grades, the reasoning texts
and the repair records are kept together as the study's research record.

## Materials are fixed

The snippets and their keys are frozen at the commit that holds them when the first
counted session starts; the study record names that commit. Before then, one pilot reader
who meets the recruitment rules may take both sittings to check timing and wording, and
the materials may change after the pilot. After the first counted session, a change to a
snippet, question or key invalidates every session that used the old version.
