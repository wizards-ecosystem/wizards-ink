# ADR-0073: Bitwise `Int` Uses the Fixed-Width Pattern

- Status: accepted
- Date: 2026-08-26
- Amends: [ADR-0013](0013-numeric-semantics.md) and
  [ADR-0056](0056-reserved-ledger.md)
- Superseded in part by: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (the named functions as the canonical surface: bit
  operators are ordinary)

## Problem

ADR-0056 assigns bitwise work to `Int.bit_and`, `bit_or`, `bit_xor`, `bit_not`, `shl`,
and `shr`, but does not define the representation those functions observe. ADR-0013 says
`Int` is signed 64-bit and arithmetic overflow panics. That still leaves three
backend-visible choices: whether a left shift discards bits or counts as arithmetic
overflow, whether right shift of a negative value fills with its sign or with zero, and
what an invalid shift count does.

Inheriting any host language's answer would make debug/release or native/Wasm behavior an
accident rather than a Wizzy law.

## Decision

**The named bitwise functions operate on an `Int`'s 64-bit two's-complement bit pattern.**

- `bit_and`, `bit_or`, and `bit_xor` combine corresponding bits.
- `bit_not` flips all 64 bits.
- `shl(count)` shifts toward the high bit, fills low bits with zero, discards bits shifted
  out of the 64-bit pattern, and interprets the result as an `Int` again.
- `shr(count)` is an arithmetic right shift: it fills high bits with the sign bit.
- A shift count must be in `0..64`. A negative count or a count of 64 or more panics with
  `shift count <n> is outside 0..63` on every backend and in every build mode.

Examples:

```wzi
0.bit_not()             // -1
5.bit_and(3)            // 1
1.shl(63)               // -9223372036854775808
1.shl(63).shl(1)        // 0: the high bit leaves the fixed-width pattern
(-2).shr(1)             // -1: right shift sign-extends
1.shl(64)               // panic: shift count 64 is outside 0..63
```

Left shift is not multiplication and does not use arithmetic overflow. Ordinary `+`, `-`,
`*`, `/`, `%`, negation, and conversions retain ADR-0013's trap-on-overflow semantics.
Code that wants multiplication by a power of two writes multiplication and receives its
overflow check.

The functions are pure, available in direct and UFCS form, and take and return `Int`.
There are no bitwise operators and no implicit unsigned type.

## Rationale

The API is explicitly about bits. Trapping when the shifted pattern does not represent the
mathematical product would make the sign bit impossible to place with `shl` and make the
operation a second, partial spelling of multiplication. Fixed-width truncation is the one
behavior that exposes all 64 bits without weakening arithmetic.

Rejecting invalid counts rather than masking them prevents `shl(64)` from silently meaning
`shl(0)`, a host-language convention that hides off-by-one errors. Arithmetic right shift
matches the only signed integer type Wizzy has and preserves the ordinary meaning of
shifting a negative signed value. A future logical right shift must be named separately or
arrive with an unsigned type; it is not smuggled into `shr`.

The two's-complement representation is observable only through these named functions.
Equality, ordering, formatting, and checked arithmetic continue to operate on signed
numeric values.

## Revisit if

A real bit-manipulation program needs a zero-filling right shift before unsigned integer
types ship. That evidence may add a separately named operation; it does not change `shr`
or make shift counts wrap.
