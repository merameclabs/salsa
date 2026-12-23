#!/usr/bin/env python3
"""report.py: tables from out/results.jsonl."""
import json, math, os, sys
from collections import defaultdict

S = os.environ['SPIKE_DIR']
rows = [json.loads(l) for l in open(f'{S}/out/results.jsonl')]
rows = [r for r in rows if 'error' not in r]
by = defaultdict(list)
for r in rows:
    by[r['scene']].append(r)


def interp(points, target):
    """kbit/s at PSNR `target`, log-linear between the two ladder points around it; None outside the ladder."""
    pts = sorted(points)
    for (p0, k0), (p1, k1) in zip(pts, pts[1:]):
        if p0 <= target <= p1 and p1 > p0:
            t = (target - p0) / (p1 - p0)
            return math.exp(math.log(k0) + t * (math.log(k1) - math.log(k0)))
    return None


mode = sys.argv[1] if len(sys.argv) > 1 else 'cbr'
for scene in ('typing', 'scroll', 'drag', 'video'):
    rs = by.get(scene, [])
    if not rs:
        continue
    print(f'\n## {scene}')
    if mode == 'cbr':
        print('| codec | config | kbit/s | PSNR-Y | PSNR-C | SSIM-Y | ms med | ms p95 | ms max | cpu ms/f | key kB | key ms | max kB after | RSS MB | f59 Y dB/exact | last Y dB/exact |')
        print('|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|')
        for r in rs:
            if 'cbr' in r['config'] or 'rule' in r['config']:
                sp = lambda x: f"{x[0]}/{x[1]:.2f}" if x else '-'
                print(f"| {r['codec']} | {r['config']} | {r['kbps']:.0f} | {r['psnr_y']} | {r['psnr_c']} | {r['ssim_y']} | {r['ms_med']} | {r['ms_p95']} | {r['ms_max']} | {r['cpu_ms_per_frame']} | {r['first_bytes']/1000:.1f} | {r['first_ms']} | {r['max_bytes_after_first']/1000:.1f} | {r['maxrss_mb']} | {sp(r['f59'])} | {sp(r['last'])} |")
    elif mode == 'ladder':
        print('| codec | config | kbit/s (after key) | PSNR-Y | SSIM-Y | ms med | ms p95 | cpu ms/f |')
        print('|---|---|---|---|---|---|---|---|')
        for r in rs:
            if 'cbr' not in r['config'] and 'rule' not in r['config']:
                print(f"| {r['codec']} | {r['config']} | {r['kbps_after_first']:.0f} | {r['psnr_y']} | {r['ssim_y']} | {r['ms_med']} | {r['ms_p95']} | {r['cpu_ms_per_frame']} |")
    elif mode == 'matched':
        ladders = defaultdict(list)
        for r in rs:
            if 'cbr' in r['config'] or 'rule' in r['config'] or 'no-screen' in r['config']:
                continue
            ladders[r['codec']].append((r['psnr_y'], r['kbps_after_first']))
        ref = dict((round(p, 2), k) for p, k in ladders['openh264'])
        anchors = sorted(ladders['openh264'])
        print('PSNR-Y anchors: OpenH264 at QP 36, 30, 24, 18 ->', ', '.join(f'{p} dB = {k:.0f} kbit/s' for p, k in anchors))
        print('| codec | ' + ' | '.join(f'kbit/s at {p} dB' for p, _ in anchors) + ' | ladder range dB |')
        print('|---|' + '---|' * (len(anchors) + 1))
        for c, pts in ladders.items():
            cells = []
            for p, k in anchors:
                v = interp(pts, p)
                cells.append(f'{v:.0f} ({v / k * 100:.0f}%)' if v else ('<' if p < min(x[0] for x in pts) else '>'))
            print(f"| {c} | " + ' | '.join(cells) + f" | {min(x[0] for x in pts)}-{max(x[0] for x in pts)} |")
