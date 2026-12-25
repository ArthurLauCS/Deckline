"""在 Windows 上用 Python 和 Pillow 运行指定场景或整个双进程矩阵。

默认测试 target/release，可用 DECKLINE_E2E_RELEASE 指定已编译的目录。
仅保留日志和截图。进程、样本、代理程序和协议不兼容的后台副本都在临时目录中。
"""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile
import time

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
RELEASE = Path(os.environ.get("DECKLINE_E2E_RELEASE", REPO / "target/release")).resolve()
RUNS = REPO / "target/workbench-e2e"
CASES = (
    ("terminal", "terminal-ink", "terminal-paper", "terminalclaude", "terminalagy", "terminalclear", "terminalclear-ink", "terminalclear-paper"),
    ("native", "native-paper", "native-ink", "providers", "providers-ink"),
    ("swap", "late", "lateagy", "restart", "restarthalf", "restartagy", "quota"), ("rapid",), ("delay", "image"), ("wrong", "wrong-en"),
    ("quit", "crash"), ("reboot",), ("during",), ("nowindow",), ("parallel", "partial"),
    ("chain", "deny"), ("cold", "coldcodex", "coldgemini", "incomplete", "tamper", "changed"),
    ("mixed",), ("ask", "ask-ink", "ask-paper"), ("git",), ("queue",), ("taskbar",),
    ("layout", "layout-paper", "layout-ink"), ("stress",), ("scroll",), ("tour", "tour-ink", "tour-paper", "tourcli", "tourcli-ink", "tourcli-paper", "toursmall", "toursmall-paper", "toursmall-ink"), ("split", "split-ink", "split-paper"), ("skills", "skills-ink", "skills-paper", "welcome", "welcome-ink"), ("teamchain", "teamchain-ink", "teampair", "teampair-paper", "teamtalk", "teamtalk-ink", "teamtalk-paper", "teamcli", "teamcli-ink", "teamcli-paper"), ("projects", "projects-ink"), ("finder", "finder-ink", "finder-paper", "teammates", "teammates-ink", "teammates-paper"), ("restrict", "withdraw", "restrictlate", "withdrawlate"),
)


def build_incompatible_host(lab):
    # 仅在独立副本改变协议号。原始 Rust 文件和待测目录不受影响。
    with tempfile.TemporaryDirectory(dir=lab) as copy:
        temp = Path(copy)
        shutil.copytree(REPO / "src", temp / "src")
        for name in ("Cargo.toml", "Cargo.lock", "build.rs"):
            shutil.copyfile(REPO / name, temp / name)
        wire = temp / "src/bin/deckline-workbench/wire.rs"
        src = wire.read_bytes()
        version = b"const VERSION:u32=1;"
        if src.count(version) != 1:
            raise RuntimeError("请按当前协议版本更新测试副本")
        wire.write_bytes(src.replace(version, b"const VERSION:u32=99;"))
        subprocess.run([
            "cargo", "build", "--release", "--locked", "--bin", "deckline-host",
            "--manifest-path", temp / "Cargo.toml", "--target-dir", lab / "mismatch-build",
        ], cwd=REPO, check=True)


def run(label,lab):
    case, _, variant = label.partition("-")
    theme = variant if variant in ("ink", "paper") else "warm"
    language = "en" if variant in ("en", "ink") else "zh"
    env = dict(os.environ, LAB_THEME=theme, LAB_LANGUAGE=language, PYTHONUTF8="1",
               LAB_ROOT=str(lab), LAB_RESULTS=str(lab.parent), DECKLINE_E2E_RELEASE=str(RELEASE))
    with (lab.parent / f"{label}.log").open("w", encoding="utf8") as output:
        status = subprocess.run(
            [sys.executable, "-u", HERE / "scenario.py", case],
            cwd=REPO, env=env, stdout=output, stderr=subprocess.STDOUT,
        )
    print(label, "通过" if status.returncode == 0 else "失败", flush=True)
    return status.returncode


if __name__ == "__main__":
    labels = [case for group in CASES for case in group]
    selected = sys.argv[1:] or labels
    if set(selected) - set(labels) - {"editor"}:
        raise SystemExit("可用场景为 " + ", ".join(labels))
    for name in ("deckline-workbench.exe", "deckline-host.exe"):
        if not (RELEASE / name).is_file():
            raise SystemExit(f"缺少待测文件 {RELEASE / name}")
    RUNS.mkdir(parents=True, exist_ok=True)
    # mkdtemp 建的目录只有本人能读，Codex 的只读沙箱会打不开里面的文件，真实模式要用普通目录。
    real=bool(os.environ.get("LAB_REAL"))
    results_dir=RUNS/f"{os.getpid()}-real" if real else Path(tempfile.mkdtemp(prefix=f"{os.getpid()}-",dir=RUNS))
    results_dir.mkdir(exist_ok=True)
    print(f"待测目录 {RELEASE}\n测试记录 {results_dir}",flush=True)
    lab=results_dir/"lab" if real else Path(tempfile.mkdtemp(dir=results_dir))
    lab.mkdir(exist_ok=True)
    try:
        subprocess.run(["rustc", "--edition=2024", HERE / "agent.rs", "-o", lab / "shim.exe"], check=True)
        if any(label.startswith("wrong") for label in selected):
            build_incompatible_host(lab)
        with ThreadPoolExecutor(max_workers=3) as pool:
            results=list(pool.map(lambda label:run(label,lab), selected))
    finally:
        # 最后退出的进程可能还占着文件一小会儿。
        for _ in range(20):
            shutil.rmtree(lab,ignore_errors=True)
            if not lab.exists(): break
            time.sleep(.5)
    raise SystemExit(int(any(results)))
