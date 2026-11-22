# Are We Fast Yet, in Wizzy

These are Wizzy ports of the Are We Fast Yet benchmarks: fourteen programs written against a
small common core of language features, with porting rules that keep the algorithm, the work done
and the verified result the same in every language. The macro benchmarks are CD, DeltaBlue,
Havlak, Json and Richards; the micro benchmarks are Bounce, List, Mandelbrot, NBody, Permute,
Queens, Sieve, Storage and Towers.

Stefan Marr, Benoit Daloze and Hanspeter Mössenböck, "Cross-Language Compiler Benchmarking: Are
We Fast Yet?", DLS 2016, [doi:10.1145/2989225.2989232](https://doi.org/10.1145/2989225.2989232).
The reference implementations are at
[smarr/are-we-fast-yet](https://github.com/smarr/are-we-fast-yet). Its `LICENSE.md` gives each
benchmark its source's licence: the suite's own code is MIT (the file headers), Richards and
DeltaBlue derive from Mario Wolczko's Smalltalk sources under his terms, and NBody and Mandelbrot
come from the Computer Language Benchmarks Game under the Revised BSD licence. These programs are
new Wizzy code; the Json input document is the one text they share with the suite.

## Running one

From the repository root:

```sh
wzi run benchmarks/are-we-fast-yet/richards.wzi
wzi run benchmarks/are-we-fast-yet/mandelbrot.wzi -- 500
```

The argument is the suite's inner-iteration count, the problem size. Without it a program runs
the smallest size the suite verifies: 1, or 2 aircraft for CD. A run prints the benchmark, the
size and `ok`, as `Richards 1 ok`, and exits 1 with a message when the result is not the suite's
expected value or the suite verifies no result for that size. The suite's timing harness is not
ported: time a run from outside. The corpus runner runs each program once at its smallest size on
the VM and on native code. Havlak takes too long for the debug-build corpus run, so it lives in
`soak/` and runs in the corpus test `every_slow_benchmark_behaves_as_recorded`, which the nightly
soak runs.

## Porting rules followed

Each port keeps the reference's algorithm, its data structures' shape, its order of operations
and its verification, following the suite's [guidelines](https://github.com/smarr/are-we-fast-yet/blob/master/docs/guidelines.md).
Wizzy has value semantics and no references, so an object graph with identity is a table of
values addressed by index, and a reference field is an `Int?` index. A class hierarchy with
dynamic dispatch is an enum matched in one function, or an interface where the suite has one.
A method that changes its receiver takes it `inout`. The suite's `som` collections are the
prelude's: `List` for `Vector`, `Deque` for a vector drained with `removeFirst`, `Map` for an
identity dictionary, and a `List` searched before each insertion for `Set` and `IdentitySet`.
`forEach` with a closure is a `for` loop, which the guidelines allow where the language has one.
A Java exception is a panic, or a `Result` where the suite raises a parse error.

## Adaptations

- **Bounce, List, Mandelbrot, Permute, Queens, Sieve, Storage, Towers:** none beyond the rules
  above; a linked node's `next` is an `Option` of the node value.
- **NBody:** bodies are a `List` updated in place by index.
- **Richards:** tasks and packets are tables; each task's private record and its function are
  one `TaskData` enum, so the scheduler matches on it instead of calling a stored closure.
- **DeltaBlue:** variables and constraints are tables; the four constraint classes are one
  `Kind` enum; strengths are named constants instead of a symbol dictionary; the unsatisfied
  list is sorted by the prelude's stable sort.
- **Havlak:** blocks, loops and union-find nodes are tables; the DFS numbering is a `Map`.
- **Json:** the value classes are one `JsonValue` enum and a parse error is a `Result`.
- **CD:** the red-black tree is a node table; Float is finite, so an axis with no motion uses
  ±1e308 for the suite's infinities; `sin` and `cos` are `std.math`'s, which reproduces FreeBSD
  msun bit for bit on every engine.
