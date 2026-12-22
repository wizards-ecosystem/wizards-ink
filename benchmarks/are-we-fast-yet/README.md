# Are We Fast Yet, in Wizzy

These are Wizzy ports of twelve Are We Fast Yet benchmarks: programs written against a
small common core of language features, with porting rules that keep the algorithm, the work done
and the verified result the same in every language. The macro benchmarks are CD, Havlak and Json;
the micro benchmarks are Bounce, List, Mandelbrot, NBody, Permute, Queens, Sieve, Storage and
Towers. The suite's other two macro benchmarks are left out, because nothing we found permits
redistributing a port of them, so this directory is not the whole suite.

Stefan Marr, Benoit Daloze and Hanspeter Mössenböck, "Cross-Language Compiler Benchmarking: Are
We Fast Yet?", DLS 2016, [doi:10.1145/2989225.2989232](https://doi.org/10.1145/2989225.2989232).
The reference implementations and their notices are in [Are We Fast Yet](https://github.com/smarr/are-we-fast-yet).
The [Wizzy third-party notices](../../THIRD-PARTY.md) record the terms for the ports.

## Running one

From the repository root:

```sh
wzi run benchmarks/are-we-fast-yet/queens.wzi
wzi run benchmarks/are-we-fast-yet/mandelbrot.wzi -- 500
```

The argument is the suite's inner-iteration count, the problem size. Without it a program runs
the smallest size the suite verifies: 1, or 2 aircraft for CD. A run prints the benchmark, the
size and `ok`, as `Queens 1 ok`, and exits 1 with a message when the result is not the suite's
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
- **Havlak:** blocks, loops and union-find nodes are tables; the DFS numbering is a `Map`.
- **Json:** the value classes are one `JsonValue` enum and a parse error is a `Result`.
- **CD:** the red-black tree is a node table; Float is finite, so an axis with no motion uses
  ±1e308 for the suite's infinities; `sin` and `cos` are `std.math`'s, which reproduces FreeBSD
  msun bit for bit on every engine.
