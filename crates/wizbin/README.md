# wizbin

`wizbin` is the static process-entry library linked beside a compiled
[Wizzy](https://github.com/wizards-ecosystem/wizards-ink) executable. The object passes its compiled
layouts, names, sites and launch descriptor to `wizbin_compiled_main`; `wizbin` runs that code on the
[`wizexec`](https://crates.io/crates/wizexec) runtime. It reads no WIR-M image and links no bytecode VM.
See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
