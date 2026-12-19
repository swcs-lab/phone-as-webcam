#!/usr/bin/env python3
"""Frame-dump checks used by tests/run-e2e.ps1.

All dumps are raw RGB24 (top-down rows, 3 bytes per pixel) produced by
ffmpeg from the virtual camera. Pure standard library (no numpy needed).
"""
import argparse
import sys


def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)


def load_raw(path, width, height):
    with open(path, "rb") as handle:
        data = handle.read()
    frame_size = width * height * 3
    if frame_size == 0 or len(data) == 0:
        fail(f"{path}: empty capture")
    if len(data) % frame_size != 0:
        fail(f"{path}: {len(data)} bytes is not a multiple of frame size {frame_size}")
    return data, frame_size, len(data) // frame_size


def pixel(data, frame_size, width, frame, x, y):
    offset = frame * frame_size + (y * width + x) * 3
    return data[offset], data[offset + 1], data[offset + 2]


def frame_is_black(data, frame_size, frame):
    start = frame * frame_size
    return max(data[start:start + frame_size]) <= 6


def classify_quad(data, frame_size, width, height, frame):
    tl = pixel(data, frame_size, width, frame, width // 4, height // 4)
    tr = pixel(data, frame_size, width, frame, width * 3 // 4, height // 4)
    bl = pixel(data, frame_size, width, frame, width // 4, height * 3 // 4)
    br = pixel(data, frame_size, width, frame, width * 3 // 4, height * 3 // 4)
    ok = (
        tl[0] >= 180 and tl[1] <= 90 and tl[2] <= 90
        and tr[1] >= 180 and tr[0] <= 90 and tr[2] <= 90
        and bl[2] >= 180 and bl[0] <= 90 and bl[1] <= 90
        and min(br) >= 180
    )
    return ok, (tl, tr, bl, br)


def class_sequence(data, frame_size, width, height, count):
    """Classifies frames into black / quad / yellow / cyan / green / magenta."""
    classes = []
    for frame in range(count):
        if frame_is_black(data, frame_size, frame):
            classes.append("black")
            continue
        quad_ok, _ = classify_quad(data, frame_size, width, height, frame)
        if quad_ok:
            classes.append("quad")
            continue
        center = pixel(data, frame_size, width, frame, width // 2, height // 2)
        r, g, b = center
        if r >= 180 and g >= 180 and b <= 90:
            classes.append("yellow")
        elif r <= 90 and g >= 180 and b >= 180:
            classes.append("cyan")
        elif r <= 90 and g >= 180 and b <= 90:
            classes.append("green")
        elif r >= 180 and g <= 90 and b >= 180:
            classes.append("magenta")
        else:
            classes.append(f"other({r},{g},{b})")
    return classes


def runs(classes):
    result = []
    for cls in classes:
        if not result or result[-1][0] != cls:
            result.append([cls, 1])
        else:
            result[-1][1] += 1
    return [(name, length) for name, length in result]


def summarize(classes):
    return " ".join(f"{name}x{length}" for name, length in runs(classes))


def cmd_black(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    worst = 0
    for frame in range(count):
        start = frame * frame_size
        worst = max(worst, max(data[start:start + frame_size]))
    if worst > 6:
        fail(f"expected black frames, max channel value {worst}")
    print(f"OK black frames={count} size={args.width}x{args.height} max_channel={worst}")


def cmd_quad(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    first = None
    last = None
    for frame in range(count):
        ok, colors = classify_quad(data, frame_size, args.width, args.height, frame)
        if not ok:
            fail(f"frame {frame} is not the quad pattern: TL={colors[0]} TR={colors[1]} BL={colors[2]} BR={colors[3]}")
        if first is None:
            first = colors
        last = colors
    print(
        f"OK quad frames={count} size={args.width}x{args.height} "
        f"first(TL={first[0]} TR={first[1]} BL={first[2]} BR={first[3]}) "
        f"last(TL={last[0]} TR={last[1]} BL={last[2]} BR={last[3]})"
    )


def cmd_solid(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    target = tuple(int(part) for part in args.rgb.split(","))
    worst = 0
    for frame in range(count):
        for fx, fy in ((0.25, 0.25), (0.75, 0.25), (0.25, 0.75), (0.75, 0.75), (0.5, 0.5)):
            rgb = pixel(data, frame_size, args.width, frame, int(args.width * fx), int(args.height * fy))
            for index in range(3):
                worst = max(worst, abs(rgb[index] - target[index]))
    if worst > args.tolerance:
        fail(f"solid color {target} differs by {worst} (> {args.tolerance})")
    print(f"OK solid frames={count} size={args.width}x{args.height} target={target} max_diff={worst}")


def cmd_appear(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    classes = class_sequence(data, frame_size, args.width, args.height, count)
    compact = runs(classes)
    names = [name for name, _ in compact]
    if names != ["black", "quad"]:
        fail(f"expected black then quad, got: {summarize(classes)}")
    black_count, quad_count = compact[0][1], compact[1][1]
    if black_count < args.min_each or quad_count < args.min_each:
        fail(f"too few frames in a phase: black={black_count} quad={quad_count}")
    print(
        f"OK appear frames={count} black={black_count} quad={quad_count} "
        f"first_quad_frame={black_count}"
    )


def cmd_lock(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    classes = class_sequence(data, frame_size, args.width, args.height, count)
    compact = runs(classes)
    names = [name for name, _ in compact]
    if names != ["black", "green"]:
        fail(f"expected black then green, got: {summarize(classes)}")
    black_count, green_count = compact[0][1], compact[1][1]
    if black_count < args.min_each or green_count < args.min_each:
        fail(f"too few frames in a phase: black={black_count} green={green_count}")
    print(
        f"OK lock-conflict frames={count} black={black_count} green={green_count} "
        f"first_green_frame={black_count}"
    )


def cmd_geom(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    classes = class_sequence(data, frame_size, args.width, args.height, count)
    compact = runs(classes)
    names = [name for name, _ in compact]
    if names != ["black", "yellow", "cyan"]:
        fail(f"expected black -> yellow -> cyan, got: {summarize(classes)}")
    for name, length in compact:
        if length < args.min_each:
            fail(f"too few frames in phase {name}: {length}")
    print(
        f"OK geometry-restart frames={count} black={compact[0][1]} "
        f"yellow={compact[1][1]} cyan={compact[2][1]}"
    )


def cmd_runs(args):
    data, frame_size, count = load_raw(args.raw, args.width, args.height)
    classes = class_sequence(data, frame_size, args.width, args.height, count)
    print(f"frames={count} runs: {summarize(classes)}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    def add_common(p):
        p.add_argument("raw")
        p.add_argument("width", type=int)
        p.add_argument("height", type=int)

    p = sub.add_parser("black")
    add_common(p)
    p.set_defaults(func=cmd_black)

    p = sub.add_parser("quad")
    add_common(p)
    p.set_defaults(func=cmd_quad)

    p = sub.add_parser("solid")
    add_common(p)
    p.add_argument("--rgb", required=True)
    p.add_argument("--tolerance", type=int, default=16)
    p.set_defaults(func=cmd_solid)

    p = sub.add_parser("appear")
    add_common(p)
    p.add_argument("--min-each", type=int, default=8)
    p.set_defaults(func=cmd_appear)

    p = sub.add_parser("lock")
    add_common(p)
    p.add_argument("--min-each", type=int, default=8)
    p.set_defaults(func=cmd_lock)

    p = sub.add_parser("geom")
    add_common(p)
    p.add_argument("--min-each", type=int, default=8)
    p.set_defaults(func=cmd_geom)

    p = sub.add_parser("runs")
    add_common(p)
    p.set_defaults(func=cmd_runs)

    args = parser.parse_args()
    args.func(args)


if __name__ == "__main__":
    main()
