#!/usr/bin/env python3
"""產生預設圖示 icons/rexult.png（1024x1024）與 icons/rexult.ico（內嵌 PNG，256x256）。

只用標準函式庫。圖示是深藍底的金色 ankh；要換成自己的圖，直接覆蓋 icons/rexult.png 與 rexult.ico 即可，
不必再跑這支。用法：python3 packaging/make-icons.py
"""
import math, struct, zlib, os

N = 1024
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "icons")


def ring(x, y, cx, cy, ro, ri, sy=1.0):
    d = math.hypot(x - cx, (y - cy) / sy)
    return ri <= d <= ro


def ankh(x, y):
    if ring(x, y, 512, 350, 150, 88, 1.25):
        return True
    if abs(x - 512) <= 42 and 470 <= y <= 880:
        return True
    return abs(y - 560) <= 40 and 290 <= x <= 734


def inside_round(x, y, r=190):
    cx = min(max(x, r), N - r)
    cy = min(max(y, r), N - r)
    return math.hypot(x - cx, y - cy) <= r


def pixel(x, y):
    if not inside_round(x, y):
        return (0, 0, 0, 0)
    if ankh(x, y):
        t = y / N
        return (int(245 - 40 * t), int(205 - 50 * t), int(90 - 30 * t), 255)
    t = (x + y) / (2 * N)
    return (int(18 + 40 * t), int(26 + 22 * t), int(62 + 50 * t), 255)


def render(size):
    rows = []
    k = N / size
    for j in range(size):
        row = bytearray([0])
        for i in range(size):
            acc = [0, 0, 0, 0]
            for dy in (0.25, 0.75):
                for dx in (0.25, 0.75):
                    p = pixel((i + dx) * k, (j + dy) * k)
                    a = p[3]
                    acc[0] += p[0] * a; acc[1] += p[1] * a; acc[2] += p[2] * a; acc[3] += a
            if acc[3]:
                row += bytes([acc[0] // acc[3], acc[1] // acc[3], acc[2] // acc[3], acc[3] // 4])
            else:
                row += bytes(4)
        rows.append(bytes(row))
    return rows


def png(size):
    raw = b"".join(render(size))

    def chunk(t, d):
        c = struct.pack(">I", len(d)) + t + d
        return c + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)

    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


os.makedirs(OUT, exist_ok=True)
open(os.path.join(OUT, "rexult.png"), "wb").write(png(1024))
p256 = png(256)
# ICO：單張 256x256 的 PNG（寬高 0 代表 256）。
ico = struct.pack("<HHH", 0, 1, 1) + struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(p256), 22) + p256
open(os.path.join(OUT, "rexult.ico"), "wb").write(ico)
print("ok")
