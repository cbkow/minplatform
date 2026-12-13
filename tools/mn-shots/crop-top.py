#!/usr/bin/env python3
"""crop-top.py <picture.png> <pixels> - cuts rows off the top of a PNG, in place (the title bar of a window's picture
taken by the system). Standard library only; 8 bits a channel, not interlaced - what `screencapture` writes."""
import struct, sys, zlib
path, cut = sys.argv[1], int(sys.argv[2]); b = open(path, "rb").read(); assert b[:8] == b"\x89PNG\r\n\x1a\n"
at, chunks = 8, []
while at < len(b):
    n, kind = struct.unpack(">I4s", b[at:at + 8]); chunks.append((kind, b[at + 8:at + 8 + n])); at += 12 + n
w, h, depth, colour, _, _, lace = struct.unpack(">IIBBBBB", chunks[0][1]); assert depth == 8 and lace == 0 and colour in (2, 6)
bpp = 4 if colour == 6 else 3; line = w * bpp; raw = zlib.decompress(b"".join(d for k, d in chunks if k == b"IDAT"))
rows, prev = [], bytearray(line)
for y in range(h):
    f = raw[y * (line + 1)]; cur = bytearray(raw[y * (line + 1) + 1:(y + 1) * (line + 1)])
    if f == 1:
        for i in range(bpp, line): cur[i] = (cur[i] + cur[i - bpp]) & 255
    elif f == 2:
        for i in range(line): cur[i] = (cur[i] + prev[i]) & 255
    elif f == 3:
        for i in range(line): cur[i] = (cur[i] + (((cur[i - bpp] if i >= bpp else 0) + prev[i]) >> 1)) & 255
    elif f == 4:
        for i in range(line):
            a = cur[i - bpp] if i >= bpp else 0; up = prev[i]; c = prev[i - bpp] if i >= bpp else 0
            p = a + up - c; pa, pb, pc = abs(p - a), abs(p - up), abs(p - c)
            cur[i] = (cur[i] + (a if pa <= pb and pa <= pc else up if pb <= pc else c)) & 255
    rows.append(cur); prev = cur
data = zlib.compress(b"".join(b"\x00" + bytes(r) for r in rows[cut:]), 6)
def chunk(kind, d): return struct.pack(">I", len(d)) + kind + d + struct.pack(">I", zlib.crc32(kind + d) & 0xffffffff)
out = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h - cut, 8, colour, 0, 0, 0))
out += b"".join(chunk(k, d) for k, d in chunks[1:] if k not in (b"IDAT", b"IEND")) + chunk(b"IDAT", data) + chunk(b"IEND", b"")
open(path, "wb").write(out)
