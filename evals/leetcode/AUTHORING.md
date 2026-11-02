<!-- WZAUDIT: authoring guide; historical idiom verification was reported at d2e9519. -->

# Writing an audit problem file

You are testing Wizzy, not fixing it. A problem file is evidence: a faithful, idiomatic
attempt at a LeetCode problem in the language the spec describes, plus the record of what
got in the way.

The original guide reported verification against `wzi 0.0.1` at `d2e9519`. That is
historical evidence, not verification of a new file or the current compiler. Current
law, [review records](https://github.com/wizards-ecosystem/wizards-ink/tree/evidence-2026-11/evals/leetcode/results) and the source-bound [manifest](problems/manifest.json)
take precedence over an old symptom or an archived author status claim.

## Hard rules

1. Edit only under `evals/leetcode/problems/` and `evals/leetcode/probes/`. Never touch
   `crates/`, `docs/`, `examples/`, or the harness. Never run `git` or `cargo`.
2. Never widen authority to make something pass. A solution needs no `uses` clause at all;
   only a `fn main() uses io` that prints does, and `main` is optional.
3. Read the law before calling something a bug: `docs/spec/*.md` and `wzi explain <code>`.
   A spelling the spec answers is your mistake; fix it and move on.
4. Do not describe a known finding again. Cite its ID (see the [findings index](https://github.com/wizards-ecosystem/wizards-ink/blob/evidence-2026-11/evals/leetcode/FINDINGS.md)) in the header.
5. Preserve required original constraints, assertions and existing workloads. If a
   compiler limitation prevents completion, record the incomplete result and its finding;
   do not reduce the input, omit the assertion or claim that a commented test was run.
   Repair author mistakes against the law without weakening what the test must establish.

## File shape

Name: `problems/lcNNNN_snake_slug.wzi`, four-digit id, letters and digits only in the
slug, and an underscore is never followed by a digit (`lc0015_three_sum.wzi`, not
`lc0015_3sum.wzi`). The compiler rejects non-canonical module names before reading the file.

```wzi
// WZAUDIT: LeetCode 1 "Two Sum" (Easy, Arrays & Hashing)
// Audit-suite program, not an accepted example. See evals/leetcode/README.md.
// Verification: source-bound records are retained in ../results/.
// Findings: none

fn two_sum(numbers: List<Int>, target: Int) -> (Int, Int)? {
    var seen = Map<Int, Int>()
    for i in 0..numbers.len() {
        let needed = target - numbers[i]
        match seen[needed] {
            Some(j) => return Some((j, i))
            None => { seen[numbers[i]] = i }
        }
    }
    None
}

test "leetcode examples" {
    assert two_sum([2, 7, 11, 15], 9) == Some((0, 1))
    assert two_sum([3, 2, 4], 6) == Some((1, 2))
    assert two_sum([3, 3], 6) == Some((0, 1))
}

test "no pair" {
    assert two_sum([1, 2, 3], 100) == None
    assert two_sum([], 0) == None
}

test "additional size stress beyond the original bound" {
    var xs = List<Int>()
    for i in 0..20000 {
        xs.push(i * 2)
    }
    assert two_sum(xs, 39998 + 39996) == Some((19998, 19999))
}
```

Every file includes the official examples, relevant boundary cases, and the original
maximum sizes, depths and value ranges. Empty inputs or larger stress workloads are
extensions when the original contract excludes them; label them separately. The sample
above illustrates file structure and an additional workload, not complete Two Sum
coverage. A large input or a fast run does not establish a complexity bound.

Keep the verification header stable. Mutable formatting, checking, review and execution
status belongs in `problems/manifest.json` and `results/`. Lasting contract or coverage
gaps belong in separate concise source comments; a completed run updates its evidence
record, not the source header.

Use an independent oracle on bounded generated cases where practical. Backend agreement
alone is not an oracle. Account for materialized collections, copy-on-write detachment,
output storage and any original operation bans. Preserve missing coverage as an explicit
gap. `fn main` is not required; `wzi test` runs test blocks without one.

## Verify, in this order

```sh
wzi fmt evals/leetcode/problems/lcNNNN_slug.wzi          # rewrites to canonical form
wzi check --deny-warnings evals/leetcode/problems/lcNNNN_slug.wzi
wzi test evals/leetcode/problems/lcNNNN_slug.wzi
wzi test --tree-walk evals/leetcode/problems/lcNNNN_slug.wzi
```

A file is `pass` only when all four are clean, both backends report nonempty agreeing
test results, and the harness retains matching source, compiler-input and executable
identities. These direct commands are local checks; a verification header cannot replace the
[harness evidence](harness/README.md). A file pass does not establish an omitted original
constraint or identity observation. Record timing as an observation with its workload
and environment; do not infer scaling or a performance grade from a test label.

## Verified idioms

The original author reported these idioms clean on both backends at `d2e9519`.
Their signatures remain governed by the current spec and prelude inventory.

| Need | Spelling |
| --- | --- |
| Growable array | `var xs = List<Int>()` or `var xs: List<Int> = []`; `xs.push(v)`; `xs.pop()` gives `Option` |
| Fixed array, grid | `filled(n, 0)`; `var g = filled(rows, filled(cols, 0))`; `g[r][c] = v`; `g[r][c] += 1` |
| Index, slice | `xs[i]` traps out of range; `xs.get(i)` answers `Option`; `xs[a..b]` and `xs.slice(a..b)`; `xs[3..1]` panics |
| Sort | `xs.sort()`; `xs.sorted()`; `xs.sort_by_key(fn(x) { (Desc(x.score), x.name) })` |
| Search | `xs.contains(v)`; `xs.index_of(v)`; `xs.insertion_point(v)` is the lower bound in a sorted list |
| Min, max | `min(a, b)`, `max(a, b)`, `xs.min()`, `xs.max()` (both `Option`), `abs(x)`, `x.abs()` |
| Swap | `xs.swap(i, j)`; `(a, b) = (b, a)` on two `var`s |
| In-place loop | `for inout x in &xs { x *= 2 }` (List only, plain name binder) |
| Map | `var m = Map<String, Int>()`; `m[k] = v`; `m[k]` is `Option`; `m[k] ?? 0`; `m.remove(k)`; `m.contains_key(k)`; `m.keys()`; `m.values()`; `for (k, v) in m` in insertion order |
| Map of lists | `m.insert_if_absent(k, [])` then `m[k].push(x)`, which updates the inner list in place |
| Set | `var s = Set<(Int, Int)>()`; `s.add(p)`; `s.contains(p)`; `s.remove(p)`; iteration in insertion order |
| Stack | a `List` with `push` and `pop`; `while let Some(top) = stack.pop() { ... }`; `stack.last()` peeks |
| Queue, deque | `Deque<T>()` with `push_back`, `push_front`, `pop_front`, `pop_back`, `front`, `back`, `len` |
| Min-heap | `var h = Heap<Int>()`; `h.push(v)`; `h.pop()`, `h.peek()` are `Option` |
| Max-heap | `Heap<Desc<Int>>()`; `h.push(Desc(v))`; `h.pop()?.inner()` reads the value back |
| Heap of pairs | `Heap<(Int, String)>()` orders lexicographically; `Heap<(Desc<Int>, String)>()` mixes directions |
| Tuples | construct `(a, b)`; read only by destructuring `let (a, b) = p`; no `.0` |
| Pattern match | literals, ranges `1..=9`, or `0 \| 1`, guards `x if x > 0`, tuple `(0, _)`, variant `Some(x)`, struct `User(name, ..)` |
| Absent | `Option`: `?? default`, `?? return None`, `?? break`, `?? continue`, `.unwrap()`, `.is_some()`, `.map(f)`, `if let Some(x) = o { } else { }` |
| Failure | `Result`: `try f()` inside a `Result`-returning fn; `.unwrap_or(v)` |
| Strings | `s.chars()` is `List<String>`; `s.chars()[i]`; `s.len()` counts code points; `s.slice(a..b)`; `s.split(",")`; `parts.join("")`; `s.trim()`; `s.contains(t)`; `s.starts_with(t)`; `s.replace(a, b)`; `s.to_lower()`; `s.repeat(n)`; `"a".code_point()`; `97.character()` is `String?`; `"42".parse_int()` is `Result`; `"{x}"` renders any `Show` value |
| Build a string | push pieces to a `List<String>` and `join`; there is no string `+` |
| Char arithmetic | `c.code_point() - "a".code_point()` |
| ASCII classes | `c.is_ascii_digit()`, `c.is_ascii_alpha()`, `c.is_ascii_alphanumeric()`, `c.is_ascii_space()` |
| Integers | `Int` is 64-bit, overflow traps; `a.checked_add(b)` answers `Option`; `-7 / 2 == -3`; `-7 % 2 == -1`; `&`, `\|`, `^`, `~`, `<<` and `>>` are the bit operators, and a shift count outside `0..63` traps; `Int8` to `Int128` and `Uint8` to `Uint128` exist, converted explicitly as `Uint8(n)` |
| Floats | `Float(n)`, `Int(x)` truncates, `sqrt(x)`; `Int` and `Float` never mix silently |
| Recursion | ordinary; recursive `struct` through `List<Node>` or `Node?`; recursive `enum` directly |
| Closures | `xs.filter(fn(x) { x > 1 }).map(fn(x) { x * 10 })`; a callback passed straight to `map`, `filter`, `sort_by_key` may mutate captured `var`s |
| Loops | `for x in xs`, `for i in 0..n`, `for i in 0..=n`, `while cond`, `while let PAT = e`, `loop { ... break }`; `break`/`continue` take no label |
| Comparisons and bits | `0 <= i < n` chains in one direction; `a & b`, `a ^ b`, `x >> 1`, `x.count_ones()`; there is no `&=` or `\|=` |
| List helpers | `xs.sum()` (List<Int>), `xs.count(f)`, `xs.any(f)`, `xs.all(f)`, `xs.last()`, `xs.reversed()`, `xs.to_set()`, `(a..b).to_list()`; `xs[a..b]` and `xs.slice(a..b)` share the list's storage, and the [cost model](../../docs/design/memory.md#cost-model) names the generic paths where a slice still copies (WZA-011) |
| Imports | `import std.env` and `import std.fs`; an `as env` alias that repeats the last segment is a warning |
| Early exit | `return` anywhere; `return` and `break` are `Never`, so `let v = opt ?? return None` |
| Tests | `test "name" { assert cond }`; `assert a == b` prints both sides on failure; `assert cond, "msg {x}"` |
| Structs | `struct P { x: Int, y: Int }` on separate lines; `P(x: 1, y: 2)`; `var p = ...; p.x = 3`; functions taking `inout P` are dot-callable: `p.record(4)` |
| Generics | `fn largest<T: Ord + Copy>(xs: List<T>, fallback: T) -> T`; bounds `Show`, `Eq`, `Ord`, `Hash`, `Copy` |

## Verified gotchas

These symptoms were recorded during the historical audit. Some are current rules, some
are planned changes, and some have later repairs. Cite the finding and affected revision
when reporting an incomplete result; the old symptom is not a current run.

| Symptom | Cause | What to do |
| --- | --- | --- |
| `unparsed-hole` then three more errors on a `"{"` | every `{` in a string, including a test title, opens a hole (spec/08) | write `"{{"` and `"}}"`; the cascade is WZA-005 |
| `exclusivity` on `xs.swap(0, xs.len() - 1)` or `xs.push(xs.len())` | historical WZA-003; two-phase calls (ADR-0136 item 1, G-040) now evaluate every ordinary argument before exclusive access begins | write the argument in place; `exclusivity` now means two overlapping `inout` places or a closure argument that touches one |
| `escaping-capture` on `let add = fn(y) { total += y }` | a closure bound to a local is treated as escaping | inline the closure into the call, or thread state through `inout` parameters of a top-level fn; WZA-004 |
| six errors starting `unused-result: this fn({error})` on `fn` inside `fn` | nested function declarations do not exist | make it a top-level fn; WZA-006 |
| `call depth limit reached` around 4,000 frames | historical fixed-limit panic; [spec/07](../../docs/spec/07-errors.md#guest-call-depth-budget) now specifies the declared guest-call budget, with current G-027 evidence in [STATUS.md](../../STATUS.md) | retain the original depth and report any budget-limited result; an iterative algorithm must still meet every original requirement, including any recursive follow-up; WZA-002 |
| VM cleanup ownership failure during a depth-limit exit | historical WZA-001; ownership repair and focused regression evidence landed at `a9cf638` | use the separately attested candidate result and retain required workloads; the ownership repair does not close G-027 or establish full-suite success |
| `noncanonical-name` on `leaf_15` or `lc_1_two_sum` | underscore followed by a digit | `leaf15`, `lc1_two_sum` |
| a local binder such as `query` is rejected | claimed words remain reserved even before their feature ships (spec/01, ADR-0056) | choose an ordinary identifier such as `probe_word`; the same rule applies inside test fixtures |
| `unknown-method: no in-scope function index_of takes String first` | `index_of` exists for `List`, not `String` | search `s.chars()` or use `contains`; record as missing prelude surface |
| `s[0]` rejected | strings are not indexable (spec/08) | `s.chars()[0]` |
| `a + b` on strings rejected | no string `+` (spec/08) | `"{a}{b}"` or push and `join` |
| `unused-result` on a bare call | discarded values must be written `let _ = f()` | do that |
| `p.0` is a parse error | tuples destructure only (spec/04) | `let (a, b) = p` |
| `1 + 2.0` rejected | no numeric coercion (spec/03) | `Float(1) + 2.0` |
| `xs.push(..)` on a `let` | `let` is immutable (spec/02) | `var` |
| `expected a newline or , between match arms` at an `=` inside an arm | assignment is a statement; an arm body is an expression or a block (spec/06) | `None => { seen[k] = i }` |
| value-returning function ends with a `loop` containing `return` arms | all loops are unit-valued statements (ADR-0117), so the function's trailing loop does not supply its result | let the loop establish the result state and use the actual result expression after it; do not append an unreachable fallback |
| `for i in n..0` runs zero times | ranges never count down (spec/04) | `for k in 0..n { let i = n - 1 - k }` |

Compiler stack safety and guest execution budgets are separate gates. Neither a repaired
compiler stack nor historical advice to stay below a smaller depth establishes that an
original maximum-depth algorithm case passes. Retain previously commented required
cases as missing coverage until an unchanged full requirement is implemented and run.

## Prelude surface not present

These are absent from `docs/spec/prelude-inventory.md` today. Note each one you miss as a
friction item with the spelling you used; do not invent one. WZA-015 keeps the current
evidence for each.

`first`, `insert(i, v)`, `remove(i)` on lists, `fold`/`reduce`, `enumerate`,
`zip`, `flatten`, `dedup`, `chunks`, `windows`, reversed ranges, open-ended slices
(`xs[i..]`), `index_of`/`find` on `String`, `char_at`, `reverse` on `String`,
`to_string` (use `"{x}"`), `pow`, `gcd`, `log2`, `Int` parsing with a radix, `sort_by`
with a comparator (only `sort_by_key`), binary search by key (only `insertion_point`),
`Map.entries()` (use `for (k, v) in m`), `Set.to_list()` (iterate).

## What to return

Record each file's status in its results artifact: how many verify iterations it took,
and every friction item
with the exact snippet, the diagnostic or behavior, the spec sentence you checked, your
classification (`bug`, `limitation`, `gap`, `author_error_fixed`), the workaround, and
the known finding ID if one applies. Also list the prelude functions you missed, an honest
line-count comparison with the Python solution you would have written, and the one or two
places where the Wizzy version is cleaner or worse than Python, Rust, and Go.
