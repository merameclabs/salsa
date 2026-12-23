#!/usr/bin/env python3
"""run.py SCENE... : every encoder configuration on each scene; one JSON line per run in out/results.jsonl."""
import json, os, re, subprocess, sys, time
import numpy as np

S = os.environ['SPIKE_DIR']
W, H, N = 1280, 800, 300
FS = W * H * 3 // 2
RULE = 3951  # kbit/s: salsa-encode's bitrate rule for 1280x800 (8 Mbit/s per 1080p of picture)
H264 = f'{S}/rs/target/release/h264enc'
RAV1E = f'{S}/rs/target/release/rav1enc'
AOM, VPX, SVT = f'{S}/bin/enc_aom', f'{S}/bin/enc_vpx', f'{S}/bin/enc_svt'


def configs():
    c = []
    # today's: OpenH264 as salsa encode makes it; its own rate control at the rule, and fixed QPs
    c.append(('openh264', 'salsa rule-rate', [H264], [f'bitrate={RULE*1000}'], 'h264'))
    for qp in (18, 24, 30, 36):
        c.append(('openh264', f'qp{qp}', [H264], [f'qp={qp}'], 'h264'))
    for cpu in (9, 10, 11):
        for th in (1, 2):
            c.append(('libaom', f'cpu{cpu} t{th} cbr', [AOM], [f'cpu={cpu}', f'threads={th}', f'bitrate={RULE}'], 'ivf'))
    for q in (12, 24, 36, 48):
        c.append(('libaom', f'cpu10 t1 q{q}', [AOM], ['cpu=10', 'threads=1', f'q={q}'], 'ivf'))
    c.append(('libaom', 'cpu10 t1 cbr +intrabc', [AOM], ['cpu=10', 'threads=1', f'bitrate={RULE}', 'intrabc=1'], 'ivf'))
    c.append(('libaom', 'cpu10 t1 cbr no-screen', [AOM], ['cpu=10', 'threads=1', f'bitrate={RULE}', 'screen=0', 'palette=0'], 'ivf'))
    c.append(('libaom', 'cpu10 t1 q24 no-screen', [AOM], ['cpu=10', 'threads=1', 'q=24', 'screen=0', 'palette=0'], 'ivf'))
    for cpu in (7, 8, 9):
        for th in (1, 2):
            c.append(('libvpx-vp9', f'cpu{cpu} t{th} cbr', [VPX], ['codec=vp9', f'cpu={cpu}', f'threads={th}', f'bitrate={RULE}'], 'ivf'))
    for q in (12, 24, 36, 48):
        c.append(('libvpx-vp9', f'cpu8 t1 q{q}', [VPX], ['codec=vp9', 'cpu=8', 'threads=1', f'q={q}'], 'ivf'))
    for cpu in (6, 12):
        for th in (1, 2):
            c.append(('libvpx-vp8', f'cpu-{cpu} t{th} cbr', [VPX], ['codec=vp8', f'cpu={cpu}', f'threads={th}', f'bitrate={RULE}'], 'ivf'))
    for q in (8, 20, 36, 52):
        c.append(('libvpx-vp8', f'cpu-6 t1 q{q}', [VPX], ['codec=vp8', 'cpu=6', 'threads=1', f'q={q}'], 'ivf'))
    svt = ['rtc=1', 'scm=1', 'pred-struct=1', 'keyint=-1', 'lookahead=0']
    for p in (9, 10, 11):
        for th in (1, 2):
            c.append(('svt-av1', f'preset{p} lp{th} cbr', [SVT], svt + [f'preset={p}', f'lp={th}', 'rc=2', f'tbr={RULE}'], 'ivf'))
    for q in (20, 30, 40, 50):
        c.append(('svt-av1', f'preset10 lp1 crf{q}', [SVT], svt + ['preset=10', 'lp=1', 'rc=0', f'crf={q}'], 'ivf'))
    c.append(('rav1e', 'speed10 t1 cbr', [RAV1E], ['speed=10', 'threads=1', f'bitrate={RULE*1000}'], 'ivf'))
    c.append(('rav1e', 'speed10 t2 cbr', [RAV1E], ['speed=10', 'threads=2', f'bitrate={RULE*1000}'], 'ivf'))
    for q in (60, 100, 150):
        c.append(('rav1e', f'speed10 t1 q{q}', [RAV1E], ['speed=10', 'threads=1', f'q={q}'], 'ivf'))
    return c


def metrics(src, dec):
    """Global PSNR of Y and of chroma; the last frame's and frame 59's luma PSNR and exact-pixel share."""
    sse_y = sse_c = 0.0
    n = 0
    spot = {}
    with open(src, 'rb') as a, open(dec, 'rb') as b:
        while True:
            x, y = a.read(FS), b.read(FS)
            if len(x) < FS or len(y) < FS:
                break
            x = np.frombuffer(x, np.uint8).astype(np.int16)
            y = np.frombuffer(y, np.uint8).astype(np.int16)
            d = x - y
            dy = d[:W * H]
            e = float(np.dot(dy.astype(np.float64), dy))
            sse_y += e
            dc = d[W * H:].astype(np.float64)
            sse_c += float(np.dot(dc, dc))
            if n in (59, N - 1):
                mse = e / (W * H)
                spot[n] = (round(10 * np.log10(255 * 255 / mse), 2) if mse else 99.0,
                           round(float((dy == 0).mean()), 4), int(np.abs(dy).max()))
            n += 1
    p = lambda sse, px: round(10 * np.log10(255 * 255 / (sse / px)), 2) if sse else 99.0
    return n, p(sse_y, n * W * H), p(sse_c, n * W * H / 2), spot


def ssim(src, dec):
    r = subprocess.run(['ffmpeg', '-hide_banner', '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-s', f'{W}x{H}', '-i', src,
                        '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-s', f'{W}x{H}', '-i', dec, '-lavfi', 'ssim', '-f', 'null', '-'],
                       capture_output=True, text=True)
    m = re.search(r'SSIM Y:([0-9.]+)', r.stderr)
    return float(m.group(1)) if m else None


def run(scene, name, label, cmd, args, kind, keep=False):
    src = f'{S}/cap/{scene}.yuv'
    tag = re.sub(r'[^a-z0-9]+', '-', f'{scene}-{name}-{label}'.lower())
    out, csv, dec = f'{S}/out/{tag}.{kind}', f'{S}/out/{tag}.csv', f'{S}/out/dec.yuv'
    t = time.time()
    r = subprocess.run(cmd + [src, str(W), str(H), out, csv] + args, capture_output=True, text=True, timeout=900)
    wall = time.time() - t
    tail = r.stderr.strip().splitlines()[-1] if r.stderr.strip() else ''
    info = dict(re.findall(r'(\w+)=([0-9.]+)', tail))
    rows = [l.split(',') for l in open(csv).read().splitlines()[1:]]
    b = np.array([int(x[1]) for x in rows], float)
    us = np.array([float(x[2]) for x in rows])
    subprocess.run(['ffmpeg', '-v', 'error', '-y'] + (['-f', 'h264'] if kind == 'h264' else []) +
                   ['-i', out, '-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'yuv420p', dec], check=False)
    n, py, pc, spot = metrics(src, dec)
    res = {
        'scene': scene, 'codec': name, 'config': label, 'args': ' '.join(args), 'rc': r.returncode,
        'frames_out': len(rows), 'frames_decoded': n,
        'kbps': round(b.sum() * 8 / (N / 30) / 1000, 1), 'kbps_after_first': round(b[1:].sum() * 8 / ((N - 1) / 30) / 1000, 1),
        'first_bytes': int(b[0]), 'first_ms': round(us[0] / 1000, 2),
        'max_bytes_after_first': int(b[1:].max()), 'p95_bytes': int(np.percentile(b[1:], 95)),
        'ms_med': round(float(np.median(us[1:])) / 1000, 2), 'ms_p95': round(float(np.percentile(us[1:], 95)) / 1000, 2),
        'ms_max': round(float(us[1:].max()) / 1000, 2), 'ms_mean': round(float(us[1:].mean()) / 1000, 2),
        'cpu_ms_per_frame': round(float(info.get('cpu_ms', 0)) / N, 2), 'maxrss_mb': round(float(info.get('maxrss_kb', 0)) / 1024, 1),
        'init_ms': round(float(info.get('init_us', 0)) / 1000, 2), 'lag_frames': info.get('max_lag_frames'),
        'psnr_y': py, 'psnr_c': pc, 'ssim_y': ssim(src, dec), 'f59': spot.get(59), 'last': spot.get(N - 1), 'wall_s': round(wall, 1),
    }
    if not keep:
        os.remove(out)
    os.remove(dec)
    return res


if __name__ == '__main__':
    only = os.environ.get('ONLY')
    with open(f'{S}/out/results.jsonl', 'a') as f:
        for scene in sys.argv[1:]:
            for name, label, cmd, args, kind in configs():
                if only and only not in name:
                    continue
                try:
                    res = run(scene, name, label, cmd, args, kind)
                except Exception as e:  # noqa
                    res = {'scene': scene, 'codec': name, 'config': label, 'error': repr(e)}
                f.write(json.dumps(res) + '\n')
                f.flush()
                print(res.get('scene'), name, label, res.get('kbps'), res.get('ms_med'), res.get('ms_p95'), res.get('psnr_y'), res.get('error', ''), flush=True)
