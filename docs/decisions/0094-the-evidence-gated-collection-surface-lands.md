# ADR-0094: The Evidence-Gated Collection Surface Lands

- Status: accepted; heap-ordering clause superseded by
  [ADR-0111](0111-a-heap-has-multiset-equality-but-no-language-order.md)
- Amended by: [ADR-0178](0178-standard-library-gaps-are-decided-per-gap.md) (the map entry bullet: a grouped insert is `insert_if_absent` plus the keyed place)
- Date: 2026-08-29
- Extended by: [ADR-0165](0165-list-any-stops-at-the-first-match.md) (`List.any`)
- Amends: [ADR-0067](0067-set-and-deque.md), [ADR-0028](0028-stdlib-scope.md),
  [ADR-0089](0089-characters-convert-to-code-points.md)

## Problem

[ADR-0067](0067-set-and-deque.md) admitted `Set` and `Deque` and held everything else back
in one sentence: "`Heap`, a frequency-counting function, a filled-list constructor, a
defaulted map subscript, and any sorted map or set. Each is a plausible addition and **none
has a failing program recorded against it yet**." It named
[ADR-0068](0068-leetcode-evidence.md) as the mechanism that would produce those programs
and predicted `Heap` would be the first thing it named.

The mechanism ran. The [graded catalogue](../../generated/problems/) is thirty-six records
with a structured `bucket_three` field, and nineteen findings sit in it. This record spends
the ones that name a missing operation, and says what it does not spend and why.

| Recorded | Records | Evidence |
| --- | --- | --- |
| A `List` cannot be made at a size with a repeated value | 5 | every DP table opens with a three-line fill loop |
| No character classification | 3 | ASCII lexing and traversal read substantially worse |
| Lists cannot be concatenated | 1 | every merge of two lists is a hand-written loop |
| No binary search over a sorted `List` | 1 | the lower-bound loop is rewritten by hand |
| No value-returning `sorted` | 1 | a sorted key costs three lines |
| Strings cannot be repeated | 1 | `k[body]` expands by pushing k copies and joining |
| `min`/`max` take exactly two arguments | 1 | every three-way choice nests them |
| A `Map` exposes no first entry | 1 | reading the oldest key is a loop that breaks immediately |
| `Heap` bounds are expressible, the machinery is error-prone | 1 | the predicted first naming |

## Decision

**Everything in that table lands.** Nine additions, each closing a recorded program.

```wzi
filled(5, 0)                  // fn filled<T: Copy>(Int, T) -> List<T>
xs.concat(ys)                 // fn concat<T>(List<T>, List<T>) -> List<T>
xs.index_of(2)                // fn index_of<T: Eq>(List<T>, T) -> Int?
sorted.insertion_point(k)     // fn insertion_point<T: Ord>(List<T>, T) -> Int
xs.sorted()                   // fn sorted<T: Ord>(List<T>) -> List<T>
xs.min()  xs.max()            // fn min<T: Ord + Copy>(List<T>) -> T?
"ab".repeat(3)                // fn repeat(String, Int) -> String
m.first_entry()               // fn first_entry<K: Hash + Copy, V: Copy>(Map<K, V>) -> (K, V)?
c.is_ascii_digit()            // and is_ascii_alpha, is_ascii_alphanumeric, is_ascii_space
```

**`Heap<T: Ord>` joins the prelude** as an ordinary primitive type beside `Set` and
`Deque`, with `Heap<T>()`, `push`, `pop`, `peek` and `len`. It is a **min-heap**, and a
max-heap is `Heap<Desc<T>>`, because [ADR-0048](0048-sort-by-key.md)'s `Desc` already
reverses a derived order and a second type would be a second mechanism for one job.

```wzi
var h = Heap<Int>()
h.push(3)
let smallest = h.pop()        // Int?
```

Three rules keep `Heap` honest about what it is:

- **It is not iterable.** A heap has one observable order and it is the order things leave
  it in, so `for x in h` is refused rather than given an order the type does not have.
- **`Show` renders it in pop order**, which is the only order that is a fact about the
  value rather than about the array underneath.
- **Equality and ordering compare the elements, not the array**, exactly as `Set` and `Map`
  already compare as sets and maps rather than as their insertion vectors.

**The classification predicates are `ascii`-named on purpose.** `is_ascii_digit` holds when
the string is non-empty and every character is one, which is Python's `str.isdigit()` shape
and is total, so no predicate panics. Unicode-wide classification would need tables
[ADR-0057](0057-strings-count-characters.md) declined to ship, and an unqualified
`is_digit` that quietly meant ASCII would be the exact trap that record set out to close:
`is_digit` followed by `code_point() - 48` is only correct for ASCII, and the name should
say so.

## What this does not spend, and why

- **A map entry API.** The recorded program is a grouped insert:
  `var g = groups[k] ?? []`, `g.push(w)`, `groups[k] = g`. Closing it needs either an
  entry object or `inout` through an `Option`, and neither has a spelling that fits a
  language where `m[k]` already answers with an `Option`. The three lines stay, and this
  is the one recorded finding here left open.
- **Chained comparisons** (`lo < x < hi`). A recorded program asked; it is a syntax
  change, `lo < x && x < hi` says the same thing, and
  [ADR-0066](0066-one-symbol-one-job.md) is against spending a symbol on a second reading.
- **`int_max` as a sentinel.** Refused with its reasons in
  [ADR-0090](0090-integer-arithmetic-answers-on-request.md), and nothing here is new.
- **A sorted `Map` or `Set`.** [ADR-0067](0067-set-and-deque.md) held them and no record
  names one.
- **`digit_value`.** With `code_point` shipped, an ASCII digit is `c.code_point() - 48`
  behind an `is_ascii_digit`, which is the spelling that stays correct when someone reaches
  for hex.

## Rationale

The bar is [ADR-0067](0067-set-and-deque.md)'s own, and it is a low one on purpose: a
program that should work and does not. It is low because the alternative — adding a
collection operation because it is plausible — is how a standard library becomes a pile,
and because [ADR-0016](0016-corpus-split-and-gates.md) already decided that evidence, not
taste, moves this line. Nine of nineteen recorded findings name an operation; the other ten
name something this record deliberately does not add.

`insertion_point` rather than `binary_search` or `lower_bound` is a naming decision of the
kind [ADR-0089](0089-characters-convert-to-code-points.md) already made against `ord` and
`chr`. It returns the first index at which the value could be inserted keeping the list
sorted, membership is `xs.get(at) == Some(value)`, and every binary search is built from
it. `lower_bound` says nothing to a reader who has not met C++, and `binary_search` would
have to answer with `Result<Int, Int>` to be as useful.

`first_entry` rather than `first` is the one naming decision the implementation forced. A
prelude name is taken from every program that will ever be written, and `first` is a word
users spend on their own functions constantly; taking it turned an existing test fixture's
`fn first<T>(value: T, other: T) -> T` into an unresolvable call wherever its first
argument's type was not yet known. One recorded program is not enough to spend a common
word, and `first_entry` also says the thing it returns is an entry rather than a key.

`filled` is a function rather than a `List<T>(count, value)` overload because a nullary
function "has nothing to resolve on and is always alone under its name"
([ADR-0037](0037-surface-forks.md) §2), so `List<T>()` cannot be overloaded. Written
`filled(count: 5, value: 0)` it also reads better than the constructor would.

`Heap` is a primitive type rather than Wizzy source in the prelude only because of a
naming rule: [ADR-0055](0055-naming-is-checked.md) makes functions `snake_case`, so no
Wizzy source can declare the `Heap<T>()` constructor that `Set<T>()` and `Deque<T>()` both
have, and an opaque struct seals the field-wise form. A heap that spelled its own
construction differently from every other collection would be a worse addition than one
that cost a type.

## Revisit if

A recorded program needs a grouped insert often enough to justify designing the map entry
API, or a `Heap` use needs stable ties. The second would be `Heap<(T, Int)>` with a
sequence number rather than a stability guarantee on the type, because a stable heap is a
different data structure wearing the same name.
