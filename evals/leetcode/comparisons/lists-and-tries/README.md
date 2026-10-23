<!-- WZAUDIT: lists-and-tries comparison family; not language law. -->

# Linked-list, trie and stack-design comparisons

This family compares twelve original LeetCode contracts in Wizzy, Python, Go and Rust:
LC2, 19, 21, 23, 25, 143, 155, 206, 208, 211, 212 and 287. LC21, 23, 155, 206 and 208
are earlier catalogue programs that were outside the 76 qualified algorithms; the others
are new. The [qualification record](../../qualification.json) holds each problem's
sizes, review, allocations, diagnostics and the run that executed it.

## Model

Linked lists are `enum ListNode { End  Node(Int, ListNode) }` values. LeetCode's
programs relink nodes; a Wizzy list is a value, so every answer is a new list with the
same sequence, and an untouched tail is shared rather than copied. Node identity, in-place
relinking and LC25's O(1)-space follow-up are therefore not observed. LC143 takes its list
`inout`, which is how value semantics states "modify in place". LC287 keeps the original
promise not to modify the array and to use O(1) extra space: every language uses Floyd's
cycle detection. LC155, LC208 and LC211 are design problems: a struct and functions that
take it `inout`, driven by a command stream.

## Transport

A line is `parameter payload...`. Lists are a count then values; LC19 and LC25 carry `n`
and `k` as the parameter; LC23 is a count of lists then each list. Words are a count then
Unicode code points. Command streams are a count then opcodes with their arguments, and
every void command and query answer appears in the output in order. LC212's board is rows,
columns, then cells; its answer is checked as a set.

## Obligations not covered

- LC208: 30,000 calls each on a 2,000-letter word is about 230 MB on one input line,
  beyond the Go driver's 64 MiB line buffer and about 19 GB to decode in the Wizzy driver.
  Each dimension is covered at its maximum separately, and 30,000 calls with 100 maximal
  words together.
- LC211: the dense fan-out case runs 200 worst-case two-dot misses, not 9,324; every
  original dimension is still at its maximum.
- LC19: the Rust program counts the length and walks again, the most direct safe Rust; a
  one-traversal recursive form exists. The complexity class is the same.

The [authoring record](../../results/author-batch14-2026-10-22.json) keeps the friction
met while writing these programs.
