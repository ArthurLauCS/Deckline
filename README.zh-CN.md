# Deckline

[English](README.md) | 简体中文

Windows 11 上的竖型桌面窗口（约屏幕 1/3 宽，默认贴主屏右缘），把 [Orca](https://github.com/stablyai/orca) 里各项目的工作树和 Claude、Antigravity（AGY）代理的状态集中列在一处：**待确认**、**运行中**、**完成未看**、**休眠**、**空闲**；单击一行即可直达 Orca 里对应的终端。

Deckline 读取 Orca 本机的运行信息（`%APPDATA%\orca\orca-runtime.json`），经 Orca 的本机接口同步与操作；Orca 未运行时显示断开。

## 下载与安装

到 [GitHub Releases](https://github.com/ArthurLauCS/Deckline/releases/latest) 下载 `Deckline-Setup-<版本>.exe` 并运行。

- **系统要求**：仅支持 Windows 11 x64。
- **安装位置**：按当前用户安装到 `%LOCALAPPDATA%\Programs\Deckline`，不需要管理员权限。
- **命令行 PATH**：安装时「把 deckline 命令加入 PATH」默认勾选，会把安装目录下的 `bin` 加入当前用户的 `PATH`。装完后需重启一次 Orca，其内部的终端和 Claude 会话才能找到 `deckline`。
- **SmartScreen 提示**：安装包未做代码签名，Windows SmartScreen 拦截时点击**更多信息** → **仍要运行**。

### 卸载

在系统设置的**应用**中卸载。卸载时会从用户 `PATH` 移除 `bin`；数据目录 `%APPDATA%\Deckline`（设置、分组、简短名、隐藏列表、回收站、清理报告与审计日志 `audit.txt`）默认保留，如需彻底清理请手动删除该目录。

## 功能

- **数据密集列表**：采用数据密集风格，各项目与行通栏紧挨着排列，没有圆角卡片；项目头里的项目名放大显示，且每个项目各自一种颜色。工作树行显示简短名（或目录名）、分支、代理、对话摘要、相对时间、状态竖轨与图形；支持状态筛选页签与实时搜索，列表右侧的滚动条可直接按住拖动。
- **按代理铺底色**：工作树行和通用对话栏按代理铺底色——**Claude** 用暖陶土色，**AGY** 用冷海蓝色。
- **三种状态的视觉与动效**：
  - **运行中**：左边竖轨上有光段往下流动，状态图标转圈。
  - **待确认**：琥珀色流光外框和微光呼吸。
  - **完成未看**：翡翠绿流光外框、微光呼吸，圆点外有扩散的微环。
  - 在设置中将**高亮模式**切到**静默省电**，会停掉所有持续动效，只保留静态的外框和竖轨。
- **本地编排与分组**：支持拖动排序、拖到一起成组、拆分分组、改组名与折叠；编排只保存在 Deckline 本地，不改动 Orca。
- **通用对话栏与行内确认**：每个项目带一条**通用对话**栏，支持**快聊**，或带名字开启新工作树（**快聊 / 转树**，可选 Claude 或 AGY；文件夹项目仅支持快聊）。待确认请求支持在行内直接确认。
- **工作树详情抽屉**：跳转到该工作树的各个终端、修改或清除简短名、隐藏或取消隐藏。
- **自动取名**（设置中的**自动取名**，默认关闭）：需要本机已安装 Claude Code。开启后，代理结束一轮回复时，Deckline 会调用 Claude Code（Haiku）为附加工作树生成不超过 12 字的中文简短名，并同步写回 Orca 左侧卡片标题（已在 Orca 中手动改过名的卡片不覆盖）；主工作区和文件夹项目不自动取名。在详情抽屉改名或通过 `deckline name <简短名>` 设定的名字会锁定，自动取名不再改动；点**清除简短名**或运行 `deckline name --clear` 后可重新自动取名。自动取到的名字在详情抽屉中标有**自动**。
- **Claude 托管抽屉**（顶栏**托管** / 英文界面为 **Auto**）：支持闲置自动休眠（关 / 1 / 2 / 4 / 8 小时）、已合并分支自动隐藏、删除先进 24 小时回收站，并可查看最近操作与撤销。主工作区，以及处于**待确认**、**运行中**、**完成未看**状态的工作树不会被自动处理。
- **清理建议报告**（顶栏**清理** / 英文界面为 **Cleanup**）：只读检查各附加工作树（分支是否已合入主线、远端分支是否已删、工作区是否干净、最后提交时间、对话状态，以及 Orca 自身不肯删的原因），将结果交给 Claude Code（Sonnet）写成清理建议报告并存到 `%APPDATA%\Deckline\reports\cleanup-<时间>.md`，点击底栏显示的路径可用默认程序打开。该操作不会删除任何内容，具体删除由你看完报告后在 Claude 对话里决定。需要本机已安装 Claude Code，未安装时按钮旁会提示「没找到 Claude Code」。
- **吸顶自动隐藏**：按住顶栏拖到显示器顶边松手即可吸顶。窗口收成顶边一条置顶细触发条，有**待确认**或**运行中**的项时带小色段提示；鼠标停在触发条上滑出窗口、移开收回（设置弹层、抽屉或输入框开着时不收）；向下拖离顶边即可解除吸顶，恢复普通窗口。吸顶状态下关闭再重开，仍保持吸顶收起。
- **自动清理残留**：在 Orca 中直接删除的工作树，它在 Deckline 中保存的简短名、隐藏标记与自动取名记录会自动清掉。
- **外观、语言与底栏**：提供暗色与亮色两套主题（默认跟随系统），支持**柔和呼吸** / **静默省电**两种高亮模式，支持中英双语（设置中入口固定显示为**语言/Language**）。底栏显示 Deckline 自身的内存占用。

## 命令行（`deckline`）

可在任意终端或 Claude 会话中调用，通过本机命名管道交给运行中的 Deckline 执行：

```text
deckline list                   列出工作树（自动取名的标「(自动取名)」）
deckline name <简短名>           设置 Deckline 中显示的简短名（锁定后自动取名不再改动）
deckline name --clear           清除简短名（清除后可重新自动取名）
deckline hide | show            在 Deckline 中隐藏或显示
deckline sleep                  请 Orca 休眠该工作树
deckline delete                 删除：先放入 Deckline 回收站 24 小时，再由 Orca 删除（不强删、保留分支）

--worktree, -w <路径|编号|名称>   指定其他工作树；默认操作当前目录所在的工作树
```

- **退出码**：`0` 成功，`1` 被拒绝或执行失败，`2` Deckline 未在运行。
- 命令回复跟随 Deckline 当前界面语言（`deckline help` 为中英双语固定文本，Deckline 未运行时也可查看）。

## 构建与测试

需要 Rust stable（edition 2024）与 Windows 11 上的 MSVC 编译工具。

```powershell
cargo build --release
```

产物为 `target\release\deckline.exe`（主程序）和 `target\release\deckline-cli.exe`（命令行程序，安装时重命名为 `bin\deckline.exe`）。

```powershell
cargo test
```

- **安装包**（需要 [Inno Setup 6](https://jrsoftware.org/isdl.php)）：
  ```powershell
  powershell -ExecutionPolicy Bypass -File scripts\installer.ps1
  ```
  产物在 `target\installer\Deckline-Setup-<版本>.exe`。
- **更新图标**：修改 `assets/icon.svg` 或 `assets/icon-small.svg` 后运行 `python scripts/icon.py`（需要 Chrome、Pillow 和 Windows SDK 的 `rc.exe`）。
- **更新第三方声明**：依赖变化后运行 `python scripts/notices.py`。
- **资源占用量测**：运行 `scripts\measure.ps1`。

## 许可证

采用 [MIT 许可证](LICENSE)，第三方声明见 [THIRD_PARTY_NOTICES.txt](THIRD_PARTY_NOTICES.txt)。
