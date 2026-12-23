#!/usr/bin/env bash
set -euo pipefail
S=${SPIKE_DIR:?}
p() { grep "^$1 " $S/devpkgs.txt | cut -d' ' -f2; }
A=$(p libaom.dev) AL=$(p libaom.out) V=$(p libvpx.dev) VL=$(p libvpx.out) SV=$(p svt-av1)
mkdir -p $S/bin
cd $S/c
gcc -O2 -DUSE_AOM -I$A/include enc_av.c -o $S/bin/enc_aom -L$AL/lib -Wl,-rpath,$AL/lib -laom
gcc -O2 -I$V/include enc_av.c -o $S/bin/enc_vpx -L$VL/lib -Wl,-rpath,$VL/lib -lvpx
gcc -O2 -I$SV/include enc_svt.c -o $S/bin/enc_svt -L$SV/lib -Wl,-rpath,$SV/lib -lSvtAv1Enc
ls -la $S/bin $AL/lib $VL/lib $SV/lib
