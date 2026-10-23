<!-- WZAUDIT: graphs comparison family; not language law. -->

# Graph comparisons

This family compares eleven new catalogue programs in Wizzy, Python, Go and Rust:
LC127, 130, 210, 332, 417, 684, 695, 778, 787, 994 and 1584. The
[qualification record](../../qualification.json) holds each problem's sizes, review,
allocations, diagnostics and the run that executed it. The premium-only statements of
LC261, 269, 286 and 323 are not authored; LC133 is outside the catalogue's scope.

## Model

Every grid search uses an explicit stack, frontier list or heap, so no lawful grid depends
on recursion depth. LC130 takes its board `inout`. LC210 accepts any valid order: the
oracle requires the empty list exactly when the prerequisites are cyclic, and otherwise a
permutation of every course that respects every pair. LC417's cells are checked as a set.
LC787 answers `Int?`, printed as -1 for no route. LC332 is the lexically smallest
Eulerian itinerary by Hierholzer's algorithm.

## Transport

Grids are rows, columns, then cells row-major. Edge lists are a count then flattened
tuples; LC787 carries `k` and LC778 nothing in the parameter. Words and airport codes are
a count then Unicode code points.

## Obligations not covered

LC210's complete 2,000-course prerequisite graph (1,999,000 pairs) is not in the
population: adjacency pushes through an indexed place copy the inner list
([WZA-010](../../findings/WZA-010-indexed-place-push-copies-inner-list.md)), which makes
it take tens of seconds. 2,000 courses with sparse pairs and complete graphs on 200 and
300 courses are covered.
