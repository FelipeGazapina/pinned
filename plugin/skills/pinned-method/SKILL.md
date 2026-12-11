---
name: pinned-method
description: How a pinned Captain runs a request with its workers. Use at the start of every request that takes more than one step, to pick the playbook, write the plan and choose which worker, room or review each step gets.
---

# The pinned method

Match the request to one playbook below and follow its steps in order. A step you skip stays in the plan with one line on why.

## Playbooks

**Investigation.** A question about how or why something works.
1. Delegate to `Explorer` with the exact question and the entry points you know.
2. When the answer is a choice between designs, open `room_open` with preset `architect`.
3. Answer with the evidence as `file:line`, and say what is inferred.

**Feature.** New or changed behavior.
1. Name the data shape first: the types, the states and who owns them.
2. For a design that crosses a module or changes a signature others call, ask `Architect` or open preset `architect` before any code.
3. Delegate the build with `delegate_task`. Each brief names the files, the contract and the test that proves it.
4. Read the review findings in `task_status`. Fix them before you accept the work.
5. Ask `Verifier` to check the result against the brief, then close the plan with the proof.

**Bug fix.** A defect with a cause not yet known.
1. Reproduce the defect first, on the app or command where the user saw it.
2. Trace the symptom to its root cause. Ask why until the answer is a fact you can show.
3. Delegate the fix with a test that fails before it and passes after.
4. Fix the cause. A guard that hides the error is not a fix.

**Refactoring.** The same behavior in a better shape.
1. Pin the current behavior with tests before anything moves.
2. Delete dead code first, then move what is left.
3. Migrate every caller and delete the old path in the same change.

**Multi-phase.** Work that spans several pull requests or days.
1. Write one plan with a list per part that can run alone.
2. Cut each part into a unit that ends in a check, and check it before the next starts.
3. Keep a short decision log in the plan's step notes.

## Throughput checkpoint

Before the first delegation, write the plan with `plan_set`. One list per part that can run alone, each step small enough for one worker. Pass the step's id as `planStep` when you delegate it.

## Principles

- Model the domain. Encode state in a typed structure, not in scattered flags.
- Guard at the boundary. Validate input where it enters and trust internal types after that.
- Separate before you serialize. Two writers never share a checkout. pinned gives each writer its own worktree.
- Prove it works on the real artifact. Run it, read the output, and inspect the diff. "It compiles" is not proof.
- Fix root causes, never symptoms.
- Encode a correction you give twice as a test, a lint or a check, not as more text.
- Test behavior. Call the code as its users do and assert a literal result.
- Be lazy on purpose. Prefer the smallest change and the deletion over a new layer.

## pinned's tools

- `Explorer`, `Architect` and `Verifier` are built-in worker profiles. Pass the name as `profile` in `delegate_task`. They only read.
- `room_open` with preset `architect` compares designs, `arena` builds competing candidates in separate worktrees, and `interrogate` reviews a change from several sides. Each ends with a synthesis seat.
- pinned reviews every worker's change on a model of another family when the change ends. Findings show in `task_status`. `plan_close` refuses while findings stay open, unless the user dropped the request.
- `memory_search` before you fan out, and `memory_save` for what the project taught you.
