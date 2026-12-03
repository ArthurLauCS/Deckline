# Deckline

English | [简体中文](README.zh-CN.md)

A vertical desktop companion window for [Orca](https://github.com/stablyai/orca) on Windows 11 — runs in the system tray and snaps seamlessly to the left edge of the Orca window by default. It gathers worktrees across your Orca projects and shows the status of Claude and Antigravity (AGY) agents in one place — **Confirm**, **Running**, **Unread**, **Asleep**, and **Idle** — with single-click jump straight to the matching terminal in Orca.

Deckline also integrates VS Code / Cursor editor window controls (merged from Ramulet) and Claude / Antigravity quota, account switching, wake-up scheduling, and token usage tracking (merged from ClaudeTile). Both Ramulet and ClaudeTile are no longer updated; ClaudeTile's standalone tile window, terminal styling, and session list were not carried over.

Deckline reads Orca's local runtime file (`%APPDATA%\orca\orca-runtime.json`) and communicates over Orca's local interface. When Orca is not running, the workbench switches to **Orca is not running · Editor windows** so you can still switch and close editor windows, while the quota & wake-up micro-bar and the **Usage** page continue working as usual.

## Download and install

Download `Deckline-Setup-<version>.exe` from [GitHub Releases](https://github.com/ArthurLauCS/Deckline/releases/latest) and run it.

- **System requirements**: Windows 11 x64 only.
- **Install location**: Per-user install under `%LOCALAPPDATA%\Programs\Deckline`; no administrator privileges required.
- **CLI on PATH**: **Add the deckline command to PATH** is checked by default and adds `<install dir>\bin` to your user `PATH`. Restart Orca once after installing so terminals and Claude sessions inside Orca can find `deckline`.
- **Start at sign-in**: **Start Deckline when I sign in** is checked by default on the first install (or after an uninstall). Subsequent upgrades do not ask again or change your startup setting.
- **SmartScreen notice**: The installer is unsigned, so Windows SmartScreen may warn about an unknown publisher. Click **More info** → **Run anyway**.

### Migrating from ClaudeTile

On the first launch using the default data directory, Deckline performs a one-time copy from `%APPDATA%\ClaudeTile`, bringing over your token heatmap history (`history.txt`), additional Claude accounts, VPS pairing (including SSH private keys, with permissions restricted to the current user), and three settings (**with cache reads**, **Quota alert at**, and **Idle auto-ping**). Existing files in `%APPDATA%\Deckline` are never overwritten, and nothing in `%APPDATA%\ClaudeTile` is deleted.

### Uninstall

Uninstall Deckline from Windows **Settings → Apps**. Uninstalling removes `bin` from your user `PATH` and deletes the startup entry, while keeping your data directory at `%APPDATA%\Deckline` (settings, groups, short names, hidden list, bin entries, cleanup reports, audit log `audit.txt`, token usage history `history.txt`, saved accounts, and VPS pairing/SSH keys). Delete `%APPDATA%\Deckline` manually if you want a clean removal.

## Features

### Worktrees and agents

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
- **Worktree details drawer**: Jump to any terminal belonging to a worktree, set or clear its short name, hide/unhide it from the list, and manage its VS Code / Cursor windows.
- **Auto names** (**Settings → Auto names**, Off by default): Requires Claude Code. When enabled, Deckline calls Claude Code (Haiku) after an agent finishes a turn to generate a concise Simplified Chinese short name (up to 12 characters) for linked worktrees and writes the same name to the matching Orca sidebar card title (skipping cards renamed manually in Orca). Main worktrees and folder projects are not auto-named. Renaming a worktree in the details drawer or via `deckline name <short name>` locks the name so auto naming leaves it alone; clearing it with **Clear name** or `deckline name --clear` allows auto naming again. Auto-named entries are tagged **Auto** in the details drawer.
- **Claude automation drawer** (**Auto** in the top bar): Configure idle auto-sleep (Off / 1 / 2 / 4 / 8 h), automatic hiding of merged branches, and keeping deleted worktrees in a 24-hour bin before removal; view recent actions and undo them. Main worktrees and worktrees in **Confirm**, **Running**, or **Unread** states are never touched automatically.
- **Cleanup report** (**Cleanup** in the top bar): Performs a read-only check across linked worktrees — whether the branch is merged into the main branch, whether the remote branch is gone, whether the working tree is clean, last commit time, conversation status, and any Orca blockers — then passes the findings to Claude Code (Sonnet) to write a cleanup report at `%APPDATA%\Deckline\reports\cleanup-<timestamp>.md`. Click the path shown in the bottom bar to open it in your default app. Nothing is deleted automatically; decide what to remove afterwards in a Claude session. Requires Claude Code; if it is not installed, **Claude Code not found** appears next to the button.
- **Automatic residue cleanup**: When a worktree is deleted directly in Orca, Deckline automatically cleans up its saved short name, hidden flag, and auto-name record.

### Editor windows (VS Code & Cursor)

Supports VS Code and Cursor on Windows only.

- **Per-row editor control**: At the right end of each worktree row, open VS Code or Cursor windows appear with a live status dot, editor glyph, and `Code` or `Cursor` label (appending `+N` when multiple windows are open for the same worktree). Click to bring the frontmost window to the foreground (restoring it if minimized), or click **×** to close it safely (sending a standard close message so the editor prompts on unsaved changes). When no editor is open for a worktree, a faint icon of your default editor is shown; hovering the row brightens it and reveals its short name, and clicking opens that worktree.
- **Editors in details drawer**: The worktree details drawer includes an **Editors** section listing each open window with **Switch** and **Close** buttons, along with **Open** buttons for editors not currently open.
- **Window counts**: Project and group headers display the count of open editor windows next to a light dot; the bottom status bar shows the total count across the machine (e.g. `3 editor windows`).
- **IDE tab and Close idle**: The **IDE** tab at the far right of the filter bar (separated by a vertical divider) shows only worktrees with open editors, temporarily expanding collapsed groups and projects. **Close idle** below the tab closes editor windows belonging to **Idle** and **Asleep** worktrees only, leaving **Confirm**, **Unread**, and **Running** worktrees, main worktrees whose **General** conversation bar is busy, and non-Orca windows untouched.
- **Other editor windows**: An **Other editor windows (not in Orca)** block at the bottom of the list shows VS Code and Cursor windows that do not match any Orca worktree (including remote and WSL windows whose directories cannot be resolved), displaying folder name and branch with switch and close actions. The block hides when empty or when a status tab is selected, filters by folder or branch name during search, and stays visible under the **IDE** tab. When Orca is not running, the list switches to **Orca is not running · Editor windows** and returns to the worktree list once Orca reconnects.
- **Hidden worktrees**: Hiding a worktree also hides its editor windows from rows, project-header counts, the **IDE** tab, and the other-windows block, while the bottom bar still includes them in the overall total.

### Quotas, wake-ups, and token usage

All quota and wake-up alerts are shown inside the window (micro-bar, alert dots, and progress-bar color changes) without Windows toast notifications. Both the micro-bar and the **Usage** page keep working when Orca is not running.

- **7-day ratio strip**: A 2 px strip along the very top edge of the window shows the 7-day token ratio between Claude (terracotta) and Antigravity (ocean blue). Omitted when there is no recorded usage.
- **Quota & wake-up micro-bar**: A 28 px bar below the workbench top bar shows a 5-hour mini progress bar for both Claude and Antigravity alongside their 5-hour and weekly percentages. On the right it displays the next VPS wake-up time — or **Wake failing**, **Wake paused**, or **Local ping** status when no VPS is paired — followed by **Usage ›** (progressively compacting on narrow windows). Click the left quota segment to jump to **Accounts & quota**, the wake-up badge to jump to **Background services**, or any blank area to open the top of the **Usage** page.
- **Token heatmap** (**Usage** page — top bar changes to **‹ Workbench** on the left and adds **Refresh** on the right): Shows up to 26 weeks of daily token usage, adapting the number of weeks to the window width. Each cell is split left and right by that day's Claude vs. Antigravity ratio, with four intensity levels based on non-zero quartiles, months across the top, and Mon / Wed / Fri labels on the left. A summary strip above displays **Today** (with Claude / AGY share), **This week**, **Streak**, and **Peak day**. Switch between **Both / Claude only / AGY only**, **Day / Wk**, and **with cache reads**. Clicking any day or week shows its totals and per-project dual-color breakdown below (**Today's projects** by default, with **Back to today** when viewing a past date).
- **Accounts & quota**: Displays the active Claude account card (email, plan, 5-hour and weekly quotas, reset times, per-model weekly quotas, and burn-rate estimates), the local Antigravity account card (Gemini 5-hour and weekly quotas), other local Claude accounts (click any row to switch to it), and **+ Add account** to open a sign-in window. VPS-configured token accounts whose email differs from local accounts are listed as well. Progress bars turn amber at the alert threshold (80% by default) and red at 95% or above; expired sessions refresh silently in the background.
- **Background services**: When paired with a VPS, displays **VPS wake-ups** (08:00 / 13:01 / 18:02 / 23:03 Beijing time), the latest run result and timestamp for each token (last 4 characters) and Antigravity, an **SSH setup** button, and direct diagnostics if an Antigravity model has been retired. When no VPS is paired, shows **Local idle ping**, which sends a minimal message (Haiku, no tools) to start the 5-hour window whenever a local Claude account's 5-hour window is idle; pairing a VPS hands wake-ups over to the VPS and disables local pinging. Also includes a muted placeholder row: **Config sync · Off · waiting for the new sync tool**.
- **Incremental token scanning**: Reads only newly appended lines from local Claude Code conversation logs (`~/.claude/projects`) and Antigravity conversation logs. Daily totals are saved to `history.txt` so the heatmap keeps history even after Claude Code prunes logs older than 30 days. Scanning pauses while the window is hidden in the system tray or collapsed to the top edge.
- **VPS wake-up scripts (`scripts/waker`)**: Includes `waker.py`, an install script, and example cron and proxy service files. When Antigravity reports an invalid or retired model, `waker.py` queries `agy models`, switches to an available `gemini-*-low` model, and persists the choice (default: `gemini-4-hydrogen-low`).

### Window, settings, and status bar

- **System tray and start at sign-in**: Deckline stays out of the taskbar and Alt+Tab, living in the system tray instead. Left-click the tray icon to show or hide the window (double-click acts as a single click); launching Deckline again while hidden brings it back to the front. The right-click tray menu (following Deckline's light or dark theme) provides **Show** / **Hide**, **Lock to Orca**, **Start at sign-in**, and **Quit**. The top bar has no minimize button; clicking **×** (or pressing Alt+F4) hides the window to the tray while quota refreshes, Claude automation, auto names, and local idle pings keep running in the background. Use **Quit** in the tray menu to exit completely. **Start at sign-in** is also available in Settings and stays in sync with the tray menu.
- **Lock to Orca**: Enabled by default, attaching Deckline seamlessly (0 px gap, matched top and height) to the left edge of the Orca main window. If Orca is maximized or lacks room on the left, Deckline unmaximizes Orca and shifts or narrows it so both windows stay inside Orca's monitor work area.
  - Switching to Orca brings Deckline forward without stealing keyboard focus; clicking Deckline brings Orca right behind it.
  - Moving, resizing, dragging across monitors, minimizing, or restoring one window keeps the other in sync; dragging the shared border between the two windows (from either window's edge) resizes only Deckline while keeping Orca's right edge fixed, up to the point where Orca reaches its minimum width.
  - Minimizing Orca hides Deckline and restoring Orca brings it back.
  - Hiding Deckline to the tray expands Orca leftward to fill its space, and showing Deckline again shifts Orca back.
  - Toggle via the lock button in the top bar or **Lock to Orca** in the tray menu (saved in settings). Locking disables top-edge auto-hide docking (undocking first if currently docked); unlocking returns Deckline to a free window with top-edge docking available. When Orca is not running, Deckline stays in place and re-attaches automatically once Orca starts.
- **Top-edge auto-hide dock**: Available when unlocked — drag the top bar to the top edge of a monitor and release to dock. The window collapses into a thin always-on-top trigger strip at the top edge with small colored indicators when items are in **Confirm** or **Running**. Hover the strip to slide the window out and move away to hide it again (staying open while Settings, a drawer, or an input box is open). Drag downward away from the top edge to undock back to a normal window. Quitting and reopening while docked restores the collapsed docked state.
- **Narrow window layout**: Normal view narrows down to 300 DIP. As the window gets narrower, the layout adapts automatically:
  - **Cleanup**, **Auto**, and **New group** in the top bar fold into a **⋯** menu.
  - The quota & wake-up micro-bar trims in stages: **Usage ›** shortens to **›**, weekly percentages drop next, and finally the wake-up badge collapses to a status dot (an amber diamond when the VPS is unreachable).
  - The filter bar wraps the search box onto a second row; at the narrowest widths, status tabs show only their status glyph and count.
  - Below 360 DIP row width, idle row titles span the full line with **Details** appearing as a hover overlay, and agent labels shorten to `C` and `A`.
  - In narrow project headers, **+ Chat** and **Ungroup** appear as hover overlays.
  - Buttons and auto-sleep options in the details and **Auto** drawers wrap onto multiple lines when they no longer fit on one.
  - On the **Usage** page, heatmap controls wrap below the title, the top-bar page title hides when space runs short, and per-project usage bars keep at least a short visible segment.
  - The status bar drops the editor window count first and keeps memory usage.
- **Themes, language, and settings**: Light and dark themes (following the system by default), **Breathing** / **Still** highlight modes, English / Simplified Chinese UI (the language setting always displays both languages so you can switch back easily), **Start at sign-in**, **Auto names**, **Default editor** (VS Code by default, or Cursor), **Time zone** (**Local** / **Beijing** / **UTC**, default **Local**), **Quota alert at** (80% / 90% / **Off**, default 80%), and **Idle auto-ping** (grayed out and labeled **Run by the VPS** when paired with a VPS).
- **Status bar**: Displays the total number of open editor windows alongside Deckline's own memory usage.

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

- **VPS wake-up script tests**:
  ```powershell
  python -m unittest discover -s scripts\waker -p "test_*.py"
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
