# wizgen

`wizgen` lowers verified [Wizzy](https://github.com/wizards-ecosystem/wizards-ink) programs
through Cranelift. `object` emits a relocatable object for the linker. `load` makes the same
code callable in the current process. Both paths use the typed layouts and task runtime in
[`wizexec`](https://crates.io/crates/wizexec). See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
