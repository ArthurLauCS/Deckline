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

- **Data-dense list**: Projects are displayed as distinct project blocks separated by 10 px gutters with a 1 px border and a 3 px project-level status rail on the far left, colored by the project's most urgent status (**Confirm** amber > **Unread** emerald > **Running** teal; none when all items are idle). Each 38 px project header adds a subtle status tint on its left edge when active and sticks to the top of the list while scrolling. Project names use high-contrast bold text with a 3 px identity color bar to the left (one color per project; the name itself is no longer colored). The drag handle appears on header hover, and status badges with glyphs and counts on the right summarize **Confirm**, **Done**, and **Running** items. Rows beneath a project are indented with a vertical guide line showing ownership; rows use a neutral background (only **Confirm** and **Unread** rows carry a subtle status tint), and agents are identified by the colored dot and name on the right. Each worktree row shows its short name (or directory name), branch, agent, conversation summary, relative time, status rail, and status glyph. Filter by status tab or narrow the list with live search, and drag the scrollbar on the right edge directly.
- **Project status strip**: A persistent strip of chips sits right below the filter bar, listing all top-level projects plus any grouped projects that currently have **Confirm**, **Unread**, or **Running** items (shown with a dashed border). Chips are ordered by **Confirm** > **Unread** > **Running** > **Idle** with status glyphs and counts, wrapping to additional lines as needed without changing the list order. Clicking a chip automatically expands the project and its group, scrolls just enough to reveal the entire block, and briefly highlights it; if the project is hidden by an active filter or search, those are cleared first.
- **Compact rows**: **Idle** and **Asleep** worktree rows collapse to a single line showing the status glyph, **Main** or **Hidden** badge, title, branch, agent, and relative time. **Details** appears on hover, and clicking still jumps straight to Orca. **Running**, **Confirm**, and **Unread** rows keep the full three-line layout.
- **Status visuals and animations**:
  - **Running**: A light pulse flows downward along the left vertical rail while the status glyph spins.
  - **Confirm**: An amber flowing-light border with a gentle breathing glow.
  - **Unread**: An emerald flowing-light border with a gentle breathing glow and expanding rings around the status dot.
  - Switching **Highlight** in Settings to **Still** stops all continuous animations, leaving only static borders and the left rail.
- **Local grouping and ordering**: Drag projects to reorder, drag one onto another to form a group, split groups, rename groups, or collapse sections. When a group is collapsed, projects inside it with **Confirm** or **Unread** items surface on the right of the group header as badges showing the project name and count; click a badge to expand the group and jump to that project, and overflow badges fold into a **+N** badge that expands the group on click. Grouping and order live locally in Deckline and do not modify Orca.
- **General conversation bar and inline confirmation**: For Git projects, the **General** bar collapses into a **+ Chat** button on the right of the project header while idle, opening an input box below the header when clicked; once it becomes **Running**, **Confirm**, or **Unread**, it expands into its own row below the header. Folder projects always show their **General** bar. Use it for quick chat (**Chat**) or starting a named worktree with Claude or AGY (**Chat / New tree**; folder projects offer quick chat only). Pending confirmation requests can be approved inline.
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
