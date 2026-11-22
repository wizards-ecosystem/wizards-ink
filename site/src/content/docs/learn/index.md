---
title: Learn Wizzy
description: Build the compiler from source, create a project, and learn the language from one page.
sidebar:
  order: 1
---

Wizzy is an experimental language for backend and userland programs. Its compiler checks
that values never alias, that failures are handled or propagated, that tasks stay inside
the scope that started them, and that a launch grants all the authority the whole program
needs. That last check runs before `main` starts and is not a sandbox: the ambient forms
(`fs.read_text(path)`) still reach the host, and a collaborator handed a narrowed
capability holds only that. A scoped grant such as `--allow fs.read:./data` refuses a program
that reaches the same effect through an ambient form.

Read these pages in order:

1. [Installation](./installation/) builds the `wzi` toolchain from a source checkout.
2. [Your first project](./first-project/) scaffolds, checks, tests, and runs a program.
3. [Writing Wizzy](./writing-wizzy/) is the whole language on one page: every form, the
   standard library, the commands, and the habits from other languages the compiler refuses.

There is no released toolchain yet, and the repository is not public. The instructions
work from a source checkout for people who have been given access.

For the exact rules rather than a tutorial, read the
[language specification](../reference/spec/) or the
[accepted decisions](../design/decisions/).
