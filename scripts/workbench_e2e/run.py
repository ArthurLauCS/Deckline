"""在 Windows 上用 Python 和 Pillow 运行指定场景或整个双进程矩阵。

先构建 target/polish-verify-v9 下的 release。脚本只在 target/v9-lab 内准备测试程序和数据。
"""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import os
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
REPO = HERE.parents[1]
LAB = REPO / "target/v9-lab"
CASES = (
    ("swap",), ("rapid",), ("delay", "image"), ("wrong", "wrong-en"),
    ("quit", "crash"), ("during",), ("nowindow",), ("parallel", "partial"),
    ("chain", "deny"), ("cold", "coldcodex", "coldgemini", "incomplete", "tamper", "changed"),
    ("mixed",), ("ask",), ("git",), ("queue",),
    ("layout", "layout-paper", "layout-ink"), ("stress",),
)


def build_incompatible_host():
    # 仅在独立副本改变协议号。原始 Rust 文件和 v9 发布目录不受影响。
    with tempfile.TemporaryDirectory(dir=LAB) as copy:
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
            "--manifest-path", temp / "Cargo.toml", "--target-dir", LAB / "mismatch-build",
        ], cwd=REPO, check=True)


def run(label):
    case, _, variant = label.partition("-")
    theme = variant if variant in ("ink", "paper") else "warm"
    language = "en" if variant in ("en", "ink") else "zh"
    env = dict(os.environ, LAB_THEME=theme, LAB_LANGUAGE=language, PYTHONUTF8="1")
    with (LAB / f"{label}.log").open("w", encoding="utf8") as output:
        status = subprocess.run(
            [sys.executable, "-u", HERE / "scenario.py", case],
            cwd=REPO, env=env, stdout=output, stderr=subprocess.STDOUT,
        )
    print(label, "通过" if status.returncode == 0 else "失败", flush=True)
    return status.returncode


if __name__ == "__main__":
    labels = [case for group in CASES for case in group]
    selected = sys.argv[1:] or labels
    if set(selected) - set(labels):
        raise SystemExit("可用场景为 " + ", ".join(labels))
    for name in ("deckline-workbench.exe", "deckline-host.exe"):
        if not (REPO / "target/polish-verify-v9/release" / name).is_file():
            raise SystemExit("请先编译 v9 发布版")
    LAB.mkdir(parents=True, exist_ok=True)
    subprocess.run(["rustc", "--edition=2024", HERE / "agent.rs", "-o", LAB / "shim.exe"], check=True)
    if any(label.startswith("wrong") for label in selected):
        build_incompatible_host()
    with ThreadPoolExecutor(max_workers=3) as pool:
        results = list(pool.map(run, selected))
    raise SystemExit(int(any(results)))
