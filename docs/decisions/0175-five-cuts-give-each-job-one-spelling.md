# ADR-0175: Five Cuts Give Each Job One Spelling

- Status: accepted
- Date: 2026-11-02
- Amended by: [ADR-0179](0179-a-function-type-parameter-is-copyable-unless-marked-resource.md) (generic code that crosses tasks and keeps its value writes `<T: Transfer>`, since a function's `<T>` is copyable; taking a slice never copies the list, since a maybe-linear list cannot be sliced)
- Amends: [ADR-0134](0134-systems-numerics-and-bytes-are-ordinary-types.md) (the named bit
  functions it let remain as library functions are gone; its endian accessors, raw-float
  helpers and wrapping and saturating families live in standard modules),
  [ADR-0090](0090-integer-arithmetic-answers-on-request.md) (`n.shl(k)` and `n.shr(k)` leave its
  table, and `n << k` and `n >> k` take their row),
  [ADR-0051](0051-ranges-are-values.md) (its `xs.slice(window)` example is now `xs[window]`), and
  [ADR-0071](0071-identity-payloads-require-data.md) (`Data` stays the property a payload is
  judged by, and stops being a bound a program writes)
- Applies: [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md) (`while let` is the
  drain) and [ADR-0117](0117-one-spelling-per-loop-intent.md) to the library and chapter that
  had not followed them

## Problem

`AGENTS.md` says that if two constructs are secretly one, ship one. New proposals pass that test
through the rubric in the vision, but nothing had asked it of what already shipped. Asking it
finds five places where the language offers a second spelling of one job, or a prelude name almost
no program uses:

1. A queue drain was `while let` in [ADR-0136](0136-six-ergonomic-changes-close-the-syntax-faucet.md)
   and `loop` with `?? break` in chapter 10 and in the prelude's `pop_front_while` and
   `pop_back_while`, which is the very loop ADR-0136 cited as the problem.
2. `bit_and`, `bit_or`, `bit_xor`, `bit_not`, `shl` and `shr` repeat the operators chapter 3 calls
   canonical.
3. `xs.slice(r)` on a list is a prelude function whose body is `xs[r]`.
4. The prelude's inventory carries 63 rows of endian accessors and 90 of wrapping and saturating
   helpers beside `to_bits`, `from_bits` and `total_key`, for a handful of call sites.
5. `Data` is a bound no real program writes, for consumers (`Shared`, graph domains) that do not
   exist yet.

## Program

The corpus is `examples/`, `evals/leetcode/problems/`, `generated/selfhost/` and `benchmarks/`.

- `while let` appears 37 times in it, and `?? break` 21 times, among them the iterator in
  `examples/v0.3/interfaces.wzi`.
- The named bit functions had 58 calls in 16 audit solutions, each a plain mask or shift.
- `wrapping_` has three calls in three programs: `lc0115`, `lc0518` and
  `examples/v0.3/checksums.wzi`. `saturating_` and the raw float functions have none. The endian
  accessors have one program, `examples/v0.3/archive.wzi`.
- `<T: Data>` appeared in four test programs and nothing else.

## Decision

**Each job keeps one spelling, and rarely used numeric operations are imported.**

1. **`while let` is the drain.** The prelude and chapter 10 use it. `loop` stays legal: this is
   guidance, not a refusal, and existing programs are not rewritten for it.
2. **The named bit functions are removed.** `&`, `|`, `^`, `~`, `<<` and `>>` are the only
   spelling. The named functions existed on `Int` alone, and on `Int` they agree with the operators
   on every value and on every shift count: a count of 64 or more, or a negative one, panics
   with the same message. The one thing lost is passing one as a function value, which no program
   did; a closure does it.
   Checking that agreement found one bug, now fixed: `a >> b == c` and `a >> b >> c` lowered as
   comparison chains, because lowering read the first `>` of `>>` as a comparison. They now mean
   what [chapter 4](../spec/04-expressions-and-control-flow.md) says.
3. **`slice` on a list is removed**, and `xs[r]` is the spelling. `slice` and `byte_slice` on a
   `String` stay: they are not duplicates, because a string is deliberately not bracket-sliced
   ([ADR-0057](0057-strings-count-characters.md)) and the name carries the unit.
4. **Two standard modules take the rarely used numeric operations**, through the mechanism the host
   modules already use: a builtin registered under a module rather than the prelude.
   - `std.bytes` has `read_T_E`, `write_T_E` and `push_T_E`.
   - `std.num` has the `wrapping_` and `saturating_` families, and `to_bits`, `from_bits` and
     `total_key`.

   A call names the module and passes the value first: `num.wrapping_add(a, b)`,
   `bytes.write_uint16_le(&data, 0, v)`. Neither function is a dot-call candidate, because
   [ADR-0092](0092-dot-calls-reach-the-type-s-home-module.md) bounds candidates by the receiver's
   home module, and these types live in the prelude. `checked_*`, `count_ones` and the conversions
   stay in the prelude: `checked_*` is what chapter 3 teaches for arithmetic that answers, and a
   conversion is spelled with the name of the type it produces, so `Float32(x)` goes where the type
   goes. A module call now selects among a module's overloaded builtins by its first argument, as
   it already did among a module's overloaded functions.
5. **`Data` is not nameable in source.** `<T: Data>` is `unknown-trait`. `interface Data` is
   `reserved-interface-name`, because `Shared` and graph domains will use the word and a program
   that took it now would break then. The property stays, as exactly `Copy` and `Transfer` together:
   a resource is not `Copy`, and a handle, a function or a foreign opaque type is not `Transfer`, so
   the checker needs no third answer. `Transfer` alone says a value holds no task handle; `Copy` does
   not, because a handle copies. Generic code that crosses tasks and keeps its value writes
   `<T: Copy + Transfer>`. A later record restores the bound when `Shared` or a graph domain needs it.

## Rejected

- **Keeping wrapping helpers in the prelude.** They are the honest choice for hash functions, but
  three programs use them, and the import costs those programs one line. A module that names the
  family also says, at the top of a file, that this arithmetic is unusual.
- **Moving the whole families' `checked_` partners too.** `checked_*` is the rule for arithmetic that
  can fail, taught beside the operators, and used across the corpus.
- **Refusing `loop` drains.** `loop` has other uses, and a lint would add a rule to remove a sentence.

Scala 3 dropped `do-while` as rare and expressible with `while`
([reference](https://docs.scala-lang.org/scala3/reference/dropped-features/do-while.html)); Zig
removed `usingnamespace` and its `async` keywords after they had shipped, and moved the job to the
standard library ([0.15.1 notes](https://ziglang.org/download/0.15.1/release-notes.html)). ADR-0122 says a form no program can compile with is reserved,
not frozen, so cuts land before the freeze and additions can wait.

## Interactions

- Memory: a list slice no longer passes through a generic call. In a body on the general plan,
  slicing a `List<T>` still copies the list ([design/memory.md](../design/memory.md#cost-model)).

  > Superseded by [ADR-0179](0179-a-function-type-parameter-is-copyable-unless-marked-resource.md):
  > a list whose elements may be linear cannot be sliced, so taking a slice never copies the list.

- Panics: a panic in a list slice names the caller's line, with no prelude frame.
- Compile cost: each compile parses a smaller prelude and builds two more standard modules, so
  compile charges move a little for every program, and user module numbers start two later.
- Bytecode: the builtin table shrinks, so a builtin's index changes, and `pop_front_while` and
  `pop_back_while` compile to the `while let` shape. Observable behavior does not change.
- Audit suite: the edited solutions and their drivers are the same programs in a new spelling. Their
  comparison runs bind the old bytes and are measured again at the next qualification.

## Migration status

M1, before the Foundation Baseline under [ADR-0126](0126-stability-is-earned-in-stages.md). Nothing
has been released, so the removed spellings need no migration epoch or targeted diagnostic under
[ADR-0104](0104-unreleased-semantics-need-no-migration-epoch.md): they are ordinary `unknown-name`,
`unknown-method` and `unknown-trait` errors. Every program in the tree moved in this change.

## Acceptance

The prelude inventory test holds the new surface. The corpus, the fixtures and the audit suite's
pins pass in the new spelling. The bit operators' agreement with the removed functions was checked
before the removal, on the VM and the tree walker, over boundary values and shift counts of -1, 0, 1, 2, 31, 32, 62, 63, 64 and
65.

## Rationale

Each cut has the same shape. A reader who sees `xs[r]`, `a & b` or `while let` has one thing to know,
and an inventory of about 145 names is smaller to learn than one of 229 for no loss of power. The
cost is real but small: a longer call for code that uses an imported operation, and a closure where a
named bit function was passed as a value.

## Revisit if

- Real programs call `std.num` or `std.bytes` often enough that the prefix is material. The answer is
  a prelude name for the operation they call, not the whole family.
- `Shared` or graph domains need `Data`, which restores it as a bound.
