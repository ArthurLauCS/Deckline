---
name: review-independently
description: Use when you ask a teammate to check a design or a change. Keeps your conclusions from steering the reviewer, and gets back comments you can verify directly.
---
# Review independently

## When you send it out
- Write only the goal, the scope of the change and how to check it. Leave out your conclusions, the spots you suspect and "I think it is fine".
- A review only reads. Set read_only to true.
- When the conclusion matters a lot, have a different model check it. The same one tends to miss the same problem.

## What to ask for
Every finding states four things: which line of which file, how to trigger it, what it leads to and what the evidence is. Anything without evidence goes in a separate list of questions. If nothing was found, say which places were checked.

## When it comes back
1. Open the code and check every finding. Run what can be run. Fix only what holds up.
2. For findings that don't hold up, write one sentence saying why. Don't drop them silently.
3. After the fixes, run the affected tests again before you answer the user.
