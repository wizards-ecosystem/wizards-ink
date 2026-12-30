# ADR-0174: Evidence lives outside the tree and a declaration is a page plus a tag

- Status: accepted
- Date: 2026-11-02
- Amends: [GOVERNANCE.md](../../GOVERNANCE.md) in where a declaration's record lives,
  [ADR-0085](0085-the-core-gate-is-an-executable-relation.md) in what checks the gate,
  [ADR-0042](0042-theory-sequencing.md) in its exemption for `docs/research/`, and
  [ADR-0148](0148-checks-run-in-tiers-and-rows-are-declared-in-batches.md) in where a declaration
  and its evidence live, [ADR-0167](0167-the-integrator-declares-m1-rows-as-release-delegate.md) in
  its lines that `apply` indexes the record and that a delegated record is a `declaration` record in
  the research index, and [ADR-0171](0171-quiet-host-measurements-run-on-the-laptop-runner.md) in
  retaining `gate-<date>.json` under `benchmarks/`
- Amended by: [ADR-0204](0204-the-core-gate-is-an-exhaustive-match-and-corpus-coverage.md) in
  decision 5 and the `core_law.rs` sentence of its acceptance, and [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) in decision 6
  (a record changes only by a retargeted link, a header line and a dated note) and the restore
  sentence of its Interactions, and [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md)
  in who the declarer of decisions 2 and 4 is and in the `declare_rows.py` sentence of its Interactions

### Amendment, 2026-12-29

[ADR-0266](0266-private-studies-publish-a-validated-summary.md) replaces public retention of
private study payloads with a validated public summary and hash commitments. Full private
retention and independent review remain required. The original decision below records the
earlier retention arrangement.

## Problem

A checkout carried 228 MB, and 201 MB of it was logs and evidence: `docs/research`, the audit
suite's results, comparison inputs and dated benchmark records. More than half of the Markdown was
the same material. The compiler reads almost none of it, and most of what depended on it was tests
that policed the logs themselves. A contributor searching the tree met dated records before the
law, and every declaration added to the pile: the M1 record alone is 140 KB with 299 Markdown links, 219 of them into raw artifacts. The
existing rule that a change needs no new audit or plan file did not stop the growth, because
nothing failed when one was added. The owner decided on 2026-11-02 that the logs leave the tree.

## Program

The gate is the program, as it is for the other process records. The worked cases are the M0 and
M1 declarations, which [docs/declarations/](../declarations/m1.md) identifies with one page each, and
the G-023 row, whose record that page finds at the tag.

## Decision

**Evidence lives outside the tree, and a declaration is one page in `docs/declarations/` plus an
annotated tag that reaches its record and evidence. The page identifies; the record binds.**

1. The tree holds law, teaching, test inputs and the current status and plan. Studies, audits,
   implementation records, run logs, dated measurements and raw results are not tracked on `main`.
   What happened is in git, the commit and the pull request.
2. A declaration page is `docs/declarations/mN.md`, one per milestone. For each revision declared it
   makes one claim: these rows were declared held at this revision, on this date, by this declarer,
   under this record. It states those identifying facts, the record's link at the tag with its
   SHA-256, and the row ids as a plain list, and it tells a reader that a row is held only as its
   record states. The record carries what ADR-0148 and [GOVERNANCE.md](../../GOVERNANCE.md) require a
   declaration to bind, row by row: the required tests, retained evidence, limitations, compatibility
   promise, artifacts and public wording. A page never summarizes them, because a summary cannot carry
   a caveat faithfully, and [STATUS.md](../../STATUS.md) states current limitations. A held roadmap row
   carries its decision and a link to the page, and there is no index to update. Quiet-host records
   such as ADR-0171's gate files are retained outside the tree and cited by SHA-256 in the record.
3. Everything that left the tree on this record stays reachable at the annotated tag
   `evidence-2026-11`, on the last commit that tracked it, through links of the form
   `https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/<path>`. History is not
   rewritten, and no release asset is attached.
4. A later declaration writes its record and bundle outside the tree. To publish them the declarer
   places a new annotated `evidence-*` tag on a commit outside `main` whose tree adds the bundle
   under `evidence/`, and the page links the record at that tag. An evidence tag is never a `v*` tag, which would start the release
   workflow.
5. ADR-0085's gate is checked by `crates/wizc/tests/core_law.rs` alone. The foundation law matrix
   is frozen at the tag and no longer has to index each decision. ADR-0042's exemption for
   `docs/research/` lapses because the directory is gone: `a_guarantee_names_its_evidence` reads
   every page under `docs/`.
6. A record's text keeps its meaning. A link in a decision record that pointed at a removed path
   changes to the tag by path alone, and no other word of the record changes.

## Rejected

- **Keeping the evidence in an archive directory.** The bytes, the search results and the policing
  tests all stay, and the Problem is unchanged.
- **Rewriting history to shrink the clone.** It would change the revisions the declarations bind,
  `80cf76c` among them, and that identity is what a declaration is for.
- **A release asset for the bundle.** Publishing an artifact is the owner's act under
  [GOVERNANCE.md](../../GOVERNANCE.md), and a tag already reaches every byte without one.
- **A private record as the evidence.** A public claim cannot rest on a page its reader cannot open.
  The private record keeps plans; the launch playbooks moved there on this record because they are
  plans, and no claim cites them.
- **A second repository for evidence.** A tag in this repository reaches the same bytes with one
  mechanism fewer, and each link stays bound to the revision next to it.

## Interactions

- **Memory, effects, authority, concurrency:** none. No Wizzy program changes meaning.
- **Tooling:** `scripts/declare_rows.py` writes the record and reports to a directory outside the tree
  and only the identifying section to the page in `docs/declarations/`. The audit harness reads retained JSON restored from the tag by
  [`scripts/restore_evidence.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-15-m2/scripts/restore_evidence.py), and the removed paths are ignored so a restored copy leaves a clean
  tree. CI and the merge tier restore first and fail if the tag cannot be fetched; on a developer's
  machine without the data, the tests that read it skip and name the command. The document tests and
  the site read what git lists, so a restored directory cannot fail them.
  [`crates/wizc/tests/leetcode.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/leetcode.rs) reads only what stays.
- **Native and component boundaries:** none.
- **Self-hosting:** none.

## Migration status

Greenfield incubation under [ADR-0126](0126-stability-is-earned-in-stages.md). No pinned project is
affected, no source compatibility is involved, and no migration epoch or targeted diagnostic is
created. A permalink returns 404 until the repository is public.

## Acceptance

`the_tree_keeps_no_logs_of_its_work` and its control in [`crates/wizc/tests/law.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/law.rs) refuse a tracked
path that left, an unlisted `docs/` directory or root page, a date in a path under `docs/`,
`benchmarks/` or `evals/`, and a tracked `.log`, `.lcov` or `.gz`.
`every_roadmap_row_is_well_formed_and_acyclic` and `every_declaration_page_binds_its_rows` in
[`crates/wizc/tests/records.rs`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/crates/wizc/tests/records.rs) hold every ledger item to a row, a held row to its page, and a page to
its revision, date, record link and digest, and row ids. [`scripts/test_declare_rows.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_declare_rows.py) holds the tool
to writing the record outside the tree, asking for a limitation per row there, and writing only a
pointer to the page. [`scripts/test_restore_evidence.py`](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11-09/scripts/test_restore_evidence.py) holds the restore to failing rather than
skipping when the tag cannot be fetched or lacks the data. `core_law.rs` keeps ADR-0085's gate.

## Rationale

Records are not the reference: peers keep decisions beside the code and measurements elsewhere, and
Wizzy's tests bind its decisions to its code, so those stay. A permalink keeps every citation
checkable while the checkout, the search and the review surface hold only what is current. A soft
rule did not hold this, so a failing test does.

## Revisit if

A reader or a release needs evidence the tag cannot serve, for example if the repository opens and
a tag link stops being a stable way to reach a large file. The superseding record moves the bundle
to a release asset, not back into the tree.

**Amended 2026-11-16 by [ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md).** Beyond decision 6's retargeted link, an accepted record changes only by a header line naming the record that amends it and a dated amendment note at its end that points at that record; no sentence is rewritten in place. `scripts/restore_evidence.py` left the tree on 2026-11-15, so the Interactions' "CI and the merge tier restore first and fail if the tag cannot be fetched" and the skip on a machine without the data describe nothing that exists: no CI step, tier or test restores or reads retained evidence, and a reader reaches it by its link at the tag. The tests this record's Acceptance names were retired on 2026-11-14; what they held is kept by review at each milestone ([ADR-0213](0213-ten-corrections-close-the-m3-records-audit.md) item 3).

**Amended 2026-11-21 by [ADR-0218](0218-the-integrator-holds-a-milestone-on-retained-evidence-and-fresh-agents-stand-in-for-outside-readers.md).** From M3 on, "the declarer" in decisions 2 and 4 is the integrator named in [docs/lanes.md](../lanes.md), who holds the milestone with no separate owner declaration. A page's claim is now that these rows were held at this revision, on this date, by the integrator, under this record. The page and the annotated `evidence-*` tag are unchanged, and ADR-0218 reaffirms them. `scripts/declare_rows.py` left the tree on this date, so the Interactions' tooling sentence describes the tool as it was. The integrator writes the record by hand from the retained manifests, outside the tree, and writes the page's section itself.
