---
name: arena
description: Run a bakeoff where several models build the same thing and a judge picks the best. Use when a design or an implementation has more than one plausible answer and the cost of a wrong pick is high.
---

# Arena

1. Write one brief every candidate builds from: the goal, the files, the contract, and the test or command that proves a candidate works.
2. Call `orchestrator_capabilities` and pick models from different families, one per candidate.
3. Open the room with `room_open` and preset `arena`. Seat one builder per candidate and a judge as the last seat. Give each builder its `model`. Leave `isolation` out: pinned gives each builder its own worktree.
4. When the builders finish, ask `Verifier` to cross-judge. Give it every candidate's worktree and the brief's criteria. It reruns each proof and scores each criterion with its evidence.
5. Pick the base: the candidate that meets the most criteria with the least code.
6. Graft what another candidate did better onto the base, one piece at a time, rerunning the proof after each.
7. Report the base, each graft and the evidence that settled it. Cancel the losing workers.
