#!/usr/bin/env python3
import argparse
import json
import re
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter, ImageFont


CELL_WIDTH = 9
CELL_HEIGHT = 18
PADDING = 18
TITLE_HEIGHT = 34
WINDOW_INSET = 12
MAX_GIF_BYTES = 4 * 1024 * 1024
REGULAR_FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"
BOLD_FONT = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono-Bold.ttf"


EMOJI_FALLBACK = {"🐢": "✓", "⚖": "≈", "🔥": "▲", "⛔": "✖", "🚀": "➤", "✈": "➤"}


def load_fonts():
    return (
        ImageFont.truetype(REGULAR_FONT, 14),
        ImageFont.truetype(BOLD_FONT, 14),
        ImageFont.truetype(REGULAR_FONT, 13),
    )


def rgb(value):
    return tuple(int(channel) for channel in value)


def render_frame(frame, fonts):
    regular, bold, title_font = fonts
    width = frame["width"]
    height = frame["height"]
    grid_width = width * CELL_WIDTH
    grid_height = height * CELL_HEIGHT
    window_width = grid_width + 2 * WINDOW_INSET
    window_height = TITLE_HEIGHT + grid_height + 2 * WINDOW_INSET
    canvas = Image.new(
        "RGB",
        (window_width + 2 * PADDING, window_height + 2 * PADDING),
        "#0b0e14",
    )
    shadow = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    shadow_draw = ImageDraw.Draw(shadow)
    window_box = (
        PADDING,
        PADDING + 5,
        PADDING + window_width,
        PADDING + 5 + window_height,
    )
    shadow_draw.rounded_rectangle(window_box, radius=14, fill=(0, 0, 0, 150))
    canvas = Image.alpha_composite(canvas.convert("RGBA"), shadow.filter(ImageFilter.GaussianBlur(10)))
    draw = ImageDraw.Draw(canvas)
    x0, y0, x1, y1 = PADDING, PADDING, PADDING + window_width, PADDING + window_height
    draw.rounded_rectangle((x0, y0, x1, y1), radius=14, fill="#151a24", outline="#364056", width=1)
    draw.rectangle((x0 + 1, y0 + 14, x1 - 1, y0 + TITLE_HEIGHT), fill="#202838")
    for index, color in enumerate(("#ff5f57", "#febc2e", "#28c840")):
        dot_x = x0 + 17 + index * 19
        draw.ellipse((dot_x, y0 + 12, dot_x + 10, y0 + 22), fill=color)
    title_box = draw.textbbox((0, 0), "agentop", font=title_font)
    title_x = x0 + (window_width - (title_box[2] - title_box[0])) // 2
    draw.text((title_x, y0 + 9), "agentop", font=title_font, fill="#c8d0df")
    marker_x = x1 - 16 - frame["index"] % 36
    draw.ellipse((marker_x, y0 + 15, marker_x + 3, y0 + 18), fill="#5ca8ff")

    grid_x = x0 + WINDOW_INSET
    grid_y = y0 + TITLE_HEIGHT + WINDOW_INSET
    cells = frame["cells"]
    for row in range(height):
        for column in range(width):
            cell = cells[row * width + column]
            left = grid_x + column * CELL_WIDTH
            top = grid_y + row * CELL_HEIGHT
            draw.rectangle(
                (left, top, left + CELL_WIDTH - 1, top + CELL_HEIGHT - 1),
                fill=rgb(cell["bg"]),
            )
    for row in range(height):
        for column in range(width):
            cell = cells[row * width + column]
            symbol = cell["symbol"]
            if not symbol.strip():
                continue
            left = grid_x + column * CELL_WIDTH
            top = grid_y + row * CELL_HEIGHT
            if len(symbol) == 1 and 0x2800 <= ord(symbol) <= 0x28FF:
                draw_braille(draw, left, top, ord(symbol) - 0x2800, rgb(cell["fg"]))
            else:
                # DejaVu Sans Mono has no colour emoji: draw a same-meaning glyph it has.
                symbol = EMOJI_FALLBACK.get(symbol, symbol)
                draw.text(
                    (left, top - 1),
                    symbol,
                    font=bold if cell["bold"] else regular,
                    fill=rgb(cell["fg"]),
                )
    return canvas.convert("RGB")


def draw_braille(draw, left, top, pattern, color):
    dots = (
        (1, 0, 0x01),
        (1, 1, 0x02),
        (1, 2, 0x04),
        (5, 0, 0x08),
        (5, 1, 0x10),
        (5, 2, 0x20),
        (1, 3, 0x40),
        (5, 3, 0x80),
    )
    for x, y, mask in dots:
        if pattern & mask:
            cx = left + x + 1
            cy = top + 2 + y * 4
            draw.ellipse((cx, cy, cx + 1, cy + 1), fill=color)


def adaptive_palette(frames):
    samples = []
    step = max(1, len(frames) // 24)
    for index, frame in enumerate(frames):
        if index % step == 0:
            samples.append(frame)
    sample = Image.new(
        "RGB",
        (samples[0].width, samples[0].height * len(samples)),
        "#0b0e14",
    )
    for index, frame in enumerate(samples):
        sample.paste(frame, (0, index * frame.height))
    return sample.quantize(colors=256, method=Image.Quantize.MEDIANCUT)


def encode_gif(frames, output):
    palette = adaptive_palette(frames)
    indexed = [
        frame.quantize(palette=palette, dither=Image.Dither.FLOYDSTEINBERG)
        for frame in frames
    ]
    indexed[0].save(
        output,
        save_all=True,
        append_images=indexed[1:],
        duration=100,
        loop=0,
        optimize=True,
        disposal=2,
    )


def save_gif(frames, output):
    output.parent.mkdir(parents=True, exist_ok=True)
    current = frames
    while True:
        encode_gif(current, output)
        if output.stat().st_size <= MAX_GIF_BYTES:
            return current
        if len(current) > 10:
            current = current[::2]
        else:
            current = [
                frame.resize(
                    (int(frame.width * 0.85), int(frame.height * 0.85)),
                    Image.Resampling.LANCZOS,
                )
                for frame in current
            ]


def draw_window(image, title):
    font = ImageFont.truetype(REGULAR_FONT, 13)
    margin = 18
    bar_height = 34
    inner_x = margin + 12
    inner_y = margin + bar_height + 12
    width = image.width + 24
    height = image.height + bar_height + 24
    canvas = Image.new("RGB", (width + margin * 2, height + margin * 2), "#0b0e14")
    shadow = Image.new("RGBA", canvas.size, (0, 0, 0, 0))
    ImageDraw.Draw(shadow).rounded_rectangle(
        (margin, margin + 5, margin + width, margin + 5 + height),
        radius=14,
        fill=(0, 0, 0, 150),
    )
    canvas = Image.alpha_composite(canvas.convert("RGBA"), shadow.filter(ImageFilter.GaussianBlur(10)))
    draw = ImageDraw.Draw(canvas)
    draw.rounded_rectangle(
        (margin, margin, margin + width, margin + height),
        radius=14,
        fill="#151a24",
        outline="#364056",
        width=1,
    )
    draw.rectangle((margin + 1, margin + 14, margin + width - 1, margin + bar_height), fill="#202838")
    for index, color in enumerate(("#ff5f57", "#febc2e", "#28c840")):
        dot_x = margin + 17 + index * 19
        draw.ellipse((dot_x, margin + 12, dot_x + 10, margin + 22), fill=color)
    title_box = draw.textbbox((0, 0), title, font=font)
    title_x = margin + (width - (title_box[2] - title_box[0])) // 2
    draw.text((title_x, margin + 9), title, font=font, fill="#c8d0df")
    canvas.paste(image, (inner_x, inner_y))
    return canvas.convert("RGB")


def render_once(source, output):
    text = re.sub(r"\x1b\[[0-9;]*m", "", source.read_text(encoding="utf-8"))
    lines = text.splitlines()
    font_size = 14
    font = ImageFont.truetype(REGULAR_FONT, font_size)
    line_height = 18
    width = max((len(line) for line in lines), default=1) * CELL_WIDTH
    height = max(1, len(lines)) * line_height
    image = Image.new("RGB", (width, height), "#0b0e14")
    draw = ImageDraw.Draw(image)
    for index, line in enumerate(lines):
        draw.text((0, index * line_height), line, font=font, fill="#e6ecf5")
    output.parent.mkdir(parents=True, exist_ok=True)
    draw_window(image, "agentop --demo --once").save(output, format="PNG")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("source", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--scene", help="Comma-separated frame scene names")
    parser.add_argument("--once", action="store_true", help="Render a --demo --once text capture")
    args = parser.parse_args()
    if args.once:
        render_once(args.source, args.output)
        return

    scenes = set(args.scene.split(",")) if args.scene else None
    paths = sorted(args.source.glob("*.json"))
    records = [json.loads(path.read_text(encoding="utf-8")) for path in paths]
    if scenes is not None:
        records = [record for record in records if record["scene"] in scenes]
    if not records:
        raise SystemExit("no frames matched the requested scenes")
    fonts = load_fonts()
    frames = [render_frame(record, fonts) for record in records]
    saved_frames = save_gif(frames, args.output)
    review_dir = args.output.parent.parent / "target" / "media-review"
    review_dir.mkdir(parents=True, exist_ok=True)
    frames[len(frames) // 2].save(review_dir / f"{args.output.stem}-middle.png", format="PNG")
    with Image.open(args.output) as gif:
        if gif.n_frames < 1:
            raise SystemExit(f"no frames written to {args.output}")
        if args.output.stat().st_size > MAX_GIF_BYTES:
            raise SystemExit(f"{args.output} exceeds the 4 MB size limit")
        print(
            f"{args.output}: {gif.n_frames} frames, {gif.size[0]}x{gif.size[1]}, "
            f"{args.output.stat().st_size} bytes (source frames: {len(records)}, "
            f"rendered frames: {len(saved_frames)})"
        )


if __name__ == "__main__":
    try:
        main()
    except (OSError, ValueError, KeyError) as error:
        print(f"render_gif.py: {error}", file=sys.stderr)
        raise SystemExit(1)
