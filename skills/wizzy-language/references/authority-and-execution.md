# Authority and execution

Effects in a `uses` clause and the capability report are part of the program contract.
Do not add or broaden them solely to make an edit compile or run.

Before execution:

```sh
wzi check --deny-warnings
wzi capabilities
```

Review newly introduced effects against the user's requested behavior. Ask before adding
filesystem, environment, network, process, or other host authority. Do not use `wzi fix`
to accept a widened `uses` clause without that review.

Launch allow/deny flags narrow the compiler-computed whole-program authority. They do not
form a general operating-system sandbox. `wzi mcp --root <project>` confines compiler file
queries to the supplied root; it does not grant permission to access files outside it.

Resources are owned values. Respect moves, `inout` mutation, and explicit cleanup. Do not
replace an ownership diagnostic with shared ambient state or an undeclared host action.
