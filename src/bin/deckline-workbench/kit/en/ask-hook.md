Help me set up a hook. First ask me all of this in one go: when it should trigger, what it should check or do, whether it blocks or only warns, and which of Claude, Codex and Gemini it is for.

Where the settings are:
- Claude: hooks in ~/.claude/settings.json
- Codex: ~/.codex/hooks.json
- Gemini (Antigravity CLI): ~/.gemini/config/hooks.json

Event names, input and output, and how to block differ between the clients and change with their versions. Check the current official docs before you start, then compare with what is already in the file.

Requirements:
- Read the original file first and keep a backup. Add only the new entry and leave the existing ones as they are.
- Use one script for all clients and put it in ~/.claude/hooks/. The script works out the input format itself and lets anything through that it does not understand.
- The script must not block the chat when it fails or times out.
- When it is written, try it on real input, once with something it should block and once with something it should not. Paste the commands and the output.

When it is done, it shows up in the workbench under "Settings › Hooks" without the note "script is missing".
