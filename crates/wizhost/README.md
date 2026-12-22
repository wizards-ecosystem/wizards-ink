# wizhost

`wizhost` holds the hosts a [Wizzy](https://github.com/wizards-ecosystem/wizards-ink) toolchain
installs beside its compiler. The `wizhost` program runs, tests, links and writes out the programs a
compiler hands it, and `wizfiles` makes the compiler's file changes. Neither depends on a compiler:
each learns what it needs from the image and the request it is given. See the
[compiler architecture](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/compiler-architecture.md).

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
