#!/usr/bin/env python3
"""Generate the README header banners (header.svg, header-mobile.svg) in
DataZoo's colours, as the website (its light theme).

Text is set with Typst (Lato) and embedded as outlined glyphs, so the SVGs
render identically on GitHub without web fonts. Requires `typst` on PATH and
the Lato font (pass its directory via LATO_DIR, default ~/.local/share/fonts).
Same build as sipemu/ggplot-rs's banner.

    python3 docs/readme/make_header.py
"""
import math
import os
import random
import re
import subprocess
import tempfile

HERE = os.path.dirname(os.path.abspath(__file__))
FONT_DIR = os.environ.get("LATO_DIR", os.path.expanduser("~/.local/share/fonts"))

# DataZoo, as the website (its light Starlight theme, website/src/styles)
BG = "#F4F5F3"
PANEL = "#FFFFFF"
LINE = "#E1E4DF"
INK = "#121A19"
MUTED = "#7C8784"
TEAL = "#0B5D5E"
MINT = "#3BB3A6"
PINK = "#C03A62"
INDIGO = "#3D56A6"
AMBER = "#C27C0E"

TITLE = "anofox-visualization · dashboards, reports and slides from annotated SQL"
DESC = (
    "The anofox-visualization wordmark on a light background with the line "
    "'Dashboards, reports and slides from annotated SQL.' Beside it, a SQL "
    "query with role casts (::XAXIS, ::LINECHART, ::METRIC) and an arrow to "
    "the dashboard it becomes: three KPI tiles, a line chart with a forecast "
    "band, a bar chart and a donut."
)


# ---------------------------------------------------------------- text ----
def typst_svg(markup, size, color, weight="regular"):
    """Render one line of text with Typst; return (inner_svg, width, height) in pt."""
    src = (
        '#set page(width: auto, height: auto, margin: 0pt, fill: none)\n'
        f'#set text(font: "Lato", size: {size}pt, fill: rgb("{color}"), '
        f'weight: "{weight}", top-edge: "cap-height", bottom-edge: "descender")\n'
        f"{markup}\n"
    )
    with tempfile.TemporaryDirectory() as d:
        typ, out = os.path.join(d, "t.typ"), os.path.join(d, "t.svg")
        open(typ, "w").write(src)
        subprocess.run(
            ["typst", "compile", "--font-path", FONT_DIR, typ, out], check=True
        )
        svg = open(out).read()
    m = re.search(r'viewBox="0 0 ([\d.]+) ([\d.]+)"', svg)
    w, h = float(m.group(1)), float(m.group(2))
    svg = re.sub(r"<\?xml[^>]*\?>", "", svg).strip()
    return svg, w, h


def place(svg, w, h, x, y):
    """Position a Typst SVG with its top-left corner at (x, y)."""
    return re.sub(
        r"<svg ",
        f'<svg x="{x:.1f}" y="{y:.1f}" ',
        re.sub(r' (width|height)="[^"]*pt"', "", svg, count=2),
        count=1,
    ).replace("<svg ", f'<svg width="{w:.1f}" height="{h:.1f}" ', 1)


def text_block(x, y, mobile):
    s = 0.82 if mobile else 1.0
    word, ww, wh = typst_svg(
        f'anofox-visualization#text(fill: rgb("{PINK}"))[.]', 44 * s, INK, "bold"
    )
    tag, tw, th = typst_svg(
        "Dashboards, reports and slides from annotated SQL.", 19 * s, TEAL
    )
    parts = [place(word, ww, wh, x, y), place(tag, tw, th, x, y + wh + 12 * s)]
    if not mobile:
        sub, sw, sh = typst_svg(
            "DuckDB extension · browser · PDF · PowerPoint · Word · MCP", 14.5, MUTED
        )
        parts.append(place(sub, sw, sh, x, y + wh + 12 + th + 12))
    return "".join(parts)


# ------------------------------------------------------------- graphic ----
def smooth_path(pts):
    """Catmull-Rom through pts as cubic Béziers."""
    d = f"M{pts[0][0]:.1f},{pts[0][1]:.1f}"
    for i in range(len(pts) - 1):
        p0 = pts[max(i - 1, 0)]
        p1, p2 = pts[i], pts[i + 1]
        p3 = pts[min(i + 2, len(pts) - 1)]
        c1 = (p1[0] + (p2[0] - p0[0]) / 6, p1[1] + (p2[1] - p0[1]) / 6)
        c2 = (p2[0] - (p3[0] - p1[0]) / 6, p2[1] - (p3[1] - p1[1]) / 6)
        d += f" C{c1[0]:.1f},{c1[1]:.1f} {c2[0]:.1f},{c2[1]:.1f} {p2[0]:.1f},{p2[1]:.1f}"
    return d


def ribbon(upper, lower):
    d = smooth_path(upper)
    d += f" L{lower[-1][0]:.1f},{lower[-1][1]:.1f}"
    d += smooth_path(lower[::-1])[len(f"M{lower[-1][0]:.1f},{lower[-1][1]:.1f}"):]
    return d + " Z"


def mono(text, size, color):
    """A line of SQL in a monospace face (outlined like the rest)."""
    return typst_svg(f'#text(font: "DejaVu Sans Mono")[{text}]', size, color)


def code_panel(x0, y0, w, h):
    """The query: plain SQL, its roles in colour."""
    o = [f'<rect x="{x0:.1f}" y="{y0:.1f}" width="{w:.1f}" height="{h:.1f}" rx="6" fill="{PANEL}" stroke="{LINE}"/>']
    lines = [
        [("SELECT", MUTED)],
        [("  month", INK), ("::XAXIS", PINK), (",", MUTED)],
        [("  revenue", INK), ("::LINECHART", TEAL), (",", MUTED)],
        [("  region", INK), ("::CATEGORY", INDIGO)],
        [("FROM", MUTED), (" sales;", INK)],
        [("", INK)],
        [("SELECT", MUTED), (" sum(rev)", INK), ("::METRIC", AMBER)],
    ]
    yy = y0 + 14
    for parts in lines:
        xx = x0 + 12
        for t, c in parts:
            if not t:
                continue
            svg, tw, th = mono(t.replace(" ", "~"), 9.6, c)
            o.append(place(svg, tw, th, xx, yy))
            xx += tw
        yy += 17
    return "".join(o)


def arrow(x0, x1, y):
    return (
        f'<line x1="{x0:.1f}" y1="{y:.1f}" x2="{x1 - 7:.1f}" y2="{y:.1f}" stroke="{TEAL}" stroke-width="2.2" stroke-linecap="round"/>'
        f'<path d="M{x1:.1f},{y:.1f} L{x1 - 9:.1f},{y - 5.5:.1f} L{x1 - 9:.1f},{y + 5.5:.1f} Z" fill="{TEAL}"/>'
    )


def card(x, y, w, h):
    return f'<rect x="{x:.1f}" y="{y:.1f}" width="{w:.1f}" height="{h:.1f}" rx="5" fill="{PANEL}" stroke="{LINE}"/>'


def kpi(x, y, w, h, value, colour, up):
    o = [card(x, y, w, h)]
    v, vw, vh = typst_svg(value.replace("$", "\\$"), 15, INK, "bold")
    o.append(place(v, vw, vh, x + 10, y + 10))
    o.append(f'<rect x="{x + 10:.1f}" y="{y + h - 13:.1f}" width="{w * 0.38:.1f}" height="4" rx="2" fill="{MUTED}" fill-opacity="0.45"/>')
    # the delta: a small triangle
    tx, ty = x + w - 18, y + 15
    d = f"M{tx:.1f},{ty + 7:.1f} L{tx + 5:.1f},{ty - 1:.1f} L{tx + 10:.1f},{ty + 7:.1f} Z" if up else f"M{tx:.1f},{ty:.1f} L{tx + 5:.1f},{ty + 8:.1f} L{tx + 10:.1f},{ty:.1f} Z"
    o.append(f'<path d="{d}" fill="{colour}"/>')
    # a sparkline
    rnd = random.Random(len(value))
    pts, v = [], 0.5
    for k in range(10):
        v = min(0.95, max(0.05, v + (0.08 if up else -0.06) + rnd.gauss(0, 0.07)))
        pts.append((x + w * 0.52 + k * (w * 0.4) / 9, y + h - 8 - v * 16))
    o.append('<path d="M' + " L".join(f"{a:.1f},{b:.1f}" for a, b in pts) + f'" fill="none" stroke="{colour}" stroke-width="1.5" stroke-linejoin="round"/>')
    return "".join(o)


def line_chart(x, y, w, h, rnd):
    o = [card(x, y, w, h)]
    m = 10
    X = lambda t: x + m + t * (w - 2 * m)
    Y = lambda v: y + h - m - v * (h - 2 * m - 4)
    for i in range(1, 4):
        gy = y + m + (h - 2 * m) * i / 4
        o.append(f'<line x1="{x + m:.1f}" y1="{gy:.1f}" x2="{x + w - m:.1f}" y2="{gy:.1f}" stroke="{INK}" stroke-opacity="0.06"/>')
    f = lambda t: 0.25 + 0.4 * t + 0.08 * math.sin(t * 11)
    n_obs = 15
    obs = [(X(k / 20), Y(f(k / 20) + rnd.gauss(0, 0.025))) for k in range(n_obs)]
    fut = [k / 20 for k in range(n_obs - 1, 21)]
    up = [(X(t), Y(f(t) + 0.04 + 0.25 * (t - fut[0]))) for t in fut]
    lo = [(X(t), Y(f(t) - 0.04 - 0.25 * (t - fut[0]))) for t in fut]
    o.append(f'<path d="{ribbon(up, lo)}" fill="{PINK}" fill-opacity="0.2"/>')
    o.append(f'<path d="{smooth_path([(X(t), Y(f(t))) for t in fut])}" fill="none" stroke="{PINK}" stroke-width="1.8" stroke-dasharray="4 3"/>')
    o.append(f'<path d="{smooth_path(obs)}" fill="none" stroke="{TEAL}" stroke-width="2"/>')
    # a second series
    g = lambda t: 0.18 + 0.22 * t + 0.05 * math.cos(t * 9)
    o.append(f'<path d="{smooth_path([(X(k / 20), Y(g(k / 20))) for k in range(n_obs)])}" fill="none" stroke="{INDIGO}" stroke-width="1.6"/>')
    return "".join(o)


def bars(x, y, w, h):
    o = [card(x, y, w, h)]
    vals = [(0.9, TEAL), (0.72, TEAL), (0.55, INDIGO), (0.41, INDIGO), (0.3, AMBER)]
    m, gap = 10, 5
    bh = (h - 2 * m - gap * (len(vals) - 1)) / len(vals)
    for i, (v, c) in enumerate(vals):
        o.append(f'<rect x="{x + m:.1f}" y="{y + m + i * (bh + gap):.1f}" width="{v * (w - 2 * m):.1f}" height="{bh:.1f}" rx="1.5" fill="{c}"/>')
    return "".join(o)


def donut(x, y, w, h):
    """A donut: shares of a whole."""
    o = [card(x, y, w, h)]
    cx, cy = x + w / 2, y + h / 2
    r = min(w, h) / 2 - 12
    rw = r * 0.42
    start = -math.pi / 2
    for share, c in ((0.42, TEAL), (0.26, INDIGO), (0.19, PINK), (0.13, AMBER)):
        a0, a1 = start, start + share * 2 * math.pi - 0.05
        big = 1 if a1 - a0 > math.pi else 0
        p = lambda a, rr: (cx + rr * math.cos(a), cy + rr * math.sin(a))
        (x0, y0), (x1, y1) = p(a0, r), p(a1, r)
        (x2, y2), (x3, y3) = p(a1, r - rw), p(a0, r - rw)
        o.append(
            f'<path d="M{x0:.1f},{y0:.1f} A{r:.1f},{r:.1f} 0 {big} 1 {x1:.1f},{y1:.1f} '
            f'L{x2:.1f},{y2:.1f} A{r - rw:.1f},{r - rw:.1f} 0 {big} 0 {x3:.1f},{y3:.1f} Z" fill="{c}"/>'
        )
        start += share * 2 * math.pi
    return "".join(o)


def graphic(x0, x1, y0, y1, seed=3):
    """The query, an arrow, the dashboard it becomes."""
    rnd = random.Random(seed)
    h = y1 - y0
    code_w = 0.36 * (x1 - x0)
    out = [code_panel(x0, y0 + 10, code_w, h - 20)]
    ax0, ax1 = x0 + code_w + 8, x0 + code_w + 40
    out.append(arrow(ax0, ax1, y0 + h / 2))
    dx0 = ax1 + 8
    dw = x1 - dx0
    gap = 8
    kh = 44
    kw = (dw - 2 * gap) / 3
    for i, (val, c, up) in enumerate([("$4.2M", TEAL, True), ("96.6%", MINT, True), ("1,284", PINK, False)]):
        out.append(kpi(dx0 + i * (kw + gap), y0, kw, kh, val, c, up))
    ry = y0 + kh + gap
    rh = h - kh - gap
    lw = dw * 0.56
    out.append(line_chart(dx0, ry, lw, rh, rnd))
    bw = (dw - lw - 2 * gap) * 0.45
    out.append(bars(dx0 + lw + gap, ry, bw, rh))
    out.append(donut(dx0 + lw + 2 * gap + bw, ry, dw - lw - 2 * gap - bw, rh))
    return "".join(out)


# ---------------------------------------------------------------- page ----
def banner(width, height, mobile):
    if mobile:
        gx0, gx1, gy0, gy1 = 30, 570, 124, 296
        text = text_block(30, 32, True)
    else:
        gx0, gx1, gy0, gy1 = 560, 1170, 30, 226
        text = text_block(54, 70, False)
    return (
        f'<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
        f'width="{width}" height="{height}" viewBox="0 0 {width} {height}" role="img" '
        f'aria-labelledby="title description"><title id="title">{TITLE}</title>'
        f'<desc id="description">{DESC}</desc>'
        f'<rect width="{width}" height="{height}" fill="{BG}"/>'
        f'{graphic(gx0, gx1, gy0, gy1)}{text}</svg>\n'
    )


if __name__ == "__main__":
    for name, (w, h, mobile) in {
        "header.svg": (1200, 256, False),
        "header-mobile.svg": (600, 318, True),
    }.items():
        with open(os.path.join(HERE, name), "w") as fh:
            fh.write(banner(w, h, mobile))
        print("wrote", name)
