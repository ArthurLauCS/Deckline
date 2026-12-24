# Deckline

English | [简体中文](README.zh-CN.md)

A Windows 11 desktop workbench that brings your locally installed Claude Code, Codex, and Antigravity CLI (`agy` / Gemini) into one window. Chat directly, switch to each client's native CLI, or open a **Team** chat where one client leads and delegates tasks to the other two.

Deckline uses the clients and sign-ins already on your machine and leaves their settings alone. The window is `deckline-workbench.exe`; sessions run in the background `deckline-host.exe`, so work continues after you close the window.

## Download and install

Download `Deckline-Workbench-Setup-<version>.exe` from [GitHub Releases](https://github.com/ArthurLauCS/Deckline/releases/latest) and run it.

- **System requirements**: Windows 11 x64 (build 22000 or later).
- **Install location**: Per-user install under `%LOCALAPPDATA%\Programs\Deckline`; no administrator privileges required.
- **SmartScreen notice**: The installer is unsigned. If Windows SmartScreen blocks it, click **More info** → **Run anyway**.
- **Upgrading from the older sidebar edition**: The installer automatically removes the old `Deckline.exe`, `bin\deckline.exe`, old shortcuts, the `bin` user `PATH` entry, the startup entry, and legacy registry keys. Existing data in `%APPDATA%\Deckline` is left untouched.

## First run

On the first launch on a machine, Deckline opens the **Get started** page in the settings window and adds three starter team skills (`写任务书`, `独立复核`, `合并结论`) to the team folder.

1. Under **Clients**, check whether Claude, Codex, and Gemini are installed, signed in, and how much quota remains. Click **How to install** or **Sign in** (opens the client's own sign-in flow in a separate command window; Deckline never handles credentials), or **Pause** / **Resume** any client.
2. Under **Teamwork**, pick the default mode for new chats (**Solo** or a team flow), or click **New team chat** to start immediately.
3. Under **Skills** and **Hooks**, verify the starter skills are added, click **Share all** to make your own skills available to all three clients, and check if any configured hooks cannot run.
4. Under **Ask an AI**, pick a helper to draft a skill, set up a hook, or tune teamwork. It only inserts the prompt into the input box for you to review and send.

## Features

### Chats and CLI

- **Three-pane window**: Projects, worktrees, and chats on the left; sessions in the center; changes on the right. A title bar button hides or shows the sidebar.
- **Switch between Chat and CLI**: Click **Chat | CLI** in the tab row or press ``Ctrl+` `` to switch views on the same session without duplicating it. Unsent drafts are preserved, and the CLI stays alive in the background for instant return.
- **All chats**: Click the magnifier in the title bar or press `Ctrl+P` (`Ctrl+Shift+P` in the CLI) for one list of every open, closed, and archived chat across all projects. Search by title, message, project, branch, or full text, then press `Enter` to go there.
- **Default view**: Under **General** settings, open new chats in the chat view, in the CLI, or in whichever you used last.
- **Three access levels**: Switch **Read only**, **Ask first**, or **Full access** per session in the bottom bar.

### Team collaboration

- **Solo and six team flows**: Toggle **Solo | Team** in the tab row. In Team mode, the current chat acts as lead and splits into main and teammate columns, with six built-in flows: **Auto**, **Build**, **Research**, **Review**, **Compare**, and **Debate**.
- **Delegate from Chat or CLI**: Opening a team CLI attaches Deckline's built-in `deckline` dispatch tool for all three clients, letting the lead delegate and receive results directly without copy-pasting.
- **Teammates in Chat or CLI**: Under **General** settings, choose where teammates work when the lead is in the chat, and when it is in the CLI. In CLI mode the next column shows the teammate's own CLI, and its answer goes back to the lead automatically.
- **Availability and fallback**: When a client is missing, signed out, out of quota, or paused, the lead is told who is out, and work sent to someone unavailable is turned down right away instead of waiting. When two teammates are needed and only one other client is available, the lead's own client opens a second chat to cover the second role. Clients recover automatically once quota returns or a turn succeeds.
- **Dispatch read/write checks**: The lead states whether teammates should edit files or only look. When it does not, Deckline reads the brief; naming an access mode or limiting the scope does not lock teammates to read-only. Teammates never exceed the access level of the chat that sent them.

### Changes panel

- Click **± Changes** in the title bar to toggle the diff panel (right-click to switch between **Workspace changes** and **Changes from this task**). Supports syntax highlighting, inline word-level diffs, line wrap toggle, drag resizing, and expanded view.
- Select lines to add review comments and insert them into the chat draft or CLI input in one click without auto-sending.

### Settings window, prompts, skills, and hooks

- Click the gear icon in the title bar or sidebar footer, or press `Ctrl+,`, to open the standalone settings window. Press it again or `Esc` to close, and `Ctrl+Tab` to move to the next tab. It remembers its position and size while chats stay usable.
- Ten tabs on the left: **Get started**, **Appearance**, **Window**, **General**, **Team**, **Prompts**, **Skills**, **Hooks**, **Context**, and **About**.
- **Prompts**: View, edit, and **Restore** the built-in team rules, six flow guides, and three starter skills, or expand **Full text** to inspect the exact instructions sent to the lead. Unedited items update with new releases; edited ones are kept with an update notice, and replaced copies are archived in `旧版` inside the Team folder.
- **Skills**: Inspect local skills and per-client availability, expand update history inline in skill details, and **Share with all three** or **Unshare** via directory junctions (one source copy shared everywhere). Same-name copies are compared for differences with a **Keep this one** action that moves replaced copies into `旧版`.
- **Hooks**: Read-only view of configured hooks across all three clients, flagging **Script missing** and **Program not found** without running them, alongside a summary of what each built-in access level blocks.

### Quotas, alerts, and layouts

- **Quotas and status**: The sidebar tracks remaining quotas for Claude, Codex, and Gemini as well as session states (responding, waiting for confirmation, unread completion, background tasks). Control notifications (**Everything** / **Important only** / **Nothing**) and sound in **General**.
- **Layouts and themes**: Drag tabs to split solo chats into two columns, or pick **One column**, **Two columns**, **Projects on second screen**, or **Chats in two windows** from **Window layout** or **Window** settings. Includes **Warm charcoal**, **Midnight teal**, **Warm paper**, and **System** themes in English and Simplified Chinese.

## Data and uninstall

- **Data folder**: Stored under `%LOCALAPPDATA%\Deckline\Workbench`, including the encrypted workspace (`desk.bin`), closed chats (`closed`), logs (`Logs`), skill history (`SkillHistory`), and team prompts, starter skills, and archived `旧版` copies (`Team`).
- **Uninstall**: Remove from Windows **Settings → Apps**. Uninstalling stops `deckline-workbench.exe` and `deckline-host.exe` running from the install folder and keeps `%LOCALAPPDATA%\Deckline\Workbench` by default; delete that folder manually for a full cleanup.

## Build and test

Requires Windows 11 x64, Rust stable (edition 2024), and MSVC build tools (`build.rs` compiles the internal Git guard and embeds the prebuilt app icon and manifest without requiring the Windows SDK).

```powershell
# Build the workbench and host (outputs target\release\deckline-workbench.exe and deckline-host.exe)
cargo build --release --bin deckline-workbench --bin deckline-host

# Unit tests
cargo test --bin deckline-workbench

# End-to-end window tests (requires Python and Pillow; optionally pass scenario names like native)
python scripts/workbench_e2e/run.py

# Build the installer (requires Inno Setup 6; outputs target\installer\Deckline-Workbench-Setup-<version>.exe)
powershell -ExecutionPolicy Bypass -File scripts\installer.ps1
```

- Run `python scripts/icon.py` after updating icons, and `python scripts/notices.py` after changing dependencies.

## Documentation and license

- Full current behavior reference: [docs/workbench.zh-CN.md](docs/workbench.zh-CN.md).
- Licensed under the [MIT License](LICENSE). Third-party notices are listed in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).
