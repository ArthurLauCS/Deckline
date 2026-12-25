<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/images/readme/logo-dark.svg">
  <img src="docs/images/readme/logo-light.svg" alt="Deckline" width="300">
</picture>

### 三家 AI，一个窗口。

免费的 Windows 11 桌面工作台，用的就是你电脑上装好的 Claude Code、Codex 和 Gemini。<br>
把活交给其中一位，它会拆开分给另外两位，核对以后给你一份答案。

<a href="https://github.com/ArthurLauCS/Deckline/releases/latest"><img src="docs/images/readme/zh/download.svg" alt="下载 Windows 11 安装包" height="44"></a>

[图文教程](docs/tutorial.zh-CN.md) &nbsp;·&nbsp; [宣传片，52 秒](https://github.com/ArthurLauCS/Deckline/releases/latest/download/deckline-zh.mp4) &nbsp;·&nbsp; [三步上手](#三步上手) &nbsp;·&nbsp; [English](README.md) &nbsp;·&nbsp; 简体中文

<a href="https://github.com/ArthurLauCS/Deckline/releases/latest/download/deckline-zh.mp4"><img src="docs/images/readme/zh/hero.webp" alt="点发送以后，Claude 把活分给 Codex 和 Gemini，镜头依次推近两位的回答，两边都找到 split.py 第 6 行。"></a>

<sub>画面是真实的软件窗口，项目和三家的回答是为演示准备的。</sub>

</div>

- **用你自己的客户端**：直接用本机装好、登录过的那几家，不改它们的设置。
- **过程都看得见**：队友在旁边各开一条会话干活，随时能看、能插话、能叫停。
- **关掉窗口照样跑**：任务在后台接着做，再打开就能看到结果。

## 一份活，六种分法

把会话切到「团队」，它就成了队长：先看清问题，给每位队友写好任务书，收回来核对，最后给你一份答案。三家谁都能当队长。

![六张小图。自动：队长看着分。分工实现：Codex 写，Gemini 审。并行调研：Codex 和 Gemini 一人查一半。独立复核：Claude 做完，Codex 从头再查。双方案：同一份任务书，各出一个方案。拉群讨论：Codex 和 Gemini 当面争，Claude 拍板。](docs/images/readme/zh/flows.webp)

### 意见不合？让两位当面争

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/zh/still-debate.webp"><img src="docs/images/readme/zh/debate.webp" alt="Gemini 主张轮流，Codex 主张总是第一位出。Gemini 拿出一张表，Codex 重算以后改了主意，最后由 Claude 裁决。"></picture>

第一轮各写各的，互相看不到。后面互相反驳，不同意就得拿出新证据，最多三轮。队长不参加讨论，最后由它拍板。你随时能插话，也能提前叫停。

### 一位写，另一位审

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/zh/changes.webp"><img src="docs/images/readme/zh/build.webp" alt="Codex 改好 split.py 并跑通测试，Gemini 审过改动，99.99 变成 100.00。"></picture>

说一句「Codex 来写，写完让 Gemini 复核」就行。审的那位看的是真实改动，不是只看总结。队长最后告诉你做了什么、还有什么没测。

### 聊天还是 CLI，都是同一条会话

<picture><source media="(prefers-reduced-motion: reduce)" srcset="docs/images/readme/zh/cli.webp"><img src="docs/images/readme/zh/everyday.webp" alt="聊天翻过来就是 Claude 的 CLI。接着是全部会话的单子，和三种配色。"></picture>

按 `` Ctrl+` ``（`Esc` 下面那个键）翻到客户端自己的命令行（CLI），再按一次翻回来。在 CLI 里也能给队友派活。

| 在 CLI 里也能派活 | 看改动，在代码上写评论 |
|---|---|
| ![左栏是 Claude 的 CLI，右栏是它派出去的 Codex](docs/images/readme/zh/cli.webp) | ![右边的改动栏选中一行，下面写着评论](docs/images/readme/zh/changes.webp) |

## 三步上手

1. **装好你用的 AI**：Claude Code、Codex、Antigravity CLI（`agy`，用的是 Gemini）。有一家就能聊，装两家以上才能互相检查。
2. **[下载安装包](https://github.com/ArthurLauCS/Deckline/releases/latest)**，双击安装。要 Windows 11 x64，只装给当前用户，不需要管理员权限。安装包没有签名，SmartScreen 拦下时点「更多信息」→「仍要运行」。
3. **打开软件，照着第一页走**。哪家能用一眼就看得到，没装、没登录的，旁边有安装说明和登录按钮。然后点左边的「＋」选项目文件夹，点标签行的「团队」，说要做什么。

| 1. 看看谁能用 | 2. 选一种分法 | 3. 看着队友干活 |
|---|---|---|
| [![教程图：开始使用](docs/images/tutorial/zh/01-start.webp)](docs/tutorial.zh-CN.md#1-装好先看开始使用) | [![教程图：切到团队](docs/images/tutorial/zh/06-team.webp)](docs/tutorial.zh-CN.md#6-点团队选一种分工) | [![教程图：队友在干活](docs/images/tutorial/zh/09-watch.webp)](docs/tutorial.zh-CN.md#9-旁边一栏看队友干活) |

剩下的都在 **[图文教程](docs/tutorial.zh-CN.md)** 里，一共 19 步。

## 每天用着顺手

<table>
<tr><td width="170"><b>会话都找得回来</b></td><td>按 <code>Ctrl+P</code>，所有项目的会话都在一张单子里，关掉的、归档的也在，说过的话也能搜。</td></tr>
<tr><td><b>回到离开时的那条</b></td><td>换项目、重启以后，都停在你上次看的那条会话。</td></tr>
<tr><td><b>权限你说了算</b></td><td>每条会话选「只读」「改动前询问」或「完整权限」，队友的权限不会超过派它的那条会话。</td></tr>
<tr><td><b>额度看得见</b></td><td>三家还剩多少、谁在跑、谁在等你，都在左边。额度用完的那家不会被派活。</td></tr>
<tr><td><b>队友在哪干活随你</b></td><td>聊天或 CLI 都行，答完自己交回队长。</td></tr>
<tr><td><b>规则和技能随你改</b></td><td>分工约定和六种流程都能改。一个技能点一下就能共用给三家。</td></tr>
<tr><td><b>怎么摆都行</b></td><td>一栏、两栏、第二块屏幕、两个窗口。暖炭橙黑、深墨青蓝、暖纸浅色三种配色。</td></tr>
</table>

<details>
<summary><b>全部功能</b></summary>

### 会话与 CLI

- **三栏主界面**：左边是项目、工作树和会话列表，中间是会话，右边是改动。点标题栏的按钮收放侧边栏。不想看到的项目，右键「从侧边栏移除」，会话都还留着。
- **聊天和 CLI 随时互切**：点标签行的「聊天 | CLI」或按 `` Ctrl+` ``，两边是同一条会话。没发的草稿会留着，CLI 切走后留在后台，回来立刻显示。
- **全部会话**：点标题栏的放大镜或按 `Ctrl+P`（CLI 里按 `Ctrl+Shift+P`），能搜标题、说过的话、项目、分支和正文，选中按回车就过去。
- **新项目先开哪几家**：设置「通用」里选，单选多选都行，按点的先后排。新会话总是开聊天、总是开 CLI，还是跟上次一样，也在这里选。
- **三档权限**：底栏按会话切换「只读」「改动前询问」「完整权限」。

### 团队协作

- **单人和六种流程**：点标签行的「单人 | 团队」随时切换。当前会话当队长，队友出现在旁边一栏。
- **聊天和 CLI 都能派活**：打开团队 CLI 时，三家都会接上工作台自带的 `deckline` 工具，队长直接派活、收结果，不用复制粘贴。这个工具只在这一次启动时接上。
- **队友用聊天还是 CLI**：主对话在聊天里、在 CLI 里时分别选。选了 CLI，旁边那一栏就是队友自己的 CLI，答完自动交回。
- **少一位也能开工**：某一家没装、没登录、额度用完或被暂停时，队长会知道，派给它的活当场退回。需要两位队友而另外两家只剩一家时，由队长那家另开一条会话补上。额度恢复或再次成功后自动能用，你自己暂停的要点「恢复」。
- **能不能改文件说清楚**：队长派活时写明要改文件还是只看。没写的按任务书判断，只是提到某个权限的名字或划定改动范围，不会把队友锁成只读。

### 改动栏

- 点标题栏的「± 改动」打开，右键切换「工作区改动」和「任务改动」。代码着色，一行里改动的字另外标出，能换行、拖宽、放大看。
- 选中代码行写评论，点一下就整段放进聊天草稿或 CLI 输入框，不会替你发送。

### 设置、提示词、技能与钩子

- 点标题栏的齿轮或按 `Ctrl+,` 打开，设置是独立窗口，开着时会话照常能用。十页：**开始使用**、**外观**、**窗口**、**通用**、**团队**、**提示词**、**技能**、**钩子**、**上下文**、**关于**。
- **提示词**：看和改分工约定、六种流程、三个入门技能，点「全文」能看到实际发给队长的整段。没改过的跟着版本更新，改过的原样保留，换下来的放进「旧版」文件夹。
- **技能**：看装了哪些、三家谁能用、每次更新改了什么。点「让三家都能用」会用目录链接共用同一份，改一处都生效。同名的几份内容不同时，点「以这份为准」选留哪份。
- **钩子**：只读列出三家配好的钩子，标出找不到的脚本和程序，不代为运行，同时写明每档权限拦什么。

### 额度、提醒与布局

- 左侧显示 Claude、Codex、Gemini 的剩余额度，以及哪些会话正在回答、在等你、做完还没看。提醒可以选「全部」「仅重要」「静默」。
- 拖标签能把单人会话分成两栏，也可以在标题栏选布局：一栏、两栏、项目放到第二块屏幕、会话分到两个窗口。
- 中文或英文。第一次打开时，Windows 显示中文或装过中文键盘就用中文，其他情况用英文，在「外观」里随时能换。工作台发给 AI 的分工约定和任务说明也跟着用同一种语言。

</details>

<details>
<summary><b>数据放在哪、升级和卸载</b></summary>

- **安装位置**：`%LOCALAPPDATA%\Programs\Deckline`，只装给当前用户。
- **数据位置**：`%LOCALAPPDATA%\Deckline\Workbench`，包括加密的工作现场（`desk.bin`）、已关闭的会话（`closed`）、日志（`Logs`）、技能更新历史（`SkillHistory`），以及团队的约定、流程和技能（`Team`）。
- **登录**：在客户端自己的窗口里完成，工作台不经手账号和密码。
- **从旧的侧边栏版升级**（0.3.0 及以前）：安装包会删掉旧版的 `Deckline.exe`、`bin\deckline.exe`、旧快捷方式、用户 `PATH` 里的 `bin`、开机启动项和旧注册表记录。`%APPDATA%\Deckline` 里的数据不动。
- **卸载**：在 Windows **设置 → 应用** 里卸载。会结束安装目录下的 `deckline-workbench.exe` 和 `deckline-host.exe`，数据文件夹默认保留，想彻底清掉就自己删除。

</details>

<details>
<summary><b>构建与测试</b></summary>

需要 Windows 11 x64、Rust stable（edition 2024）和 MSVC 工具链。`build.rs` 会一并编译内部 Git 守卫，嵌入现成的图标与清单，不用另装 Windows SDK。

```powershell
# 编译窗口和后台（target\release\deckline-workbench.exe 与 deckline-host.exe）
cargo build --release --bin deckline-workbench --bin deckline-host

# 单元测试
cargo test --bin deckline-workbench

# 在隐藏桌面上跑窗口测试（需要 Python 与 Pillow，后面加场景名只跑那几个，例如 native）
python scripts/workbench_e2e/run.py

# 打安装包（需要 Inno Setup 6，输出 target\installer\Deckline-Workbench-Setup-<版本>.exe）
powershell -ExecutionPolicy Bypass -File scripts\installer.ps1
```

改了图标以后运行 `python scripts/icon.py`，改了依赖以后运行 `python scripts/notices.py`。每处行为的完整说明在 [docs/workbench.zh-CN.md](docs/workbench.zh-CN.md)。

</details>

## 致谢

感谢 [LINUX DO](https://linux.do) 社区。

## 许可证

[MIT 许可证](LICENSE)，第三方声明见 [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt)。

宣传片配乐：California，作者 [LiQWYD](https://www.liqwydmusic.com)，来自 [free-stock-music.com](https://www.free-stock-music.com)，按 [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/deed.zh-hans) 使用，做过剪辑，并加了音效。
