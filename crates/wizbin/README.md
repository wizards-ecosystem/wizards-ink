# wizbin

`wizbin` is the start of every [Wizzy](https://github.com/wizards-ecosystem/wizards-ink) executable:
a static library linked beside a program's object. It reads the program's embedded WIR-M image
through [`wizir`](https://crates.io/crates/wizir)'s verifier, its launch record and its entry table,
and runs `main` on the [`wizexec`](https://crates.io/crates/wizexec) runtime, with no compiler and no
bytecode VM. See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
