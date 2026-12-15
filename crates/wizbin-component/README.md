# wizbin-component

The linker selects this archive for a compiled program that declares a component.
It exports `wizbin_compiled_component_main`, which forwards the object's layouts,
names, sites and launch descriptor to the shared compiled entry with the component
runtime. Component imports call compiled functions on the current task. The archive
links neither the compiler nor a bytecode VM.

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
