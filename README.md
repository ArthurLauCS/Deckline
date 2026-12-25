<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/logo-dark.svg">
  <img src="docs/images/readme/logo-light.svg" alt="Deckline" width="300">
</picture>

### Three AIs. One window.

A free Windows 11 app for the Claude Code, Codex and Gemini you already use.<br>
Give one of them a task. It splits the work, hands parts to the other two, and comes back with one answer.

<a href="https://github.com/ArthurLauCS/Deckline/releases/latest"><img src="docs/images/readme/en/download.svg" alt="Download for Windows 11" height="44"></a>

[Picture tutorial](docs/tutorial.md) &nbsp;·&nbsp; [Film, 52 seconds](https://github.com/ArthurLauCS/Deckline/releases/latest/download/deckline-en.mp4) &nbsp;·&nbsp; [Get started](#get-started) &nbsp;·&nbsp; English &nbsp;·&nbsp; [简体中文](README.zh-CN.md)

<a href="https://github.com/ArthurLauCS/Deckline/releases/latest/download/deckline-en.mp4"><img src="docs/images/readme/en/hero.webp" alt="After Send, Claude splits the work between Codex and Gemini. The camera moves in on each answer, and both point to line 6 of split.py."></a>

<sub>The real window. The project and the answers were prepared for this demo.</sub>

</div>

- **Your own clients.** Deckline runs the apps and sign-ins already on your PC and leaves their settings alone.
- **Nothing hidden.** Teammates work in their own chats next to yours. Read along, step in, or stop them at any time.
- **Keeps going.** Close the window and the work continues in the background.

## Six ways to split the work

Switch a chat to **Team** and it becomes the lead. It looks at the problem, writes a brief for each teammate, checks what comes back and gives you one answer. Any of the three can lead.

![Six small diagrams. Auto: the lead decides. Build: Codex writes, Gemini reviews. Research: Codex and Gemini each take half. Review: Claude does the work, Codex checks it from the start. Compare: one brief, two proposals. Debate: Codex and Gemini argue, Claude decides.](docs/images/readme/en/flows.webp)

### They disagree? Let them argue

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/en/still-debate.webp"><img src="docs/images/readme/en/debate.webp" alt="Gemini wants to take turns, Codex wants the first person to pay. Gemini answers with a table, Codex checks the numbers and changes its mind, and Claude decides."></picture>

First each side writes its position without seeing the other. Then they answer each other, for up to three rounds. To keep disagreeing, a side must bring new evidence. The lead stays out of it and decides at the end. You can add your own view or end it early.

### One builds, one reviews

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/en/changes.webp"><img src="docs/images/readme/en/build.webp" alt="Codex rewrites split.py and runs the tests, Gemini reviews the change and passes it, and 99.99 turns into 100.00."></picture>

Say it in one sentence: “Have Codex write it, then Gemini review it.” The reviewer reads the actual changes, not just the summary, and the lead tells you what was done and what was not tested.

### Chat or CLI, same session

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/en/cli.webp"><img src="docs/images/readme/en/everyday.webp" alt="A chat turns around to show the same session in Claude's CLI. Then the list of all chats, and the three color themes."></picture>

Press `` Ctrl+` `` to flip a chat to the client's own CLI and back. A team can hand out work from there too.

| Hand out work from the CLI | Read the diff and write on it |
|---|---|
| ![Claude's CLI on the left, the Codex chat it started on the right](docs/images/readme/en/cli.webp) | ![A selected line in the changes panel with a note below it](docs/images/readme/en/changes.webp) |

## Get started

1. **Install the AIs you use**: Claude Code, Codex, or Antigravity CLI (`agy`), which runs Gemini. One is enough to chat. Two or more can check each other.
2. **[Download the installer](https://github.com/ArthurLauCS/Deckline/releases/latest)** and run it. It needs Windows 11 x64, installs for your account only and asks for no administrator rights. It is not signed, so if SmartScreen stops it, click **More info** → **Run anyway**.
3. **Open Deckline and follow the first page.** It shows which clients are ready, with install help and a sign-in button for the others. Then click **＋** on the left to choose your project folder, click **Team** in the tab row, and ask.

| 1. See who is ready | 2. Pick a flow | 3. Watch them work |
|---|---|---|
| [![Tutorial picture: the Get started page](docs/images/tutorial/en/01-start.webp)](docs/tutorial.md#1-start-with-the-get-started-page) | [![Tutorial picture: switching to Team](docs/images/tutorial/en/06-team.webp)](docs/tutorial.md#6-switch-to-team-and-pick-a-flow) | [![Tutorial picture: teammates at work](docs/images/tutorial/en/09-watch.webp)](docs/tutorial.md#9-watch-them-work-side-by-side) |

The **[picture tutorial](docs/tutorial.md)** covers the rest, 19 steps in all.

## Made for every day

<table>
<tr><td width="210"><b>Find any chat</b></td><td><code>Ctrl+P</code> lists open, closed and archived chats across all projects, and searches what was said in them.</td></tr>
<tr><td><b>Back where you left off</b></td><td>Each project reopens on the chat you last used, even after a restart.</td></tr>
<tr><td><b>You hold the keys</b></td><td>Read only, Ask first or Full access, per chat. A teammate never gets more than the chat that sent it.</td></tr>
<tr><td><b>Quota in sight</b></td><td>See what is left for all three, who is running and who is waiting for you. A client that is out of quota gets no work.</td></tr>
<tr><td><b>Teammates in chat or CLI</b></td><td>Pick where they work. Either way, their answers go back to the lead automatically.</td></tr>
<tr><td><b>Your rules, your skills</b></td><td>Edit the team rules and the six flows. Share a skill with all three clients in one click.</td></tr>
<tr><td><b>Your layout</b></td><td>One column, two, a second screen or two windows, in warm charcoal, midnight teal or warm paper.</td></tr>
</table>

<details>
<summary><b>Every feature in detail</b></summary>

### Chats and CLI

- **Three-pane window**: projects, worktrees and chats on the left, sessions in the center, changes on the right. A title bar button hides or shows the sidebar. Right-click a project you no longer need and choose **Remove from sidebar**. Its chats are kept.
- **Switch between Chat and CLI**: click **Chat | CLI** in the tab row or press `` Ctrl+` ``. Both show the same session. Unsent drafts are kept, and the CLI stays alive in the background for an instant return.
- **All chats**: click the magnifier in the title bar or press `Ctrl+P` (`Ctrl+Shift+P` in the CLI). Search by title, message, project, branch or full text, then press `Enter` to go there.
- **New projects**: under **General** in settings, choose which clients open in a new project (one or several, in the order you click them) and whether new chats open in the chat view, in the CLI, or in whichever you used last.
- **Three access levels**: switch **Read only**, **Ask first** or **Full access** per chat in the bottom bar.

### Team chats

- **Solo and six flows**: toggle **Solo | Team** in the tab row. The current chat becomes the lead, and teammates appear in a second column.
- **Hand out work from the chat or the CLI**: a team CLI gets Deckline's own `deckline` tool in all three clients, so the lead can send work and receive the results without copy and paste. It is attached for that run only.
- **Teammates in the chat or the CLI**: choose this separately for a lead in the chat and a lead in the CLI. In CLI mode the next column shows the teammate's own CLI, and its answer goes back to the lead automatically.
- **Someone is missing**: when a client is not installed, signed out, out of quota or paused, the lead is told, and work sent to it is turned down right away. If two teammates are needed and only one other client is available, the lead's own client opens a second chat to fill in. Clients return once quota is back or a turn succeeds. One that you paused stays out until you click **Resume**.
- **Read or write**: the lead states whether teammates may edit files or only look. If it does not, Deckline reads the brief. Naming an access mode or limiting the scope does not lock teammates to read-only.

### Changes panel

- **± Changes** in the title bar opens the diff. Right-click it to switch between **Workspace changes** and **Task diff**. Syntax colors, word-level changes, line wrap, drag to resize, and a larger view.
- Select lines, write a note, and put all notes into the chat draft or the CLI input in one click. Nothing is sent for you.

### Settings, prompts, skills and hooks

- The gear in the title bar or `Ctrl+,` opens settings in a window of its own, while chats stay usable. Ten tabs: **Get started**, **Appearance**, **Window**, **General**, **Team**, **Prompts**, **Skills**, **Hooks**, **Context** and **About**.
- **Prompts**: read and edit the team rules, the six flows and the three starter skills, or open **Full text** to see exactly what the lead receives. Pieces you never edited are updated with each new version. Edited ones stay as they are, and replaced copies are kept in the `Older versions` folder.
- **Skills**: see what is installed and which client can use it, read the update history, and share a skill with all three through directory links, so there is one copy to edit. When copies with the same name differ, **Keep this one** picks the one to keep.
- **Hooks**: a read-only list of the hooks set up in all three clients. It marks missing scripts and programs without running anything, and lists what each access level blocks.

### Quota, alerts and layout

- The sidebar shows the quota left for Claude, Codex and Gemini, and which chats are answering, waiting for you, or done and unread. Alerts can be **Everything**, **Important only** or **Nothing**.
- Drag a tab to split solo chats into two columns, or pick a layout in the title bar: one column, two columns, projects on a second screen, or chats in two windows.
- English or Chinese. The first launch uses Chinese when Windows is in Chinese or has a Chinese keyboard, and English otherwise. You can change it under **Appearance**. The rules and briefs that Deckline sends to the AIs use the same language.

</details>

<details>
<summary><b>Where data is kept, upgrading and uninstalling</b></summary>

- **Install location**: `%LOCALAPPDATA%\Programs\Deckline`, for the current user.
- **Data**: `%LOCALAPPDATA%\Deckline\Workbench`, including the encrypted workspace (`desk.bin`), closed chats (`closed`), logs (`Logs`), skill history (`SkillHistory`), and team rules, flows and skills (`Team`).
- **Sign-in**: runs in the client's own window. Deckline never handles your account or password.
- **Upgrading from the old sidebar edition** (0.3.0 and earlier): the installer removes `Deckline.exe`, `bin\deckline.exe`, the old shortcuts, the `bin` entry in your user `PATH`, the startup entry and the old registry keys. Data in `%APPDATA%\Deckline` is left as it is.
- **Uninstalling**: use Windows **Settings → Apps**. It stops `deckline-workbench.exe` and `deckline-host.exe` from the install folder and keeps the data folder. Delete that folder yourself for a full cleanup.

</details>

<details>
<summary><b>Build and test</b></summary>

You need Windows 11 x64, Rust stable (edition 2024) and the MSVC build tools. `build.rs` also compiles the internal Git guard and embeds the prebuilt icon and manifest, so the Windows SDK is not required.

```powershell
# Build the window and the background process (target\release\deckline-workbench.exe and deckline-host.exe)
cargo build --release --bin deckline-workbench --bin deckline-host

# Unit tests
cargo test --bin deckline-workbench

# Window tests on a hidden desktop (needs Python and Pillow; add scenario names to run only some, such as native)
python scripts/workbench_e2e/run.py

# Build the installer (needs Inno Setup 6; target\installer\Deckline-Workbench-Setup-<version>.exe)
powershell -ExecutionPolicy Bypass -File scripts\installer.ps1
```

Run `python scripts/icon.py` after changing the icon, and `python scripts/notices.py` after changing dependencies. How everything behaves is written down in [docs/workbench.zh-CN.md](docs/workbench.zh-CN.md) (Chinese).

</details>

## Thanks

Thanks to the [LINUX DO](https://linux.do) community (Chinese).

## License

[MIT](LICENSE). Third-party notices are in [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt).

Film music: California by [LiQWYD](https://www.liqwydmusic.com), from [free-stock-music.com](https://www.free-stock-music.com), used under [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/deed.en). Edited, with sound effects added.
