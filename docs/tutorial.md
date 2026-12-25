# Picture tutorial

English | [简体中文](tutorial.zh-CN.md)

A walk-through from the first launch. Steps 1 to 5 cover the basics, steps 6 to 16 cover multi-agent work, and the last three are for everyday use.

The pictures show the real window, version 0.7.0. The fair-split project and the answers from the three clients were prepared for this demo. Click a picture to see it full size.

- **Start**: [1 Get started](#1-start-with-the-get-started-page) · [2 The window](#2-know-the-window) · [3 Add a project](#3-add-a-project-and-open-a-chat) · [4 Ask something](#4-ask-something-and-set-the-access) · [5 Read the diff](#5-read-the-diff-and-comment-on-it)
- **Multi-agent**: [6 Pick a flow](#6-switch-to-team-and-pick-a-flow) · [7 Hand out work](#7-hand-out-work-in-one-sentence) · [8 The brief](#8-the-lead-writes-a-brief-first) · [9 Watch](#9-watch-them-work-side-by-side) · [10 Speak up](#10-speak-up-while-they-work) · [11 Approve](#11-gold-means-it-needs-you) · [12 Summary](#12-teammates-report-back-the-lead-sums-up) · [13 Write and review](#13-one-writes-the-other-reviews) · [14 Debate](#14-not-sure-let-them-argue-it-out) · [15 From the CLI](#15-prefer-the-cli-it-works-there-too) · [16 Fixed roles](#16-decide-who-writes-and-who-reviews)
- **Everyday**: [17 Find a chat](#17-ctrl--p-finds-any-chat) · [18 See progress](#18-come-back-and-see-where-things-stand) · [19 Layout and colors](#19-arrange-it-your-way)
- [Shortcuts](#shortcuts) · [When something looks wrong](#when-something-looks-wrong)

## Start

### 1. Start with the Get started page

![The Get started page in settings. The upper half shows whether Codex, Claude and Gemini are ready and how much quota is left, with Pause buttons on the right and the clients that open first in new projects. The lower half has New team chat and the default for new chats.](images/tutorial/en/01-start.webp)

- **Sign in** opens the client's own sign-in window. Deckline never handles your account or password. Click refresh in the top right when you are done.
- You do not need all three. One client is enough to chat and even to open a team, with another chat of the same client as the teammate. To have different AIs check each other, install at least two.
- The **New projects** setting applies to projects you open for the first time. Projects you have already used stay as they are.
- To see this page again, click the gear or press `Ctrl+,`, then click **Get started** on the left.

### 2. Know the window

![The whole window with eight marked areas: projects, worktrees and chats, main chat, teammates, message box, bottom bar, title bar, tasks and usage.](images/tutorial/en/02-window.webp)

A narrow window shows one column at a time. Click **Team 2 ›** and **‹ Lead** after the tabs to go back and forth.

### 3. Add a project and open a chat

![On the left, the project list and worktrees. On the right, the new chat menu that opens from the plus button, with Claude, Codex and Gemini to choose from.](images/tutorial/en/03-project.webp)

- **Main worktree** is all you need to begin. A worktree is another folder of the same Git repository, one per branch, so several branches can be edited at once. Never used them? The rest of this tutorial works without them.
- **General** is a place for questions that are not about changing code. It shares a folder with **Main worktree** but keeps its own chats. If a chat is not in one, look in the other, or press `Ctrl+P`.
- Once every chat of a project is closed, the project opens with one blank chat. The earlier ones are under **Chats** on the left, one click away.
- To take a project off the list, right-click it and choose **Remove from sidebar**. Its chats are kept, and opening the folder again brings it back.

### 4. Ask something and set the access

![A normal solo question and answer. The message box, model and effort, and access are marked below, with the menu of three access levels on the right.](images/tutorial/en/04-ask.webp)

The three access levels:

- **Read only**: it can look but not edit files.
- **Ask first**: it stops for your approval before it edits files or runs a risky command, see step 11.
- **Full access**: it edits files and runs commands without asking. New chats use this level until you pick another one.

A closed chat comes back with the access it had. One opened from **Codex history** or **Claude history** in the + menu starts as read-only. Switch it back before you ask for edits.

### 5. Read the diff and comment on it

![A line is selected in the changes panel with a note written below it. After Draft all, the note and that line of code appear in the chat message box.](images/tutorial/en/05-diff.webp)

In a Git repository, the changes panel opens automatically when the window is wide enough. Once you close it with **± Changes**, it stays closed until you click that button again.

## Multi-agent

### 6. Switch to Team and pick a flow

![The Solo and Team switch in the tab row, six team flows and the roles of the three clients, with a table on when to use each flow.](images/tutorial/en/06-team.webp)

- Not sure? Stay on **Auto**. The lead does small things itself and only splits bigger ones.
- A reply in progress is not affected. The new choice applies from your next message. Other open chats stay as they are, and chats you open later start with this choice.

### 7. Hand out work in one sentence

![Four pairs. On the left is what you say, on the right is the task the lead sends out: parallel, in order, debate, and no names.](images/tutorial/en/07-say.webp)

On **Auto**, the lead follows what you say. With any other flow it follows that flow, so switch the flow first if you want it done differently.

Copy one of these and change it to your own task.

| You want | Say |
|---|---|
| Both look into it | Have Codex and Gemini each look into why the export is slow. Read-only. |
| One writes, one reviews | Have Codex write it, then Gemini review it. |
| Just one of them | Ask Gemini to read this guide and list what is unclear. Read-only. |
| Both argue it out | Cache in memory or on disk? Let Codex and Gemini debate it, then you decide. |
| No teammates this time | Do not delegate this one. |

### 8. The lead writes a brief first

![The full brief: background, what Codex looks at, what Gemini looks at, look only. Below it are the state of each teammate and the Pause and Cancel next buttons.](images/tutorial/en/08-brief.webp)

Teammates never get more access than the chat that sent them. If this chat is read-only, so are they.

### 9. Watch them work, side by side

![The teammate column. Codex is running a command on the left, Gemini's read-only chat is on the right. Tabs, finished steps, current activity and the fold button are marked.](images/tutorial/en/09-watch.webp)

- Teammates stay after they finish and fold away when you hand out the next task. Chats with an unsent draft, a custom name or a pin stay open.
- Only the tab folds away, the chat is still there. Open it again with **Open chat ›** on that task in the main chat, or with `Ctrl+P`.

### 10. Speak up while they work

![The message area in the teammate column with Steer, Later, BTW, who gets it and Stop, plus Pause and Cancel next in the lead's column.](images/tutorial/en/10-steer.webp)

- It is heading the wrong way: use **Steer**.
- You want to add something, but it can wait: use **Later**.
- You are just curious: use **BTW**, short for “by the way”.
- You want it to end: click **Stop**. To hold the next step only, click **Pause** in the lead's column.

### 11. Gold means it needs you

![The project and worktree turn gold and 1 to review appears at the bottom. On the right is the approval page with the command, the choice to allow or deny, and a button to confirm.](images/tutorial/en/11-confirm.webp)

A teammate that needs approval comes to the front automatically, unless you are writing to another teammate at that moment.

### 12. Teammates report back, the lead sums up

![The main chat lists both replies, then the lead's conclusion with a table of what was checked, the result and by whom, and the total time.](images/tutorial/en/12-summary.webp)

### 13. One writes, the other reviews

![Four steps: you say it, Codex writes and changes 3 files, Gemini sees the answer and the changes and passes the review, the lead sums up with a Changes button.](images/tutorial/en/13-chain.webp)

- The second teammate does not start until the first one has finished.
- To make sure the reviewer cannot edit files, say “Have Codex write it, then have Gemini do a read-only review”, or tick **Read only, no edits** for it on the page in step 16.

### 14. Not sure? Let them argue it out

![A debate in round 2 with both positions and their evidence. The message box below speaks to both, and the lead's verdict is on the right.](images/tutorial/en/14-debate.webp)

Three rounds at most, and you can click **End here** at any time. It takes several times the time and quota, so skip it when a quick look at the code settles the question.

### 15. Prefer the CLI? It works there too

![In Claude's CLI, one sentence hands work to Codex and Gemini, and their answers come back as a table. On the right is the same conversation in the chat view, and at the bottom left is the setting for where teammates work.](images/tutorial/en/15-cli.webp)

- The tool for handing out work exists only in team CLIs opened by Deckline. Your own client settings are not changed.
- When a task sent from the CLI breaks off because a teammate lost the connection, failed or was stopped, what it has written so far still comes back, marked as possibly incomplete and with the reason.

### 16. Decide who writes and who reviews

![The Team page in settings. Each client can be in or paused, with a role, extra instructions and a read-only box.](images/tutorial/en/16-roles.webp)

- **Edit rules and flows** in the top right opens the **Prompts** page. Under **What the lead receives**, open **Full text** to read exactly what is sent. To change a piece, click **Edit** next to it.
- **3 skills** next to a name is how many skills that client can use now. Click it to see which. A skill is a set of written instructions for the AI, and teams work without any.

## Everyday

### 17. Ctrl + P finds any chat

![The list of all chats with a search box on top and chats from three projects, most recently used first.](images/tutorial/en/17-find.webp)

Temporary chats keep no history, so they are gone once closed. While the cursor is in the changes panel, `Ctrl+P` filters files. Click the chat first.

### 18. Come back and see where things stand

![Four panels: task progress, quota left for the three clients, a heatmap of the last 16 weeks, and what this chat used.](images/tutorial/en/18-progress.webp)

Work goes on after you close the window, and the results are there when you open it again. To stop the background process as well, click **Quit completely** under **About** in settings and confirm. Work in progress stops too.

### 19. Arrange it your way

![The four choices in the window layout menu, and the window in three color themes: Warm charcoal, Midnight teal and Warm paper.](images/tutorial/en/19-look.webp)

## Shortcuts

With a CLI in front, most keys go to the CLI. These still work: `Alt+↓`, `Ctrl+1` / `Ctrl+2`, `Ctrl+Tab`, `` Ctrl+` ``, `Ctrl+F`, `Ctrl+,` and the ones with `Ctrl+Shift` and a letter, such as `Ctrl+Shift+P`.

| Keys | What it does |
|---|---|
| `Enter` / `Shift+Enter` | Send / new line |
| `Ctrl+P` | All chats. In a CLI, press `Ctrl+Shift+P` |
| `Ctrl+K` | Search projects and branches |
| `Alt+↓` | Jump to the next chat waiting for you |
| `` Ctrl+` `` | Flip between chat and CLI |
| `Ctrl+1` / `Ctrl+2` | Left column / right column |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next tab / previous tab |
| `Ctrl+T` / `Ctrl+W` | New chat with the current client / close this tab |
| `Ctrl+Shift+T` | Reopen the chat you just closed |
| `Ctrl+↑` / `Ctrl+↓` | Previous question / next question, after a click in the chat text |
| `Ctrl+F`, then `F3` | Find in the chat, go to the next match |
| `Ctrl+O` | Add a file |
| `Ctrl+B` | Ask a side question |
| `Ctrl+,` | Settings |

## When something looks wrong

- **Nothing happens after you hand out work.** Someone is probably waiting for you. Look for a gold project on the left, or press `Alt+↓` to go straight there.
- **Only one of the two replied.** For work sent from the chat, the task line says **Select a reply**. Click **Choose** to go on with the reply you have, or to give the unfinished part to another client.
- **A teammate can look but not edit.** Check whether you asked for read-only, whether the chat that sent it is read-only, or whether the read-only box is ticked for that client under **Team**.
- **One client cannot be used.** **Get started** says whether it is missing, signed out or out of quota. A team still works with one or two clients: the lead's own client opens another chat to fill in.
- **An earlier chat is gone.** Press `Ctrl+P` and search for its title or something you said. Closed and archived chats are all there. Only temporary chats are not kept.

For every detail, see the full reference: [workbench.zh-CN.md](workbench.zh-CN.md) (Chinese).
