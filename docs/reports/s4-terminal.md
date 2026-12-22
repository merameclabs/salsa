# S4: terminal engine pair

**Recommendation:** keep libghostty-vt + ghostty-web, pinned to ghostty-web 0.4.0 with the
workarounds below, and with grapheme clustering (mode 2027) pinned off. The pass with a real
screen reader has not been made.

**Measured at:** `16e5abea` (October 2026, one full run of the repository's checks; a commit of the
history before the repository was published).

S4 is the plan's spike on the terminal engine pair: libghostty-vt in the gateway and ghostty-web
in the browser, against the fallback of alacritty_terminal and xterm.js. This report is its
evidence: differential fuzzing of the two engines, conformance, query coverage, echo latency (T3)
and what was found in each engine. Its numbers are from one machine, a shared arm64 VM, over
loopback. It describes the page as it was then; the web app has since replaced that page.

## Recommendation

PLAN §10's exit criterion for S4, item by item:

| Criterion | Result |
|---|---|
| Zero divergence under fuzzing | **Met:** 0 divergent cases in 100,000 seeded cases (1,000 of them 64 KiB long), 0 ghostty-web exceptions, 0 diffs outside the restricted subset. |
| vttest and esctest pass | **Met:** 35 vttest screens equal their goldens; esctest 317 of 470 with every failure categorised. |
| Every query is answered | **Met:** 42 of 42, gateway p99 0.078 ms. |
| T3 | **Met** against the checks' limits on one machine: predicted echo p95 15.7 ms (≤ 1 vsync), in the first frame; on screen p95 32.5 ms with no injected latency; model echo p50 2.2–2.5 ms. The on-screen echo is RTT + up to 2 vsyncs, not 1, because of Chrome's input-deferral scheduling (T3 below); this caveat applies to any WebSocket-fed web client, not just to the engine pair. |
| Screen-reader pass | **Not made yet** (built and automated as far as a browser allows). |

Zero divergence needed four fixes in Salsa, listed under the fuzzing section. Two of them work
around ghostty-web 0.4.0 bugs (a variation selector or mark in the last column, and a wide
character at the end of the row above an overwrite), and one of those is a normalisation in the
gateway's snapshot. A matched ghostty-web build from the gateway's Ghostty commit would make both
unnecessary, but nothing measured here requires one. The xterm.js fallback would trade these two
known, contained quirks for a width provider and a CUP after every non-ASCII run, with no
evidence that it would do better.

Mode 2027 should stay pinned: with it on, 83 % of cases diverge, and the gateway's own engine
segfaults on 0.3 % of them.

## Differential fuzzing

**Cases:** 100,000

**Divergent cases:** 0

**How:** `checks/04-terminal-client/fuzz.sh`: four shards of `salsa-dev fuzz term` (the gateway's libghostty-vt,
`snapshot()` and `encode_diff`, with the adapter's catch-up through history) piped into
`web/tests/fuzz/ghostty-web.ts` (ghostty-web 0.4.0's own WASM terminal in Node, a fresh instance
per case, set up by `web/src/emulator.ts` as the page sets it up). Each case is a seeded geometry
(8–120 × 2–50) and a `fuzz_stream` of 2 KiB (64 KiB for every hundredth seed), fed in chunks of
1–256 bytes.

**This run:** 2,164,378 diffs; 578,450 compared steps; 970,289,832 compared cells.

| Kind | Divergent cases |
|---|---|
| text, width, fg, bg, flags, link | 0 each |
| cursor, alt_screen, scrollback | 0 each |
| crash (ghostty-web threw) | 0 |
| subset violations (diffs) | 0 |
| gateway engine crashes | 0 |

**The comparator works:** 200 self-test cases, each with one cell of its last expected screen
corrupted, were all flagged: 34 text, 34 width, 33 fg, 33 bg, 33 flags, 33 link. Nothing is
normalised in the comparison.

**Fixes made in Salsa** (the calibration started at about 1.5 %, and the first `fuzz_stream` run at
15 %):

1. **The last column keeps one code point** (snapshot normalisation, `salsa-term`
   `normalize_row`, test `snapshot_keeps_one_code_point_in_the_last_column`). After a base in the
   last column the cursor waits to wrap; ghostty-web then drops a following VS15 or VS16, and
   attaches a combining mark or ZWJ to the cell before. The gateway's engine keeps them with the
   base. The snapshot (so the viewers' diffs and the agents' view) now keeps only the base there.
   Reproducer: in a 5-column terminal, `abcd❤️` (ghostty-web shows `❤`) and `abcde` + U+0301
   (ghostty-web shows `d́` then `e`).
2. **The encoder repairs a wide character that ends the row above** (`encode.rs`
   `repair_wide_end`, test `encoder_repairs_a_wide_end_after_a_column_0_overwrite`). When
   ghostty-web prints over a wide character (or its tail) in column 0 or 1 with a cell of
   another width, it marks the previous row's last cell narrow, as if it were the spacer that
   wraps a wide character, even when it is the tail of a wide character in the last two columns.
   The encoder rewrites that wide character (wide over wide changes nothing else). Reproducer, 6
   columns: `EEEEＡ ESC[2;1H 中 ESC[2;1H x`: row 0's last cell becomes width 1.
3. **RIS scrolls no line** (`scan.rs` `Split::Reset`, test `ris_scrolls_no_line_off`). RIS drops
   the engine's history, and the scrolled-line counter took the lost anchor row for a screenful
   scrolling off. The encoder then pushed a phantom gap: a marker and a run of line feeds. Those
   runs, over rows holding hyperlinks and graphemes, were what crashed ghostty-web (F5 below): all
   34 crashes in the first 200 long cases went away with this fix.
4. **Leaving the alternate screen keeps the lines scrolled meanwhile** (`encode.rs`, test
   `leaving_the_alternate_screen_keeps_lines_scrolled_meanwhile`). A full diff back to the
   primary screen now pushes the lines the primary screen scrolled in the same feed into the
   client's scrollback, all of them while the history holds them.

The generator also catches up through history as the adapter does (`Terminal::catch_up`), so a
case only skips lines (with a gap marker) when the history lost them, as in a real session.

**Divergence left:** none. Each case reproduces with
`salsa-dev fuzz term --seed-base S --cases 1 | node web/tests/fuzz/ghostty-web.ts --explain`.

## Grapheme clustering (mode 2027)

10,000 cases (seeds 0–9,999, 100 long) with clustering unpinned on the gateway and on in
ghostty-web: **8,262 divergent (82.6 %)**, by kind text 8,099, width 7,785, fg 5,418, bg 4,803,
flags 2,440, link 1,497, scrollback 441; no ghostty-web exception. An earlier measure found 224 in 1,000
with `random_stream`; `fuzz_stream` adds far more clusters (ZWJ, regional indicators, VS15/VS16,
Devanagari conjuncts), and clusters written in pieces across diffs can't be rebuilt in the
restricted subset.

**The gateway's engine crashed on 30 of them** (0.3 %): libghostty-vt segfaults in
`terminal.page.Page.moveGrapheme` (`src/terminal/page.zig:1630`), called from
`Terminal.print` (`Terminal.zig:1015`), while printing U+0937 after `क्` with clustering on.
Seed 395 reproduces it (`salsa-dev fuzz term --seed-base 395 --cases 1 --mode2027 on`). The
generator makes cases in worker processes so such a crash costs only that case (`gateway_crashes`).

Mode 2027 stays pinned off. Zero divergence is far away with it on, and the crash is a reason to
keep it off on the gateway regardless of the client.

## Conformance: vttest and esctest

As this run confirmed them (`03/term.vttest`, `03/term.esctest`):
- **vttest:** the 35 screens of menus 1, 2 and 8 equal their goldens on the gateway and in the
  client; menu 6's reports say OK.
- **esctest:** 470 tests in 65 classes: 317 passed, 24 known bugs, 17 skipped, 112 failed. The
  failures by category: 37 engine, 63 xterm (xterm-only features and xterm's own choices), 11
  unsupported, 1 policy (`testdata/term/esctest-expected.tsv`). The engine ones are findings
  1–14 below.

## Query coverage

All 42 queries answered (`03/term.queries`), 0 unanswered:
- `query_gateway_p99` **0.078 ms** (limit 1 ms);
- `query_rtt_p95` **0.205 ms** (limit 3 ms; answered locally, faster than a client round trip).

## T3: echo latency

| Measure | This run | Limit | Plan target |
|---|---|---|---|
| Model echo (SSH, gateway) | p50 2.515 ms, p95 2.884 ms | 3.0 / 6.0 ms | the model within RTT + 2 ms |
| Model echo (engine + diff) | p50 2.207 ms, p95 2.553 ms | 3.0 / 6.0 ms | the model within RTT + 2 ms |
| On screen, no injected latency | p50 25.0 ms, p95 32.5 ms, max 33.9 ms, n 124 | 33 ms | on screen within RTT + 1 vsync |
| Predicted echo, 100 ms injected | p50 8.7 ms, p95 15.7 ms, max 17.7 ms, n 210 | 20 ms | within 1 vsync (16.7 ms) |
| Predicted echo, frames | at most 1 | 1 | in the first frame after the key |
| Mispredictions at a shell prompt | 0 of 210 shown | 0 | — |

The on-screen echo is about the time to the next frame plus one frame, whatever the round trip.
The diff reaches the net worker about 4 ms after the key (a debug build), but the page receives
the worker's message only just after the next frame starts, so the echo is painted in the frame
after that. The cause is Chromium's `DeferRendererTasksAfterInput` scheduler feature, which is on
by default (Playwright stopped disabling it in its PR #35573): after a discrete input event, the
renderer defers deferrable tasks until the next frame has been produced. Measured here
(Chromium `chromium-1248`, 30 keys 25 ms apart):
- feature on (the default): the page received every echo 0.5 ms after a frame start, however
  early the worker had it; echo to frame 17–33 ms;
- `--disable-features=DeferRendererTasksAfterInput`: the page received each echo 0.2 ms after the
  worker; echo to frame 4.7–20.7 ms, so within RTT + 1 vsync;
- the worker posting through a `MessageChannel` port instead of `self.postMessage`: unchanged
  from the default. A WebSocket on the main thread wouldn't help either: Chromium's task-type
  table lists WebSocket tasks as deferrable.

So with Chrome's defaults, a web client fed by a WebSocket or a worker shows the echo within
RTT + 2 vsyncs, not RTT + 1, when the RTT is under a frame. The p95 then sits at about 32.5–33 ms by construction, within 0.5 ms
of the 33 ms limit. Typeahead's predicted echo doesn't depend on any of this: the overlay is
drawn in the keydown handler itself.

## Screen reader

**Built** (`web/src/screen-reader.ts`):
- a **"Screen reader mode"** toggle (`aria-pressed`) in the status bar above the targets, off by
  default and remembered in `localStorage`;
- a visually hidden **mirror** of the terminal's rows (`role="list"`, one `listitem` per row, the
  rows as the gateway's snapshot reads them), rewritten at most every 100 ms;
- a visually hidden **`aria-live="polite"` log**, in the page from load, that announces new
  output 100 ms after the first change: per line (numbered absolutely, so scrolling doesn't
  repeat lines), the new suffix or the whole changed line, plus lines that scrolled off unseen,
  capped at 2,000 characters; characters the user typed in the last 5 s aren't announced again
  when echoed (they stay in memory, never in the DOM);
- the canvas is `aria-hidden` while the mode is on.

**Automated:** three unit tests and four e2e tests (`screen-reader.spec.ts`), and `@sr-perf`: the
longest main-thread task during a 5 s flood with the mode on was 0 ms (limit 100 ms).

**The pass:** with Orca, NVDA or VoiceOver, turn on "Screen reader mode", open
dev-ssh, run `echo hello` (spoken once, as `hello` and the new prompt, not the typed command) and
`ls /`; in browse or review mode read every row, prompt included; in `less /etc/services` page
with Space, review the rows and quit with `q`. **Result: not made yet.**

## Engine findings

**The engine's 14** (libghostty-vt 0.2.2, Ghostty a887df42), unchanged:
1. DECSTR (`CSI ! p`) is ignored.
2. DECSCL is ignored.
3. ANSI-mode DECRQM and every DCS are dropped (Salsa answers them).
4. RIS keeps colours a program set with OSC 4 and OSC 10 (and the browser follows the engine).
5. TBC 0 toggles a stop; `CSI g` without a parameter is rejected.
6. Backspace moves past a DECSLRM left margin.
7. With origin mode, CHA, HPR and VPR offset by the margins twice.
8. `#RGB` colours are scaled to the full range.
9. Reverse wrap follows xterm patch 383.
10. Xcms colour spaces and xterm's special colours aren't implemented.
11. `is_mouse_tracking()` reflects the mode bits, not the mode in effect.
12. Kitty graphics compiled out still replies with an error.
13. A title over 1,024 bytes is cut at byte 1,024 and can end up empty.
14. DECCOLM needs mode 40, which Salsa pins off.

**F1–F9, expected of ghostty-web 0.4.0 before the spike:**
- **F1, no colour operations:** confirmed in effect: Salsa resolves OSC 4/10/11/12 into cells and
  `Diff.colors`, and the browser shows exactly what the query answers report (`term.colors`,
  `programs' colours reach the browser`).
- **F2, colour 0 means the default:** confirmed: without `0x1000000 | rgb`, SGR 40 renders
  `0x1d1f21` (`palette black renders black` fails); with it, all colours are exact.
- **F3, black backgrounds skipped:** confirmed; `installBlackBackground` fills them.
- **F4, one instance per terminal:** followed (each emulator and each fuzz case gets its own
  instance), not re-measured.
- **F5, one terminal can crash:** corrected. The crashes need hyperlinks and graphemes in rows that
  scroll through long runs of line feeds; Salsa's phantom gaps after RIS produced those runs (fix
  3). A 545-token reduction from seed 599 (before the fix) is repeated `OSC 8 ;; https://…`
  opens on wide and multi-codepoint cells, a decomposed `é`, and several hundred line feeds at the
  bottom row of a 111 × 42 terminal. After the fix: 0 crashes in 100,000 cases. Removing either
  the links or the graphemes from that reduction also removes the crash; so does nothing else
  tried (explicit link ids helped in 2 of 4 seeds). The page still recovers from a crash
  (`the terminal recovers when its emulator crashes`).
- **F6, `getViewport()` needs `update()`:** confirmed; the harness and the page call it first.
- **F7, mode 2027 starts on:** confirmed; `EMULATOR_INIT` turns it off.
- **F8, what a cell exposes:** confirmed, with one correction: a spacer *head* (a wide character
  wrapped from the last column) also reports width 0, like a tail. Salsa never sends one: the
  gateway's spacer head is a blank cell.
- **F9, theme changes after `open()`:** confirmed; the page applies `Diff.colors` with the
  renderer's `setTheme` and redraws.

**New:**
- **N1.** ghostty-web drops a variation selector after a narrow base in the last column and
  attaches a combining mark or ZWJ to the cell before (fix 1).
- **N2.** ghostty-web marks the row above narrow at its end when column 0 or 1 is overwritten
  across widths (fix 2).
- **N3.** libghostty-vt segfaults in `Page.moveGrapheme` with mode 2027 on (30 of 10,000 cases).
- **N4.** ghostty-web's `scrollbackLimit` doesn't bound the scrollback in lines: with 1,000, a
  terminal kept 1,769 lines. The fuzz compares the newest 200 lines both sides keep.
- **N5.** ghostty-web's `write()` throws `RangeError: offset is out of bounds` on empty data. Diffs
  are never empty.
- **N6.** Chromium (`DeferRendererTasksAfterInput`, on by default) delivers the net worker's
  messages only after the frame that follows a key press, which costs the on-screen echo a frame
  (T3 above). It's the browser's behaviour, not ghostty-web's.

## Known differences

What ghostty-web 0.4.0's cells don't expose, so the fuzz can't compare it (F8), and what its
renderer can't draw:
- **Underline style and colour:** cells carry one underline flag. The gateway sends `4:x` styles
  and `58` colours; the browser draws every style as a single line in the text colour.
- **Overline:** sent, neither exposed nor drawn.
- **The title:** the page doesn't show it; OSC 2 is in the subset and the engine keeps it.
- **The cursor's colour and shape:** not exposed by `getCursor()` (always "block"); the cursor
  colour is applied to the renderer from `Diff.colors`, and DECSCUSR is in the subset.
- **Blink:** exposed but not drawn by the renderer; `web/src/blink.ts` blinks it.
- **Faint:** drawn at half opacity, not as a dimmed colour.
- **The last column:** after normalisation (fix 1), a narrow last-column cell shows only its base,
  on the gateway's screen as in the browser.
