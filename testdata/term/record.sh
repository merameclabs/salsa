#!/usr/bin/env bash
# Records the terminal fixture corpus: the raw PTY output of real
# programs at a fixed size, via `script -q`. Run inside the dev shell, from the repository root:
#   bash testdata/term/record.sh
# The recordings depend on the programs' versions and timing, so rerunning changes the bytes;
# the tests only need each fixture to be real terminal output of its kind.
set -euo pipefail
cd "$(dirname "$0")"
work=$(mktemp -d "${TMPDIR:-/tmp}/salsa-fixtures.XXXXXX")
trap 'rm -rf "$work"' EXIT
export SHELL=$(command -v bash) TERM=xterm-256color LANG=C.UTF-8 LC_ALL=C.UTF-8 HOME="$work"

# record NAME COLS ROWS DESCRIPTION COMMAND [INPUT-SCRIPT]
# INPUT-SCRIPT is bash that writes the keystrokes to stdout, with sleeps between them.
record() {
  local name=$1 cols=$2 rows=$3 description=$4 command=$5 input=${6:-}
  local log="$work/$name.log"
  (if [[ -n $input ]]; then bash -c "$input"; else sleep 0.1; fi) |
    script -q -E never -O "$log" -c "stty cols $cols rows $rows; $command" >/dev/null
  # Drop script's header line and its trailing "Script done" line.
  python3 - "$log" "$name.bin" <<'PY'
import sys
data = open(sys.argv[1], "rb").read()
data = data[data.index(b"\n") + 1:]
end = data.rfind(b"\nScript done on ")
if end >= 0:
    data = data[:end]
open(sys.argv[2], "wb").write(data)
PY
  jq -n --argjson cols "$cols" --argjson rows "$rows" --arg description "$description" \
    '{cols: $cols, rows: $rows, description: $description}' >"$name.json"
  echo "$name: $(stat -c %s "$name.bin") bytes"
}

# A directory with every kind of entry `ls --color` distinguishes.
mkdir -p "$work/ls/dir" "$work/ls/sticky"
chmod +t "$work/ls/sticky"
touch "$work/ls/plain.txt" "$work/ls/archive.tar.gz" "$work/ls/image.png"
printf '#!/bin/sh\n' >"$work/ls/run.sh" && chmod +x "$work/ls/run.sh"
ln -s plain.txt "$work/ls/link" && ln -s missing "$work/ls/broken"
mkfifo "$work/ls/fifo"
for i in $(seq 1 12); do touch "$work/ls/file-$i.log"; done
record ls-color 80 24 "ls -la --color=always over files, directories, links and a fifo" \
  "cd $work/ls && ls -la --color=always && ls --color=always -F"

seq 1 400 | sed 's/^/line /' >"$work/text.txt"
cat ../../crates/salsa-term/src/encode.rs >"$work/code.rs"
record vim 80 24 "vim with syntax highlighting: scroll, search, split, quit" \
  "vim -u NONE -N -c 'syntax on' -c 'set number hlsearch' $work/code.rs" \
  "sleep 0.5; printf '\x06'; sleep 0.3; printf '\x06'; sleep 0.3; printf '/Writer\r'; sleep 0.3; printf ':vsplit\r'; sleep 0.3; printf 'Gzz'; sleep 0.3; printf ':qa!\r'; sleep 0.3"

sleep 300 &
victim=$!
record htop 80 24 "htop showing one process, then quit" "htop -p $victim -d 5" \
  "sleep 1.2; printf 'q'; sleep 0.3"
kill "$victim" 2>/dev/null || true

record less 80 24 "less: page down twice, search, quit" "less $work/text.txt" \
  "sleep 0.4; printf ' '; sleep 0.2; printf ' '; sleep 0.2; printf '/line 77\r'; sleep 0.2; printf 'q'; sleep 0.2"

record unicode-wide 80 24 "CJK, ZWJ emoji, flags, VS16 and combining marks" "printf '%s\n' \
  '漢字かなカナ 中文字符 한국어 全角ＡＢＣ' \
  'ZWJ: 👩‍💻 👨‍👩‍👧‍👦 🏳️‍🌈 🧑🏽‍🚀' \
  'Flags: 🇯🇵 🇺🇸 🇩🇪 🇧🇷 🇺🇦' \
  'VS16: ❤️ ☺️ ✌️ ⚠️ ↔️ ☀️ vs text ❤ ☺ ✌' \
  'Combining: é ñ ü å a̐ o̲ x̧̊ Z̤͔ͧ̑̓ ḛ̈' \
  'Mixed: a中b👍c🇫🇷dé漢e' \
  '│box│drawing│ ┌─┬─┐ ╔═╗ ▁▂▃▄▅▆▇█' \
  && printf '%s' '中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中中x中' && printf '\n'"

record alt-screen 80 24 "enter the alternate screen, draw a framed UI, leave, and print again" "printf 'before 1\nbefore 2\n'; \
  printf '\033[?1049h\033[H\033[2J\033[7m%-80s\033[0m' ' alt screen'; \
  for r in \$(seq 3 21); do printf '\033[%d;5H\033[34m│\033[0m row %02d of the framed view \033[%d;70H\033[34m│\033[0m' \$r \$r \$r; done; \
  printf '\033[24;1H\033[7m%-79s\033[0m' ' status: alt'; sleep 0.2; \
  printf '\033[?1049l'; printf 'after\n'; printf '\033[?1049h\033[1;1Hagain\033[?1049l'; printf 'done\n'"

record truecolor 80 24 "24-bit colour gradients, 256-colour cubes, and SGR attributes" "for row in \$(seq 0 7); do \
  for col in \$(seq 0 39); do r=\$((col * 6)); g=\$((row * 32)); b=\$((255 - col * 6)); \
  printf '\033[48;2;%d;%d;%dm\033[38;2;%d;%d;%dm#' \$r \$g \$b \$b \$r \$g; done; printf '\033[0m\n'; done; \
  for i in \$(seq 16 231); do printf '\033[38;5;%dm*' \$i; done; printf '\033[0m\n'; \
  printf '\033[1mbold\033[22m \033[2mfaint\033[22m \033[3mitalic\033[23m \033[4munder\033[24m \033[4:3mcurly\033[4:0m \033[58;2;255;0;0m\033[4mred-under\033[0m \033[5mblink\033[25m \033[7minverse\033[27m \033[9mstrike\033[29m \033[53mover\033[55m\n'"

record long-wrap 80 24 "long lines that wrap across rows, with colour" "for i in 1 2 3 4 5; do \
  printf '\033[3%dm' \$i; for j in \$(seq 1 60); do printf 'w%02d-%d ' \$j \$i; done; printf '\033[0m\n'; done"

record scroll-burst 80 24 "seq 1 5000" "seq 1 5000"
