#!/usr/bin/env python3
"""生成 packaging/windows/wormail.ico（信封图标，多尺寸，BMP 格式，无第三方依赖）。

用法：python3 scripts/gen_icon.py
"""

import struct
import sys
from pathlib import Path

SIZES = [16, 24, 32, 48, 64, 128, 256]
SUPERSAMPLE = 4

# 主题色
BG_TOP = (0x4C, 0x8D, 0xF6)
BG_BOTTOM = (0x2C, 0x6B, 0xE0)
PAPER = (0xFF, 0xFF, 0xFF)
FLAP = (0xE3, 0xED, 0xFD)


def lerp(a, b, t):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def in_rounded_rect(x, y, x0, y0, x1, y1, r):
    if x < x0 or x > x1 or y < y0 or y > y1:
        return False
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    return (x - cx) ** 2 + (y - cy) ** 2 <= r * r


def in_triangle(x, y, p0, p1, p2):
    def sign(a, b, c):
        return (a[0] - c[0]) * (b[1] - c[1]) - (b[0] - c[0]) * (a[1] - c[1])

    p = (x, y)
    d1 = sign(p, p0, p1)
    d2 = sign(p, p1, p2)
    d3 = sign(p, p2, p0)
    has_neg = d1 < 0 or d2 < 0 or d3 < 0
    has_pos = d1 > 0 or d2 > 0 or d3 > 0
    return not (has_neg and has_pos)


def render(size):
    """返回 size*size 的 RGBA 像素（列表，行优先，自上而下）。"""
    img = []
    n = SUPERSAMPLE
    for py in range(size):
        row = []
        for px in range(size):
            acc = [0.0, 0.0, 0.0, 0.0]
            for sy in range(n):
                for sx in range(n):
                    # 归一化坐标 (0..1)
                    x = (px + (sx + 0.5) / n) / size
                    y = (py + (sy + 0.5) / n) / size
                    color, alpha = sample(x, y)
                    acc[0] += color[0] * alpha
                    acc[1] += color[1] * alpha
                    acc[2] += color[2] * alpha
                    acc[3] += alpha
            samples = n * n
            a = acc[3] / samples
            if a > 0:
                row.append(
                    (
                        round(acc[0] / acc[3]),
                        round(acc[1] / acc[3]),
                        round(acc[2] / acc[3]),
                        round(a * 255),
                    )
                )
            else:
                row.append((0, 0, 0, 0))
        img.append(row)
    return img


def sample(x, y):
    """返回 (颜色, 覆盖度)。"""
    bg = in_rounded_rect(x, y, 0.02, 0.02, 0.98, 0.98, 0.22)
    if not bg:
        return (0, 0, 0), 0.0

    base = lerp(BG_TOP, BG_BOTTOM, y)

    # 信封下方的柔和投影，让纸片看起来是浮起来的
    shadow = in_rounded_rect(x, y - 0.018, 0.12, 0.28, 0.88, 0.76, 0.06)
    if shadow:
        base = tuple(round(c * 0.78) for c in base)

    paper = in_rounded_rect(x, y, 0.12, 0.26, 0.88, 0.74, 0.06)
    if paper:
        flap = in_triangle(x, y, (0.12, 0.26), (0.88, 0.26), (0.5, 0.54))
        return (FLAP if flap else PAPER), 1.0
    return base, 1.0


def ico_image(pixels, size):
    """单张 32bpp BMP（XOR + AND）数据。"""
    # BITMAPINFOHEADER：高度为 2 倍（XOR + AND）
    header = struct.pack(
        "<IiiHHIIiiII",
        40,
        size,
        size * 2,
        1,
        32,
        0,
        size * size * 4,
        0,
        0,
        0,
        0,
    )
    xor = bytearray()
    for y in range(size - 1, -1, -1):  # 自下而上
        for x in range(size):
            r, g, b, a = pixels[y][x]
            xor += bytes((b, g, r, a))

    # AND 掩码：1 = 透明。整行按 4 字节对齐
    row_bytes = ((size + 31) // 32) * 4
    and_mask = bytearray()
    for y in range(size - 1, -1, -1):
        row = bytearray(row_bytes)
        for x in range(size):
            if pixels[y][x][3] == 0:
                row[x // 8] |= 0x80 >> (x % 8)
        and_mask += row

    return bytes(header) + bytes(xor) + bytes(and_mask)


def main():
    out = Path(__file__).resolve().parent.parent / "packaging" / "windows" / "wormail.ico"
    images = [(size, ico_image(render(size), size)) for size in SIZES]

    blob = bytearray(struct.pack("<HHH", 0, 1, len(images)))
    offset = 6 + 16 * len(images)
    for size, data in images:
        blob += struct.pack(
            "<BBBBHHII",
            size if size < 256 else 0,
            size if size < 256 else 0,
            0,
            0,
            1,
            32,
            len(data),
            offset,
        )
        offset += len(data)
    for _, data in images:
        blob += data

    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_bytes(bytes(blob))
    print(f"已生成 {out}（{len(SIZES)} 个尺寸，{len(blob)} 字节）")


if __name__ == "__main__":
    sys.exit(main())
