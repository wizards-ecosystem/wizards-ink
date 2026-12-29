# Predictability study materials

This directory holds the materials for the semantic-predictability study: sixteen short
Wizzy programs, the questions readers answer about them, the fixed answer keys, and the
protocol that runs the sessions. Roadmap row G-030 holds on the keys agreeing with every
admitting backend; the six-reader sessions are row G-136, a public-preview gate
([ADR-0166](../../docs/decisions/0166-the-reader-study-gates-the-public-preview.md)). Their
readers are six fresh agent sessions, not people
([ADR-0218](../../docs/decisions/0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)),
so a result will show whether agents predict Wizzy, not whether programmers do. The
six sessions ran on 2026-12-19. Their findings informed
[ADR-0243](../../docs/decisions/0243-wzi-effects-says-where-each-effect-enters-a-function.md)
and the repair rule in [ADR-0166](../../docs/decisions/0166-the-reader-study-gates-the-public-preview.md).
The repairs and required follow-up remain open, so G-136 has no signed-off result.
Nothing here is language law: `docs/decisions/` and `docs/spec/`
remain authoritative, and a snippet that disagrees with them is evidence for the owner.

| Path | What it holds |
| --- | --- |
| `snippets/sNN_name.wzi` | The sixteen programs readers see, without comments |
| `expected/sNN_name.txt` | Each program's retained run: exit status, stdout, stderr, and its `wzi effects --json` facts |
| `reader-sheet.md` | What readers get: instructions, primer, confidence scale, tools, questions |
| `answer-key.md` | Each question's answer with its evidence in `expected/`; never shown to readers |
| `protocol.md` | Recruitment, independence, timing, scoring, the repair rule and the analysis |

## Prepare a reader packet

From the repository, run
`python3 evals/predictability/packet.py <full-study-commit> R1 1 /outside/study/R1-1.zip`.
Choose R1 to R6 and sitting 1 or 2. Retain the printed revision and packet SHA-256
with the facilitator, not the reader. Give the fresh reader only the extracted
packet: the unmodified sheet and eight source files in numbered reading order.
Keep the repository, answer keys and tools out of phase 1. Preparing a packet
neither runs nor qualifies a session; the [protocol](protocol.md) still applies.

## Checking the keys

No test runs the snippets at the moment; the keys in `expected/` were last compared with
real runs before the suite was cut. Before a session, run each snippet and compare it with
its key by hand. A difference means the compiler or a snippet changed: decide which is
right before touching a key, and after the first counted session a key never changes
(see [Materials are fixed](protocol.md#materials-are-fixed)).

To run one snippet the way a reader does in phase 2, work in `snippets/`:

```sh
wzi run s09_backlog.wzi
wzi effects --json s09_backlog.wzi
```

## Leftover results close in spawn order

[ADR-0163](../../docs/decisions/0163-a-scope-owns-its-childrens-leftover-results.md) and
[spec chapter 11](../../docs/spec/11-concurrency.md#taskt) say a scope closes the results
no `join` took "in spawn order", and the VM does: a scope that spawns `render("a")`,
`render("b")` and `render("c")`, joins none and prints in each result's `close`, prints
`discard a`, `discard b`, `discard c`. Earlier revisions
closed them newest first, so S14 leaves at most one result unjoined per scope and no
question asks for the order of several; adding one is a materials change for before the
first counted session.
