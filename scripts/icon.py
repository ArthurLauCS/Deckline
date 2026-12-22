"""由 assets/icon.svg（40px 及以上）和 assets/icon-small.svg（16～32px）生成 assets/app.ico 和 assets/app.res。

用无头 Chrome 按每个尺寸单独栅格化（小图标不是大图缩小，线条才清楚），Pillow 裁切，rc.exe 编资源。
app.res 由 build.rs 链接进 deckline.exe 和 deckline-workbench.exe，编译时不需要 Windows SDK。
改了 SVG 后运行：python scripts/icon.py
"""
import glob
import io
import struct
import subprocess
import tempfile
from pathlib import Path

from PIL import Image

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
CHROME = r"C:\Program Files\Google\Chrome\Application\chrome.exe"
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]


def render(variant="normal") -> dict[int, Image.Image]:
    # 所有尺寸横排在一页里截一次图，再按位置裁出来
    x, cells = 0, []
    for s in SIZES:
        svg = (ASSETS / ("icon-small.svg" if s <= 32 else "icon.svg")).read_text(encoding="utf-8")
        if variant == "alert":
            svg = svg.replace("#139FC4", "#ED3445")
        elif variant == "badge":
            svg = ('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16">'
                   '<circle cx="8" cy="8" r="7.5" fill="#DC243D" stroke="white"/>'
                   '<path d="M7 3h2v6H7zm0 7h2v2H7z" fill="white"/></svg>')
        cells.append(f'<div style="position:absolute;left:{x}px;top:0;width:{s}px;height:{s}px">{svg}</div>')
        x += s + 8
    with tempfile.TemporaryDirectory() as tmp:
        page, shot = Path(tmp) / "sheet.html", Path(tmp) / "sheet.png"
        page.write_text("<body style='margin:0'>" + "".join(cells) + "</body>", encoding="utf-8")
        subprocess.run([CHROME, "--headless=new", "--hide-scrollbars", "--force-device-scale-factor=1",
                        f"--user-data-dir={tmp}/profile",
                        "--default-background-color=00000000", f"--window-size={x},{max(SIZES)}",
                        f"--screenshot={shot}", page.as_uri()], check=True, capture_output=True)
        sheet = Image.open(shot).convert("RGBA")
    out, x = {}, 0
    for s in SIZES:
        out[s] = sheet.crop((x, 0, x + s, s))
        x += s + 8
    return out


def write_ico(images: dict[int, Image.Image], path: Path):
    # 每个尺寸都存 PNG 数据，Vista 以后的系统都认
    blobs = []
    for s, im in images.items():
        b = io.BytesIO()
        im.save(b, "PNG")
        blobs.append((s, b.getvalue()))
    head = struct.pack("<HHH", 0, 1, len(blobs))
    offset, dirs = 6 + 16 * len(blobs), b""
    for s, data in blobs:
        dirs += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    path.write_bytes(head + dirs + b"".join(d for _, d in blobs))


def main():
    images = render()
    write_ico(images, ASSETS / "app.ico")
    # 预览：浅色、深色底各一行，检查边缘和小尺寸的清晰度
    w = sum(s + 16 for s in SIZES)
    prev = Image.new("RGBA", (w, 2 * (max(SIZES) + 16)), "#F3F4F6")
    prev.paste("#1F2937", (0, max(SIZES) + 16, w, prev.height))
    x = 8
    for s in SIZES:
        for row in range(2):
            prev.alpha_composite(images[s], (x, 8 + row * (max(SIZES) + 16)))
        x += s + 16
    (ROOT / "target").mkdir(exist_ok=True)
    prev.save(ROOT / "target" / "icon-preview.png")
    # 资源号 1：资源管理器取 exe 里编号最小的图标组
    rc = sorted(glob.glob(r"C:\Program Files (x86)\Windows Kits\10\bin\*\x64\rc.exe"))[-1]
    with tempfile.TemporaryDirectory() as tmp:
        folder = Path(tmp)
        write_ico(render("alert"), folder / "alert.ico")
        write_ico(render("badge"), folder / "badge.ico")
        (folder / "app.ico").write_bytes((ASSETS / "app.ico").read_bytes())
        (folder / "app.rc").write_text('1 ICON "app.ico"\n2 ICON "alert.ico"\n3 ICON "badge.ico"\n', encoding="ascii")
        subprocess.run([rc, "/nologo", "/fo", str(ASSETS / "app.res"), "app.rc"], cwd=folder, check=True)


if __name__ == "__main__":
    main()
