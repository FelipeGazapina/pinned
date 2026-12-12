---
name: deslop
description: Clean a diff of machine-written slop before it is committed. Use on your own diff before every commit, and on a worker's diff before you accept it.
---

# Deslop

Read the whole diff, then remove each of these.

1. Dead code: unused functions, helpers, imports, variables and parameters.
2. Debug output: prints, logs and timers added while working.
3. Commented-out code.
4. Comments that narrate steps or restate the code. Keep a comment only for a non-obvious external constraint or invariant the code cannot show.
5. Lint or type suppressions with no stated reason.
6. Guards that swallow an error or a nil that cannot happen, or that hide a real failure.
7. Wrappers with one caller, and abstractions with one implementation.
8. Changes the task did not ask for.

Then rerun the tests and the build. Report what you removed in one line per kind.
