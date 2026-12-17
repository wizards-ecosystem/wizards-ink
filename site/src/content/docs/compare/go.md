---
title: Wizzy vs Go
description: Compare Wizzy scopes with Go's WaitGroup, then see how the two languages copy and edit collections.
---

Go starts work with goroutines. A `WaitGroup` makes their completion explicit. Wizzy puts the jobs inside a `scope`, so the block itself owns when those jobs must end.

## Two jobs, one result

Square 6 and 7 separately. Return the results in input order, `[36, 49]`.

In Go 1.25 or later:

```go
package main

import (
    "fmt"
    "sync"
)

func squarePair(left, right int) [2]int {
    var result [2]int
    var tasks sync.WaitGroup
    tasks.Go(func() { result[0] = left * left })
    tasks.Go(func() { result[1] = right * right })
    tasks.Wait()
    return result
}

func main() {
    pair := squarePair(6, 7)
    fmt.Printf("[%d, %d]\n", pair[0], pair[1])
}
```

Each goroutine writes one slot; the caller reads the result after `Wait`. In the [checked Wizzy example](../#the-shared-task), the jobs return values, and the scope owns the two handles. On the current Wizzy VM, a child panic cancels its siblings and the scope waits for cleanup. Go's [`errgroup.WithContext`](https://pkg.go.dev/golang.org/x/sync/errgroup#WithContext) handles first-error cancellation through a context the jobs honor. An ordinary error and a panic are different cases.

## Copy a list, edit the draft

In Go, `draft := original` copies the slice value. Its elements still use the same underlying array. If editing `draft[0]` must leave `original[0]` alone, use [`slices.Clone`](https://pkg.go.dev/slices#Clone) when a shallow copy is enough. Go arrays are values and copy on assignment. In Wizzy, [ordinary list values already behave independently](../../concepts/value-semantics/); use `inout` when a function should write back to the caller.

## Which would I use?

**Go** for an HTTP service I need to deploy now. [`net/http`](https://pkg.go.dev/net/http) gives me the client, server, and a well-documented request context.

**Wizzy** when a small service or tool is a chance to try independent value copies, scoped tasks, and compiler-visible [effects](../../reference/authority/) together. The current VM schedules tasks on one host thread, so this is not a multicore comparison. See [project status](../../project/status/) before planning a deployment.

References: [Go's WaitGroup](https://pkg.go.dev/sync#WaitGroup.Go) · [Go's assignment rules](https://go.dev/ref/spec#Assignments) · [Wizzy structured concurrency](../../guides/structured-concurrency/)
