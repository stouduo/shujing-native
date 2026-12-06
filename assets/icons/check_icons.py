#!/usr/bin/env python3
"""图标管线校验:拿 macOS 系统渲染器(sips/CoreSVG)当裁判,核对 解析→折线/三角化 的结果。

背景:gen_icons.parse_path 曾在 Z 之后不复位当前点,"Z m-5.333 0" 从闭合前的点起算,
clickhouse 的两根条跑到画布外又把包围盒撑大——整标缩了一半,随 v0.16.0 发了出去。
光看 contact sheet 发现不了(没和官方形状逐像素叠)。

做法:同一个 SVG 画两份二值掩膜——系统渲染器一份、本管线一份——叠图后算
    miss  = 参考有、我的(向外扩 r 像素后)没有 的占比
    extra = 我的有、参考(向外扩 r 像素后)没有 的占比
细线条/曲线采样带来的是 1px 级毛边(被 r 吃掉);子路径错位、出界、丢块才会让它们变大。

用法(仅 macOS,需要 sips):
    python3 assets/icons/check_icons.py            # 品牌标(填充)+ Lucide(描边)
    python3 assets/icons/check_icons.py --parser /path/to/old_gen_icons.py   # 阳性对照
叠图落在 /tmp/shujing_icons_check/ov_<slug>.png(红=只在参考,青=只在本管线)。
"""

import argparse
import importlib.util
import pathlib
import re
import subprocess
import sys

from PIL import Image, ImageDraw, ImageFilter

HERE = pathlib.Path(__file__).resolve().parent
OUT = pathlib.Path("/tmp/shujing_icons_check")
S = 12  # 每单位像素数(24×24 → 288px)
PX = 24 * S
R = 3  # 容差半径(像素);曲线采样 + RDP 的偏差 ≈ 0.05-0.1 单位 = 1px 级


def load(path, name):
    sys.path.insert(0, str(path.parent))
    spec = importlib.util.spec_from_file_location(name, path)
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def reference(svg_text, stroke, out_png):
    d = re.search(r'd="([^"]+)"', svg_text).group(1)
    paint = ('fill="none" stroke="#ffffff" stroke-width="2" stroke-linecap="round" '
             'stroke-linejoin="round"' if stroke else 'fill="#ffffff"')
    wrapped = (f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24">'
               f'<rect width="24" height="24" fill="#000000"/><path d="{d}" {paint}/></svg>')
    f = out_png.with_suffix(".svg")
    f.write_text(wrapped)
    subprocess.run(["sips", "-s", "format", "png", "--resampleWidth", str(PX),
                    "--resampleHeight", str(PX), str(f), "--out", str(out_png)],
                   check=True, capture_output=True)
    return Image.open(out_png).convert("L").point(lambda v: 255 if v >= 128 else 0)


def reference_lucide(svg_path, out_png):
    """Lucide 原文件:fill=none + stroke=currentColor,画的是描边;换白色 + 垫黑底直接渲。"""
    text = svg_path.read_text(encoding="utf-8").replace("currentColor", "#ffffff")
    # 垫的黑底必须显式 stroke="none":<svg> 上的 stroke 属性会被它继承,画成一圈白边框
    # (首版就这样把 63 个图标全判成了 BAD——参考图自己被污染)
    text = re.sub(r"(<svg[^>]*>)",
                  r'\1<rect width="24" height="24" fill="#000000" stroke="none"/>', text, count=1)
    f = out_png.with_suffix(".svg")
    f.write_text(text)
    subprocess.run(["sips", "-s", "format", "png", "--resampleWidth", str(PX),
                    "--resampleHeight", str(PX), str(f), "--out", str(out_png)],
                   check=True, capture_output=True)
    return Image.open(out_png).convert("L").point(lambda v: 255 if v >= 128 else 0)


def mine(parser, tri, svg_path, stroke):
    """本管线的光栅:描边 = parse_svg 的折线按 2 单位宽描;填充 = RDP + 非零绕三角化。"""
    if stroke:
        subs = [s for s in parser.parse_svg(svg_path) if len(s) >= 2]
    else:
        d = re.search(r'd="([^"]+)"', svg_path.read_text(encoding="utf-8")).group(1)
        subs = [s for s in parser.parse_path(d) if len(s) >= 3]
    im = Image.new("L", (PX, PX), 0)
    dr = ImageDraw.Draw(im)
    if stroke:
        w = 2 * S
        for s in subs:
            pts = [(x * S, y * S) for x, y in s]
            if len(pts) == 1:
                pts = pts * 2
            dr.line(pts, fill=255, width=w, joint="curve")
            for px, py in (pts[0], pts[-1]):  # 圆头
                dr.ellipse([px - w / 2, py - w / 2, px + w / 2, py + w / 2], fill=255)
    else:
        subs = [s for s in subs if len(s) >= 3]
        subs = [tri.rdp(s, 0.05) for s in subs]
        verts, idx = tri.triangulate_nonzero(subs)
        for a, b, c in idx:
            dr.polygon([(verts[k][0] * S, verts[k][1] * S) for k in (a, b, c)], fill=255)
    return im


def compare(ref, me, overlay_png):
    def grow(m):
        return m.filter(ImageFilter.MaxFilter(2 * R + 1))

    rp, mp, gp_ref, gp_me = ref.load(), me.load(), grow(ref).load(), grow(me).load()
    n_ref = n_me = miss = extra = 0
    ov = Image.new("RGB", (PX, PX), (20, 20, 24))
    op = ov.load()
    for y in range(PX):
        for x in range(PX):
            r, m = rp[x, y] > 0, mp[x, y] > 0
            if r:
                n_ref += 1
            if m:
                n_me += 1
            if r and m:
                op[x, y] = (90, 90, 90)
            elif r:
                miss += gp_me[x, y] == 0
                op[x, y] = (230, 60, 60)
            elif m:
                extra += gp_ref[x, y] == 0
                op[x, y] = (60, 200, 220)
    miss = miss / n_ref * 100 if n_ref else 0.0
    extra = extra / n_me * 100 if n_me else 0.0
    ov.save(overlay_png)
    return miss, extra


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--parser", help="换一个 gen_icons.py(阳性对照用)")
    ap.add_argument("--only", help="只查这些 slug(逗号分隔)")
    args = ap.parse_args()
    parser = load(pathlib.Path(args.parser) if args.parser else HERE / "gen_icons.py", "gen_icons_x")
    tri = load(HERE / "gen_dbicons.py", "gen_dbicons_x")
    OUT.mkdir(exist_ok=True)

    jobs = []
    for slug, *_ in tri.BRANDS:
        if (HERE / "db" / f"{slug}.svg").exists():
            jobs.append((slug, HERE / "db" / f"{slug}.svg", False))
    for fname, _name in parser.ICONS:
        jobs.append((fname, HERE / "lucide" / f"{fname}.svg", True))
    if args.only:
        want = set(args.only.split(","))
        jobs = [j for j in jobs if j[0] in want]

    bad = 0
    print(f"{'icon':18s} {'miss%':>6s} {'extra%':>7s}  verdict")
    for slug, svg, stroke in jobs:
        if stroke:
            ref = reference_lucide(svg, OUT / f"ref_{slug}.png")
        else:
            ref = reference(svg.read_text(encoding="utf-8"), stroke, OUT / f"ref_{slug}.png")
        me = mine(parser, tri, svg, stroke)
        miss, extra = compare(ref, me, OUT / f"ov_{slug}.png")
        worst = max(miss, extra)
        verdict = "OK" if worst <= 3.0 else ("CHECK" if worst <= 10.0 else "BAD")
        bad += verdict != "OK"
        print(f"{slug:18s} {miss:6.2f} {extra:7.2f}  {verdict}")
    print(f"\n{len(jobs)} 个图标,{bad} 个需要看(叠图在 {OUT})")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
