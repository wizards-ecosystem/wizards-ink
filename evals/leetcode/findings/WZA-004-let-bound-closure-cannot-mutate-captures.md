<!-- WZAUDIT: finding. See evals/leetcode/README.md. -->

# WZA-004: A closure bound to a local and only ever called is treated as escaping, so local helpers cannot mutate captured state

- Severity: P2
- Kind: gap
- Area: checker, spec
- Found by: scratch probe while writing `AUTHORING.md`; recurs in every DFS or backtracking solution that wants a local `visit` helper over `seen` and `result`
- Law: spec/05 "Closure capture rules": "A closure parameter is non-escaping unless the function stores or returns it" and "An escaping closure (stored in a struct, returned, kept for later) captures immutable copies". `wzi explain escaping-capture`: "A closure is escaping when whatever receives it can keep it: a struct field, an enum payload, a list, a return value, or a parameter the callee stores rather than only calls."
- Status of law: gap. Neither text lists a `let` binding in the same frame among the receivers that make a closure escaping, and "kept for later" is not defined.
- Planned: none found.

## Repro

```wzi
fn sum_with_local_closure(xs: List<Int>) -> Int {
    var total = 0
    let add = fn(y: Int) { total += y }
    for x in xs {
        add(x)
    }
    total
}
```

```text
error[escaping-capture]: `total` is captured by value in an escaping closure
3 |     let add = fn(y: Int) { total += y }
```

The same body with the closure passed directly to `map` compiles and mutates `total`.

## Expected

Under the quoted rule, `add` is neither stored in a struct, enum, or list, nor returned,
nor passed to a callee that stores it; it is called synchronously in the frame that made
it. A reader of spec/05 expects the non-escaping rule to apply.

## Actual

Rejected. Together with the absence of nested `fn` declarations (WZA-006), a solution
that wants a local recursive helper with shared mutable state has exactly one shape: a
top-level function whose state travels through `inout` parameters.

## Impact on the suite

Backtracking (subsets, permutations, combination sum, N-Queens, word search) and graph
DFS (number of islands, course schedule, clone graph) all reach for a local helper in
Python, Rust, Go, and JavaScript. In Wizzy each needs a top-level `fn` with two to four
`inout` parameters, called with `&` at every site. The result is explicit and arguably
clearer about mutation, but it is longer and the rejection message points to the wrong
mental model (the closure is not "kept").

## Suggested action

Either extend escape inference to a `let`-bound closure that is only called in its own
frame (the compiler already infers escape for parameters, so the machinery exists), or
amend spec/05 and the `escaping-capture` explanation to state that binding a closure to a
name is itself an escape, with the reason. The audit manifest counts how many problems
paid for this.
