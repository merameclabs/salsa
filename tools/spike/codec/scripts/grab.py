#!/usr/bin/env python3
"""grab.py FBFILE OUT.bgr0 FRAMES [FPS]: copy the Xvfb framebuffer FRAMES times at FPS."""
import mmap, struct, sys, time
fb, out, n = sys.argv[1], sys.argv[2], int(sys.argv[3])
fps = float(sys.argv[4]) if len(sys.argv) > 4 else 30.0
f = open(fb, 'rb'); m = mmap.mmap(f.fileno(), 0, prot=mmap.PROT_READ)
hdr = struct.unpack('>25I', m[:100])
hsize, w, h, bpp, bpl, ncol = hdr[0], hdr[4], hdr[5], hdr[11], hdr[12], hdr[19]
off = hsize + ncol * 12
assert bpp == 32 and bpl == w * 4, (bpp, bpl, w)
print(f'{w}x{h} offset {off}', file=sys.stderr)
t0 = time.perf_counter(); late = 0
with open(out, 'wb') as o:
    for i in range(n):
        d = t0 + i / fps - time.perf_counter()
        if d > 0: time.sleep(d)
        else: late += 1
        o.write(m[off:off + bpl * h])
print(f'{n} frames in {time.perf_counter()-t0:.2f}s, {late} late', file=sys.stderr)
