# wizbin-component

The linker selects this archive when the verified program declares a component.
It supplies the component engine and uses the same entry, scheduler, call depth
and cleanup machinery as the core archive. Component imports call compiled
functions on the current task. Neither runtime links the compiler or bytecode VM.

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
