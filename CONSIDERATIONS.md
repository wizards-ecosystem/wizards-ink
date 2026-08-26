# Considerations — open items, conflicts, and where the work stands

- Written: 2026-08-25, at `ea69f53`
- Purpose: everything a fresh context needs to pick this up. Not normative.
- Deleted when: the queue in §3 is empty and
  [docs/spec/phase-3.5-syntax-freeze.md](docs/spec/phase-3.5-syntax-freeze.md) is gone.

---

## 1. Where things stand

Thirty-one open syntax questions were decided in one session and recorded as **ADR-0043
through ADR-0068** (26 records). The decisions are law; the compiler and the spec chapters
still largely implement the language from *before* them.

| | State |
| --- | --- |
| Decisions recorded | 26 of 26 |
| Decisions implemented | **2 of 26** |
| Spec chapters updated | 3 of 13 (04, 06, 07 — partially) |
| Corpus migrated | 0 of 17 |
| Part A readiness (A1/A2/A3) | not started |

**Implemented and green:**

- **[ADR-0043](docs/decisions/0043-try-precedence.md)** — `try` binds at the unary level
  (`6175012`). Operand parses at `PREFIX_BP` instead of `0`. `error[try-scope]` and its
  explain entry deleted.
- **[ADR-0045](docs/decisions/0045-never-expressions.md)** — `return`/`break`/`continue`
  are `Never`-typed expressions (`ea69f53`). Moved from `StmtKind` to `ExprKind` across 7
  files. `error[not-an-expression]` deleted, with `line_end` and the `newlines` index that
  existed only to build its fix-it. Verified: a `Never` in statement position does not trip
  `unused-result`.

Gates green at HEAD: `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test --all-targets` (0 failures).

---

## 2. Open questions — genuinely undecided

These are **not** in any ADR. Each needs a decision before the freeze.

### 2.1 The prelude surface is unspecified

[SYNTAX_STYLE.wzi](SYNTAX_STYLE.wzi) and several ADR examples use functions that no
document specifies and the compiler does not have. This is the largest undecided area, and
it grew because every recent decision assumed a standard library that was never enumerated:

| Used in examples | Status |
| --- | --- |
| `map_err`, `to_int`, `to_float`, `to_lower` | unspecified |
| `index_of`, `ends_with`, `contains` (List) | unspecified |
| `keys`, `values` (Map) | exist as builtins, unspecified in chapters |
| `min`, `max` | exist as builtins |
| `bit_and`, `bit_or`, `bit_xor`, `bit_not`, `shl`, `shr` | **required by [ADR-0056](docs/decisions/0056-reserved-ledger.md)**, do not exist |
| `counted()`, `List.filled()` | evidence-gated by [ADR-0067](docs/decisions/0067-set-and-deque.md) |

[ADR-0028](docs/decisions/0028-stdlib-scope.md) defines *rings*, not a surface. A chapter
enumerating the prelude is missing and should exist before the corpus is migrated, or the
migration will invent names.

### 2.2 `Heap` is deferred and the gap is real

[ADR-0067](docs/decisions/0067-set-and-deque.md) holds `Heap` back pending evidence, and
says plainly that it qualifies on the same grounds `Deque` did. Consequence, stated so it is
not discovered later: **Wizzy cannot currently solve Dijkstra, merge-k-sorted, streaming
top-k, or running median at their required complexity.** That conflicts with the stated goal
that almost every standard problem be solvable. [ADR-0068](docs/decisions/0068-leetcode-evidence.md)
is expected to produce the evidence quickly; if it does not, revisit 0067 directly.

### 2.3 Deferred, with no trigger scheduled

- Sorted map / sorted set — [ADR-0067](docs/decisions/0067-set-and-deque.md).
- Defaulted map subscript `graph[u, default: []]` — evidence-gated, but it is the fix for
  the map-of-lists boilerplate that appears in every graph program.
- The tag protocol — [ADR-0064](docs/decisions/0064-tag-protocol-deferred.md) strikes
  ADR-0037 §3 and waits for user-written trait impls. **ADR-0037 itself has not yet been
  given its correction note**, and [docs/spec/08-strings.md](docs/spec/08-strings.md) still
  publishes the struck type.

---

## 3. The work queue

Ordered by dependency. Each item names what it touches.

### 3.1 Compiler — widenings (break nothing, land first)

1. **[ADR-0053](docs/decisions/0053-line-continuation.md)** — accept trailing `.` and `?.`
   as continuations; `?.` joins the leading rule. `continues_after` / `continues_before` in
   `crates/wizc/src/syntax/parser.rs`; `incomplete()` in `crates/wizc/src/repl.rs` must
   buffer instead of refusing (the refusal message added in `82e7a2d` is deleted by this).
   `wzi fmt` keeps writing the leading form.
2. **[ADR-0051](docs/decisions/0051-ranges-are-values.md)** — `Range` becomes a type.
   Removes `error[range-position]`. **Watch:** in pattern position `a..b` must stay a range
   pattern, never a `Range` literal. `for` must stay lazy over it.
3. **[ADR-0050](docs/decisions/0050-construction-and-patterns.md)** — struct shorthand in
   construction (`User(id, name)`), and bare variants in expression position resolved
   against *this module's* enums plus the prelude, with `error[ambiguous-variant]` on a
   collision (structs and variants share the namespace for this check).
4. **[ADR-0046](docs/decisions/0046-binders-are-patterns.md)** — parameters become
   irrefutable patterns; `error[refutable-binder]`. **Watch:** `inout` parameters stay plain
   names; the `unused-binding` exemption extends to every name a parameter pattern binds.
5. **[ADR-0049](docs/decisions/0049-callable-fields.md)** — dot-call prefers a field of
   **function type**; a non-callable field never shadows UFCS; both matching is
   `error[ambiguous-call]`. Both candidate sets are already computed for today's
   `unknown-method` diagnostic in `crates/wizc/src/check/infer.rs`.
6. **[ADR-0047](docs/decisions/0047-diagnostics-are-answerable.md)** — `_name` silences
   `unused-binding`. `declare` in `infer.rs` currently exempts only bare `_`.

### 3.2 Compiler — new surface

7. **[ADR-0044](docs/decisions/0044-multi-line-strings.md)** — `"""` in the lexer, indent
   stripped to the closing delimiter's column, interpolation and escapes active.
   **`wzi fmt` must treat a `"""` body and its closing delimiter as one unit** or it will
   silently rewrite string contents and break the round-trip gate.
8. **[ADR-0065](docs/decisions/0065-type-syntax.md)** — `T?` in the type parser; `wzi fmt`
   rewrites `Option<T>` → `T?`; `Map<K, V>()` / `List<T>()` constructors; `[:]` removed.
9. **[ADR-0067](docs/decisions/0067-set-and-deque.md)** — `Set<T>` and `Deque<T>` in the
   prelude, both backends, `for`-iterable, insertion order.
10. **[ADR-0048](docs/decisions/0048-sort-by-key.md)** — `sort_by_key`, and `Desc` as a
    **compiler-known type whose `Ord` is the inverse of the structural derivation**. This
    is the one genuinely novel piece of type machinery in the queue: derivation currently
    has no notion of an inverted instance. Sort stability becomes a specified guarantee.

### 3.3 Compiler — breaking changes (land together, with migration errors)

Per [ADR-0063](docs/decisions/0063-migration-mechanics.md), each ships a machine-applicable
fix **or** a compile error naming the change. Never a silent shift.

11. **[ADR-0052](docs/decisions/0052-imports-name-their-binding.md)** — `import <path> as
    <name>` mandatory; bare `import` errors with a fix adding `as <last-segment>`.
12. **[ADR-0055](docs/decisions/0055-naming-is-checked.md)** — naming is a `wzi check`
    error; case becomes grammar (pattern resolution stops being type-directed, see §4.3);
    acronyms are words; leading `_` is lowercase-class. **Blocked on cross-file fix-its** —
    a rename must reach call sites in other modules, and today's fix-it machinery emits
    edits within one file only.
13. **[ADR-0057](docs/decisions/0057-strings-count-characters.md)** — `len` counts
    characters; `byte_count()`; `slice(range)` / `byte_slice(range)`; **`s[a..b]` removed**
    (`IndexKind::StrSlice` and the `Ty::Str` index arm in `infer.rs` go away, replaced by a
    teaching error). Both `len` and `s[a..b]` are semantic breaks with no safe automatic
    fix, so both become errors for one version.
14. **[ADR-0058](docs/decisions/0058-float-is-total.md)** — `Float` overflow and `0.0/0.0`
    panic; shortest-round-trip `Show`. Touches both backends and the golden files.
    **Watch:** this is what keeps derived `Ord` total, which item 10 depends on.
15. **[ADR-0062](docs/decisions/0062-bootstrap-subset.md)** — `fs.list_dir`, `io.eprint`,
    `exit(code) -> Never` under a **new `proc` effect**, `main` returning `()` or
    `Result<(), E>`. Each capability needs its simulated twin
    ([ADR-0030](docs/decisions/0030-deterministic-simulation.md)). A new effect name also
    touches [ADR-0034](docs/decisions/0034-effect-versioning.md)'s versioning rules.

### 3.4 Diagnostics — the shut rows

16. **[ADR-0056](docs/decisions/0056-reserved-ledger.md)** — `where` and `defer` get
    teaching errors; every shut character gets the error it can give (`;`, `@`, `#`, `$`,
    `'`, backtick, `~`, `^`, `<<`, `>>`, `\` outside a string). `::` already done in
    `ff2cf49`. Block comments already error; confirm the message matches the record.

### 3.5 Records with no code

[ADR-0054](docs/decisions/0054-boolean-operators.md),
[ADR-0059](docs/decisions/0059-docs-are-prose.md),
[ADR-0060](docs/decisions/0060-formatter-frozen.md) (riders only — see items 1, 7, 12),
[ADR-0061](docs/decisions/0061-loops-and-matching-stand.md),
[ADR-0066](docs/decisions/0066-one-symbol-one-job.md).

### 3.6 Documentation

17. Rewrite chapters **01, 02, 03, 05, 08, 09, 10, 11, 12, 13** for the decisions above.
    04, 06 and 07 are partially done and should be re-read against the full set.
18. Add the **prelude surface** chapter (§2.1).
19. Give [ADR-0037](docs/decisions/0037-surface-forks.md) its §3 correction note (§2.3).
20. Update [ROADMAP.md](ROADMAP.md)'s v0.4 gate to name syntax stability
    ([ADR-0063](docs/decisions/0063-migration-mechanics.md) §P3).

### 3.7 Corpus and readiness

21. Migrate `examples/v0.1` and `examples/v0.2` (17 programs) with `wzi fix`.
22. **A1** — extract 332 embedded test programs to `.wzi` fixtures so `wzi fmt` can reach
    them. This is the largest manual cost in any syntax change and it grows every week.
23. **A2** — spec fence checker. Must also catch *prose* claims: two of the four Part B
    defects were prose, not fences.
24. **A3** — second-model corpus run.
25. **[ADR-0068](docs/decisions/0068-leetcode-evidence.md)** — build the graded problem
    catalogue in `generated/problems/`, spanning all fourteen categories, each with its
    stated complexity bound. This is what settles `Heap` (§2.2).
26. **Delete** [docs/spec/phase-3.5-syntax-freeze.md](docs/spec/phase-3.5-syntax-freeze.md)
    and this file.

---

## 4. Conflicts and tensions

Decided things that pull against each other. None is a defect; each is a place where a
future change must not be made naively.

### 4.1 Keeping `&&` closed the door on bitwise operators

[ADR-0054](docs/decisions/0054-boolean-operators.md) keeps `&&`/`||`, and `&` was already
the `inout` marker while `|` was the or-pattern separator. So bitwise operations **must** be
functions ([ADR-0056](docs/decisions/0056-reserved-ledger.md)) — and those functions do not
exist yet (§2.1). Anyone reopening `and`/`or` should know that switching now frees nothing,
because both characters were spent before the question was asked.

### 4.2 Naming enforcement has exactly one escape, and it is not a suppression

[ADR-0047](docs/decisions/0047-diagnostics-are-answerable.md) forbids suppression forever;
[ADR-0055](docs/decisions/0055-naming-is-checked.md) makes non-canonical names an error. The
only way out is the component boundary's `as "foreignName"` clause, which constrains
[ADR-0026](docs/decisions/0026-interop-components.md). **Do not add an exemption** — an
exemption is a suppression wearing a different name.

### 4.3 Case becomes grammar, so pattern resolution must change

Today a bare name in a pattern is a variant if the scrutinee's enum has one, else a binding
(`bind_path_pattern`, `crates/wizc/src/check/infer.rs`). That is type-directed, and it makes
`match color { red => ... }` a silent catch-all.
[ADR-0055](docs/decisions/0055-naming-is-checked.md) makes case grammar, so this must become
case-directed, with a "did you mean `Color.Red`?" note when a lowercase name matches a
variant case-insensitively. Item 12 and item 3 must land together or neither is coherent.

### 4.4 `Desc` cannot be written in Wizzy

[ADR-0048](docs/decisions/0048-sort-by-key.md) needs an `Ord` that inverts the structural
derivation, which [ADR-0024](docs/decisions/0024-derived-traits.md) forbids writing by hand.
`Desc` is therefore compiler-known, like `Option` and `Range`. Recorded honestly in the ADR;
do not let it become a precedent for user-defined orderings.

### 4.5 Float totality is load-bearing for sorting

[ADR-0058](docs/decisions/0058-float-is-total.md) exists partly so derived `Ord` stays
total. If Float totality is ever relaxed, `sort`, `sort_by_key` and `Desc` all lose their
definedness on float keys, and there is nowhere in the language for a partial order to live.

### 4.6 `..` does two jobs on purpose

[ADR-0066](docs/decisions/0066-one-symbol-one-job.md) keeps `..` as both a range and a
struct-pattern rest, against its own rule, because `..` versus `...` is a distinction the
eye cannot make reliably. The rule serves readability, not symbol accounting.

### 4.7 One evidence process, two sources

[ADR-0068](docs/decisions/0068-leetcode-evidence.md) adds a source, not a process. Both it
and [ADR-0041](docs/decisions/0041-evidence-source.md) triage into the same three buckets
and terminate in the same records.

---

## 5. Implementation notes found the hard way

- **Multi-line `perl -0pi -e` is unreliable on this repo's `.rs` files.** Line endings
  defeat `\n` in patterns; several substitutions silently matched nothing. Use the `Edit`
  tool for multi-line source changes, or `perl` with `\r?\n` throughout.
- **Doc-link depth differs by directory.** `crates/wizc/src/*.rs` uses `../../../docs/...`;
  `crates/wizc/src/check/*.rs` and `crates/wizc/src/syntax/*.rs` need
  `../../../../docs/...`. `cargo test --test links` catches it.
- **`is_expr_kind` in `lower.rs` deliberately excludes** `BreakStmt`/`ContinueStmt`/
  `ReturnStmt`. They are statement node kinds reached directly by `lower_expr`; adding them
  would make `expr_children` treat them as expression children of a block.
- **One flaky test observed**: `crates/wzi/tests/serve.rs::every_query_answers` failed once
  against a stale binary and passed on re-run. Not reproducible.
- **The `wzi` binary used for manual checks is `./target/debug/wzi`** and needs a `cargo
  build` first; running it from a subdirectory after a `cd` is the usual cause of "no such
  file".

---

## 6. Housekeeping

- **`docs/os-userland.md` was committed by accident** in `6175012` (a `git add -A -- crates
  docs` swept it in). It is user-authored work, unrelated to that commit's message. Its
  README index row is still uncommitted, so the repo is momentarily inconsistent. Either
  commit `README.md` or move the doc out of that commit.
- **`README.md` has one uncommitted line** — the index row for the above.
- **[SYNTAX_STYLE.wzi](SYNTAX_STYLE.wzi)** is a review artifact: 13 standard problems
  written in the decided language. It does not compile, by design, and it uses the
  unspecified prelude functions in §2.1. It is the fastest way to see the whole surface at
  once, and should be deleted or moved into `generated/problems/` when
  [ADR-0068](docs/decisions/0068-leetcode-evidence.md) is executed.
- The phase-3.5 slate carries a status block saying the records govern where its text
  disagrees. That block is the only thing keeping the repo self-consistent until §3.6 is
  done.
