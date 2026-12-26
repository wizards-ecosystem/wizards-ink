# wizrun

`wizrun <artifact>` executes a versioned Wizzy bytecode artifact without linking the
compiler. It validates the image before execution and uses `wizrt`'s default limits.

From the repository root, build and run the hello example:

```sh
cargo run -p wzi -- build examples/v0.1/hello.wzi --output hello.wzb
cargo run -p wizrun -- hello.wzb
```

The destination `hello.wzb` must not already exist. The runner prints `Hello, Wizzy!`.
An unreadable, invalid, unsupported, or failed artifact exits nonzero.

The [portable-bytecode contract](https://github.com/wizards-ecosystem/wizards-ink/blob/main/docs/design/portable-bytecode.md)
defines the supported scalar subset and its limits. See
[STATUS.md](https://github.com/wizards-ecosystem/wizards-ink/blob/main/STATUS.md) for
what Wizzy does today and its evidence.

Licensed under [MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE), at your option.
[NOTICE](NOTICE) carries distribution attribution; the
[trademark policy](https://github.com/wizards-ecosystem/wizards-ink/blob/main/TRADEMARK.md)
governs the names and logo.
