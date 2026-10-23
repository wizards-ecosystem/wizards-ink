<!-- WZAUDIT: dynamic-tables comparison family; not language law. -->

# Dynamic-programming table comparisons

This family compares nine new catalogue programs in Wizzy, Python, Go and Rust: LC10,
115, 309, 312, 329, 416, 494, 518 and 647. The
[qualification record](../../qualification.json) holds each problem's sizes, review,
allocations, diagnostics and the run that executed it.

## Model

Each solver is the bottom-up table the problem calls for. LC115 and LC518 promise only
that the final answer fits 32 bits, while lawful inputs build partial counts past 2^64; the
solvers add with `wrapping_add`, which is exact modulo 2^64 and so exact for the promised
answer, and the oracles use exact integers and refuse inputs whose answer is larger.
LC329 peels cells by their count of higher neighbours, one layer per path step, so its
call depth is constant; the memoized depth-first form also passes at the 40,000-deep
monotone snake and is kept as a reference test. LC416 updates its reachability table from
a value snapshot instead of a descending loop.

## Transport

Strings are a count then Unicode code points; LC10 and LC115 send two. Matrices are rows,
columns, then cells. LC518 and LC494 carry the amount and the target as the parameter.

## Oracles

Small domains use exhaustive enumeration. Larger cases use a different formulation: LC10 a
pattern automaton, LC309 a suffix table, LC494 meet-in-the-middle, LC416 a big-integer
bitset, LC647 Manacher's algorithm, LC329 values in descending order. LC115, LC312 and
LC518 reuse their recurrence top-down above the small sizes, where it agrees with the
exhaustive method.

## Costs

LC312's n = 300 maximum spends most of its time in `max` calls
([WZA-013](../../findings/WZA-013-builtin-call-overhead-in-tight-loops.md)); the solver
keeps the idiomatic call.
