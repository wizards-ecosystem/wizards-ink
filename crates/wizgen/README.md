# wizgen

`wizgen` is the code generator of [Wizzy](https://github.com/wizards-ecosystem/wizards-ink): it lowers
WIR-M through Cranelift into native code that runs on the runtime of
[`wizexec`](https://crates.io/crates/wizexec), whose helpers that code calls. It does not depend on
the compiler. See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
