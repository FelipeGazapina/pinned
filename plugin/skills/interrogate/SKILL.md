---
name: interrogate
description: Have several models review a change adversarially from different angles. Use before shipping a contested design, a change to auth, billing or data, or any diff where a missed bug costs more than the review.
---

# Interrogate

1. Name the change: the branch or diff, what it claims to do, and the risks you already know.
2. Open `room_open` with preset `interrogate`. Seat one reviewer per angle, such as correctness, security, concurrency and the callers it breaks. The last seat writes the synthesis.
3. Each reviewer cites every finding as `file:line` with the input that breaks it. A finding with no failure scenario is noise.
4. The synthesis seat sorts the findings into four buckets by how many reviewers raised each and how well the evidence holds.
   - **Act on.** Two or more reviewers agree, or one shows a reproducible failure.
   - **Consider.** One reviewer gives plausible evidence without a reproduction yet.
   - **Noted.** The finding is true but minor, or falls outside this change's scope.
   - **Dismissed.** The finding is wrong, with the reason it is wrong.
5. Fix every Act on finding. Delegate each fix with its `planStep`, then rerun the proof.
