#!/usr/bin/env bash
# The royalty-free codec spike's measurements, start to end (bash, inside the dev shell):
#
#   SPIKE_DIR=$(mktemp -d) SALSA=$PWD tools/spike/codec/scripts/all.sh
#
# It captures four 10 s scenes (typing, scroll, drag, video) at 1280 x 800 and 30 fps from an Xfce
# desktop on Xvfb, encodes each with OpenH264 as `salsa encode` configures it (the vendored crate),
# libaom, libvpx (VP9 and VP8), SVT-AV1 and rav1e (nixpkgs' libraries, drivers in ../c and ../rs),
# and writes one JSON line per run to $SPIKE_DIR/out/results.jsonl; scripts/report.py
# cbr|ladder|matched prints the tables. The video scene needs a clip at $SPIKE_DIR/dl/bbb.mp4
# (the spike used test-videos.co.uk's Big_Buck_Bunny_720_10s_5MB.mp4). ../results holds the
# spike's own output, from a 7-core aarch64 VM.
set -euo pipefail
S=${SPIKE_DIR:?} H=$(cd "$(dirname "$0")/.." && pwd)
mkdir -p "$S"/{scripts,c,bin,cap,out,desk,dl,streams,pw}
cp "$H"/scripts/* "$S/scripts/"; cp "$H"/c/* "$S/c/"; cp "$H/scripts/decode.mjs" "$S/pw/"
for p in libaom.dev libaom.out libvpx.dev libvpx.out svt-av1; do
  echo "$p $(nix build --no-link --print-out-paths "nixpkgs#$p" | tail -1)"
done >"$S/devpkgs.txt"
bash "$S/scripts/build-c.sh"
flock /tmp/salsa-cargo.lock cargo build --release --manifest-path "$H/rs/Cargo.toml" --target-dir "$S/rs/target"
setsid "$S/scripts/desk.sh" up "$S/desk" 87 >"$S/desk/up.log" 2>&1 &
desk=$!
until grep -q ready "$S/desk/up.log" 2>/dev/null; do sleep 0.2; done
for s in typing scroll drag video; do "$S/scripts/scene.sh" "$s"; done
kill -- "-$desk" || true
for s in typing scroll drag video; do
  ffmpeg -v error -y -f rawvideo -pix_fmt bgr0 -s 1280x800 -r 30 -i "$S/cap/$s.bgr0" \
    -vf scale=out_color_matrix=bt709:out_range=pc -pix_fmt yuv420p -f rawvideo "$S/cap/$s.yuv"
  ffmpeg -v error -y -f rawvideo -pix_fmt bgr0 -s 1280x800 -r 30 -i "$S/cap/$s.bgr0" -c:v ffv1 -level 3 "$S/cap/$s.mkv"
  rm "$S/cap/$s.bgr0"
done
(cd "$S/out" && python3 "$S/scripts/run.py" scroll typing drag video)
python3 "$S/scripts/post.py" streams controls active | tee "$S/out/post.log"
for s in typing scroll drag video; do
  ffmpeg -v error -i "$S/cap/$s.mkv" -f rawvideo -pix_fmt bgr0 - | "$S/rs/target/release/tiles" 1280 800 "$S/out/tiles-$s.csv" level=1
done
# The browsers: (cd $SPIKE_DIR/pw && npm i playwright-core@<the dev shell's>) then
#   node decode.mjs chromium|firefox|webkit $SPIKE_DIR/streams scroll-av1:av01.0.05M.08 scroll-vp9:vp09.00.31.08 ...
