#!/usr/bin/env python3
"""Simple Icons 品牌图标 → 预三角化网格,生成 crates/ui-kit/src/dbicons.rs。

来源 https://simpleicons.org(路径 CC0;品牌标归各自所有者,此处用于标识连接的
数据库产品)。SVG 收在 assets/icons/db/(GitHub simple-icons 仓库 contents API
下载后原样入库)。

为什么离线三角化:epaint 的 PathShape 填充只支持凸多边形(tessellator 按扇形
展开),品牌标全是凹形还带挖孔。这里在生成期做**扫描线偶奇(even-odd)填充**:
所有子路径的边一起参与,每条水平带内 x 交点排序后两两配对出梯形 → 两个三角形,
挖孔(内圈子路径)自动被偶奇规则抠掉。运行时只按 Mesh 画顶点,与填充规则无关。

点数控制:曲线先用 RDP(ε=0.05,24×24 网格)抽稀再三角化。

暗色主题:品牌色偏暗的(kafka/sqlite/mqtt 等)自动向白色提亮到亮度 ≥0.55,
输出为 hex_dark 字段;运行时 theme::is_dark() 选择。

用法:python3 assets/icons/gen_dbicons.py
"""

import math
import os
import pathlib
import sys

HERE = pathlib.Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
from gen_icons import parse_path  # noqa: E402  复用 lucide 的 SVG path 解析

SRC = HERE / "db"
OUT = HERE.parent.parent / "crates" / "ui-kit" / "src" / "dbicons.rs"

# (slug, Rust 常量名, 显示名, 品牌色;hex 取自 simple-icons data/simple-icons.json)
BRANDS = [
    ("mysql", "MYSQL", "MySQL", "#4479A1"),    ("postgresql", "POSTGRESQL", "PostgreSQL", "#4169E1"),
    ("sqlite", "SQLITE", "SQLite", "#003B57"),
    ("redis", "REDIS", "Redis", "#FF4438"),
    ("mongodb", "MONGODB", "MongoDB", "#47A248"),
    ("clickhouse", "CLICKHOUSE", "ClickHouse", "#FFCC01"),
    ("microsoftsqlserver", "MSSQL", "SQL Server", "#9B4FD0"),  # simple-icons 已下架,字母徽标兜底
    ("duckdb", "DUCKDB", "DuckDB", "#FFF000"),
    ("apachekafka", "APACHEKAFKA", "Kafka", "#231F20"),
    ("rabbitmq", "RABBITMQ", "RabbitMQ", "#FF6600"),
    ("mqtt", "MQTT", "MQTT", "#660066"),
    ("nacos", "NACOS", "Nacos", "#5A9CF8"),  # simple-icons 无此标,字母徽标兜底
    ("consul", "CONSUL", "Consul", "#F24C53"),
    ("etcd", "ETCD", "etcd", "#419EDA"),
]


def hex_rgb(h):
    h = h.lstrip("#")
    return int(h[0:2], 16), int(h[2:4], 16), int(h[4:6], 16)


def lum(rgb):
    r, g, b = [v / 255.0 for v in rgb]
    return 0.299 * r + 0.587 * g + 0.114 * b


def lighten_to(rgb, target):
    l = lum(rgb)
    if l >= target or l >= 1.0:
        return rgb
    t = (target - l) / (1.0 - l)
    return tuple(round(v * (1.0 - t) + 255.0 * t) for v in rgb)


def darken_to(rgb, target):
    l = lum(rgb)
    if l <= target:
        return rgb
    t = target / l
    return tuple(round(v * t) for v in rgb)


def fmt_hex(rgb):
    return "#%02X%02X%02X" % rgb


def centroid_y(sub):
    return sum(p[1] for p in sub) / len(sub)


# 小尺寸裁剪:子路径质心满足谓词才保留(None = 全保留)
# mysql 官方标 = 上方海豚(质心 y≈4-8)+ 下方 "MySQL" 字标(质心 y≈11-14)
SUBPATH_KEEP = {
    "mysql": lambda s: centroid_y(s) < 10.0,
}


def rdp(points, eps):
    """Ramer–Douglas–Peucker 抽稀(保首尾点)。"""
    if len(points) < 3:
        return points[:]

    def perp(p, a, b):
        ax, ay = a
        bx, by = b
        dx, dy = bx - ax, by - ay
        n2 = dx * dx + dy * dy
        if n2 == 0:
            return math.hypot(p[0] - ax, p[1] - ay)
        t = ((p[0] - ax) * dx + (p[1] - ay) * dy) / n2
        t = max(0.0, min(1.0, t))
        return math.hypot(p[0] - (ax + t * dx), p[1] - (ay + t * dy))

    def simp(seg):
        if len(seg) < 3:
            return seg
        dmax, idx = 0.0, 0
        for i in range(1, len(seg) - 1):
            d = perp(seg[i], seg[0], seg[-1])
            if d > dmax:
                dmax, idx = d, i
        if dmax > eps:
            left = simp(seg[: idx + 1])
            right = simp(seg[idx:])
            return left[:-1] + right
        return [seg[0], seg[-1]]

    out = []
    for seg in simp(points):
        out.append(seg)
    return out


def triangulate_nonzero(subpaths):
    """扫描线非零绕规则填充:所有子路径联合 → (顶点, 索引) 三角网。

    SVG fill-rule 默认是非零绕(simple-icons 大量子路径互相重叠,偶奇规则会把
    重叠区抵消成只剩轮廓)。每条水平带内:与带相交的边按带中点 x 排序,自左向右
    累加边的方向(向下 +1 / 向上 −1),绕数 ≠ 0 的区间即覆盖;每段覆盖按该边在
    带顶/带底的精确 x 出梯形 → 2 三角形。
    """
    edges = []
    for sub in subpaths:
        n = len(sub)
        for i in range(n):
            a, b = sub[i], sub[(i + 1) % n]
            if a[1] != b[1]:
                edges.append((a, b))
    if not edges:
        return [], []
    ys = sorted({p[1] for e in edges for p in e})
    verts, idx = [], []
    for y0, y1 in zip(ys, ys[1:]):
        if y1 - y0 <= 1e-9:
            continue
        ym = (y0 + y1) / 2.0
        cross = []
        for a, b in edges:
            if (a[1] > ym) != (b[1] > ym):
                t = (ym - a[1]) / (b[1] - a[1])
                x = a[0] + t * (b[0] - a[0])
                xa = a[0] + (y0 - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                xb = a[0] + (y1 - a[1]) / (b[1] - a[1]) * (b[0] - a[0])
                d = 1 if b[1] > a[1] else -1
                cross.append((x, xa, xb, d))
        cross.sort(key=lambda e: e[0])
        wind = 0
        spans = []  # (起点边, 终点边) 的覆盖段
        open_edge = None
        for e in cross:
            if wind == 0:
                open_edge = e
            wind += e[3]
            if wind == 0:
                spans.append((open_edge, e))
                open_edge = None
        for s, e in spans:
            if abs(e[0] - s[0]) < 1e-9:
                continue
            base = len(verts)
            verts.extend([(s[1], y0), (e[1], y0), (e[2], y1), (s[2], y1)])
            idx.extend([(base, base + 1, base + 2), (base, base + 2, base + 3)])
    return verts, idx


def main():
    body = [
        "//! 数据库品牌图标(Simple Icons 单色路径,预三角化网格),",
        "//! 由 assets/icons/gen_dbicons.py 生成,不要手改。",
        "//! 路径来源 https://simpleicons.org(CC0);品牌标归各自所有者,仅用于标识",
        "//! 连接的数据库产品。",
        "//!",
        "//! 坐标在 24×24 网格。epaint 只支持凸多边形填充,故生成期已按扫描线非零绕规则",
        "//! 三角化(挖孔自动生效);绘制见 `icons::paint_db_brand`(Mesh 直绘)。",
        "",
        "/// 一个品牌:三角网(顶点 24×24 + 索引)+ 品牌色。",
        "/// hex_dark = 暗色主题提亮变体(亮度 ≥0.55);hex_light = 浅色主题加深变体(亮度 ≤0.40)",
        "pub struct DbBrand {",
        "    pub name: &'static str,",
        "    pub hex: &'static str,",
        "    pub hex_dark: &'static str,",
        "    pub hex_light: &'static str,",
        "    pub tris: DbTris,",
        "}",
        "",
        "#[derive(Clone, Copy)]",
        "pub struct DbTris {",
        "    pub verts: &'static [[f32; 2]],",
        "    pub idx: &'static [[u32; 3]],",
        "}",
        "",
    ]
    all_names = []
    for slug, const, display, hexcol in BRANDS:
        svg = SRC / f"{slug}.svg"
        rgb = hex_rgb(hexcol)
        if not svg.exists():
            body.append(f"pub const {const}: DbBrand = DbBrand {{")
            body.append(f'    name: "{display}",')
            body.append(f'    hex: "{fmt_hex(rgb)}",')
            body.append(f'    hex_dark: "{fmt_hex(lighten_to(rgb, 0.55))}",')
            body.append(f'    hex_light: "{fmt_hex(darken_to(rgb, 0.40))}",')
            body.append("    tris: DbTris { verts: &[], idx: &[] },")
            body.append("};\n")
            all_names.append(const)
            print(f"{slug}: 本地兜底(无 SVG)")
            continue
        d = ""
        for line in svg.read_text(encoding="utf-8").splitlines():
            if 'd="' in line:
                d = line.split('d="', 1)[1].split('"', 1)[0]
                break
        assert d, f"{slug}: SVG 里没有 path d"
        subs = [s for s in parse_path(d) if len(s) >= 3]
        assert subs, f"{slug}: 没解析出子路径"
        subs = [rdp(s, 0.05) for s in subs]
        # 行内小尺寸(14px)可读性裁剪:官方标里文字标在小尺寸下糊死,
        # 只留图形部分(按子路径质心位置判定)
        keep = SUBPATH_KEEP.get(slug)
        if keep:
            subs = [s for s in subs if keep(s)]
        verts, idx = triangulate_nonzero(subs)
        assert verts and idx, f"{slug}: 三角化为空"
        # 内容归一化:有些标(mysql=小海豚+大字标)在 24 网格里只占一半,
        # 行内 14px 下会糊;统一放大到内容紧贴 [1.5, 22.5](等比,居中)
        xs = [v[0] for v in verts]
        ys = [v[1] for v in verts]
        cx, cy = (min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2
        span = max(max(xs) - min(xs), max(ys) - min(ys))
        if span > 1e-6:
            k = 21.0 / span
            verts = [((x - cx) * k + 12.0, (y - cy) * k + 12.0) for x, y in verts]
        body.append(f"pub const {const}: DbBrand = DbBrand {{")
        body.append(f'    name: "{display}",')
        body.append(f'    hex: "{fmt_hex(rgb)}",')
        body.append(f'    hex_dark: "{fmt_hex(lighten_to(rgb, 0.55))}",')
        body.append(f'    hex_light: "{fmt_hex(darken_to(rgb, 0.40))}",')
        body.append("    tris: DbTris {")
        body.append("        verts: &[")
        for x, y in verts:
            body.append(f"            [{x:.3f}, {y:.3f}],")
        body.append("        ],")
        body.append("        idx: &[")
        for a, b, c in idx:
            body.append(f"            [{a}, {b}, {c}],")
        body.append("        ],")
        body.append("    },")
        body.append("};\n")
        all_names.append(const)
        print(f"{slug}: {len(subs)} 子路径 → {len(idx)} 三角形 / {len(verts)} 顶点 "
              f"{fmt_hex(rgb)}/{fmt_hex(lighten_to(rgb, 0.55))}/{fmt_hex(darken_to(rgb, 0.40))}")

    body.append("/// 全部品牌:(常量小写名, 图标)。contact sheet 与测试用")
    body.append("pub const ALL_BRANDS: &[(&str, &DbBrand)] = &[")
    for n in all_names:
        body.append(f'    ("{n.lower()}", &{n}),')
    body.append("];\n")
    OUT.write_text("\n".join(body))
    print(f"{len(all_names)} 品牌 → {OUT} ({OUT.stat().st_size // 1024} KB)")


if __name__ == "__main__":
    main()
