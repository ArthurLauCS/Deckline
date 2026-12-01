# Deckline

English | [简体中文](README.zh-CN.md)

A vertical desktop companion window for [Orca](https://github.com/stablyai/orca) on Windows 11 (about one-third of the screen width, docked to the primary monitor's right edge by default). It gathers worktrees across your Orca projects and shows the status of Claude and Antigravity (AGY) agents in one place — **Confirm**, **Running**, **Unread**, **Asleep**, and **Idle** — with single-click jump straight to the matching terminal in Orca.

Deckline reads Orca's local runtime file (`%APPDATA%\orca\orca-runtime.json`) and communicates over Orca's local interface. When Orca is not running, Deckline shows a disconnected state.

## Download and install

Download `Deckline-Setup-<version>.exe` from [GitHub Releases](https://github.com/ArthurLauCS/Deckline/releases/latest) and run it.

- **System requirements**: Windows 11 x64 only.
- **Install location**: Per-user install under `%LOCALAPPDATA%\Programs\Deckline`; no administrator privileges required.
- **CLI on PATH**: **Add the deckline command to PATH** is checked by default and adds `<install dir>\bin` to your user `PATH`. Restart Orca once after installing so terminals and Claude sessions inside Orca can find `deckline`.
- **SmartScreen notice**: The installer is unsigned, so Windows SmartScreen may warn about an unknown publisher. Click **More info** → **Run anyway**.

### Uninstall

Uninstall Deckline from Windows **Settings → Apps**. Uninstalling removes `bin` from your user `PATH`, while keeping your data directory at `%APPDATA%\Deckline` (settings, groups, short names, hidden list, bin entries, cleanup reports, and the audit log `audit.txt`). Delete `%APPDATA%\Deckline` manually if you want a clean removal.

## Features

- **Data-dense list**: Projects and rows are stacked full-width edge-to-edge with no rounded cards. Project headers show enlarged project names, each in its own color. Each worktree row shows its short name (or directory name), branch, agent, conversation summary, relative time, status rail, and status glyph. Filter by status tab or narrow the list with live search, and drag the scrollbar on the right edge directly.
- **Agent tinting**: Both worktree rows and General conversation bars are tinted by agent — warm terracotta for **Claude** and cool ocean blue for **AGY**.
- **Status visuals and animations**:
  - **Running**: A light pulse flows downward along the left vertical rail while the status glyph spins.
  - **Confirm**: An amber flowing-light border with a gentle breathing glow.
  - **Unread**: An emerald flowing-light border with a gentle breathing glow and expanding rings around the status dot.
  - Switching **Highlight** in Settings to **Still** stops all continuous animations, leaving only static borders and the left rail.
- **Local grouping and ordering**: Drag projects to reorder, drag one onto another to form a group, split groups, rename groups, or collapse sections. Grouping and order live locally in Deckline and do not modify Orca.
- **General conversation bar and inline confirmation**: Each project has a **General** bar for quick chat (**Chat**) or starting a named worktree with Claude or AGY (**Chat / New tree**; folder projects offer quick chat only). Pending confirmation requests can be approved inline.
- **Worktree details drawer**: Jump to any terminal belonging to a worktree, set or clear its short name, or hide/unhide it from the list.
- **Auto names** (**Settings → Auto names**, Off by default): Requires Claude Code. When enabled, Deckline calls Claude Code (Haiku) after an agent finishes a turn to generate a concise Simplified Chinese short name (up to 12 characters) for linked worktrees and writes the same name to the matching Orca sidebar card title (skipping cards renamed manually in Orca). Main worktrees and folder projects are not auto-named. Renaming a worktree in the details drawer or via `deckline name <short name>` locks the name so auto naming leaves it alone; clearing it with **Clear name** or `deckline name --clear` allows auto naming again. Auto-named entries are tagged **Auto** in the details drawer.
- **Claude automation drawer** (**Auto** in the top bar): Configure idle auto-sleep (Off / 1 / 2 / 4 / 8 h), automatic hiding of merged branches, and keeping deleted worktrees in a 24-hour bin before removal; view recent actions and undo them. Main worktrees and worktrees in **Confirm**, **Running**, or **Unread** states are never touched automatically.
- **Cleanup report** (**Cleanup** in the top bar): Performs a read-only check across linked worktrees — whether the branch is merged into the main branch, whether the remote branch is gone, whether the working tree is clean, last commit time, conversation status, and any Orca blockers — then passes the findings to Claude Code (Sonnet) to write a cleanup report at `%APPDATA%\Deckline\reports\cleanup-<timestamp>.md`. Click the path shown in the bottom bar to open it in your default app. Nothing is deleted automatically; decide what to remove afterwards in a Claude session. Requires Claude Code; if it is not installed, **Claude Code not found** appears next to the button.
- **Top-edge auto-hide dock**: Drag the top bar to the top edge of a monitor and release to dock. The window collapses into a thin always-on-top trigger strip at the top edge with small colored indicators when items are in **Confirm** or **Running**. Hover the strip to slide the window out and move away to hide it again (staying open while Settings, a drawer, or an input box is open). Drag downward away from the top edge to undock back to a normal window. Closing and reopening while docked restores the collapsed docked state.
- **Automatic residue cleanup**: When a worktree is deleted directly in Orca, Deckline automatically cleans up its saved short name, hidden flag, and auto-name record.
- **Themes, language, and status bar**: Light and dark themes (following the system by default), **Breathing** / **Still** highlight modes, and English / Simplified Chinese UI (the language setting always displays both languages so you can switch back easily). The bottom bar shows Deckline's own memory usage.

## Command line (`deckline`)

The `deckline` CLI can be run from any terminal or Claude session. It talks to the running Deckline instance over a local named pipe.

```text
deckline list                   list worktrees (auto-named ones are marked "(auto-named)")
deckline name <short name>      set the short name shown in Deckline (locks it from auto naming)
deckline name --clear           clear the short name (allows auto naming again)
deckline hide | show            hide or show the worktree in Deckline
deckline sleep                  ask Orca to sleep the worktree
deckline delete                 delete it: 24 h in Deckline's bin first, then Orca removes it (no force, branch kept)

--worktree, -w <path|id|name>   target another worktree; default: the one holding the current directory
```

- **Exit codes**: `0` done, `1` refused or failed, `2` Deckline is not running.
- Replies match Deckline's interface language (`deckline help` prints bilingual usage without requiring Deckline to be running).

## Build and test

Requires Rust stable (edition 2024) with MSVC build tools on Windows 11.

```powershell
cargo build --release
```

Outputs `target\release\deckline.exe` (main app) and `target\release\deckline-cli.exe` (CLI, installed as `bin\deckline.exe`).

```powershell
cargo test
```

- **Installer** (requires [Inno Setup 6](https://jrsoftware.org/isdl.php)):
  ```powershell
  powershell -ExecutionPolicy Bypass -File scripts\installer.ps1
  ```
  Produces `target\installer\Deckline-Setup-<version>.exe`.
- **App icons**: After editing `assets/icon.svg` or `assets/icon-small.svg`, run `python scripts/icon.py` (requires Chrome, Pillow, and Windows SDK `rc.exe`).
- **Third-party notices**: After changing dependencies, run `python scripts/notices.py`.
- **Resource measurement**: Run `scripts\measure.ps1`.

## License

Licensed under the [MIT License](LICENSE). Third-party notices are listed in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).
