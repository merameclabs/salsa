# vttest goldens

`vttest.sh` compares the gateway's screen at each of these vttest screens with the file of the
same name. Each file is the screen's 24 rows, right-trimmed, one per line, exactly as
`GET /api/dev/sessions/{id}/snapshot` reports them in `lines`.

**What they come from:**
- vttest 2.7 (20251205) from the pinned nixpkgs, run as `vttest -u 24x80.80` on an 80×24 terminal
  with `TERM=xterm-256color` and `LANG=C.UTF-8`.
- The engine is libghostty-vt 0.2.2 at Ghostty `a887df42`, with Salsa's pinned modes: DEC mode
  2027 and DEC mode 40 always off, so DECCOLM is ignored.
- They were recorded with a throwaway harness on that engine, and every screen was checked against
  the instruction vttest prints on it.

**The screens:**

| Files | vttest | What the screen claims |
|---|---|---|
| `1.1`–`1.6` | menu 1, cursor movements | a frame of `*` and `+` with a frame of `E`s in the middle; autowrap with the letters `I`…`Z` on both margins; four identical `A B C …` lines; "This is a correct sentence" |
| `2.1`–`2.15` | menu 2, screen features | three full lines of `*`; two identical tab-stop lines; the 80-column lines; soft and jump scroll regions; origin mode (the bottom line, then the top line); the graphic-rendition layout; save/restore cursor with a 5 × 4 block of `A`s and the DEC line-drawing characters (`─`, `◆`) |
| `8.1`–`8.14` | menu 8, VT102 insert/delete | the accordion (`A`…`X`), "Top line: A's, bottom line: X's", insert mode `A***…***B`, delete character `AB`, the staggered right column, and the ANSI insert-character line |

**Why some screens keep parts of the previous one:**
- vttest runs each of its "132 column" passes (`1.2`, `1.4`, `8.8`–`8.14`) after sending DECCOLM,
  and relies on DECCOLM's screen clear.
- Salsa pins mode 40 off, so DECCOLM does nothing, like xterm with `c132` off and the Ghostty app's
  defaults.
- So `1.3` and `1.4` keep the border of `1.2` in their top two and bottom three rows, and `1.4`
  overprints the previous screen's heading. The letters on both margins, which are what the
  autowrap test checks, are still right.

**Rules:**
- These files are the expected screens. If the gateway differs from one because of engine
  behaviour, that is a decision to make about the engine: a change never edits them to pass.
- Attributes (bold, underline, blink, inverse) aren't in the text. They are looked at by eye in
  the browser.
