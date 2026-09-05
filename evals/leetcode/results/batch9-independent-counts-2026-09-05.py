"""Independent finite-domain counts; this does not execute a Wizzy candidate."""

import itertools
import json
import math


intervals = [(start, end) for start in range(4) for end in range(start, 4)]
families = sum(
    all(left[1] < right[0] for left, right in zip(family, family[1:]))
    for size in range(len(intervals) + 1)
    for family in itertools.combinations(intervals, size)
)
counts = {
    "lc54_shapes": 10 * 10,
    "lc57_disjoint_families": families,
    "lc57_crossed_insertions": families * len(intervals),
    "lc62_legal_grids": sum(
        math.comb(rows + cols - 2, rows - 1) <= 2_000_000_000
        for rows in range(1, 101)
        for cols in range(1, 101)
    ),
    "lc72_binary_word_pairs": sum(2**size for size in range(4)) ** 2,
    "lc73_binary_matrices": sum(2 ** (rows * cols) for rows in range(1, 4) for cols in range(1, 4)),
    "lc90_ternary_arrays": sum(3**size for size in range(1, 7)),
}
assert counts == {
    "lc54_shapes": 100,
    "lc57_disjoint_families": 34,
    "lc57_crossed_insertions": 340,
    "lc62_legal_grids": 1773,
    "lc72_binary_word_pairs": 225,
    "lc73_binary_matrices": 682,
    "lc90_ternary_arrays": 1092,
}
print(json.dumps(counts, sort_keys=True))
