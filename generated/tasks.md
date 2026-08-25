# Task list

Programs to ask for, per [ADR-0041](../docs/decisions/0041-evidence-source.md). Each is
stated as *what the program should do*, never as *which feature to use* — naming the
feature would tell the generator the answer, and whether the language leads someone to the
right construct is most of what is being measured.

Tasks are grouped by what they stress. A run need not do all of them; it should record
which it did.

## Ordinary work

1. Read a text file of numbers, one per line, and print their sum, minimum and maximum.
2. Count how many times each word appears in a string, and print the three commonest.
3. Given a list of records with a name and a score, print them sorted by score descending,
   then by name.
4. Parse a `key=value` configuration string into something a program can look values up in,
   reporting a line that has no `=`.
5. Turn a list of file paths into a nested structure grouped by directory, and print it.
6. Find the longest run of increasing numbers in a list.
7. Merge two sorted lists into one sorted list, without sorting again.
8. Print a multiplication table, aligned in columns.

## Failure and absence

9. Look up a value that may not be there, and print a default when it is not — twice, once
   where the default is cheap and once where computing it is expensive.
10. Read two files and combine them, reporting *which* one failed when either does.
11. Validate a record with several fields and report **every** problem, not just the first.
12. Retry an operation that may fail, up to three times, and report the last failure if all
    three fail.

## Data and shape

13. Model a shape that is a circle, a rectangle or a triangle, and compute areas.
14. Model a tree of comments where each comment may have replies, and count them all.
15. Model a state machine with four states and print the sequence of transitions a list of
    events causes.
16. Represent a value that is either a number, a string, a list of them, or nothing — and
    print it back in a readable form.

## Mutation and ownership

17. Sort a list in place, then report whether it was already sorted before you started.
18. Maintain a running tally in a structure passed to several functions, each adding to it.
19. Swap two elements of a nested list.
20. Build a list by appending in a loop, then hand it to a function that consumes it.

## Effects and honesty

21. Write a function that is pure, and one that reads a file, and one that calls both —
    and let the compiler tell you what to write on each signature.
22. Write a program where a helper's effects change after an edit, and observe what the
    compiler asks you to do.
23. Write something that logs while computing, then remove the logging, and see what the
    signatures do.

## Concurrency

24. Start three pieces of work at once and print all their results when every one has
    finished.
25. Start work that may fail, and make sure nothing is left running when it does.
26. Send values from one piece of work to another until there are none left.

## Resources

27. Open something that must be closed, use it, and close it — including on the path where
    an operation in the middle fails.
28. Hold two such things at once and close both, in the right order.

## Deliberately awkward

These are here to find bucket 3. Each is a thing programs in other languages do routinely;
if Wizzy makes one of them hard, that is the finding.

29. Write a function that returns a function that captures a local and does I/O.
30. Keep a cache in a structure that several functions update.
31. Write something recursive over a structure that contains itself.
32. Convert a number to a string, and a string back to a number, in a program that mixes
    both freely.
33. Write a comparison that sorts by one field ascending and another descending.
34. Build a string from a loop over a list, separated by commas, without a trailing one.
