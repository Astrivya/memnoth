#!/usr/bin/env python3
"""Render the Memnoth README hero GIF (a real terminal turn in the TUI).

The scene follows the TUI layout: workspace header, right rail, transcript
with tool rows, streaming answer, and the BUILD composer. One prompt runs
through local MCP tools for vault, team, project graph, file, and history
context. Drawn at 2x and quantized once to a shared 256-colour palette.

Usage:
    python scripts/generate-hero-gif.py
    python scripts/generate-hero-gif.py --preview-dir assets/.hero-preview
"""

from __future__ import annotations

import argparse
import math
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont

ROOT = Path(__file__).resolve().parent.parent
LOGO_PATH = ROOT / "assets" / "mn-mark.png"
OUT_PATH = ROOT / "assets" / "hero.gif"

W, H = 1000, 500
SS = 2
FPS = 25
DURATION = 10.2

# Brand palette (matching the feature GIFs).
BG = (10, 9, 8)
CARD = (17, 15, 14)
CARD_EDGE = (43, 38, 35)
TITLEBAR = (22, 19, 17)
HAIRLINE = (30, 26, 24)
SURFACE = (25, 22, 20)
SURFACE_2 = (34, 29, 26)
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

FONT_DIR = Path("C:/Windows/Fonts")
FONT_CANDIDATES = {
    "mono": [
        FONT_DIR / "CascadiaMono.ttf",
        FONT_DIR / "consola.ttf",
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"),
        Path("/System/Library/Fonts/Menlo.ttc"),
    ],
    "mono_bold": [
        FONT_DIR / "CascadiaMonoBold.ttf",
        FONT_DIR / "consolab.ttf",
        Path("/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"),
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
MONO_BOLD = pick_font("mono_bold")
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


def window(t: float, start: float, end: float) -> float:
    if end <= start:
        return 1.0 if t >= start else 0.0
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
) -> float:
    if not value or alpha <= 0.001:
        return 0.0
    draw.text((s(xy[0]), s(xy[1])), value, font=fnt, fill=alpha_ink(fill, alpha), anchor=anchor)
    return fnt.getlength(value) / SS


def rounded(
    draw: ImageDraw.ImageDraw,
    box: tuple[float, float, float, float],
    radius: float,
    fill: tuple[int, int, int] | None = None,
    outline: tuple[int, int, int] | None = None,
    width: float = 1.0,
    alpha: float = 1.0,
) -> None:
    if alpha <= 0.001:
        return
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
    if alpha <= 0.001:
        return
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
    if alpha <= 0.001:
        return
    draw.line((s(x), s(y0), s(x), s(y1)), fill=alpha_ink(color, alpha), width=max(1, s(width)))


def draw_check(
    draw: ImageDraw.ImageDraw,
    x: float,
    baseline: float,
    alpha: float = 1.0,
    color: tuple[int, int, int] = GREEN,
    scale: float = 1.0,
) -> None:
    if alpha <= 0.001:
        return
    pts = [
        (x + 0.5 * scale, baseline - 4.0 * scale),
        (x + 3.6 * scale, baseline - 0.6 * scale),
        (x + 9.6 * scale, baseline - 9.4 * scale),
    ]
    draw.line(
        [(s(px), s(py)) for px, py in pts],
        fill=alpha_ink(color, alpha),
        width=max(1, s(1.7 * scale)),
        joint="curve",
    )


def draw_spinner(
    draw: ImageDraw.ImageDraw,
    cx: float,
    cy: float,
    t: float,
    color: tuple[int, int, int],
    alpha: float = 1.0,
    radius: float = 4.0,
    dot: float = 1.45,
    speed: float = 5.2,
) -> None:
    """A three-dot orbit, drawn rather than typed so no font can replace it."""
    if alpha <= 0.001:
        return
    for k in range(3):
        ang = t * speed + k * 2 * math.pi / 3
        x = cx + radius * math.cos(ang)
        y = cy + radius * math.sin(ang)
        a = alpha * (1.0 - k * 0.3)
        r = dot * (1.0 - k * 0.12)
        draw.ellipse((s(x - r), s(y - r), s(x + r), s(y + r)), fill=alpha_ink(color, a))


def draw_branch_icon(
    draw: ImageDraw.ImageDraw,
    x: float,
    baseline: float,
    color: tuple[int, int, int],
    alpha: float = 1.0,
) -> None:
    """Small git-branch icon, so the header needs no font-fallback glyph."""
    if alpha <= 0.001:
        return
    w = max(1, s(1.25))
    draw.line([(s(x + 2), s(baseline - 9)), (s(x + 2), s(baseline - 1))], fill=alpha_ink(color, alpha), width=w)
    draw.line([(s(x + 2), s(baseline - 5)), (s(x + 7), s(baseline - 8))], fill=alpha_ink(color, alpha), width=w)
    for cx, cy in [(x + 2, baseline - 9), (x + 2, baseline - 1), (x + 8, baseline - 7.5)]:
        r = 1.7
        draw.ellipse((s(cx - r), s(cy - r), s(cx + r), s(cy + r)), fill=alpha_ink(color, alpha))


# ---- window geometry --------------------------------------------------------

WIN_X, WIN_Y, WIN_W, WIN_H = 20, 16, 960, 468
WIN_R = WIN_X + WIN_W
WIN_B = WIN_Y + WIN_H
TITLEBAR_H = 28

HEADER_BASE = 68
BODY_TOP = 82
TRANSCRIPT_X0 = 44
TRANSCRIPT_X1 = 724
RAIL_X = 738
RAIL_TEXT_X = 752
RAIL_RIGHT = 956

PROMPT = "why did the retry cap change? use team context"
INPUT_START, INPUT_END = 0.55, 2.05
SUBMIT_AT = 2.08

TOOLS = [
    {
        "badge": "mcp",
        "badge_col": EMBER_SOFT,
        "tool": "vault_recall",
        "arg": '"retry cap"',
        "meta": "2 rows",
        "start": 2.22,
        "done": 2.62,
        "rail": 0,
        "live": "Reading vault",
    },
    {
        "badge": "team",
        "badge_col": EMBER_SOFT,
        "tool": "mem_search_team",
        "arg": '"retry cap"',
        "meta": "1 note",
        "start": 2.74,
        "done": 3.14,
        "rail": 1,
        "live": "Searching team context",
    },
    {
        "badge": "project",
        "badge_col": BLUE_SOFT,
        "tool": "kg_refs",
        "arg": "RETRY_CAP",
        "meta": "3 refs",
        "start": 3.26,
        "done": 3.66,
        "rail": 2,
        "live": "Checking project graph",
    },
    {
        "badge": "tool",
        "badge_col": STONE,
        "tool": "read_file",
        "arg": "src/retry.ts",
        "meta": "42 lines",
        "start": 3.78,
        "done": 4.18,
        "rail": 3,
        "live": "Reading src/retry.ts",
    },
    {
        "badge": "vault",
        "badge_col": GREEN_SOFT,
        "tool": "vault_history",
        "arg": "payment-retry-policy",
        "meta": "3 versions",
        "start": 4.30,
        "done": 4.70,
        "rail": 4,
        "live": "Reading vault history",
    },
]

ANSWER_LINE_1 = "The cap moved 3 → 5 on Sep 14 after the gateway timeout."
ANSWER_LINE_2 = "Team note agrees. Old value: /vault asof --at 2026-09-13"
EVIDENCE = "evidence · vault 2 · graph 1 · team 1 · via local mcp"

ANSWER_START = 5.02
LINE2_START = 5.56
EVIDENCE_START = 6.36
TURN_END = 6.62

RAIL_ROWS = [
    ("mcp", "connected · local"),
    ("team", "platform"),
    ("project", "payments-api"),
    ("graph", "indexed"),
    ("vault", "local"),
    ("context", "12% used"),
]


def build_static() -> Image.Image:
    layer = new_layer()

    shadow = Image.new("RGBA", (W * SS, H * SS), (0, 0, 0, 0))
    sd = ImageDraw.Draw(shadow, "RGBA")
    sd.rounded_rectangle(
        (s(WIN_X + 1), s(WIN_Y + 9), s(WIN_R - 1), s(WIN_B + 9)),
        radius=s(18),
        fill=(0, 0, 0, 155),
    )
    shadow = shadow.filter(ImageFilter.GaussianBlur(radius=s(13)))
    layer = Image.alpha_composite(layer, shadow)

    d = ImageDraw.Draw(layer, "RGBA")
    rounded(d, (WIN_X, WIN_Y, WIN_R, WIN_B), 16, fill=CARD)
    rounded(d, (WIN_X, WIN_Y, WIN_R, WIN_B), 16, outline=CARD_EDGE, width=1.1)
    # Title bar with rounded top corners and square lower edge.
    rounded(d, (WIN_X + 1, WIN_Y + 1, WIN_R - 1, WIN_Y + TITLEBAR_H), 15, fill=TITLEBAR)
    d.rectangle((s(WIN_X + 1), s(WIN_Y + 16), s(WIN_R - 1), s(WIN_Y + TITLEBAR_H)), fill=TITLEBAR)
    hline(d, WIN_X + 1, WIN_R - 1, WIN_Y + TITLEBAR_H, (35, 31, 28), width=1.0, alpha=0.9)
    hline(d, WIN_X + 24, WIN_R - 24, WIN_Y + 1, BRIGHT, width=1.0, alpha=0.05)

    # Traffic lights.
    for cx, col in [(40, (222, 92, 86)), (56, (222, 171, 72)), (72, (94, 178, 90))]:
        cy = WIN_Y + 14.5
        r = 3.8
        d.ellipse((s(cx - r), s(cy - r), s(cx + r), s(cy + r)), fill=alpha_ink(col, 0.82))

    # Centered window title.
    f_title = font(SANS_BOLD, 11.6)
    f_title_rest = font(SANS, 11.6)
    t1, t2 = "memnoth", " — payments-api"
    w1 = f_title.getlength(t1) / SS
    w2 = f_title_rest.getlength(t2) / SS
    tx = W / 2 - (w1 + w2) / 2
    text(d, (tx, WIN_Y + 18.5), t1, f_title, BRIGHT, 0.9)
    text(d, (tx + w1, WIN_Y + 18.5), t2, f_title_rest, MUTE, 0.95)

    # Right title-bar indicator.
    f_tiny = font(SANS, 10.5)
    local_w = f_tiny.getlength("local") / SS
    lx = WIN_R - 18 - local_w
    d.ellipse((s(lx - 11), s(WIN_Y + 10.2), s(lx - 6), s(WIN_Y + 15.2)), fill=alpha_ink(EMBER, 0.9))
    text(d, (lx, WIN_Y + 18.5), "local", f_tiny, MUTE, 0.95)

    # Rail divider and label.
    vline(d, RAIL_X, BODY_TOP, 336, HAIRLINE, width=1.0, alpha=0.95)
    text(d, (RAIL_TEXT_X, 100), "rail", font(MONO, 10.2), MUTE, 0.85)

    return layer


STATIC = build_static()


def header_right_state(t: float) -> tuple[str, bool, tuple[int, int, int], float]:
    if t < SUBMIT_AT:
        return ("retry cap review", False, MUTE, 0.85)
    if SUBMIT_AT <= t < ANSWER_START:
        return (f"working · {max(0.0, t - SUBMIT_AT):.1f}s · esc", True, EMBER_SOFT, 0.95)
    if ANSWER_START <= t < TURN_END:
        return (f"writing · {max(0.0, t - SUBMIT_AT):.1f}s · esc", True, EMBER_SOFT, 0.95)
    return ("retry cap review", False, MUTE, 0.85)


def draw_header(draw: ImageDraw.ImageDraw, t: float) -> None:
    f_ws = font(SANS_BOLD, 13.4)
    f_mono = font(MONO, 11.6)
    f_branch = font(MONO, 11.3)

    x = 44.0
    text(draw, (x, HEADER_BASE), "▌", font(MONO, 13.6), EMBER, 1.0)
    x += 14
    x += text(draw, (x, HEADER_BASE), "payments-api", f_ws, BRIGHT, 0.96) + 10
    draw_branch_icon(draw, x, HEADER_BASE, MUTE, 0.92)
    x += 13
    x += text(draw, (x, HEADER_BASE), "main", f_branch, MUTE, 0.9)

    right_text, right_busy, right_col, right_alpha = header_right_state(t)
    f_right = font(MONO, 11.0) if right_busy else font(SANS, 11.4)
    right_w = f_right.getlength(right_text) / SS
    if right_busy:
        right_w += 13
        rx = 956 - right_w
    else:
        rx = 956 - right_w
    if rx - x > 34:
        f_rule = font(MONO, 11.2)
        rule = "╌"
        rule_w = f_rule.getlength(rule) / SS
        rule_x0 = x + 12
        max_x1 = rx - 12
        n = int((max_x1 - rule_x0) / rule_w)
        if n > 0:
            draw.text(
                (s(rule_x0), s(HEADER_BASE)),
                rule * n,
                font=f_rule,
                fill=alpha_ink(BORDER, 0.62),
                anchor="ls",
            )
    if right_busy:
        draw_spinner(draw, rx + 5, HEADER_BASE - 4, t, right_col, right_alpha, 3.4, 1.1)
        text(draw, (rx + 13, HEADER_BASE), right_text, f_right, right_col, right_alpha)
    else:
        text(draw, (rx, HEADER_BASE), right_text, f_right, right_col, right_alpha)


def draw_rail(draw: ImageDraw.ImageDraw, t: float) -> None:
    f_label = font(MONO, 10.7)
    f_value = font(MONO, 10.7)
    y0 = 128.0
    gap = 28.0

    for i, (label, value) in enumerate(RAIL_ROWS):
        y = y0 + i * gap
        # Find the tool that touched this rail row, if any.
        flash = 0.0
        for tool in TOOLS:
            if tool["rail"] == i:
                since = t - tool["done"]
                if 0 <= since <= 0.7:
                    flash = max(flash, 1 - since / 0.7)
        flash = smooth(flash) if flash > 0 else 0.0
        if flash > 0.001:
            rounded(
                draw,
                (RAIL_TEXT_X - 8, y - 15, RAIL_RIGHT - 2, y + 6),
                6,
                fill=(36, 25, 20),
                outline=(82, 43, 28),
                width=1.0,
                alpha=flash * 0.9,
            )
        check_col = blend(GREEN, EMBER_SOFT, flash * 0.55)
        draw_check(draw, RAIL_TEXT_X, y, 0.9, check_col, 0.92)
        lx = RAIL_TEXT_X + 15
        lw = text(draw, (lx, y), f"{label}: ", f_label, MUTE, 0.9)
        text(draw, (lx + lw, y), value, f_value, TEXT if flash < 0.5 else BRIGHT, 0.95)


def draw_composer(draw: ImageDraw.ImageDraw, t: float) -> None:
    box = (44, 352, 956, 446)
    rounded(draw, box, 10, fill=(13, 12, 11), outline=EMBER, width=1.2, alpha=0.78)
    # Mode title sits on the top rule.
    title = "BUILD"
    f_mode = font(MONO_BOLD, 10.4)
    title_w = f_mode.getlength(title) / SS
    draw.rectangle((s(60), s(345), s(60 + title_w + 16), s(359)), fill=alpha_ink((13, 12, 11)))
    text(draw, (68, 356), title, f_mode, BRIGHT, 0.95)

    base = 392.0
    f_prompt = font(MONO, 13.0)
    text(draw, (64, base), "›", font(MONO, 15.0), EMBER, 0.98)

    if t < INPUT_START:
        text(draw, (86, base), "Ask Memnoth anything…", f_prompt, MUTE, 0.82)
        # Quiet caret at the start of the draft.
        blink = 0.35 + 0.65 * (1 if ((t * 1.8) % 1) < 0.58 else 0)
        draw.rectangle((s(83), s(base - 13), s(84.6), s(base + 4)), fill=alpha_ink(EMBER, 0.6 * blink))
    elif t < INPUT_END:
        p = clamp((t - INPUT_START) / (INPUT_END - INPUT_START))
        shown = PROMPT[: int(round(len(PROMPT) * p))]
        end_x = 86 + text(draw, (86, base), shown, f_prompt, BRIGHT, 0.98)
        draw.rectangle((s(end_x + 3), s(base - 13), s(end_x + 5), s(base + 4)), fill=alpha_ink(EMBER, 1.0))
    elif t < SUBMIT_AT:
        end_x = 86 + f_prompt.getlength(PROMPT) / SS
        draw.rectangle((s(end_x + 3), s(base - 13), s(end_x + 5), s(base + 4)), fill=alpha_ink(EMBER, 1.0))
    elif t < TURN_END:
        # Busy: draft is cleared and the composer waits for steering input.
        text(draw, (86, base), "Ask Memnoth anything…", f_prompt, MUTE, 0.42)
    else:
        text(draw, (86, base), "Ask Memnoth anything…", f_prompt, MUTE, 0.82)
        blink = 0.35 + 0.65 * (1 if ((t * 1.8) % 1) < 0.58 else 0)
        draw.rectangle((s(83), s(base - 13), s(84.6), s(base + 4)), fill=alpha_ink(EMBER, 0.6 * blink))

    # Footer: key hints on the left, model and effort on the right.
    if SUBMIT_AT <= t < TURN_END:
        hint = "↓ activity · / commands · alt+m models"
    else:
        hint = "type message · / commands · ? help · alt+m"
    f_footer = font(MONO, 10.2)
    text(draw, (54, 466), hint, f_footer, MUTE, 0.9)
    runtime = "claude-sonnet-4-5 · effort auto"
    rw = f_footer.getlength(runtime) / SS
    text(draw, (956 - rw, 466), runtime, f_footer, MUTE, 0.78)


def live_label(t: float) -> str:
    if t < TOOLS[0]["start"]:
        return "Thinking"
    for tool in TOOLS:
        if tool["start"] <= t < tool["done"]:
            return tool["live"]
        if tool["done"] <= t < tool["start"] + 0.42:
            # Small gap between tools keeps the last action on screen.
            continue
    if t < TOOLS[-1]["done"]:
        return "Running tools"
    if t < TURN_END:
        return "Writing"
    return ""


def draw_live_row(draw: ImageDraw.ImageDraw, t: float) -> None:
    if t < SUBMIT_AT or t >= TURN_END + 0.18:
        return
    a_in = window(t, SUBMIT_AT, SUBMIT_AT + 0.14)
    a_out = 1 - window(t, TURN_END, TURN_END + 0.18)
    a = min(a_in, a_out)
    if a <= 0.001:
        return
    label = live_label(t)
    f_live = font(MONO, 10.8)
    draw_spinner(draw, 59, 338, t, EMBER_SOFT, a, 3.8, 1.25)
    x = 70.0
    x += text(draw, (x, 342), label, f_live, TEXT, a) + 8
    text(draw, (x, 342), f"· {max(0.0, t - SUBMIT_AT):.1f}s · esc cancel", f_live, MUTE, a * 0.9)


def draw_transcript(draw: ImageDraw.ImageDraw, t: float) -> None:
    f_prompt = font(MONO, 11.8)
    f_badge = font(MONO, 9.0)
    f_tool = font(MONO, 11.0)
    f_arg = font(MONO, 11.0)
    f_meta = font(MONO, 9.8)
    f_answer = font(MONO, 11.4)
    f_evidence = font(MONO, 9.8)

    # ---- submitted prompt band ----
    pa = window(t, SUBMIT_AT, SUBMIT_AT + 0.22)
    if pa > 0.001:
        dy = 4 * (1 - ease_out((t - SUBMIT_AT) / 0.22))
        top = 86 + dy
        rounded(
            draw,
            (TRANSCRIPT_X0, top, TRANSCRIPT_X1, top + 34),
            8,
            fill=SURFACE,
            outline=(35, 31, 28),
            width=1.0,
            alpha=pa,
        )
        text(draw, (58, top + 22), "❯", f_prompt, BRIGHT, pa)
        text(draw, (78, top + 22), PROMPT, f_prompt, BRIGHT, pa)

    # ---- tool rows ----
    row_y0 = 150.0
    row_gap = 25.0
    for idx, tool in enumerate(TOOLS):
        appear = window(t, tool["start"] - 0.12, tool["start"] + 0.10)
        if appear <= 0.001:
            continue
        y = row_y0 + idx * row_gap
        dy = 3 * (1 - ease_out((t - (tool["start"] - 0.12)) / 0.22))
        cy = y + dy
        done = t >= tool["done"]
        done_a = window(t, tool["done"], tool["done"] + 0.16)
        # Flash behind a freshly completed row.
        since_done = t - tool["done"]
        row_flash = 0.0
        if 0 <= since_done <= 0.45:
            row_flash = (1 - since_done / 0.45) ** 2

        if row_flash > 0.005:
            rounded(
                draw,
                (TRANSCRIPT_X0, cy - 16, TRANSCRIPT_X1, cy + 7),
                7,
                fill=(35, 25, 20),
                alpha=row_flash * 0.55 * appear,
            )

        # Gutter: spinner while running, check once done.
        gx = 58.0
        if done:
            draw_check(draw, gx - 3, cy - 3, appear * done_a, GREEN, 1.0)
        else:
            draw_spinner(draw, 59, cy - 4, t, EMBER_SOFT, appear * 0.95, 3.6, 1.2)

        # Source badge.
        bx0, bx1 = 74.0, 130.0
        badge_col = tool["badge_col"]
        pulse = 0.0
        if 0 <= since_done <= 0.5:
            pulse = 1 - since_done / 0.5
        rounded(
            draw,
            (bx0, cy - 14, bx1, cy + 5),
            6,
            fill=blend(SURFACE_2, (42, 28, 22), pulse * 0.55),
            outline=blend(BORDER, EMBER_SOFT, pulse * 0.55),
            width=1.0,
            alpha=appear * 0.95,
        )
        bw = f_badge.getlength(tool["badge"]) / SS
        text(draw, ((bx0 + bx1) / 2 - bw / 2, cy - 0.5), tool["badge"], f_badge, badge_col, appear * 0.96)

        row_a = appear * (1.0 if done else 0.86)
        tool_col = BRIGHT if row_flash > 0.05 else TEXT
        text(draw, (142, cy), tool["tool"], f_tool, tool_col, row_a)
        text(draw, (252, cy), tool["arg"], f_arg, blend(DIM, STONE, done_a * 0.5), row_a * 0.95)
        if done:
            meta = tool["meta"]
            mw = f_meta.getlength(meta) / SS
            text(draw, (TRANSCRIPT_X1 - mw - 6, cy + 0.2), meta, f_meta, MUTE, appear * done_a * 0.95)

    # ---- answer ----
    answer_a = window(t, ANSWER_START - 0.16, ANSWER_START + 0.02)
    if answer_a > 0.001:
        line1_baseline = 284.0
        line2_baseline = 306.0
        evidence_baseline = 327.0

        # Answer marker.
        marker_a = window(t, ANSWER_START - 0.16, ANSWER_START)
        text(draw, (58, line1_baseline), "◆", f_answer, BRIGHT, marker_a * 0.96)

        # Streaming reveal for line 1.
        p1 = clamp((t - ANSWER_START) / 0.72)
        revealed1 = ANSWER_LINE_1[: int(round(len(ANSWER_LINE_1) * p1))]
        end1 = 78 + text(draw, (78, line1_baseline), revealed1, f_answer, BRIGHT, answer_a)
        if 0 < p1 < 1:
            draw.rectangle(
                (s(end1 + 2.5), s(line1_baseline - 12), s(end1 + 4.2), s(line1_baseline + 4)),
                fill=alpha_ink(EMBER, 0.9 * answer_a),
            )

        # Line 2.
        if t >= LINE2_START:
            p2 = clamp((t - LINE2_START) / 0.78)
            revealed2 = ANSWER_LINE_2[: int(round(len(ANSWER_LINE_2) * p2))]
            end2 = 78 + text(draw, (78, line2_baseline), revealed2, f_answer, TEXT, answer_a)
            if 0 < p2 < 1:
                draw.rectangle(
                    (s(end2 + 2.5), s(line2_baseline - 12), s(end2 + 4.2), s(line2_baseline + 4)),
                    fill=alpha_ink(EMBER, 0.9 * answer_a),
                )

        # Evidence line fades in once the answer settles.
        ev_a = window(t, EVIDENCE_START, EVIDENCE_START + 0.22)
        if ev_a > 0.001:
            text(draw, (78, evidence_baseline), EVIDENCE, f_evidence, MUTE, ev_a * 0.96)


def render_frame(t: float) -> Image.Image:
    layer = new_layer()
    d = ImageDraw.Draw(layer, "RGBA")
    draw_header(d, t)
    draw_rail(d, t)
    draw_transcript(d, t)
    draw_live_row(d, t)
    draw_composer(d, t)

    scene = STATIC.copy()
    scene.alpha_composite(layer)

    intro = window(t, 0.0, 0.42)
    outro = 1 - window(t, 9.68, 10.16)
    scene_alpha = min(intro, outro)
    y_off = 7 * (1 - ease_out(clamp(t / 0.46))) + 4 * smooth((t - 9.68) / 0.48)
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


def main() -> None:
    parser = argparse.ArgumentParser()
    parser.add_argument("--preview-dir", type=Path, default=None)
    args = parser.parse_args()

    frame_count = int(round(DURATION * FPS))
    times = [i / FPS for i in range(frame_count)]

    sample_times = [
        0.0, 0.35, 0.8, 1.3, 1.8, 2.15, 2.4, 2.85, 3.4, 4.0,
        4.55, 4.9, 5.35, 5.85, 6.2, 6.6, 7.3, 8.2, 9.3, 9.9,
    ]
    samples = [render_frame(t) for t in sample_times]
    if args.preview_dir:
        args.preview_dir.mkdir(parents=True, exist_ok=True)
        for i, (t, frame) in enumerate(zip(sample_times, samples)):
            frame.save(args.preview_dir / f"sample-{i:02d}-{t:.2f}s.png")
    palette = build_palette(samples)

    gif_frames: list[Image.Image] = []
    for t in times:
        frame = render_frame(t)
        gif_frames.append(frame.quantize(palette=palette, dither=Image.Dither.NONE))

    OUT_PATH.parent.mkdir(parents=True, exist_ok=True)
    gif_frames[0].save(
        OUT_PATH,
        save_all=True,
        append_images=gif_frames[1:],
        duration=int(round(1000 / FPS)),
        loop=0,
        optimize=True,
    )
    print(f"wrote {OUT_PATH.relative_to(ROOT)}: {W}x{H}, {len(gif_frames)} frames, {OUT_PATH.stat().st_size / 1024:.1f} KiB")


if __name__ == "__main__":
    main()
