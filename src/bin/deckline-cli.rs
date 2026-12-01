//! `deckline` 命令：把命令行参数和当前目录交给运行中的 Deckline（经本机管道，约定见 `link`），打印它的回复。
//! 退出码：成功 0；Deckline 拒绝或没做成 1；Deckline 没在运行 2。安装时以 deckline.exe 的名字放进 PATH。
//! 自己只回答 `help`：看用法不用等 Deckline；其余命令由 Deckline 解析，回复跟它的界面语言。

#[allow(dead_code, reason = "只用到解析和转义")]
#[path = "../json.rs"]
mod json;
#[path = "../link.rs"]
mod link;

use std::io::{BufRead, BufReader, Write};
use std::time::{Duration, Instant};

/// 用法（中英两份）
const HELP: &str = "deckline — manage Orca worktrees through the running Deckline / 经运行中的 Deckline 管理 Orca 工作树

  deckline list                 list worktrees / 列出工作树
  deckline name <short name>    set the short name shown in Deckline; auto naming leaves it alone from then on
                                取 Deckline 里显示的简短名；之后自动取名不再改它
  deckline name --clear         clear it; auto naming may name it again / 清掉简短名，自动取名可以再给它取
  deckline hide | show          hide or show it in Deckline / 在 Deckline 里隐藏、显示
  deckline sleep                ask Orca to sleep it / 请 Orca 休眠它
  deckline delete               delete it: 24 h in Deckline's bin first, then Orca removes it (no force, branch kept)
                                删除：先在 Deckline 的回收站放 24 小时，再由 Orca 删掉（不强删、保留分支）

  --worktree, -w <path|id|name>  target another worktree; default: the one holding the current directory
                                 指定别的工作树；默认是当前目录所在的那个

Exit code / 退出码: 0 done, 1 refused or failed, 2 Deckline is not running";

/// 管道正忙时最多等多久
const BUSY_WAIT: Duration = Duration::from_secs(10);
/// 找不到管道时再试多久：Deckline 接下一个连接之前，管道有一瞬不在
const ABSENT_WAIT: Duration = Duration::from_millis(500);
/// Windows 的「管道正忙」错误码
const ERROR_PIPE_BUSY: i32 = 231;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().is_none_or(|a| matches!(a.as_str(), "help" | "-h" | "--help" | "/?")) {
        println!("{HELP}");
        return;
    }
    let cwd = std::env::current_dir().map(|d| d.display().to_string()).unwrap_or_default();
    let Some(mut pipe) = connect() else {
        eprintln!("Deckline 没在运行，请先打开 Deckline / Deckline is not running; start it first");
        std::process::exit(2);
    };
    let mut line = String::new();
    let sent = pipe.write_all(format!("{}\n", link::request(&args, &cwd)).as_bytes()).is_ok();
    if sent {
        let _ = BufReader::new(&pipe).read_line(&mut line);
    }
    match link::read_reply(&line) {
        Some((true, text)) => println!("{text}"),
        Some((false, text)) => {
            eprintln!("{text}");
            std::process::exit(1);
        }
        None => {
            eprintln!("Deckline 没有回复 / Deckline did not reply");
            std::process::exit(1);
        }
    }
}

/// 连上 Deckline 的管道：正忙时等一会儿，一时找不到也再试一下；连不上为空
fn connect() -> Option<std::fs::File> {
    let name = link::pipe_name();
    let start = Instant::now();
    loop {
        match std::fs::OpenOptions::new().read(true).write(true).open(&name) {
            Ok(f) => return Some(f),
            Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY) && start.elapsed() < BUSY_WAIT => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && start.elapsed() < ABSENT_WAIT => {}
            Err(_) => return None,
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
