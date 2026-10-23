<!-- WZAUDIT: trees comparison family; not language law. -->

# Binary tree comparisons

This family compares eleven new catalogue programs in Wizzy, Python, Go and Rust: LC105,
110, 124, 199, 226, 230, 235, 297, 543, 572 and 1448. The
[qualification record](../../qualification.json) holds each problem's sizes, review,
allocations, diagnostics and the run that executed it.

## Model

A tree is `struct Tree { value: Int  left: Tree?  right: Tree? }`. Trees are values:
LC226 builds a mirrored tree instead of swapping children in place, LC235 answers the
ancestor's value, and LC297 is a pair of free functions rather than a `Codec` object; it
is checked by decoding its own encoding back to the same structure.

The guest call budget is 65,536 frames. LC235 and LC1448 admit 100,000-node chains, so
both are iterative; LC199 and LC230 are iterative because that is their usual algorithm.
The others recurse, because their deepest lawful tree stays well inside the budget
(LC124 30,000 nodes; LC543 and LC297 10,000; LC110 5,000; LC105 3,000). Every test
builder, the driver decoder and the output encoder are iterative. Python sets its
recursion limit explicitly and Rust runs its recursive drivers on a 64 MiB stack.

## Transport

Trees use the breadth-first slot encoding in `harness/comparison_inputs.py`: a count,
then tag `0` for null or tag `1` and a label; the children of the j-th present node occupy
slots `2j + 1` and `2j + 2`. LC572 sends two trees, LC235 sends the tree then `p` and `q`,
LC105 sends two vectors, and LC230 carries `k` as the parameter. Tree answers are printed
in the same encoding.

## Noted gaps

LC124's and LC1448's harness expectations use the same recurrence as their solvers on the
largest cases; their problem files check an independent brute force on small trees. LC230's
follow-up (a tree modified often) is not modeled.
