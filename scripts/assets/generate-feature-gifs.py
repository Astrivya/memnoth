#!/usr/bin/env python3
"""Render the Memnoth feature GIFs (MCP across agents, and team workspace).

Both scenes use the hero GIF's card, palette, type and shared 256-colour
quantization so the README assets look like one set.

Usage:
    python scripts/generate-feature-gifs.py
    python scripts/generate-feature-gifs.py --only mcp --preview-dir assets/.mcp-preview
"""

from __future__ import annotations

import argparse
import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
ASSETS = ROOT / "assets"
LOGOS_DIR = ASSETS / "logos"
LOGO_PATH = ASSETS / "mn-mark.png"
MCP_OUT = ASSETS / "mcp.gif"
TEAMS_OUT = ASSETS / "teams.gif"

W, H = 1000, 500
SS = 2
FPS = 25
MCP_DURATION = 9.9
TEAMS_DURATION = 9.5

BG = (10, 9, 8)
CARD = (17, 15, 14)
CARD_EDGE = (43, 38, 35)
HAIRLINE = (30, 26, 24)
SURFACE = (21, 18, 17)
SURFACE_2 = (28, 24, 22)
TRACK = (36, 31, 28)
BORDER = (61, 54, 50)
TEXT = (214, 204, 195)
CMD = (236, 230, 224)
BRIGHT = (251, 243, 236)
DIM = (156, 145, 136)
MUTE = (138, 127, 118)
STONE = (201, 184, 168)
EMBER = (255, 90, 31)
EMBER_DEEP = (204, 67, 12)
EMBER_SOFT = (255, 199, 173)
GREEN = (63, 185, 80)
GREEN_SOFT = (139, 205, 157)
BLUE_SOFT = (165, 196, 226)
PILL_DARK = (28, 20, 17)
PILL_EDGE = (82, 43, 28)

FONT_DIR = Path("C:/Windows/Fonts")
FONT_CANDIDATES = {
    "mono": [
        FONT_DIR / "CascadiaMono.ttf",
        FONT_DIR / "consola.ttf",
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
        Path("/System/Library/Fonts/Menlo.ttc"),
    ],
    "sans": [
        FONT_DIR / "segoeui.ttf",
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf"),
        Path("/System/Library/Fonts/Helvetica.ttc"),
    ],
    "sans_bold": [
        FONT_DIR / "segoeuib.ttf",
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"),
        Path("/System/Library/Fonts/Helvetica.ttc"),
    ],
}


def pick_font(kind: str) -> str:
    for candidate in FONT_CANDIDATES[kind]:
        if candidate.exists():
            return str(candidate)
    raise FileNotFoundError(f"No {kind} font found. Add a path to FONT_CANDIDATES.")


MONO = pick_font("mono")
SANS = pick_font("sans")
SANS_BOLD = pick_font("sans_bold")

_fonts: dict[tuple[str, int], ImageFont.FreeTypeFont] = {}


def font(path: str, size: float) -> ImageFont.FreeTypeFont:
    key = (path, int(round(size * SS)))
    if key not in _fonts:
        _fonts[key] = ImageFont.truetype(path, key[1])
    return _fonts[key]


def s(v: float) -> int:
    return int(round(v * SS))


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return max(lo, min(hi, v))


def lerp(a: float, b: float, t: float) -> float:
    return a + (b - a) * t


def smooth(t: float) -> float:
    t = clamp(t)
    return t * t * (3 - 2 * t)


def ease_out(t: float) -> float:
    t = clamp(t)
    return 1 - (1 - t) ** 3


def ease_in_out(t: float) -> float:
    t = clamp(t)
    return 0.5 * (1 - math.cos(math.pi * t))


def window(t: float, start: float, end: float) -> float:
    return smooth((t - start) / (end - start))


def alpha_ink(color: tuple[int, int, int], a: float = 1.0) -> tuple[int, int, int, int]:
    return (*color, int(round(255 * clamp(a))))


def blend(c1: tuple[int, int, int], c2: tuple[int, int, int], t: float) -> tuple[int, int, int]:
    t = clamp(t)
    return tuple(int(round(lerp(a, b, t))) for a, b in zip(c1, c2))


def new_layer() -> Image.Image:
    return Image.new("RGBA", (W * SS, H * SS), (0, 0, 0, 0))


def apply_layer_alpha(layer: Image.Image, a: float) -> Image.Image:
    if a >= 0.999:
        return layer
    r, g, b, alpha = layer.split()
    alpha = alpha.point(lambda v: int(v * a))
    return Image.merge("RGBA", (r, g, b, alpha))


def text(
    draw: ImageDraw.ImageDraw,
    xy: tuple[float, float],
    value: str,
    fnt: ImageFont.FreeTypeFont,
    fill: tuple[int, int, int],
    alpha: float = 1.0,
    anchor: str = "ls",
) -> None:
    if not value or alpha <= 0.001:
        return
    draw.text((s(xy[0]), s(xy[1])), value, font=fnt, fill=alpha_ink(fill, alpha), anchor=anchor)


def rounded(
    draw: ImageDraw.ImageDraw,
    box: tuple[float, float, float, float],
    radius: float,
    fill: tuple[int, int, int] | None = None,
    outline: tuple[int, int, int] | None = None,
    width: float = 1.0,
    alpha: float = 1.0,
) -> None:
    draw.rounded_rectangle(
        (s(box[0]), s(box[1]), s(box[2]), s(box[3])),
        radius=s(radius),
        fill=alpha_ink(fill, alpha) if fill else None,
        outline=alpha_ink(outline, alpha) if outline else None,
        width=max(1, s(width)),
    )


def hline(
    draw: ImageDraw.ImageDraw,
    x0: float,
    x1: float,
    y: float,
    color: tuple[int, int, int],
    width: float = 1.0,
    alpha: float = 1.0,
) -> None:
    draw.line((s(x0), s(y), s(x1), s(y)), fill=alpha_ink(color, alpha), width=max(1, s(width)))


def vline(
    draw: ImageDraw.ImageDraw,
    x: float,
    y0: float,
    y1: float,
    color: tuple[int, int, int],
    width: float = 1.0,
    alpha: float = 1.0,
) -> None:
    draw.line((s(x), s(y0), s(x), s(y1)), fill=alpha_ink(color, alpha), width=max(1, s(width)))


def check(draw: ImageDraw.ImageDraw, x: float, baseline: float, alpha: float = 1.0, color=GREEN) -> None:
    draw.line(
        [(s(x), s(baseline - 5)), (s(x + 4.2), s(baseline - 0.8)), (s(x + 11), s(baseline - 10))],
        fill=alpha_ink(color, alpha),
        width=s(1.8),
        joint="curve",
    )


def check_centered(
    draw: ImageDraw.ImageDraw,
    cx: float,
    cy: float,
    alpha: float = 1.0,
    color=GREEN,
    scale: float = 1.0,
) -> None:
    pts = [
        (cx - 4.6 * scale, cy + 0.2 * scale),
        (cx - 1.2 * scale, cy + 3.6 * scale),
        (cx + 5.2 * scale, cy - 4.0 * scale),
    ]
    draw.line(
        [(s(x), s(y)) for x, y in pts],
        fill=alpha_ink(color, alpha),
        width=max(1, s(1.7 * scale)),
        joint="curve",
    )


def draw_lock(
    draw: ImageDraw.ImageDraw,
    cx: float,
    cy: float,
    size: float,
    color: tuple[int, int, int],
    alpha: float = 1.0,
) -> None:
    body_w = size * 0.86
    body_h = size * 0.58
    bx0 = cx - body_w / 2
    by0 = cy - size * 0.08
    bx1 = bx0 + body_w
    by1 = by0 + body_h
    rounded(draw, (bx0, by0, bx1, by1), size * 0.14, fill=color, alpha=alpha)
    r = size * 0.27
    draw.arc(
        (s(cx - r), s(by0 - r * 1.75), s(cx + r), s(by0 + r * 0.25)),
        180,
        360,
        fill=alpha_ink(color, alpha),
        width=max(1, s(size * 0.16)),
    )
    draw.ellipse(
        (s(cx - size * 0.08), s(by0 + body_h * 0.34), s(cx + size * 0.08), s(by0 + body_h * 0.34 + size * 0.16)),
        fill=alpha_ink(CARD, alpha),
    )


def segmented_text(
    draw: ImageDraw.ImageDraw,
    x: float,
    baseline: float,
    segments: list[tuple[str, tuple[int, int, int]]],
    fnt: ImageFont.FreeTypeFont,
    reveal: int | None = None,
    alpha: float = 1.0,
) -> float:
    cursor = x
    remaining = reveal
    for value, color in segments:
        if reveal is not None:
            if remaining is not None and remaining <= 0:
                break
            if remaining is not None:
                value = value[:remaining]
                remaining -= len(value)
        if value:
            draw.text((s(cursor), s(baseline)), value, font=fnt, fill=alpha_ink(color, alpha), anchor="ls")
            cursor += fnt.getlength(value) / SS
    return cursor


def bezier(
    p0: tuple[float, float],
    p1: tuple[float, float],
    p2: tuple[float, float],
    p3: tuple[float, float],
    u: float,
) -> tuple[float, float]:
    u = clamp(u)
    v = 1 - u
    x = v**3 * p0[0] + 3 * v**2 * u * p1[0] + 3 * v * u**2 * p2[0] + u**3 * p3[0]
    y = v**3 * p0[1] + 3 * v**2 * u * p1[1] + 3 * v * u**2 * p2[1] + u**3 * p3[1]
    return x, y


def draw_curve(
    draw: ImageDraw.ImageDraw,
    pts: list[tuple[float, float]],
    color: tuple[int, int, int],
    width: float,
    alpha: float,
) -> None:
    if len(pts) < 2:
        return
    draw.line(
        [(s(x), s(y)) for x, y in pts],
        fill=alpha_ink(color, alpha),
        width=max(1, s(width)),
        joint="curve",
    )


def draw_partial_curve(
    draw: ImageDraw.ImageDraw,
    curve: tuple[tuple[float, float], tuple[float, float], tuple[float, float], tuple[float, float]],
    progress: float,
    color: tuple[int, int, int],
    width: float,
    alpha: float,
    n: int = 28,
) -> None:
    progress = clamp(progress)
    if progress <= 0 or alpha <= 0:
        return
    pts = [bezier(*curve, progress * i / n) for i in range(n + 1)]
    draw_curve(draw, pts, color, width, alpha)


def draw_pulse(
    draw: ImageDraw.ImageDraw,
    curve: tuple[tuple[float, float], tuple[float, float], tuple[float, float], tuple[float, float]],
    u: float,
    alpha: float,
    color: tuple[int, int, int] = EMBER,
    radius: float = 3.2,
) -> None:
    if alpha <= 0:
        return
    x, y = bezier(*curve, u)
    for dx, dy, r, a in ((0, 0, radius * 2.8, 0.20), (0, 0, radius, 1.0)):
        draw.ellipse(
            (s(x - r), s(y - r), s(x + r), s(y + r)),
            fill=alpha_ink(color, alpha * a),
        )


def center_text(
    draw: ImageDraw.ImageDraw,
    cx: float,
    baseline: float,
    value: str,
    fnt: ImageFont.FreeTypeFont,
    fill: tuple[int, int, int],
    alpha: float = 1.0,
) -> None:
    draw.text((s(cx), s(baseline)), value, font=fnt, fill=alpha_ink(fill, alpha), anchor="ms")


def paste_logo(layer: Image.Image, cx: float, cy: float, height: float, alpha: float = 1.0) -> None:
    if alpha <= 0.001:
        return
    logo = Image.open(LOGO_PATH).convert("RGBA")
    target_h = s(height)
    target_w = int(round(logo.width * target_h / logo.height))
    logo = logo.resize((target_w, target_h), Image.Resampling.LANCZOS)
    logo = apply_layer_alpha(logo, alpha)
    layer.alpha_composite(logo, (s(cx) - target_w // 2, s(cy) - target_h // 2))


_logo_cache: dict[tuple[str, int, int], Image.Image] = {}


def paste_host_logo(
    layer: Image.Image,
    name: str,
    cx: float,
    cy: float,
    box_w: float,
    box_h: float,
    alpha: float = 1.0,
) -> None:
    """Paste an official agent logo, fitted inside a logical box."""
    if alpha <= 0.001:
        return
    key = (name, s(box_w), s(box_h))
    if key not in _logo_cache:
        logo = Image.open(LOGOS_DIR / f"{name}.png").convert("RGBA")
        logo.thumbnail((key[1], key[2]), Image.Resampling.LANCZOS)
        _logo_cache[key] = logo
    logo = _logo_cache[key]
    if alpha < 0.999:
        logo = apply_layer_alpha(logo, alpha)
    layer.alpha_composite(logo, (s(cx) - logo.width // 2, s(cy) - logo.height // 2))


CARD_X, CARD_Y, CARD_W, CARD_H = 40, 40, 920, 420


def build_static(section: str, right_label: str, with_panels: bool = False) -> Image.Image:
    layer = new_layer()

    shadow = Image.new("RGBA", (W * SS, H * SS), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow, "RGBA")
    sd.rounded_rectangle(
        (s(CARD_X + 1), s(CARD_Y + 9), s(CARD_X + CARD_W - 1), s(CARD_Y + CARD_H + 9)),
        radius=s(22),
        fill=(0, 0, 0, 150),
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=s(13)))
    layer = Image.alpha_composite(layer, shadow)

    d = ImageDraw.Draw(layer, "RGBA")
    rounded(d, (CARD_X, CARD_Y, CARD_X + CARD_W, CARD_Y + CARD_H), 21, fill=CARD)
    rounded(d, (CARD_X, CARD_Y, CARD_X + CARD_W, CARD_Y + CARD_H), 21, outline=CARD_EDGE, width=1.1)
    hline(d, CARD_X + 24, CARD_X + CARD_W - 24, CARD_Y + 1, BRIGHT, width=1.0, alpha=0.055)
    hline(d, CARD_X + 26, CARD_X + CARD_W - 26, 94, HAIRLINE, width=1.0)

    if with_panels:
        rounded(d, (72, 112, 572, 438), 12, fill=SURFACE, outline=HAIRLINE, width=1.0)
        rounded(d, (594, 112, 928, 438), 12, fill=(19, 16, 14), outline=HAIRLINE, width=1.0)

    paste_logo(layer, 82, 67, 23)

    text(d, (104, 67), "memnoth", font(SANS_BOLD, 15.5), BRIGHT, anchor="lm")
    vline(d, 184, 57, 77, BORDER, width=1.0)
    text(d, (199, 67), section, font(SANS, 13.5), MUTE, anchor="lm")

    # Right status, flush to the inner card edge.
    f_right = font(SANS, 12.5)
    right_w = f_right.getlength(right_label) / SS
    text_x = 928 - right_w
    d.ellipse((s(text_x - 17), s(64), s(text_x - 11), s(70)), fill=alpha_ink(EMBER))
    text(d, (text_x, 67), right_label, f_right, MUTE, anchor="lm")
    return layer


# ============================================================================
# MCP scene
# ============================================================================

MCP_STATIC = build_static("mcp server", "local stdio · free · unlimited")

MCP_CMD = [
    ("memnoth mcp add ", BRIGHT),
    ("--local ", STONE),
    ("--clients ", STONE),
    ("claude,cursor,codex,zed,opencode,vscode,gemini", EMBER_SOFT),
]

MCP_LEFT_X, MCP_LEFT_R = 68, 368
MCP_PANEL_X, MCP_PANEL_R = 428, 932
MCP_TOP, MCP_BOTTOM = 112, 418
MCP_CARD_TOPS = [112, 218, 324]
MCP_CARD_H = 94

MCP_HOSTS = [
    ("Claude Code", "claude"),
    ("Cursor", "cursor"),
    ("Codex", "codex"),
    ("Zed", "zed"),
    ("OpenCode", "opencode"),
    ("VS Code", "vscode"),
    ("Gemini", "gemini"),
]

MCP_CARDS = [
    {
        "name": "Claude Code",
        "logo": "claude",
        "q": "how long do sessions last?",
        "a": "30 min · corrected Sep 14",
        "rows": [0],
        "q_in": 2.50,
        "send": 2.94,
        "arrive": 3.14,
        "back": 3.46,
        "answer": 3.54,
        "synced": 3.68,
    },
    {
        "name": "Codex",
        "logo": "codex",
        "q": "why did it change?",
        "a": "PCI scope changed · team note agrees",
        "rows": [1, 3],
        "q_in": 3.82,
        "send": 4.26,
        "arrive": 4.46,
        "back": 4.78,
        "answer": 4.86,
        "synced": 5.00,
    },
    {
        "name": "OpenCode",
        "logo": "opencode",
        "q": "where is RETRY_CAP used?",
        "a": "src/retry.ts · 3 refs",
        "rows": [2],
        "q_in": 5.14,
        "send": 5.58,
        "arrive": 5.78,
        "back": 6.10,
        "answer": 6.18,
        "synced": 6.32,
    },
]
for _idx, _card in enumerate(MCP_CARDS):
    _card["x"] = MCP_LEFT_X
    _card["y"] = MCP_CARD_TOPS[_idx]
    _card["cy"] = _card["y"] + MCP_CARD_H / 2
    _curve = (
        (MCP_LEFT_R, _card["cy"]),
        (MCP_LEFT_R + 20, _card["cy"] - 4),
        (MCP_PANEL_X - 20, _card["cy"] + 4),
        (MCP_PANEL_X, _card["cy"]),
    )
    _card["curve"] = _curve

MCP_CONTEXT_ROWS = [
    ("vault", EMBER_SOFT, "sessions expire in 30 min", "auth · corrected Sep 14 · PCI scope changed"),
    ("history", STONE, "3 versions · 15 min → 30 min", "old value still answerable with asof"),
    ("graph", BLUE_SOFT, "RETRY_CAP → src/retry.ts", "3 refs · local code graph"),
    ("team", GREEN_SOFT, "platform note agrees with the change", "payments-api · 1 source"),
]

MCP_ROW_TOPS = [182, 222, 262, 302]
MCP_ROW_H = 40
MCP_MAIN_IN = (2.18, 2.46)
MCP_FINAL_SYNC = 6.46


def mcp_row_glow(t: float, row_index: int) -> float:
    glow = 0.0
    for card in MCP_CARDS:
        if row_index in card["rows"]:
            a = window(t, card["arrive"], card["arrive"] + 0.12)
            b = 1 - window(t, card["back"] + 0.04, card["back"] + 0.26)
            glow = max(glow, a * b)
    return glow


def mcp_curve_points(curve: tuple[tuple[float, float], tuple[float, float], tuple[float, float], tuple[float, float]]) -> list[tuple[float, float]]:
    return [bezier(*curve, i / 24) for i in range(25)]


def render_mcp_setup(t: float, alpha: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")
    f_cmd = font(MONO, 12.8)
    f_out = font(MONO, 12.0)

    cmd_start, cmd_end = 0.35, 1.50
    setup_out = window(t, 2.08, 2.34)
    dy = -6 * setup_out
    out_alpha = alpha * (1 - setup_out)
    if out_alpha <= 0.001:
        return layer

    # First line: the real registration command types in.
    if t >= cmd_start:
        p = clamp((t - cmd_start) / (cmd_end - cmd_start))
        baseline = 142.0
        total_chars = len("".join(v for v, _ in MCP_CMD))
        reveal = int(round(total_chars * p))
        text(d, (72, baseline + dy), "❯", f_cmd, EMBER, out_alpha)
        end_x = segmented_text(d, 96, baseline + dy, MCP_CMD, f_cmd, reveal=reveal, alpha=out_alpha)
        if p >= 1:
            blink_on = ((t - cmd_end) * 2.1) % 1 < 0.58
            c_alpha = 1.0 if (t < cmd_end + 0.2 or blink_on) else 0.22
        else:
            c_alpha = 1.0
        d.rounded_rectangle(
            (s(end_x + 3), s(baseline + dy - 16), s(end_x + 5.2), s(baseline + dy + 4)),
            radius=s(1),
            fill=alpha_ink(EMBER, c_alpha * out_alpha),
        )

    # Second line: one local server is now registered for every supported host.
    out_a = window(t, 1.56, 1.78) * out_alpha
    if out_a > 0.001:
        oy = 5 * (1 - ease_out((t - 1.56) / 0.24))
        baseline = 180.0
        check(d, 74, baseline + oy, out_a)
        text(d, (96, baseline + oy), "local MCP registered", f_out, BRIGHT, out_a)
        x_meta = 96 + f_out.getlength("local MCP registered") / SS + 12
        text(d, (x_meta, baseline + oy), "7 agents · free · unlimited", f_out, MUTE, out_a)

    return layer


def render_mcp_main(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")

    f_name = font(SANS_BOLD, 11.8)
    f_status = font(MONO, 9.6)
    f_query = font(MONO, 10.8)
    f_answer = font(MONO, 11.0)
    f_title = font(SANS_BOLD, 15.8)
    f_sub = font(MONO, 10.6)
    f_src = font(MONO, 10.2)
    f_row = font(MONO, 11.3)
    f_subrow = font(MONO, 9.7)
    f_small = font(MONO, 9.6)
    f_cap = font(MONO, 10.6)

    # --- connector lines and active port nodes ---
    for card in MCP_CARDS:
        active = window(t, card["q_in"], card["q_in"] + 0.14) * (
            1 - window(t, card["synced"] + 0.12, card["synced"] + 0.42)
        )
        col = blend(HAIRLINE, EMBER_DEEP, 0.42 + 0.5 * active)
        draw_curve(d, mcp_curve_points(card["curve"]), col, 1.35, 0.62 + 0.3 * active)
        # Port dot on the shared panel edge.
        pr = 3.0 + 1.0 * active
        d.ellipse(
            (s(MCP_PANEL_X - pr), s(card["cy"] - pr), s(MCP_PANEL_X + pr), s(card["cy"] + pr)),
            fill=alpha_ink(blend(TRACK, EMBER_SOFT, active), 0.95),
        )

    # --- shared context panel ---
    any_glow = max(mcp_row_glow(t, i) for i in range(len(MCP_CONTEXT_ROWS)))
    edge = blend(CARD_EDGE, PILL_EDGE, 0.22 + 0.35 * any_glow)
    rounded(
        d,
        (MCP_PANEL_X, MCP_TOP, MCP_PANEL_R, MCP_BOTTOM),
        18,
        fill=(20, 17, 15),
        outline=edge,
        width=1.15,
    )
    hline(d, MCP_PANEL_X + 22, MCP_PANEL_R - 22, MCP_TOP + 1, BRIGHT, width=1.0, alpha=0.06)

    # Panel identity.
    paste_logo(layer, MCP_PANEL_X + 30, MCP_TOP + 24, 23)
    text(d, (MCP_PANEL_X + 48, MCP_TOP + 29), "memnoth MCP", f_title, BRIGHT)
    # Local indicator on the right.
    local_label = "local"
    local_w = f_status.getlength(local_label) / SS
    lx = MCP_PANEL_R - 22 - local_w
    d.ellipse((s(lx - 11), s(MCP_TOP + 21.5), s(lx - 5.5), s(MCP_TOP + 27)), fill=alpha_ink(EMBER, 0.95))
    text(d, (lx, MCP_TOP + 29), local_label, f_status, MUTE)
    text(d, (MCP_PANEL_X + 24, MCP_TOP + 48), "local stdio server · free · unlimited", f_sub, MUTE)
    hline(d, MCP_PANEL_X + 24, MCP_PANEL_R - 24, MCP_TOP + 62, HAIRLINE, width=1.0, alpha=0.95)

    # Shared context rows: vault, history, graph, team.
    for i, (tag, tag_col, main, sub) in enumerate(MCP_CONTEXT_ROWS):
        top = MCP_ROW_TOPS[i]
        glow = mcp_row_glow(t, i)
        if glow > 0.001:
            rounded(
                d,
                (MCP_PANEL_X + 12, top + 1, MCP_PANEL_R - 12, top + MCP_ROW_H - 1),
                8,
                fill=(35, 26, 21),
                outline=PILL_EDGE,
                width=1.0,
                alpha=glow * 0.9,
            )
            rounded(
                d,
                (MCP_PANEL_X + 12, top + 6, MCP_PANEL_X + 15.5, top + MCP_ROW_H - 6),
                1.8,
                fill=EMBER,
                alpha=glow * 0.95,
            )
        tag_x = MCP_PANEL_X + 24
        main_x = MCP_PANEL_X + 102
        row_tag_col = blend(tag_col, BRIGHT, glow * 0.25)
        text(d, (tag_x, top + 18), tag, f_src, row_tag_col, 0.88 + 0.12 * glow)
        main_col = blend(TEXT, BRIGHT, glow * 0.8)
        text(d, (main_x, top + 18), main, f_row, main_col, 0.92)
        text(d, (main_x, top + 34), sub, f_subrow, MUTE, 0.9)
        if i < len(MCP_CONTEXT_ROWS) - 1:
            hline(d, MCP_PANEL_X + 24, MCP_PANEL_R - 24, top + MCP_ROW_H, HAIRLINE, width=1.0, alpha=0.55)

    # Supported hosts strip.
    text(d, (MCP_PANEL_X + 24, 358), "connects to any coding agent", f_small, MUTE, 0.92)
    slot = (MCP_PANEL_R - 24 - (MCP_PANEL_X + 24)) / len(MCP_HOSTS)
    for k, (_, logo_name) in enumerate(MCP_HOSTS):
        cx = MCP_PANEL_X + 24 + slot * (k + 0.5)
        paste_host_logo(layer, logo_name, cx, 379, 21, 21)
    center_text(d, (MCP_PANEL_X + MCP_PANEL_R) / 2, 407, "local knowledge · fast local reads · no cloud", f_small, MUTE, 0.86)

    # --- agent conversation cards ---
    for card in MCP_CARDS:
        x = card["x"]
        y = card["y"]
        cy = card["cy"]
        active = window(t, card["q_in"], card["q_in"] + 0.14) * (
            1 - window(t, card["synced"] + 0.12, card["synced"] + 0.42)
        )
        done = window(t, card["synced"], card["synced"] + 0.18)
        outline = blend(HAIRLINE, PILL_EDGE, 0.22 + 0.55 * active)
        outline = blend(outline, BORDER, 0.25 * done)
        fill = blend(SURFACE, (31, 24, 20), 0.65 * active)
        rounded(d, (x, y, MCP_LEFT_R, y + MCP_CARD_H), 12, fill=fill, outline=outline, width=1.05 + 0.25 * active)
        # Active edge bar on the side nearest the server.
        if active > 0.01 or done > 0.01:
            bar_col = GREEN_SOFT if done > 0.6 else EMBER
            rounded(
                d,
                (MCP_LEFT_R - 4, y + 15, MCP_LEFT_R - 1.5, y + MCP_CARD_H - 15),
                1.2,
                fill=bar_col,
                alpha=max(active, done * 0.65) * 0.92,
            )

        # Agent identity and connection status.
        paste_host_logo(layer, card["logo"], x + 24, y + 23, 21, 21)
        text(d, (x + 42, y + 27), card["name"], f_name, BRIGHT, 0.95)

        synced_a = window(t, card["synced"], card["synced"] + 0.16)
        status_label = "synced" if synced_a > 0.2 else "connected"
        status_w = f_status.getlength(status_label) / SS
        st_x = MCP_LEFT_R - 14 - status_w
        if status_label == "synced":
            check_centered(d, st_x - 10, y + 22.5, synced_a, GREEN, 0.8)
            text(d, (st_x, y + 26), "synced", f_status, GREEN_SOFT, synced_a)
        else:
            dot_col = blend(GREEN, EMBER_SOFT, active * 0.7)
            dot_r = 2.2 + 0.6 * active
            d.ellipse(
                (s(st_x - 10 - dot_r), s(y + 20.5 - dot_r), s(st_x - 10 + dot_r), s(y + 20.5 + dot_r)),
                fill=alpha_ink(dot_col, 0.85 + 0.15 * active),
            )
            text(d, (st_x, y + 26), "connected", f_status, MUTE, 1 - 0.2 * active)

        # Agent question.
        qa = window(t, card["q_in"], card["q_in"] + 0.20)
        if qa > 0.001:
            qdy = 3 * (1 - ease_out((t - card["q_in"]) / 0.22))
            text(d, (x + 16, y + 52 + qdy), "›", f_query, EMBER, qa * 0.95)
            text(d, (x + 32, y + 52 + qdy), card["q"], f_query, BRIGHT, qa * 0.94)

        # Reading state, then the shared answer.
        lookup_a = window(t, card["send"] + 0.06, card["send"] + 0.18) * (
            1 - window(t, card["answer"] - 0.08, card["answer"])
        )
        if lookup_a > 0.001:
            for k in range(3):
                bounce = 0.5 + 0.5 * math.sin((t - card["send"]) * 10.0 - k * 0.9)
                dx = x + 22 + k * 11
                dy = y + 74 - 2.2 * bounce
                d.ellipse((s(dx - 2.2), s(dy - 2.2), s(dx + 2.2), s(dy + 2.2)), fill=alpha_ink(EMBER_SOFT, lookup_a * (0.5 + 0.5 * bounce)))
            text(d, (x + 58, y + 77), "reading shared context", f_small, MUTE, lookup_a * 0.9)

        ans_a = window(t, card["answer"], card["answer"] + 0.20)
        if ans_a > 0.001:
            ady = 3 * (1 - ease_out((t - card["answer"]) / 0.22))
            check(d, x + 18, y + 74 + ady, ans_a * 0.95, GREEN)
            text(d, (x + 34, y + 77 + ady), card["a"], f_answer, BRIGHT, ans_a * 0.95)

    # --- moving pulses: question out, answer back ---
    for card in MCP_CARDS:
        send = card["send"]
        travel = 0.20
        if send <= t <= send + travel + 0.07:
            u = smooth((t - send) / travel)
            fade = 1 - window(t, send + travel, send + travel + 0.07)
            draw_pulse(d, card["curve"], u, fade, EMBER, 2.8)
        back = card["back"]
        btravel = 0.18
        if back <= t <= back + btravel + 0.07:
            u = 1 - smooth((t - back) / btravel)
            fade = 1 - window(t, back + btravel, back + btravel + 0.07)
            draw_pulse(d, card["curve"], u, fade, GREEN_SOFT, 2.7)

    # --- final shared-context caption ---
    cap_a = window(t, MCP_FINAL_SYNC, MCP_FINAL_SYNC + 0.30)
    if cap_a > 0.001:
        center_text(d, W / 2, 440, "one local MCP server · one shared context · every agent in sync", f_cap, STONE, cap_a * 0.95)

    return layer


def render_mcp_scene(t: float) -> Image.Image:
    layer = new_layer()
    setup_out = window(t, 2.08, 2.34)
    if t < 2.36:
        setup = render_mcp_setup(t, 1.0)
        if setup_out > 0.001:
            setup = apply_layer_alpha(setup, 1 - setup_out)
        layer.alpha_composite(setup, (0, s(-6 * setup_out)))
    main_a = window(t, *MCP_MAIN_IN)
    if main_a > 0.001:
        main_layer = render_mcp_main(t)
        if main_a < 0.999:
            main_layer = apply_layer_alpha(main_layer, main_a)
        layer.alpha_composite(
            main_layer,
            (0, s(8 * (1 - ease_out((t - MCP_MAIN_IN[0]) / (MCP_MAIN_IN[1] - MCP_MAIN_IN[0]))))),
        )
    return layer


def render_mcp_frame(t: float) -> Image.Image:
    scene = MCP_STATIC.copy()
    scene.alpha_composite(render_mcp_scene(t))
    intro = window(t, 0.0, 0.45)
    outro = 1 - window(t, 9.40, 9.86)
    scene_alpha = min(intro, outro)
    y_off = 8 * (1 - ease_out(clamp(t / 0.5))) + 4 * smooth((t - 9.40) / 0.46)
    scene = apply_layer_alpha(scene, scene_alpha)
    canvas = Image.new("RGBA", (W * SS, H * SS), alpha_ink(BG))
    canvas.alpha_composite(scene, (0, s(y_off)))
    return canvas.convert("RGB").resize((W, H), Image.Resampling.LANCZOS)


# ============================================================================
# Teams scene
# ============================================================================

TEAMS_STATIC = build_static("teams", "encrypted sync", with_panels=True)

TEAMS_CX = 761.0
LEFT_PANEL_INNER_X = 94.0

CMD_TEAM = [
    ("memnoth teams create ", BRIGHT),
    ("platform", EMBER_SOFT),
]
CMD_GRANT_L1 = [
    ("memnoth projects access grant prj_1 ", BRIGHT),
    ("\\", MUTE),
]
CMD_GRANT_L2 = [
    ("    --team ", STONE),
    ("team_1 ", TEXT),
    ("--level ", STONE),
    ("developer", EMBER_SOFT),
]
CMD_SEARCH_L1 = [
    ("memnoth team-context-search ", BRIGHT),
    ('"retry policy" ', EMBER_SOFT),
    ("\\", MUTE),
]
CMD_SEARCH_L2 = [
    ("    --row repo-api=", STONE),
    ('"exponential backoff" ', EMBER_SOFT),
    ("\\", MUTE),
]
CMD_SEARCH_L3 = [
    ("    --row repo-web=", STONE),
    ('"exponential backoff"', EMBER_SOFT),
]
CMD_AUDIT = [
    ("memnoth teams audit ", BRIGHT),
    ("--range ", STONE),
    ("7d", EMBER_SOFT),
]

TEAM_AVATARS = [
    ("M", (64, 47, 38), EMBER_SOFT),
    ("D", (80, 49, 33), BRIGHT),
    ("N", (49, 45, 43), STONE),
]

REPO_CARDS = [
    ("repo-api", 608.0, 680.5),
    ("repo-web", 769.0, 841.5),
]
REPO_TOP, REPO_BOTTOM = 326, 378
BRANCH_Y = 314
PROJECT_BOTTOM = 304


def render_teams_right(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")

    f_org = font(SANS_BOLD, 12.2)
    f_org_small = font(MONO, 10.0)
    f_card_title = font(SANS_BOLD, 14.5)
    f_card_sub = font(MONO, 10.3)
    f_badge = font(MONO, 10.2)
    f_repo = font(MONO, 11.7)
    f_repo_meta = font(MONO, 10.0)
    f_avatar = font(MONO, 9.6)

    # Org pill.
    org_a = window(t, 0.36, 0.68)
    if org_a > 0.001:
        dy = 5 * (1 - ease_out((t - 0.36) / 0.32))
        y0 = 124 + dy
        rounded(d, (TEAMS_CX - 62, y0, TEAMS_CX + 62, y0 + 26), 13, fill=SURFACE_2, outline=BORDER, width=1.0, alpha=org_a)
        # Center "Acme  ·  org" as two styles.
        w_main = f_org.getlength("Acme") / SS
        w_sep = f_org_small.getlength("  ·  org") / SS
        total = w_main + w_sep
        sx = TEAMS_CX - total / 2
        text(d, (sx, y0 + 17.5), "Acme", f_org, BRIGHT, org_a)
        text(d, (sx + w_main, y0 + 17.5), "  ·  org", f_org_small, MUTE, org_a)

    # Connector org -> team.
    org_team_a = window(t, 0.62, 0.86)
    if org_team_a > 0.001:
        vline(d, TEAMS_CX, 150, 164, blend(TRACK, BORDER, 0.3), width=1.2, alpha=org_team_a)

    # Team card.
    team_a = window(t, 0.86, 1.18)
    if team_a > 0.001:
        dy = 6 * (1 - ease_out((t - 0.86) / 0.34))
        x0, y0, x1, y1 = 608, 164 + dy, 914, 218 + dy
        rounded(d, (x0, y0, x1, y1), 12, fill=CARD, outline=CARD_EDGE, width=1.1, alpha=team_a)
        text(d, (624, 187 + dy), "platform", f_card_title, BRIGHT, team_a)
        text(d, (624, 203.5 + dy), "team workspace", f_card_sub, MUTE, team_a)

        # Avatars pop in one by one.
        for k, (initial, fill_c, ink_c) in enumerate(TEAM_AVATARS):
            av_t = 1.02 + k * 0.13
            av = window(t, av_t, av_t + 0.26)
            if av <= 0.001:
                continue
            r = 11.0 * ease_out(av)
            cx = 860 + k * 17
            cy = 191 + dy
            d.ellipse(
                (s(cx - r), s(cy - r), s(cx + r), s(cy + r)),
                fill=alpha_ink(fill_c, av * team_a),
                outline=alpha_ink(BORDER, av * team_a),
                width=max(1, s(1.0)),
            )
            if av > 0.55:
                text(d, (cx, cy + 3.5), initial, f_avatar, ink_c, team_a * window(av, 0.55, 1.0), anchor="ms")

    # Connector team -> project with grant badge.
    grant_time = 2.48
    grant_draw = ease_out(clamp((t - 1.96) / 0.40))
    grant_a = window(t, grant_time - 0.38, grant_time - 0.10)
    if grant_draw > 0:
        col = blend(TRACK, EMBER_DEEP, 0.25 + 0.55 * grant_a)
        vline(d, TEAMS_CX, 218, 218 + 32 * grant_draw, col, width=1.2, alpha=0.85)
        if grant_draw >= 1:
            d.line(
                [(s(TEAMS_CX - 4), s(246)), (s(TEAMS_CX), s(250)), (s(TEAMS_CX + 4), s(246))],
                fill=alpha_ink(col, 0.95),
                width=s(1.4),
                joint="curve",
            )
    if grant_a > 0.001:
        dy = 4 * (1 - ease_out((t - (grant_time - 0.38)) / 0.28))
        pill_w = f_badge.getlength("developer") / SS + 24
        rounded(
            d,
            (TEAMS_CX - pill_w / 2, 224 + dy, TEAMS_CX + pill_w / 2, 244 + dy),
            10,
            fill=PILL_DARK,
            outline=PILL_EDGE,
            width=1.0,
            alpha=grant_a,
        )
        center_text(d, TEAMS_CX, 238.5 + dy, "developer", f_badge, EMBER_SOFT, grant_a)
        # pulse from team to project
        if grant_time <= t <= grant_time + 0.36:
            p = smooth((t - grant_time) / 0.36)
            y = 218 + 34 * p
            d.ellipse((s(TEAMS_CX - 8), s(y - 8), s(TEAMS_CX + 8), s(y + 8)), fill=alpha_ink(EMBER, 0.20))
            d.ellipse((s(TEAMS_CX - 3), s(y - 3), s(TEAMS_CX + 3), s(y + 3)), fill=alpha_ink(EMBER_SOFT, 1.0))

    # Project card.
    proj_a = window(t, 1.72, 2.04)
    if proj_a > 0.001:
        dy = 6 * (1 - ease_out((t - 1.72) / 0.34))
        grant_flash = max(0.0, 1 - abs(t - (grant_time + 0.36)) / 0.32)
        grant_flash = smooth(grant_flash) if grant_flash > 0 else 0.0
        x0, y0, x1, y1 = 608, 250 + dy, 914, 304 + dy
        outline = blend(CARD_EDGE, PILL_EDGE, 0.70 * grant_flash)
        rounded(d, (x0, y0, x1, y1), 12, fill=CARD, outline=outline, width=1.1 + 0.3 * grant_flash, alpha=proj_a)
        text(d, (624, 274 + dy), "payments", f_card_title, BRIGHT, proj_a)
        text(d, (624, 290.5 + dy), "restricted project", f_card_sub, MUTE, proj_a)
        draw_lock(d, 890, 278 + dy, 15, blend(STONE, EMBER_SOFT, 0.35 * grant_flash), proj_a)

    # Branch lines and repo cards.
    repos_a = window(t, 3.30, 3.62)
    query_send = 4.42
    q_travel = 0.30
    if repos_a > 0.001:
        branch_col = blend(TRACK, BORDER, 0.35)
        branch_alpha = 0.8 * repos_a
        vline(d, TEAMS_CX, PROJECT_BOTTOM, BRANCH_Y, branch_col, width=1.2, alpha=branch_alpha)
        hline(d, 680.5, 841.5, BRANCH_Y, branch_col, width=1.2, alpha=branch_alpha)
        for _, _, cx in REPO_CARDS:
            vline(d, cx, BRANCH_Y, REPO_TOP, branch_col, width=1.2, alpha=branch_alpha)

        # Brighten branch and show pulses only while the query travels.
        q_prog = clamp((t - query_send) / q_travel)
        q_active = 0.0
        if query_send <= t <= query_send + q_travel + 0.35:
            q_active = math.sin(math.pi * clamp((t - query_send) / (q_travel + 0.35)))
        if q_active > 0.01:
            vline(d, TEAMS_CX, PROJECT_BOTTOM, BRANCH_Y, EMBER, width=1.4, alpha=0.75 * q_active)
            hline(d, 680.5, 841.5, BRANCH_Y, EMBER, width=1.4, alpha=0.75 * q_active)
        if query_send <= t <= query_send + q_travel:
            for target in (680.5, 841.5):
                if q_prog <= 0.5:
                    u = smooth(q_prog * 2)
                    px, py = TEAMS_CX, lerp(PROJECT_BOTTOM, BRANCH_Y, u)
                else:
                    u = smooth((q_prog - 0.5) * 2)
                    px, py = lerp(TEAMS_CX, target, u), BRANCH_Y
                d.ellipse((s(px - 7), s(py - 7), s(px + 7), s(py + 7)), fill=alpha_ink(EMBER, 0.18 * (1 - 0.5 * q_prog)))
                d.ellipse((s(px - 2.8), s(py - 2.8), s(px + 2.8), s(py + 2.8)), fill=alpha_ink(EMBER_SOFT, 1.0))

        for i, (name, rx, rcx) in enumerate(REPO_CARDS):
            ra = window(t, 3.30 + i * 0.08, 3.60 + i * 0.08)
            if ra <= 0.001:
                continue
            rdy = 6 * (1 - ease_out((t - (3.30 + i * 0.08)) / 0.34))
            y0 = REPO_TOP + rdy
            y1 = REPO_BOTTOM + rdy
            arrival_t = query_send + q_travel + 0.02
            flash = max(0.0, 1 - abs(t - arrival_t) / 0.30)
            flash = smooth(flash) if flash > 0 else 0.0
            cited = window(t, arrival_t, arrival_t + 0.20)
            outline = blend(CARD_EDGE, PILL_EDGE, 0.55 * flash + 0.12 * cited)
            fill = blend(CARD, (27, 21, 18), 0.55 * flash)
            rounded(d, (rx, y0, rx + 145, y1), 10, fill=fill, outline=outline, width=1.05 + 0.25 * flash, alpha=ra)
            text(d, (rx + 12, y0 + 21), name, f_repo, BRIGHT if cited > 0.2 else TEXT, ra)
            meta_x = rx + 12
            text(d, (meta_x, y0 + 39), "in scope", f_repo_meta, MUTE, ra * (1 - cited))
            if cited > 0.001:
                check_centered(d, meta_x + 5, y0 + 35, ra * cited, GREEN, 0.80)
                text(d, (meta_x + 18, y0 + 39), "cited · 1 receipt", f_repo_meta, STONE, ra * cited)

    # Bottom trust badges.
    badges_a = window(t, 6.82, 7.16)
    if badges_a > 0.001:
        dy = 6 * (1 - ease_out((t - 6.82) / 0.34))
        specs = [("audit on", 88, 6.82), ("encrypted sync", 142, 6.98)]
        widths = [w for _, w, _ in specs]
        gap = 10
        total = sum(widths) + gap
        x = TEAMS_CX - total / 2
        for (label, w, bt) in specs:
            ba = window(t, bt, bt + 0.26)
            if ba > 0.001:
                bdy = dy + 4 * (1 - ease_out((t - bt) / 0.28))
                rounded(
                    d,
                    (x, 392 + bdy, x + w, 418 + bdy),
                    13,
                    fill=SURFACE_2,
                    outline=blend(BORDER, PILL_EDGE, 0.45 * ba),
                    width=1.05,
                    alpha=ba,
                )
                check_centered(d, x + 15, 405 + bdy, ba, GREEN, 0.85)
                text(d, (x + 26, 409 + bdy), label, f_badge, STONE if label == "audit on" else EMBER_SOFT, ba)
            x += w + gap

    return layer


def render_teams_left_phase1(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")
    f_cmd = font(MONO, 12.8)
    f_out = font(MONO, 11.8)
    f_lbl = font(MONO, 11.0)

    # Command 1: create team.
    c1s, c1e = 0.50, 1.02
    p1 = clamp((t - c1s) / (c1e - c1s))
    if t >= c1s:
        base = 148
        text(d, (LEFT_PANEL_INNER_X, base), "❯", f_cmd, EMBER)
        total = len("".join(v for v, _ in CMD_TEAM))
        ex = segmented_text(d, LEFT_PANEL_INNER_X + 22, base, CMD_TEAM, f_cmd, reveal=int(round(total * p1)))
        c_alpha = 1.0
        if p1 >= 1:
            c_alpha = 1.0 if ((t - c1e) < 0.2 or ((t - c1e) * 2.1) % 1 < 0.58) else 0.22
        d.rounded_rectangle(
            (s(ex + 3), s(base - 15), s(ex + 5.2), s(base + 4)),
            radius=s(1),
            fill=alpha_ink(EMBER, c_alpha),
        )

    o1 = window(t, 1.12, 1.36)
    if o1 > 0:
        dy = 4 * (1 - ease_out((t - 1.12) / 0.26))
        check(d, LEFT_PANEL_INNER_X + 2, 174 + dy, o1)
        text(d, (LEFT_PANEL_INNER_X + 24, 174 + dy), "team created", f_out, BRIGHT, o1)
        xm = LEFT_PANEL_INNER_X + 24 + f_out.getlength("team created") / SS + 12
        text(d, (xm, 174 + dy), "platform", f_out, MUTE, o1)

    # Command 2: restricted project grant, wrapped on two lines.
    c2s, c2e = 1.44, 2.38
    p2 = clamp((t - c2s) / (c2e - c2s))
    if t >= c2s:
        len1 = len("".join(v for v, _ in CMD_GRANT_L1))
        len2 = len("".join(v for v, _ in CMD_GRANT_L2))
        total = len1 + len2
        r = int(round(total * p2))
        text(d, (LEFT_PANEL_INNER_X, 220), "❯", f_cmd, EMBER)
        ex = LEFT_PANEL_INNER_X + 22
        if r > 0:
            ex = segmented_text(d, LEFT_PANEL_INNER_X + 22, 220, CMD_GRANT_L1, f_cmd, reveal=min(r, len1))
        if r > len1:
            ex = segmented_text(d, LEFT_PANEL_INNER_X + 22, 244, CMD_GRANT_L2, f_cmd, reveal=r - len1)
        cy = 244 if r > len1 else 220
        cx = ex if r > 0 else LEFT_PANEL_INNER_X + 22
        c_alpha = 1.0
        if p2 >= 1:
            c_alpha = 1.0 if ((t - c2e) < 0.15 or ((t - c2e) * 2.1) % 1 < 0.58) else 0.22
        d.rounded_rectangle(
            (s(cx + 3), s(cy - 15), s(cx + 5.2), s(cy + 4)),
            radius=s(1),
            fill=alpha_ink(EMBER, c_alpha),
        )

    o2 = window(t, 2.48, 2.74)
    if o2 > 0:
        dy = 4 * (1 - ease_out((t - 2.48) / 0.26))
        check(d, LEFT_PANEL_INNER_X + 2, 278 + dy, o2)
        text(d, (LEFT_PANEL_INNER_X + 24, 278 + dy), "developer access", f_out, BRIGHT, o2)
        xm = LEFT_PANEL_INNER_X + 24 + f_out.getlength("developer access") / SS + 12
        text(d, (xm, 278 + dy), "platform → payments", f_out, MUTE, o2)

    return layer


def render_teams_left_phase2(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")
    f_cmd = font(MONO, 12.3)
    f_out = font(MONO, 11.8)
    f_lbl = font(MONO, 11.0)

    c3s, c3e = 3.36, 4.36
    p = clamp((t - c3s) / (c3e - c3s))
    if t >= c3s:
        lines = [CMD_SEARCH_L1, CMD_SEARCH_L2, CMD_SEARCH_L3]
        lens = [len("".join(v for v, _ in row)) for row in lines]
        total = sum(lens)
        r = int(round(total * p))
        text(d, (LEFT_PANEL_INNER_X, 148), "❯", f_cmd, EMBER)
        cursors = [148, 172, 196]
        remaining = r
        ex = LEFT_PANEL_INNER_X + 22
        cy = 148
        for i, row in enumerate(lines):
            if remaining <= 0:
                break
            used = min(remaining, lens[i])
            ex = segmented_text(d, LEFT_PANEL_INNER_X + 22, cursors[i], row, f_cmd, reveal=used)
            cy = cursors[i]
            remaining -= used
        if r > 0:
            d.rounded_rectangle(
                (s(ex + 3), s(cy - 15), s(ex + 5.2), s(cy + 4)),
                radius=s(1),
                fill=alpha_ink(EMBER, 1.0),
            )
        elif p <= 0:
            d.rounded_rectangle(
                (s(LEFT_PANEL_INNER_X + 25), s(133), s(LEFT_PANEL_INNER_X + 27.2), s(152)),
                radius=s(1),
                fill=alpha_ink(EMBER, 1.0),
            )

    o1 = window(t, 4.62, 4.86)
    if o1 > 0:
        dy = 4 * (1 - ease_out((t - 4.62) / 0.26))
        check(d, LEFT_PANEL_INNER_X + 2, 230 + dy, o1)
        text(d, (LEFT_PANEL_INNER_X + 24, 230 + dy), "repo-api", f_out, BRIGHT, o1)
        xm = LEFT_PANEL_INNER_X + 24 + f_out.getlength("repo-api") / SS + 12
        text(d, (xm, 230 + dy), "cited · exponential backoff", f_out, EMBER_SOFT, o1)

    o2 = window(t, 4.80, 5.04)
    if o2 > 0:
        dy = 4 * (1 - ease_out((t - 4.80) / 0.26))
        check(d, LEFT_PANEL_INNER_X + 2, 256 + dy, o2)
        text(d, (LEFT_PANEL_INNER_X + 24, 256 + dy), "repo-web", f_out, BRIGHT, o2)
        xm = LEFT_PANEL_INNER_X + 24 + f_out.getlength("repo-web") / SS + 12
        text(d, (xm, 256 + dy), "cited · exponential backoff", f_out, EMBER_SOFT, o2)

    o3 = window(t, 5.02, 5.28)
    if o3 > 0:
        dy = 4 * (1 - ease_out((t - 5.02) / 0.26))
        d.ellipse(
            (s(LEFT_PANEL_INNER_X + 6), s(284 + dy - 2), s(LEFT_PANEL_INNER_X + 10), s(284 + dy + 2)),
            fill=alpha_ink(EMBER, o3),
        )
        text(d, (LEFT_PANEL_INNER_X + 24, 288 + dy), "2 repos in scope · 2 receipts kept", f_lbl, MUTE, o3)

    return layer


def render_teams_left_phase3(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")
    f_cmd = font(MONO, 12.8)
    f_out = font(MONO, 11.8)

    c4s, c4e = 6.28, 6.74
    p = clamp((t - c4s) / (c4e - c4s))
    if t >= c4s:
        base = 148
        text(d, (LEFT_PANEL_INNER_X, base), "❯", f_cmd, EMBER)
        total = len("".join(v for v, _ in CMD_AUDIT))
        ex = segmented_text(d, LEFT_PANEL_INNER_X + 22, base, CMD_AUDIT, f_cmd, reveal=int(round(total * p)))
        c_alpha = 1.0
        if p >= 1:
            c_alpha = 1.0 if ((t - c4e) < 0.15 or ((t - c4e) * 2.1) % 1 < 0.58) else 0.22
        d.rounded_rectangle(
            (s(ex + 3), s(base - 15), s(ex + 5.2), s(base + 4)),
            radius=s(1),
            fill=alpha_ink(EMBER, c_alpha),
        )

    rows = [
        (6.84, "access granted", "platform → payments"),
        (7.04, "context search", "repo-api, repo-web"),
        (7.24, "audit ready", "7d window · entries kept"),
    ]
    for start, label, meta in rows:
        a = window(t, start, start + 0.24)
        if a <= 0:
            continue
        dy = 4 * (1 - ease_out((t - start) / 0.26))
        baseline = 180 + rows.index((start, label, meta)) * 26 + dy
        check(d, LEFT_PANEL_INNER_X + 2, baseline, a)
        text(d, (LEFT_PANEL_INNER_X + 24, baseline), label, f_out, BRIGHT, a)
        xm = LEFT_PANEL_INNER_X + 24 + f_out.getlength(label) / SS + 12
        text(d, (xm, baseline), meta, f_out, MUTE, a)

    tag_a = window(t, 7.56, 7.94)
    if tag_a > 0.001:
        dy = 5 * (1 - ease_out((t - 7.56) / 0.34))
        # Quiet divider above the closing line.
        hline(d, LEFT_PANEL_INNER_X, 544, 366 + dy, HAIRLINE, width=1.0, alpha=tag_a)
        d.ellipse((s(LEFT_PANEL_INNER_X + 2), s(387 + dy - 2.5), s(LEFT_PANEL_INNER_X + 7), s(387 + dy + 2.5)), fill=alpha_ink(EMBER, tag_a))
        text(d, (LEFT_PANEL_INNER_X + 18, 393 + dy), "Shared context. Clear access. Full history.", font(SANS, 15.0), BRIGHT, tag_a)

    return layer


def render_teams_scene(t: float) -> Image.Image:
    layer = new_layer()
    layer.alpha_composite(render_teams_right(t))

    p1 = window(t, 0.42, 0.62) * (1 - window(t, 3.02, 3.22))
    p2 = window(t, 3.20, 3.40) * (1 - window(t, 5.98, 6.16))
    p3 = window(t, 6.14, 6.34)

    for a, fn, slide in ((p1, render_teams_left_phase1, 0), (p2, render_teams_left_phase2, 0), (p3, render_teams_left_phase3, 0)):
        if a <= 0.001:
            continue
        content = fn(t)
        content = apply_layer_alpha(content, a * window(t, 0.45, 0.65) if fn is render_teams_left_phase1 else a)
        layer.alpha_composite(content, (0, s(slide)))

    return layer


def render_teams_frame(t: float) -> Image.Image:
    scene = TEAMS_STATIC.copy()
    scene.alpha_composite(render_teams_scene(t))
    intro = window(t, 0.0, 0.45)
    outro = 1 - window(t, 9.05, 9.48)
    scene_alpha = min(intro, outro)
    y_off = 8 * (1 - ease_out(clamp(t / 0.5))) + 4 * smooth((t - 9.05) / 0.43)
    scene = apply_layer_alpha(scene, scene_alpha)
    canvas = Image.new("RGBA", (W * SS, H * SS), alpha_ink(BG))
    canvas.alpha_composite(scene, (0, s(y_off)))
    return canvas.convert("RGB").resize((W, H), Image.Resampling.LANCZOS)


def build_palette(frames: list[Image.Image]) -> Image.Image:
    thumb_w, thumb_h = 500, 250
    cols = 5
    rows = math.ceil(len(frames) / cols)
    montage = Image.new("RGB", (cols * thumb_w, rows * thumb_h), BG)
    for i, frame in enumerate(frames):
        thumb = frame.resize((thumb_w, thumb_h), Image.Resampling.LANCZOS)
        montage.paste(thumb, ((i % cols) * thumb_w, (i // cols) * thumb_h))
    return montage.quantize(colors=256, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE)


def generate_gif(
    name: str,
    out_path: Path,
    render_frame,
    duration: float,
    sample_times: list[float],
    preview_dir: Path | None,
) -> None:
    frame_count = int(round(duration * FPS))
    times = [i / FPS for i in range(frame_count)]

    samples = [render_frame(t) for t in sample_times]
    if preview_dir:
        preview_dir.mkdir(parents=True, exist_ok=True)
        for i, (sample_t, frame) in enumerate(zip(sample_times, samples)):
            frame.save(preview_dir / f"{name}-sample-{i:02d}-{sample_t:.2f}s.png")
    palette = build_palette(samples)

    gif_frames: list[Image.Image] = []
    for t in times:
        frame = render_frame(t)
        gif_frames.append(frame.quantize(palette=palette, dither=Image.Dither.NONE))

    out_path.parent.mkdir(parents=True, exist_ok=True)
    gif_frames[0].save(
        out_path,
        save_all=True,
        append_images=gif_frames[1:],
        duration=int(round(1000 / FPS)),
        loop=0,
        optimize=True,
    )
    print(f"wrote {out_path.relative_to(ROOT)}: {W}x{H}, {len(gif_frames)} frames, {out_path.stat().st_size / 1024:.1f} KiB")


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--only", choices=("mcp", "teams"), default=None)
    parser.add_argument("--preview-dir", type=Path, default=None)
    args = parser.parse_args()

    if args.only in (None, "mcp"):
        generate_gif(
            "mcp",
            MCP_OUT,
            render_mcp_frame,
            MCP_DURATION,
            [0.2, 0.9, 1.4, 1.8, 2.3, 2.7, 3.0, 3.3, 3.8, 4.2, 4.55, 4.9, 5.4, 5.8, 6.15, 6.5, 7.5, 8.8, 9.6],
            args.preview_dir,
        )
    if args.only in (None, "teams"):
        generate_gif(
            "teams",
            TEAMS_OUT,
            render_teams_frame,
            TEAMS_DURATION,
            [0.2, 0.8, 1.25, 1.9, 2.55, 2.95, 3.55, 4.2, 4.75, 5.1, 5.6, 6.15, 6.65, 7.1, 7.5, 8.0, 8.6],
            args.preview_dir,
        )


if __name__ == "__main__":
    main()
