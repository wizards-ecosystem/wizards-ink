# wizcomp

`wizcomp` is the component runtime of [Wizzy](https://github.com/wizards-ecosystem/wizards-ink): it
runs a program's WebAssembly components through wasmtime, without WASI, with Wizzy callables as their
only imports, on the runtime of [`wizexec`](https://crates.io/crates/wizexec). It does not depend on
the compiler. See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
