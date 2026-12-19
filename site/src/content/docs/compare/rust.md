---
title: Wizzy vs Rust
description: Compare scoped Wizzy tasks with Rust scoped threads, and see the trade between copying values and borrowing data.
---

Rust already has a scope that joins its child threads. The difference worth looking at is how each language lets those jobs use data.

## Two jobs, one result

Square 6 and 7 separately. Return the results in input order, `[36, 49]`.

```rust
use std::thread;

fn square_pair(left: i64, right: i64) -> [i64; 2] {
    thread::scope(|scope| {
        let a = scope.spawn(|| left * left);
        let b = scope.spawn(|| right * right);
        [a.join().expect("left thread"), b.join().expect("right thread")]
    })
}

fn main() {
    println!("{:?}", square_pair(6, 7));
}
```

Rust's [scoped threads](https://doc.rust-lang.org/std/thread/fn.scope.html) can borrow data that lives long enough, and the scope joins its threads. The [checked Wizzy example](../#the-shared-task) uses language-level tasks and returns values from the joins. These are different runtime units: the current Wizzy VM schedules tasks on one host thread; the Rust example uses native threads.

## Copy a list, edit the draft

A Rust `Vec` moves on assignment. Borrow it to read without copying, or clone a vector of numbers when the draft needs its own elements. Rust makes that ownership choice useful when a buffer is large or shared for a reason. In Wizzy, assigning an ordinary list gives each variable [independent edits](../../concepts/value-semantics/) by default. The runtime can share storage until a write.

## Which would I use?

**Rust** for a native library that needs an [explicit C interface](https://doc.rust-lang.org/reference/items/external-blocks.html), or when I want precise ownership and borrowing in the program's API. Those are reasons to use the language, not ceremony to remove.

**Wizzy** for exploring services and tools where I'd rather start with independent values and make write-back explicit. It also shows what the program may ask the host to do through [`uses` and launch grants](../../reference/authority/). The toolchain is experimental; [current status](../../project/status/) is the place to check what's usable.

References: [Rust ownership](https://doc.rust-lang.org/book/ch04-01-what-is-ownership.html) · [Rust borrowing](https://doc.rust-lang.org/book/ch04-02-references-and-borrowing.html) · [Wizzy task scopes](../../guides/structured-concurrency/)
