# 04. Salsa ownership, and an unfiled decision

Severity: high. This is the one place where the change ships an interim mechanism
that its own author has already concluded cannot work, while the decision to
replace it exists only in a directory that `cargo clean` deletes.

## The situation

Three facts, each independently verifiable:

1. **The tree still runs on Salsa.** `Cargo.toml:27` pins `salsa = "=0.28.2"`,
   and `crates/wizc/src/db/` is built on it.
2. **The tree adds an application-side mirror of Salsa's internal ownership.**
   `crates/wizc/src/db/lifecycle.rs` (314 lines, new and untracked) counts
   Salsa-owned objects from outside with `AtomicUsize` counters and charges them
   through a set of constants: `SALSA_OWNER_NODES`, `SALSA_INPUT_SLOT_WORK`,
   `SALSA_INPUT_FIELD_WORK`, `SALSA_PROGRAM_FILE_HANDLE_WORK`,
   `SALSA_MEMO_ALLOCATION_WORK`, `SALSA_MEMO_HEADER_WORK`,
   `SALSA_REVISION_ORIGIN_WORK`, `SALSA_MEMO_OUTPUT_HANDLE_WORK`. Nine such
   constants in `db/` are defined as `= 1`. It is wired into `db.rs`,
   `db/input.rs`, `db/queries.rs` and `db/frontend.rs`.
3. **A draft decision argues that mirror cannot work.**
   `target/adr-0143-query-state-draft.md`, proposed 2026-09-12, says exactly
   this:

   > An application mirror cannot repair this. It would have to reproduce Salsa's
   > private memo-validation and revision logic to predict whether a call takes
   > the cold path, and an event hook observes the allocation after it happened.
   > Charging every call as cold would be a proxy for hidden state rather than
   > accounting for the owner that actually exists.

   Its decision is to remove the Salsa query spine and have the stage-0 compiler
   own a compact incremental spine behind the existing `RootDatabase` facade. It
   supersedes ADR-0018's Salsa requirement.

`STATUS.md` already records the underlying gap honestly: "Salsa-owned inputs,
memos, revisions and final database destruction do not yet have a bounded
retirement contract."

## The two problems

### F4.1 The decision is unfiled and sits where it will be lost

`target/` is gitignored, and `cargo clean` removes it. An architectural decision
that supersedes an ADR is currently one build command away from deletion, and it
is invisible to anyone reading the repository.

`AGENTS.md` makes design docs law and points supersession at the process in
`CONTRIBUTING.md`. A draft is allowed to be a draft, but it belongs in the
decision process, not in a build directory.

Move it to a tracked location and run the supersession process on it. If the
owner is not ready to decide, it is a `proposal` lifecycle record in
`docs/research/`, which the index already supports and which states plainly that
the record decided nothing. Either way it stops being disposable.

Acceptance: the draft exists in a tracked path, indexed, with a lifecycle label
that matches its status, and ADR-0018's Salsa clause is either superseded or
explicitly still standing.

### F4.2 The mirror charges a nominal 1 for costs it cannot see

Nine `SALSA_*_WORK` constants in `db/` are `= 1`. They stand for real allocations
whose size Salsa does not expose: claim-table insertion and growth, a dependency
set, a boxed memo, retained `deleted_entries` replacements, 128-entry input
pages, and the implicit `check_memo::interned_arguments` ingredient the draft
describes.

Charging 1 for these is not accounting, it is a placeholder that makes the ledger
balance. The compiler's published promise is exact, deterministic accounting with
refusal one unit short of the need. For everything Salsa owns, the ledger is
currently a constant unrelated to the quantity it names.

To be fair to the code: no comment in `db/lifecycle.rs` claims otherwise, and no
"approximate" or "estimate" wording was found anywhere in the new modules. The
defect is that the constants read like measurements and are not labelled as
stand-ins.

Until the decision in F4.1 is made, the minimum repair is honesty at both ends:

- Name the constants for what they are, or comment the block once to say these
  stand in for third-party allocations the engine does not expose.
- Keep `STATUS.md`'s admission of the gap, and make sure no record claims bounded
  retirement over Salsa-owned state on the strength of these counters.

Acceptance: either the spine decision lands and the mirror goes away, or the
mirror's constants say what they are and no document claims a bound they do not
establish.

## What not to do

Do not tune the nine constants to make a memory gate pass. Their problem is not
that the numbers are wrong, it is that no number is derivable. That is the
argument the draft already makes, and it is a good one.

## A note on the draft itself

The draft is strong work: the failing path is named concretely (a cold tracked
query, the `SyncTable` insert before `WillExecute`), the alternatives are weighed
rather than dismissed, and vendoring is rejected for a stated reason. Its
"Program" section is a real acceptance procedure rather than a wish. Whatever the
owner decides, this document should not be the thing that gets deleted by a build
command.
