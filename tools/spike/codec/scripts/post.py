#!/usr/bin/env python3
"""post.py: the kept streams for the browser decode test, and the functional checks of the controls
salsa encode uses (forced key frame, retarget with no key frame, per-frame quantizer, temporal layers,
active map, the encoder's own reconstruction)."""
import os, subprocess, sys
import numpy as np

S = os.environ['SPIKE_DIR']
W, H = 1280, 800
FS = W * H * 3 // 2
D = f'{S}/streams'
os.makedirs(D, exist_ok=True)
AOM, VPX, SVT, H264 = f'{S}/bin/enc_aom', f'{S}/bin/enc_vpx', f'{S}/bin/enc_svt', f'{S}/rs/target/release/h264enc'


def enc(cmd, scene, name, ext, *args):
    out, csv = f'{D}/{name}.{ext}', f'{D}/{name}.csv'
    r = subprocess.run([cmd, f'{S}/cap/{scene}.yuv', str(W), str(H), out, csv, *args], capture_output=True, text=True)
    rows = np.loadtxt(csv, delimiter=',', skiprows=1)
    err = [l for l in r.stderr.splitlines() if 'failed' in l or 'error' in l.lower()]
    return rows, r.stderr.strip().splitlines()[-1], err


def kbps(rows, a, b):
    return rows[a:b, 1].sum() * 8 / ((b - a) / 30) / 1000


def decode_last(path, kind='ivf'):
    r = subprocess.run(['ffmpeg', '-v', 'error', '-i', path, '-fps_mode', 'passthrough', '-f', 'rawvideo', '-pix_fmt', 'yuv420p', '-'], capture_output=True)
    return len(r.stdout) // FS, np.frombuffer(r.stdout[-FS:], np.uint8)


what = sys.argv[1:] or ['streams', 'controls', 'active']
if 'streams' in what:
    for scene in ('scroll', 'video'):
        enc(H264, scene, f'{scene}-h264', 'h264', 'bitrate=3951000')
        enc(AOM, scene, f'{scene}-av1', 'ivf', 'cpu=10', 'threads=1', 'bitrate=3951')
        enc(VPX, scene, f'{scene}-vp9', 'ivf', 'codec=vp9', 'cpu=8', 'threads=1', 'bitrate=3951')
        enc(VPX, scene, f'{scene}-vp8', 'ivf', 'codec=vp8', 'cpu=6', 'threads=1', 'bitrate=3951')
        enc(SVT, scene, f'{scene}-svt', 'ivf', 'rtc=1', 'scm=1', 'pred-struct=1', 'keyint=-1', 'lookahead=0', 'preset=10', 'lp=1', 'rc=2', 'tbr=3951')
    for tl in (2, 3):
        rows, tail, err = enc(AOM, 'scroll', f'scroll-av1-tl{tl}', 'ivf', 'cpu=10', 'threads=1', 'bitrate=3951', f'tl={tl}')
        print(f'libaom L1T{tl}: {kbps(rows,0,300):.0f} kbit/s, ms med {np.median(rows[1:,2])/1000:.2f}', err)
        rows, tail, err = enc(VPX, 'scroll', f'scroll-vp9-tl{tl}', 'ivf', 'codec=vp9', 'cpu=8', 'threads=1', 'bitrate=3951', f'tl={tl}')
        print(f'libvpx-vp9 L1T{tl}: {kbps(rows,0,300):.0f} kbit/s, ms med {np.median(rows[1:,2])/1000:.2f}', err)

if 'controls' in what:
    for label, cmd, base in (('libaom', AOM, ['cpu=10', 'threads=1']), ('libvpx-vp9', VPX, ['codec=vp9', 'cpu=8', 'threads=1']), ('libvpx-vp8', VPX, ['codec=vp8', 'cpu=6', 'threads=1'])):
        rows, tail, err = enc(cmd, 'scroll', 'ctl', 'ivf', *base, 'bitrate=3951', 'keyat=100')
        keys = [int(i) for i in np.nonzero(rows[:, 3])[0]]
        print(f'{label} forced key frame at 100: key frames at {keys}, its bytes {int(rows[100,1])}, ms {rows[100,2]/1000:.1f}', err)
        rows, tail, err = enc(cmd, 'video', 'ctl', 'ivf', *base, 'bitrate=3951', 'rate2=500', 'at=150')
        keys = [int(i) for i in np.nonzero(rows[:, 3])[0]]
        print(f'{label} retarget 3951 -> 500 kbit/s at frame 150 (video scene): {kbps(rows,30,150):.0f} kbit/s before, {kbps(rows,180,300):.0f} after (frames 180-299), key frames at {keys}', err)
        if 'vp8' not in label:
            rows, tail, err = enc(cmd, 'video', 'ctl', 'ivf', *base, 'bitrate=3951', 'fq=20', 'fqat=100')
            print(f'{label} per-frame quantizer from frame 100 (20 on even, 40 on odd frames): last quantizer read back for frames 98-105: {[int(x) for x in rows[98:106,4]]}; bytes {[int(x) for x in rows[98:106,1]]}', err)
        if 'vp8' not in label:
            rows, tail, err = enc(cmd, 'scroll', 'ctl', 'ivf', *base, 'bitrate=3951', f'recon={D}/recon.yuv')
            n, last = decode_last(f'{D}/ctl.ivf')
            rec = np.fromfile(f'{D}/recon.yuv', np.uint8)
            same = rec.size == last.size and bool((rec == last).all())
            print(f'{label} encoder reconstruction of the last frame equals the decoder\'s (ffmpeg): {same}' + ('' if same or rec.size != last.size else f' (max diff {int(np.abs(rec.astype(int)-last.astype(int)).max())}, differing {float((rec!=last).mean()):.4f})'), err)

if 'active' in what:
    print('| codec | scene | active map | kbit/s | ms med | ms p95 | cpu ms/f | PSNR-Y last frame |')
    print('|---|---|---|---|---|---|---|---|')
    for label, cmd, base in (('libaom cpu10', AOM, ['cpu=10', 'threads=1']), ('libvpx-vp9 cpu8', VPX, ['codec=vp9', 'cpu=8', 'threads=1'])):
        for scene in ('typing', 'scroll', 'drag', 'video'):
            src_last = np.fromfile(f'{S}/cap/{scene}.yuv', np.uint8, offset=FS * 299)
            for a in (0, 1):
                rows, tail, err = enc(cmd, scene, 'act', 'ivf', *base, 'bitrate=3951', f'active={a}')
                n, last = decode_last(f'{D}/act.ivf')
                d = (src_last[:W * H].astype(float) - last[:W * H]) ** 2
                cpu = float(tail.split('cpu_ms=')[1].split()[0]) / 300
                print(f'| {label} | {scene} | {a} | {kbps(rows,0,300):.0f} | {np.median(rows[1:,2])/1000:.2f} | {np.percentile(rows[1:,2],95)/1000:.2f} | {cpu:.2f} | {10*np.log10(255*255/d.mean()):.2f} | {err if err else ""}')
