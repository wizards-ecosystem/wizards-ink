# wizbin

`wizbin` is the static process-entry library linked beside a compiled
[Wizzy](https://github.com/wizards-ecosystem/wizards-ink) executable. The object supplies one launch
descriptor to `wizbin_core_main_abi2`. It points to the compiled entry and its layout and source
tables. [`wizexec`](https://crates.io/crates/wizexec) runs the code without a bytecode VM.
See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
