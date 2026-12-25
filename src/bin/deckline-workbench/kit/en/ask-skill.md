Help me write a skill (SKILL.md). First ask me all of this in one go: what it should do, when it should be used on its own, whether there are examples or docs already, and whether it is for everyday use or for the team only.

How to write it:
- Start with name and description between two lines of ---. The description says when to use the skill. The AI decides from this sentence alone whether to read it.
- The body holds only the steps, commands, traps and checks that an AI would not guess. No filler. Put long material in another file in the same folder and say in the body when to read it.
- Look through the existing skills first. If it fits into one of them, don't create another.

Where to put it:
- For everyday use as well: ~/.claude/skills/<name>/SKILL.md, this one copy only. When it is written, I click "Share with all three" in the workbench under "Settings › Skills". The other two clients then read the same copy, and later changes go only here.
- For the team's lead only: {TEAM}\skills\<name>\SKILL.md.

When it is written, try it on a small real task, then tell me what you tried and how it went.
