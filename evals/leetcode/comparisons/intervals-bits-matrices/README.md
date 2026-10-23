<!-- WZAUDIT: intervals-bits-matrices comparison family; not language law. -->

# Interval, bit and in-place matrix comparisons

This family compares eleven catalogue programs in Wizzy, Python, Go and Rust: LC7, 48,
73, 190, 191, 215, 371, 435, 678, 763 and 1851. LC48 and LC73 are earlier catalogue
programs that were outside the 76 qualified algorithms; the others are new. The
[qualification record](../../qualification.json) holds each problem's sizes, review,
allocations, diagnostics and the run that executed it. LC252 and LC253 are premium-only
statements and are not authored.

## Model

LC7 forbids 64-bit storage: the Wizzy solver works in `Int32` and detects overflow with
`checked_mul` and `checked_add`, and the other languages keep the same restriction. LC371
adds without `+` or `-` by the `Int32` carry loop, whose shift discards the high bit.
LC190 reverses a `Uint32`, covering the whole 0..2^32-1 domain. LC48 and LC73 take their
matrix `inout`; LC73 keeps its O(1) marker state in the first row and column. LC215 keeps a
size-k min-heap, LC1851 sweeps offline with a heap of `(size, right)`.

## Transport

Intervals are a count then flattened `(start, end)` pairs; queries, numbers and strings
are a count then values (strings as code points). Matrices are rows, columns, then cells
row-major, and matrix answers carry each row's length. LC215 carries `k` as the
parameter.
