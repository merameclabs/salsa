# The verification harness

These tools let an agent use the software as a person does. A virtual screen shows what is
happening, real mouse and keyboard input drives it, and real terminals run interactive commands.
They are for verifying a change for real, by an agent or by a person. Their state is the
checkout's own, so two checkouts of the repository can each run a desk, a browser and terminals at
once. A parallel checkout sets `SALSA_SLOT=N` (it is "slot N" below): the dev recipes' ports are
100 × N above there, and their state directories end `-slotN`.

The examples below keep their own files under `~/scratch`, a directory on disk that is yours
(`mkdir -p ~/scratch` once); any directory outside the checkout does as well.

| Tool | What it is | State |
|---|---|---|
| `desk` | A virtual X display (Xvfb). Screenshots, mouse, keyboard and clipboard through xdotool, ImageMagick and xclip, there or on a display it didn't start (a testenv's), and a Chromium started there as on a desktop target | `.harness/desk.json`, `chromium-N.json` |
| `browser` | A Chromium (Playwright) that you drive one command at a time. Headed on the desk when one is running, headless otherwise | `.harness/browser.json`, `browser.log` |
| `term` | Real terminals (ptys) on a private tmux server, for interactive programs such as `just dev-ssh` and `just dev-embed` | `.harness/term/` |
| `embed-page` | A directory of your own as a host page on the origin `just dev-embed` lists for one, with the plain example's backend: "A page of your own on an embed origin", below | none |
| `model-proxy` | A real Anthropic model for an agent run, each request logged and Claude's check of an edited history forced: "An agent's LLM: a real model, its requests logged", below | the log you name |
| `api` | One call of Salsa's API as a person on `just dev-login` (signed in through the test IdP), as `just dev-ssh`'s dev user, or as an agent (DPoP); `api sessions` lists the open sessions' ids: "The API as a person", below | none |
| `link` | A slow link (rate each way, delay, loss) between the browser and a server, changed live: "A slow link: `link`", below | `.harness/link/` |
| `at` | Another revision's `salsa`, `salsa-dev`, `salsa-client` (and `web/dist`), built beside the checkout for a before/after measure: "Before and after", below | the `--into` directory |

Each tool's `--help` lists its commands, and after a command (`browser screenshot --help`, `term
screen --help`) prints that command's. A command typed wrong (a flag it doesn't take, one with no
value) fails with exit 2, and leaves the browser and its pages as they were. The X tools come
from the flake's pinned nixpkgs, built once into the Nix store; Playwright comes from
`web/node_modules` (`just web-install`). Nothing ever opens on the machine's own display: the
browser runs on the desk or headless, and never on Wayland.

## Worked example: Salsa's web terminal

```sh
H=tools/harness
$H/desk start                                   # DISPLAY=:90 (1280x800)
$H/term start dev -- just dev-ssh               # the server and a test sshd, in a real terminal
$H/term wait dev 'Open (https://\S+)' --timeout 300   # first builds can be slow
$H/browser start                                # headed on the desk
$H/browser open https://127.0.0.1:8443          # the app (/ opens /app/); the certificate is accepted
$H/browser click 'text=dev-ssh'                 # open a session
$H/browser wait "__salsaAppTest.of().terminalText().includes('\$')" --timeout 20

$H/desk click "$($H/browser term-cell 10 5 --screen)"   # focus the terminal with a real click
$H/desk type 'seq 1 300'
$H/desk key Return
$H/desk screenshot                                      # prints the PNG's path; Read it to look
$H/browser eval '__salsaAppTest.of().scrollbackLines().length'   # exact state, to back up what you saw
$H/desk scroll 600 400 up --clicks 10                    # the real mouse wheel
$H/browser axe                                  # accessibility: the e2e suite's axe rules; exit 1 on a violation
$H/browser open https://127.0.0.1:8443 --new --strict-tls   # fails: as a person's browser, it refuses the certificate

$H/term keys dev C-c                            # Ctrl-C to `just dev-ssh`
$H/term status dev                              # "exited 0", or the failing exit code
$H/browser stop; $H/term stop --all; $H/desk stop
```

## desk: the screen, mouse and keyboard

- `desk screenshot [PATH]` saves the whole screen as PNG and prints the path. Look at it with
  the Read tool.
- `desk click X Y [--button left|middle|right] [--double] [--mod shift,ctrl,alt]`, `desk move`,
  `desk drag X1 Y1 X2 Y2 [--mod shift] [--hold SECONDS]` and `desk scroll X Y
  up|down|left|right [--clicks N] [--mod shift,ctrl,alt]`, which holds the keys across the wheel's
  clicks (`desk scroll 640 400 down --mod shift` scrolls a browser's page sideways).
  A drag takes a quarter of a second and is held still for 50 ms before the release; a person
  stops for longer (`--hold 0.3`), which is what a timer in the page sees.
- `desk type TEXT` types character by character. `desk key KEY...` presses keys by xdotool name,
  such as `Return`, `Escape`, `ctrl+a`, `shift+Tab` or `F10`. A right-hand modifier (`Alt_R`,
  `Control_R`, `Shift_R`, `Super_R`) presses that key alone, as a person's does: `desk key Alt_R+q`
  is AltGr+Q on a layout with AltGr. (xdotool by itself presses its left twin with it.)
  Both first make sure the keys will reach a window. A display with no window manager (a
  testenv's, the desk's) keeps whatever focus a program last set: PointerRoot at first (the keys
  go to the window under the pointer), or None once a window that took the focus closes, and then
  they go nowhere, silently. Where they would reach no window, `type` and `key` give the focus to
  the display's only top-level window and say so, or refuse, listing the windows and naming `desk
  focus`.
- `desk focus [WINDOW]` gives the keyboard focus to a top-level window, by its id from `desk
  windows` or a regex of its name or class (`desk focus xterm`: a testenv's is named `env`, of
  class XTerm), or with no WINDOW to the only one there is.
- `desk clipboard` prints the system clipboard, `--primary` the selection, and `--set TEXT`
  sets it.
- `desk windows` lists the visible windows and their geometry.
- `--display WHERE`, before or after the command, acts on an X display desk didn't start: a
  testenv's desktop, such as `just dev-ssh`'s dev-vnc (the display its `dev-vnc: Xvfb :N` line
  names). WHERE is `:N`, `N`, or a file holding a testenv's `--json` line (`"display": ":N"`).
  Every command takes it but `start` and `stop`, which are the display's owner's.
- `desk chromium [URL] [--spki SPKI] [--home DIR]` starts Playwright's Chromium on the display (the
  desk's, or `--display`'s) as on a desktop target, as `web/tests/e2e/yardstick-helpers.ts` starts
  it: both read `desktop-chromium.json` (the variables it keeps of yours, its switches, its
  preferences). It has a home of its own (`.harness/chromium-N/home`, or `--home`; downloads go to
  `~/Downloads` without a question) and none of this machine's session: with your D-Bus it would ask
  your desktop portal for its file chooser, which opens nowhere the display shows, and with
  `FONTCONFIG_FILE` set empty it draws no text. Its window fills the screen. It prints its pid and
  home. `desk chromium URL` again opens URL in the running one; `desk chromium --stop` ends it (and
  `desk stop` the desk's). `--spki` trusts one certificate, as yardstick-systems' `spki`; a person's
  way past `just dev-ssh`'s is the warning's Advanced, then Proceed. Return in its GTK file chooser
  cancels (Chromium since 146): Open, or Alt+O, takes the file.
- `desk video [--size WxH] [--at X,Y]` plays ffplay's testsrc2 on the display (the desk's, or
  `--display`'s) at 30 fps, every picture different, as the e2e suite's `playVideo` does: moving
  video for a desktop session (`desk --display :N video`, dev-vnc's `:N` from `just dev-ssh`'s
  `dev-vnc: Xvfb :N` line). It returns once the window shows, and prints its pid; `desk video
  --stop` ends it. ffplay is the dev shell's (`nix develop -c tools/harness/desk …`). Its window
  takes the keyboard focus when it opens and leaves None when it closes; desk gives the focus back
  where it found it both times (to PointerRoot, never None), so the keys typed while it plays (a
  person's, through the session) don't reach ffplay, whose `q` quits it.

Coordinates are screen pixels, from the top left. A command accepts them as `X Y`, `"X Y"` or
`X,Y`, so the output of `browser term-cell --screen` and `browser screen-xy` pastes in as one
quoted argument in any shell.

## browser: the page

- `browser open URL [--new [--private] [--strict-tls]]`, `pages`, `page N` and `close [N]`.
  `--new` opens a second window, for example for a join link; it shares the first window's
  cookies and storage. `--new --private` opens it in a new browser context, with cookies and
  storage of its own, as a private window: a second person signed in beside the first.
  `pages` marks such a page `(private)`, and `page N`, `webauthn add` and the rest work on it as
  on any page.
- **Certificates.** Every context accepts certificate errors, so `just dev-ssh`'s self-signed
  certificate opens, except one opened with `--new --strict-tls`: a context of its own (as
  `--private`) that checks certificates as a person's browser does. Use it where a certificate
  error changes what the page can do: Chromium refuses WebAuthn (passkeys) on a page with one,
  which the other contexts hide. `open` fails there with the certificate's error
  (`net::ERR_CERT_AUTHORITY_INVALID`) and the page stays on Chromium's warning; `pages` marks it
  `(strict TLS)`.
- **A CA of your own.** `browser start --ca FILE` makes Chromium trust FILE's certificates (PEM)
  as roots, as a person's browser trusts an authority they added (in an NSS database, in a home of
  the browser's own): an ACME server's (Pebble's root, from its management port's `/roots/0`; Let's
  Encrypt staging's) or a private CA's. A `--new --strict-tls` page then checks the server's chain
  against them, and passkeys work there as on a real certificate.
- `browser cookies` lists the current page's context's cookies (name, domain and path, and
  `httpOnly`), and `browser cookies clear [NAME…]` removes them (all, or each NAME): a session that
  ended without the menu's Sign out (it expired, its cookie was cleared), whose page goes on as it
  was until it asks the server again (`browser reload`). A NAME the context hasn't fails, with the
  ones it has.
- `browser reload` loads the current page again and waits for its load: the page as the server
  has it now. A page shows what it read when it loaded (the Runs form its providers, a list its
  rows), so reload before you count something changed since as missing. A command that isn't one
  (`browser relaod`) exits 1 with the commands there are, in one line.
- `browser click SELECTOR` takes a Playwright selector: `'text=dev-ssh'`,
  `'data-testid=app-session-menu'` or CSS. `browser click --xy X Y` clicks page coordinates.
- `browser fill SELECTOR TEXT` sets a field's text at once, as Playwright's `fill`: it replaces
  what was there and fires `input`, for an `<input>`, a `<textarea>` or a contenteditable
  (`browser fill 'data-testid=salsa-agent-task' 'Type salsa'`; `''` empties it). `browser fill
  SELECTOR --file PATH` takes the text from a file (relative to your directory) as it is, of any
  length: an argument stops at 128 kB, which a PEM bundle passes (`browser fill
  'data-testid=app-providers-edit-key' --file key.txt`). `--file -` reads stdin, for text that
  starts with `--` too (`printf -- '--x' | $H/browser fill '#name' --file -`). `type` and
  `desk type` are for when the keys themselves matter.
- `browser select SELECTOR VALUE...` picks a `<select>`'s option(s), each by its value or its
  label (`browser select 'internal:label="Keyboard layout"' German`, in Preferences). An option
  that isn't there fails at once and lists the ones that are.
- `browser theme light|dark|system [--timeout S]` sets the app's theme as the e2e suite's
  `withTheme` does: it keeps the choice where the user's menu keeps it (`salsa.theme` in the
  page's localStorage, `THEME_KEY` in `web/app/src/theme.ts`; `system` removes it), reloads the
  page, and waits (10 s) until the page shows that theme with no colour transition still running,
  so `browser axe` straight after it reads the theme's colours, not a mix. It prints the theme in
  force (`page 0: theme dark (kept: dark) · URL`; `system` is the browser's, light here). Open the
  app first: a blank page has no storage, and a page that shows no theme fails. The menu
  (`data-testid=app-user-menu`, then `app-menu-theme-dark`) is the way a person does it; it
  switches in place, through the transition.
- `browser download SELECTOR [PATH] [--timeout S]` clicks the element and saves the file the
  click downloads (a link, an attachment, a blob URL with `download`), and prints where, the name
  the page suggested and the size. PATH is a file, or a directory to save the suggested name in;
  without it, the file goes to `$HARNESS_EVIDENCE` (or `.harness/downloads/`). A click that starts
  no download within S seconds (30) fails.
- `browser axe [--selector SEL] [--json]` runs axe-core (`web/node_modules/axe-core`) on the page,
  or on SEL's element, with the e2e suite's rules (`AXE_TAGS` in `web/tests/e2e/app-helpers.ts`:
  WCAG 2.2 AA and best practice), and prints each violation, its elements and how to fix it. It
  exits 1 when there are any. It works under Salsa's CSP, and checks the top document, not its
  iframes (open a frame's URL to check it).
- `browser overflow [--width W]… [--view V]… [--base URL] [--json]` lists what scrolls sideways
  or overflows on every route of the app, at 1280, 1024 and 768 px (or each `--width`). **Run it
  after a change to layout, before any wide e2e run.** The routes are `routes.ts`'s views. Each
  route is loaded fresh at each width, as it opens by default, in a context of the command's own
  that has the current page's cookies. Your page is left as it was. For each route it prints
  `ok`, or what it found, each with its test id (or its tag inside the nearest test id). It
  exits 1 when something counts (`✗`):
  - `page`: the page scrolls sideways.
  - `past`: an element reaches past the window, with no box between it and the window that
    scrolls or clips.
  - `clips`: a box hides what it holds, with no ellipsis.
  - `scrolls`: a box (a table's region) scrolls sideways. It counts at 1280 px and up only:
    narrower, a table may scroll in its region.
  - `scrollbar`: a list that scrolls only when it must resizes something outside it as its
    scrollbar comes and goes, so the page moves when the list starts or stops scrolling
    (`✗ scrollbar app-tabs by 1 px (it resizes app-panel-dev-ssh)`: the tabs above a session's
    screen before ux-workspace's fix, where a remote desktop was resized when a tab opened). Each
    such list is measured with its scrollbar and without, whether it scrolls now or not, so one
    tab is enough to show it. It counts at every width, and is found only where scrollbars take
    room (the harness's Chromium, above). The measure can't see a layout that moves for another
    reason when a list starts to scroll (a script that measures it, a font loaded late): for that,
    put the list in that state in headed Chromium on the desk and look.
  - `truncates`: an ellipsis. It is listed (`·`) and never counts.

  For a box, it also names the widest thing inside it
  (`✗ scrolls app-admin-table-region by 978 px (widest inside: app-admin-table, 2000 px wide)`).
  A box made to scroll sideways (`SCROLLS_BY_DESIGN` in `app-overflow-helpers.ts`: the tabs
  above a session's screen, with more sessions open than they have room for) is listed, and
  doesn't count.
  Open the app on the server first:
  - On `just dev-ssh`, it covers the admin's 25 routes in about 12 s.
  - On `just dev-login`, signed in as frank (see "The users"), it covers the person's and
    people's pages, and the signed-out ones (sign-in, setup, invite) in a context without the
    cookies.

  The last lines name what wasn't shown on that server, and why. `--here` measures the current
  page as it is, at its size: the state you set up yourself (five sessions' tabs open, a menu
  open). `web/tests/e2e/app-overflow.spec.ts` runs the same measure at 1280 and 768 for every
  change to the app (`app.overflow`). A new route needs a visit in `app-overflow-helpers.ts`:
  the spec and the command fail without one.
- `browser type TEXT`, `press KEY...` (Playwright names such as `Enter`, `Control+C`,
  `ArrowUp`) and `insert TEXT` (as an IME commit or a paste).
- `browser eval EXPR` prints the result of a JavaScript expression in the page.
  `browser wait EXPR [--timeout S]` waits until it is truthy (a navigation under it, as a form is
  submitted, is "not yet": it reads the new page), and
  `browser wait-text TEXT [--selector SEL]` waits for visible text.
- `browser screenshot [PATH] [--full] [--selector SEL]` captures the page alone.
- `browser console` shows console messages and page errors since the start.
- `browser resize W H` resizes the window (the viewport, headless or in Firefox), and prints the
  page's size. A headed Chromium window is never under 500 px wide, so `resize 375 740` there
  refuses, puts the window back, and says to `browser stop` and `browser start --headless --size
  375x653` (the page that window would have had): a phone's width is headless. In Firefox, headed
  too, W H is the page's size: `resize 375 740` gives a page of 375 × 740 at the left of a window
  that stays 500 px wide.
- `browser screen-xy X Y` converts page coordinates to desk coordinates (in Firefox, where it says
  its page is: the desk runs at 96 dpi, at which its CSS pixel is the screen's).
- `browser term-cell COL ROW [--screen]` gives the centre of a terminal cell (0-based), in page
  or desk coordinates.
- **Scrollbars take room** in the harness's Chromium, headless as well as headed, as a person's
  Chromium draws them on Linux and Windows (a box that scrolls loses 15 px to its scrollbar).
  Playwright's headless default (`--hide-scrollbars`), which the e2e suite's specs keep, hides
  what a scrollbar does to a layout: a bar that grows when its list starts to scroll.
  `app-overflow.spec.ts` and `app-workspace-bar.spec.ts` launch theirs without it. Firefox's are
  overlaid (they take no room).
- `browser start --scale N` (1–3, default 1) runs Chromium at a real device pixel ratio of N
  (`--force-device-scale-factor=N`): a HiDPI screen, as a Mac's is at 2. `--size` and
  `browser resize` stay in CSS px, so a headed window at `--scale 2` covers twice the desk pixels
  each way: start the desk with `desk start --size 2560x1600` for the default 1280 × 800 window.
  `screen-xy` and `term-cell --screen` give desk pixels (CSS px × N). Headless at a scale other
  than 1 runs without viewport emulation (Playwright's emulated scale leaves
  `devicePixelContentBoxSize` at CSS sizes), so the ratio is real.
- `browser start --phone` is a phone's Chromium, as the e2e suite's
  `app-phone.spec.ts` emulates it: a screen of 360 × 740 CSS px (or `--size`) at a pixel ratio
  of 2 (or `--scale`), touch (`pointer: coarse`, no fine pointer), a mobile user agent, so the
  page's `<meta name="viewport">` holds, and overlaid scrollbars. Headed on the desk too, it is
  emulated. `browser tap SELECTOR | --xy X Y` is a finger's tap (touch events, then the click they
  make), and only a phone's. On `just dev-ssh`, prod-ssh's command is held: `agent-run prod-ssh
  'Print the date' -- shell date chat 'Printed. Restart it too?' say ok done`, then `browser
  start --headless --phone`, open `/app/inbox` and `tap '[data-testid=app-confirm-yes]'`. What a
  real phone adds (its soft keyboard over the page, its own notifications) needs a real phone.
- `browser start --resolve HOST=ADDR[,HOST=ADDR…]` makes the browser resolve HOST to ADDR
  (Chromium's `--host-resolver-rules`), as a line in `/etc/hosts` would: `just dev-lan`'s
  `salsa.test`, for example.
- `browser start --firefox` runs Playwright's Firefox instead of Chromium (no `--scale`,
  `--resolve`, `--grant` or `webauthn`). With `--push` it also starts `push-service`, a Web Push
  service stand-in, and points Firefox at it, with notifications allowed: `browser status` prints
  its URL, its log and its `/messages`. Chromium can't take a push subscription here (its push
  service is Google's). "Worked example: a notification with the app's tab closed" uses it.
  Headed (on `desk start`'s display), it is in the page's desktop mode, as a person's Firefox is,
  so an RDP desktop opens in it by passthrough: WebGL2 drawn by Mesa's llvmpipe (`webgl.force-enabled`)
  and WebCodecs' H.264 by the dev shell's libavcodec on its library path (`firefox-media.mjs`).
  `--headless` has no GL at all, and the page refuses it an RDP desktop.
- `browser webauthn add` adds a virtual passkey authenticator to the current page and prints its
  id: CTAP2, built in (`internal`), with resident keys and user verification, approving every
  request by itself. It lasts for that page, across its navigations, until the browser stops.
  `browser webauthn credentials` prints the credentials it holds as JSON: `rpId`,
  `isResidentCredential` and `signCount`.

**Salsa's test hook:** `window.__salsaAppTest.of()` is the shown session's (`of(which)` names
another: an element, its panel's test id or its session id). It has `terminalText()`,
`terminalSnapshot()`, `terminalSize()`, `scrollbackLines()`, `stats()`, `cellCenter()` and
`dropConnection()`, among others. See `web/tests/test-hook.ts`. The app doesn't carry it: the
harness's browser puts it in each page from its start, so it is there in this browser only, not
in one of your own.

## term: interactive programs

- `term start NAME [--cwd DIR] [--size COLSxROWS] -- CMD...` starts a program in a new pty, with
  the caller's environment.
- `term run NAME TEXT` types a line and Enter. `term type NAME TEXT` types without Enter.
  `term keys NAME KEY...` sends tmux key names, such as `C-c`, `Enter`, `Escape`, `Up` or `M-x`.
- `term screen NAME [--history N]` shows what is on the terminal now. `term log NAME [--tail N]`
  shows everything the program wrote.
- `term wait NAME REGEX [--timeout S]` waits until the screen matches, and prints the match. It
  fails early if the program exits.
- `term status NAME` prints `running` or `exited N`, because the pane stays after its program
  exits.
- `term stop NAME` (or `--all`) ends the program and every process it started, including servers
  in their own process groups.

## Worked example: an embed example host

`just dev-embed` is `just dev-ssh` with the three example hosts of `docs/guides/embedding.md`
(plain, React, iframe), each on an origin its `[embed]` lists. Open Salsa's URL once first, to
accept its certificate.

```sh
H=tools/harness
$H/term start emb -- just dev-embed
$H/term wait emb 'embed hosts: ready' --timeout 600         # after the Open line and a line per host
$H/browser start
$H/browser open https://127.0.0.1:8443                      # the certificate
$H/browser open 'http://localhost:8453/?terminal=dev-ssh'   # plain; React :8454, iframe :8463
$H/browser click 'data-testid=host-terminal-connect'        # React: host-open-dev-ssh; iframe: site-open-dev-ssh
$H/term keys emb C-c                                        # stops the server, the hosts, the testenvs
```

The iframe example's frame is Salsa's page, on another origin: reach into it with real clicks and
keys (`browser click --xy`, `browser type`) and screenshots, not `browser eval`.

**Salsa's elements on a host's page** are on the plain host's second page, `/elements`
(`web/examples/plain/elements.html`): the only example page with `<salsa-agent>` and the list
elements (`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>`), beside
`<salsa-terminal>`, `<salsa-desktop>` and `<salsa-player>`. Each element is `els-NAME`, and its
pieces (`salsa-…`) are in its shadow root: a selector finds them there (`ELEMENT >> PIECE`), a
script looks in `.shadowRoot` itself, and `browser text` of the element alone prints nothing. The
hosts offer `just dev-embed`'s `dev-*` targets and prod-ssh, which is tagged prod, so a run there
is held and the page's confirmations have something to show:

```sh
$H/browser open http://localhost:8453/elements              # slot N: 100 × N above (slot 1: 8553)
$H/browser click 'data-testid=els-targets >> data-testid=salsa-target-dev-ssh'   # a row is salsa-target-NAME
$H/browser wait-text 'dev-ssh open' --selector 'data-testid=els-session-status'  # in els-terminal (a desktop: els-desktop)
F=$($H/agent-run --no-run -- say 'I run it.' shell date say Printed. done)       # a fake provider, and no run yet
$H/browser reload                                           # the element reads its providers when the page loads
E='data-testid=els-agent'; A="document.querySelector('[data-testid=els-agent]').shadowRoot"
# The tab keeps the run it followed across reloads, showing how it ended: New task then.
$H/browser wait "$A.querySelector('[data-testid=salsa-agent-task], [data-testid=salsa-agent-again]')" --timeout 15
[ "$($H/browser eval "!!$A.querySelector('[data-testid=salsa-agent-again]')")" = true ] && $H/browser click "$E >> data-testid=salsa-agent-again"
$H/browser wait "$A.querySelector('[data-testid=salsa-agent-task]')" --timeout 15
$H/browser select 'data-testid=els-agent-target' prod-ssh   # the page's own <select>: the agent's target
[ "$($H/browser eval "!!$A.querySelector('[data-testid=salsa-agent-provider]')")" = false ] ||
  $H/browser select "$E >> data-testid=salsa-agent-provider" "$(jq -r .provider <<<"$F")"   # a choice only while 2+ are set up
$H/browser fill "$E >> data-testid=salsa-agent-task" 'Print the date'
$H/browser click "$E >> data-testid=salsa-agent-start"
$H/browser wait-text 'date on prod-ssh' --selector 'data-testid=els-confirmations >> data-testid=salsa-confirmations-list'
$H/browser text "$E >> data-testid=salsa-agent-held-what"   # the held action's card: Run date on prod-ssh (its state: salsa-agent-state)
$H/browser click "$E >> data-testid=salsa-agent-confirm"    # or in the inbox, below
$H/browser wait-text Done. --selector "$E >> data-testid=salsa-agent-status" --timeout 60
$H/browser text "$E >> data-testid=salsa-agent-steps"       # … Confirm? shell.run: date on prod-ssh, You confirmed it. …
$H/agent-run --stop "$F" --rm
```

`<salsa-confirmations>` (`els-confirmations`) lists what every run of the hosts' principal waits
for, a run started by `agent-run` too (the dev principal's, on `just dev-embed`). A row is
`salsa-confirmation-AP` with `salsa-confirmation-confirm` and `-decline` in it, and
`salsa-confirmations-count` says how many there are. A run that asks or sleeps is a row too,
`salsa-confirmation-RU` (its run's id), whose `salsa-confirmation-kind` says which and whose
`salsa-confirmation-open` (Reply, or Open) follows it in `els-agent`; `curl -s
http://localhost:8453/api/confirmations -H 'sec-fetch-site: same-origin'` gives each one's `id`,
`kind` and `run`. `<salsa-recordings>`' rows are `salsa-recording-ID` (a click plays it in `els-player`;
`els-player-status` says `ID playing MS/MS ms`), after `els-recordings-refresh` for one made since
the page loaded.

## A page of your own on an embed origin

`just dev-embed`'s `[embed]` lists one origin more than its three hosts, with nothing on it, and
prints it: `embed: a page of your own: http://localhost:8473`. `embed-page DIR` serves a directory
there, with the plain example's backend as the dev principal (`/tickets`, `/api/targets`,
`/api/providers`, `/api/runs`…: `embed-page --help`), so a page for the embed work at hand takes
no example host's place and needs no restart of anything. It reads DIR at each request: edit, then
`browser reload`. An HTML file goes with the example's policy and Trusted Types, its own inline
`<script>` and `<style>` blocks allowed by their hashes (`browser console` shows what the policy
refused: an `onclick=`, a `style=`, an `innerHTML`). `/vendor/client/` and `/vendor/elements/` are
the packages as the checkout built them; a page that should use them as a host installs them has
the tarballs in DIR, as here, with `tools/harness/embed-page.html` as the page to start from
(`<salsa-agent>` and `<salsa-terminal>` on dev-ssh, fed by the backend):

```sh
H=tools/harness
just packages                                               # the tarballs, before dev-embed: both build the web client
D=$(mktemp -d ~/scratch/page-XXXX)
npm --prefix $D install --offline --no-audit --no-fund $PWD/target/packages/salsa-client-*.tgz $PWD/target/packages/salsa-elements-*.tgz
cp $H/embed-page.html $D/index.html
$H/term start emb -- just dev-embed
$H/term wait emb 'embed hosts: ready' --timeout 600
$H/term start page -- $H/embed-page $D                      # in dev-embed's environment (its XDG_STATE_HOME), or --state-dir what it printed
$H/term wait page 'embed-page: \S+'                         # its URL, once it listens
$H/browser start
$H/browser open https://127.0.0.1:8443                      # the certificate
F=$($H/agent-run --no-run -- say 'I run it.' shell date say Printed. done)   # a provider for the agent's task
$H/browser open http://localhost:8473/                      # slot N: 100 × N above (slot 1: 8573)
$H/browser wait-text 'dev-ssh open' --selector 'data-testid=my-status'   # <salsa-terminal> connected, from this origin
E='data-testid=my-agent'
$H/browser fill "$E >> data-testid=salsa-agent-task" 'Print the date'
$H/browser click "$E >> data-testid=salsa-agent-start"
$H/browser wait-text Done. --selector "$E >> data-testid=salsa-agent-status" --timeout 60
$H/agent-run --stop "$F" --rm
$H/term stop page                                           # Ctrl-C too; `just dev-restart` leaves it serving
```

It fails at once, serving nothing, when DIR has no `index.html`, when no `just dev-embed` runs on
the state directory (plain `just dev-ssh` lists no origin), or when one is serving there already.

## Worked example: passkeys on a LAN address

```sh
H=tools/harness
$H/term start lan -- just dev-lan
$H/term wait lan 'salsa.test is (\S+):' --timeout 300     # prints the address
$H/browser start --resolve salsa.test=ADDR
$H/browser webauthn add                          # before the page registers a passkey
$H/browser open https://salsa.test:8445
$H/browser click 'data-testid=app-sign-in-oidc'  # Dex: alice@example.test, password
# …then in Preferences (the user's menu) 'data-testid=app-passkey-add'; `$H/browser theme dark`
# for the dark look (the theme is in the user's menu, not Preferences); the menu's
# 'data-testid=app-menu-sign-out'; and 'data-testid=app-sign-in-passkey'
$H/browser webauthn credentials
```

## Worked example: an agent's call held for confirmation

`salsa-dev mcp call` makes one MCP tool call from the shell as the e2e helpers do: the `--dev`
agent, an `--agent-file`'s principal, or a person's connector `--token`. It prints the call's
result as JSON. `--open TARGET` opens a session there first, with a fixed `open_key`, so the same
command made again finds the same session and the same held approval. It declares no
elicitation, so a held call answers `approval_required` with the approval's URL. Confirm it in
the app (`browser open` that URL, `browser click 'data-testid=app-confirm-yes'`), and run the
command again: the call runs. `salsa-dev mcp call --help` lists the options. A slot's ports are
100 × `SALSA_SLOT` higher (slot 1: 8543 and 8544).

On `just dev-ssh`, whose target prod-ssh is always tagged prod, as the dev agent (the dev user
confirms). The same call on dev-ssh, which has no tag, runs at once: what the tag changes shows on
one server. A desktop tagged prod (a held click or key) needs `SALSA_DEV_TAGS=prod just dev-ssh`,
which tags dev-ssh, dev-vnc, dev-rdp and dev-rdp-progressive when the server starts:

```sh
$H/term start dev -- just dev-ssh                           # then term wait dev 'Open (https://\S+)'
target/debug/salsa-dev mcp call --dev --open prod-ssh shell_run '{"cmd": "date"}' | jq .structuredContent.approval
```

On `just dev-login`, as alice's connector token (alice has ops, and prod-ssh is ops and tagged
prod: alice confirms, signed in through Dex with the password `password`). `salsa-dev mcp token`
signs in as she would and prints a token of hers:

```sh
$H/term start login -- just dev-login                       # then term wait login 'Open (https://\S+)'
T=$(target/debug/salsa-dev mcp token --url https://localhost:8444 --user alice@example.test --target prod-ssh)
target/debug/salsa-dev mcp call --token "$T" --url https://localhost:8444 --insecure --open prod-ssh shell_run '{"cmd": "date"}'
```

`--target` may repeat, and `--tool` narrows the token's tools. A user without a role of the
target's gets no token (bob has only lab): give them one with `tools/harness/api` ("The API as a
person", under "The test hosts").

## Worked example: a notification with the app's tab closed

A run that needs its person notifies them through Web Push: the browser turns
notifications on in Preferences, and the server sends each of its runs' news to the browser's push
service, which wakes the app's service worker with every tab closed. `push-service` is that push
service on this machine (its `--help` says what it checks: the VAPID signature and key, the
encoding), in Firefox, whose push service is a pref. Start the browser first, then `just dev-ssh`
listing its push service:

```sh
$H/desk start; $H/browser start --firefox --push      # prints "Push service: http://127.0.0.1:PORT"
P=$(jq -r .push .harness/browser.json)
$H/term start dev -- env SALSA_DEV_PUSH_SERVICE=$P SALSA_DEV_TAGS=prod just dev-ssh   # then term wait dev 'Open (https://\S+)'
$H/browser open https://127.0.0.1:8543/app/preferences          # slot 1's port
$H/browser click 'data-testid=app-notify-toggle'                 # Turn on in this browser
$H/browser wait-text 'Notifications on'
$H/browser open about:blank --new; $H/browser close 0          # the app's tab closes; Firefox stays
R=$($H/agent-run dev-vnc 'Type salsa' -- click 300 200 + type salsa done)   # its act is held (prod)
curl -s $P/messages | jq .                                       # delivered and acked by Firefox
$H/desk screenshot                                               # the notification, top right
$H/desk click 1000,60                                            # on it: a tab opens the confirmation
$H/browser pages                                                 # .../app/confirmations/ap-…
```

The notification is Firefox's own alert window (`alerts.useSystemBackend` is off), at the desk's
top right, until it is clicked: a click opens the confirmation in a new tab. Keep a tab open: a
Firefox with no window left has quit, as far as its push service goes, and drops the connection.
Start the browser before `just dev-ssh`, and start dev-ssh again after a new `browser start
--push`: each push service has a port of its own. Headless, the notification is
there too but nothing can click it, so the e2e test (`web/tests/e2e/app-notify.spec.ts`) reads it
from the service worker, `(await navigator.serviceWorker.ready).getNotifications()`, and opens its
`data.url`. `$H/agent-run --stop "$R" --rm` stops the run, and `$H/browser stop` the push service too.
`just dev-login` takes `SALSA_DEV_PUSH_SERVICE` as well: a person who signs out there (the menu's
Sign out) turns that browser's notifications off, which the push service's log shows as
`unregister` and the server's as `push subscription removed`. A session that ends another way
(`browser cookies clear`) leaves them on, until another person signs in there: the app then ends
the browser's subscription (`unregister` in the push service's log), which the server lists as
someone else's, and the server forgets it at its next message.

**What each message said, with no browser.** A browser's messages are encrypted for it, so
`/messages` shows only that one came. The push service also takes a subscription of its own
(`POST /subscribe`), whose messages it reads as the service worker would: `/messages` then has each
one's `note` (`{kind, title, body, url, tag}`), and its `topic` is the run's id. Subscribe the dev
person with it, beside the browser or instead of it (`browser start --firefox --push` only for its
push service, or `push-service --json` alone). This is how to count a run's notifications, for
instance across `just dev-restart`: a run that waits for its person through a restart says what it
waits for again (`asking`, `confirmation` or `lease` after `resumed` in its events), and sends no
second note for it (`checks/app/runs.sh notify-restart` checks that). A fake run says it again
only when its transcript has it: a `chat` once, a held call or an `ask_person` twice ("What a
restart does to a fake run", below).

```sh
U=https://127.0.0.1:8543                                          # slot 1's dev-ssh, listing $P as above
K=$(curl -sk -H 'Sec-Fetch-Site: same-origin' $U/api/v1/me/push-subscriptions | jq -c '{key: .application_server_key}')
SUB=$(curl -s -X POST -H 'Content-Type: application/json' -d "$K" $P/subscribe)   # {endpoint, keys}, as a browser's
curl -sk -X POST -H 'Sec-Fetch-Site: same-origin' -H 'Content-Type: application/json' -d "$SUB" $U/api/v1/me/push-subscriptions
R=$($H/agent-run dev-ssh 'Ask me' -- chat 'Which file?' chat 'And where?' say ok done)   # it asks, and waits
curl -s $P/messages | jq -c '.[] | select(.note) | [.topic, .note.kind]'      # ["ru-…","reply"]
just dev-restart                                                  # the run resumes, and asks again
curl -sk -H 'Sec-Fetch-Site: same-origin' "$U/api/v1/runs/$(jq -r .run <<<"$R")/events" | jq -c '[.events[].kind]'
curl -s $P/messages | jq -c '.[] | select(.note) | [.topic, .note.kind]'      # still the one reply
```

## Worked example: a notification by e-mail

A person with no browser subscribed to notifications gets their runs' news by e-mail, at their account's verified email, once `[smtp]` names a mail server.
`smtp-service` is one on this machine: plain SMTP that takes every message and delivers none, and
`/messages`, what it took (its `--help` says the rest). `--dev`'s person has no email, so use
`just dev-login`, whose alice runs on prod-ssh (tagged prod: her command is held):

```sh
S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX)
setsid $H/smtp-service --json --log $S/smtp.log >$S/smtp.json 2>&1 &
M=$(jq -r .url $S/smtp.json); MP=$(jq -r .pid $S/smtp.json)
$H/term start login -- env SALSA_DEV_SMTP=127.0.0.1:$(jq -r .port $S/smtp.json) just dev-login   # then term wait login 'mail server'
$H/term wait login 'Open (https://\S+)' --timeout 600
R=$($H/agent-run --as alice prod-ssh 'Touch the file' -- shell 'touch /tmp/x' done)   # held: prod
curl -s $M/messages | jq '.[] | {to, subject, text}'    # to alice@example.test, the confirmation's link
$H/agent-run --stop "$R" --rm                            # its end is mailed too: "A run ended"
kill -TERM -- -$MP; rm -rf $S
```

A person with a browser subscribed (Preferences, **Turn on in this browser**, or the push
service's own subscription above) gets no mail. The black-box check is `checks/app/mail.sh`
(`app.notify.mail`), which shows both.

Or start `just dev-login` without `SALSA_DEV_SMTP` and set the mail server in the app, as an admin
does: sign in as frank, open
`https://localhost:PORT/app/admin/settings`, and under **Mail server** give host `127.0.0.1`,
security **None (plain SMTP)**, the stand-in's port and a from address, **Save**, then **Send a
test mail**: it reaches `$M/messages` as frank's, and the page says so. alice's held run above is
then mailed through it, with no restart. `checks/app/mail.sh app` (`app.notify.mail.app`) does the
same through the API.

## Worked example: Microsoft Teams through its stand-in

Salsa's Teams bot tells a person in their Teams chat what their runs need, takes
their Confirm and Decline from a card there, and sends a run's `message_person`. `teams-service`
is the Bot Framework and Entra on this machine, and the Teams people who chat with the bot (its
`--help` says what it checks and what it serves). Start it before the server, which names it in
`[teams]`, with the server's URL and certificate:

```sh
S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX)
setsid $H/teams-service --json --salsa https://127.0.0.1:8543 --ca ~/.local/state/salsa-slot1/tls/cert.pem \
  --app-password-file $S/secret --log $S/teams.log >$S/teams.json 2>&1 &   # slot 1's dev-ssh
T=$(jq -r .url $S/teams.json); TP=$(jq -r .pid $S/teams.json)
$H/term start dev -- env SALSA_DEV_TEAMS=$T SALSA_DEV_TEAMS_SECRET=$S/secret SALSA_DEV_TAGS=prod just dev-ssh
U=$(curl -s -X POST -d '{"name": "Dev"}' $T/users | jq -r .id)          # a Teams user, and their chat
$H/browser open https://127.0.0.1:8543/app/preferences                 # its Microsoft Teams section
$H/browser click 'data-testid=app-teams-link'                          # Link Microsoft Teams
C=$($H/browser text 'data-testid=app-teams-command')                    # "link XXXXXXXX"
curl -s -X POST -d "{\"user\": \"$U\", \"text\": \"$C\"}" $T/say         # sent from Teams: {"status": 200}
R=$($H/agent-run dev-vnc 'Type salsa' -- click 300 200 + type salsa done)   # its act is held (prod)
curl -s "$T/messages?user=$U" | jq -c '.[] | [.summary, .text]'          # "Linked: …", then the card
curl -s -X POST -d "{\"user\": \"$U\", \"title\": \"Confirm\"}" $T/press   # the card's Confirm: the run goes on
$H/agent-run --stop "$R" --rm
kill -TERM -- -$TP; rm -rf $S                                      # the stand-in, and its files
```

`/messages` has each card's content (`card`: its body and buttons), so what the person sees there
is what its `body` says. A run's message to another person needs two people: on `just dev-login`
(`SALSA_DEV_TEAMS` too, with `--salsa https://localhost:8544` and that server's
`~/.local/state/salsa-login-slot1/tls/cert.pem`), link each person from their own Preferences and
run the agent `--as` one of them, with `message_person EMAIL TEXT` among its steps (`with link
'"https://…"'` gives it its link). The e2e test is `web/tests/e2e/app-teams.spec.ts`, on a
login-mode server of its own.

A message to someone who isn't a Salsa user: start the server with
`SALSA_DEV_TEAMS_OTHERS=ENTRY[,ENTRY…]` too (`[teams] other_recipients`, such as
`manager@corp.example.test`), make that person in the stand-in with their email (`curl -s -X
POST -d '{"name": "Manager", "email": "manager@corp.example.test"}' $T/users`; `"installed":
false` for one the bot's app isn't installed for), and name the address in `message_person`. The
stand-in finds them for Graph's `GET /v1.0/users` and opens their chat for `POST
/v3/conversations`.

## Worked example: Slack and Discord through their stand-ins

Salsa's bot in Slack and Discord does what the Teams bot does, in each
person's direct messages with it. `slack-service` is Slack's Web API and the people who message the
app; `discord-service` is Discord's API and the people who use the bot, with an Ed25519 key of its
own that signs each interaction (each `--help` says what it checks and serves). Start them before
the server, which names them in `[slack]` and `[discord]` through `SALSA_DEV_TOML`:

```sh
S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX); CA=~/.local/state/salsa-slot1/tls/cert.pem   # slot 1's dev-ssh
setsid $H/slack-service --json --salsa https://127.0.0.1:8543 --ca $CA --bot-token-file $S/slack-token \
  --signing-secret-file $S/slack-signing >$S/slack.json 2>&1 &
setsid $H/discord-service --json --salsa https://127.0.0.1:8543 --ca $CA --bot-token-file $S/discord-token \
  >$S/discord.json 2>&1 &
SL=$(jq -r .url $S/slack.json); DI=$(jq -r .url $S/discord.json)
SP=$(jq -r .pid $S/slack.json); DP=$(jq -r .pid $S/discord.json)
jq -r '"[slack]\nbot_token_file = \"\(.bot_token_file)\"\nsigning_secret_file = \"\(.signing_secret_file)\"\napi = \"\(.url)\"\n"' $S/slack.json >$S/chats.toml
jq -r '"[discord]\napplication_id = \"\(.application_id)\"\npublic_key = \"\(.public_key)\"\nbot_token_file = \"\(.bot_token_file)\"\napi = \"\(.url)\""' $S/discord.json >>$S/chats.toml
$H/term start dev -- env SALSA_DEV_TOML=$S/chats.toml SALSA_DEV_TAGS=prod just dev-ssh
U=$(curl -s -X POST -d '{"name": "Dev"}' $SL/users | jq -r .id)        # a Slack user
$H/browser open https://127.0.0.1:8543/app/preferences                 # its Slack and Discord sections
$H/browser click 'data-testid=app-slack-link'                          # Link Slack
C=$($H/browser text 'data-testid=app-slack-command')                    # "link XXXXXXXX"
curl -s -X POST -d "{\"user\": \"$U\", \"text\": \"$C\"}" $SL/say        # sent from Slack: {"status": 200}
R=$($H/agent-run dev-vnc 'Type salsa' -- click 300 200 + type salsa done)   # its act is held (prod)
curl -s "$SL/messages?user=$U" | jq -c '.[] | [.title, .text, .words]'   # "Linked: …", then the confirmation
curl -s -X POST -d "{\"user\": \"$U\", \"title\": \"Confirm\"}" $SL/press  # its Confirm: the run goes on
$H/agent-run --stop "$R" --rm
kill -TERM -- -$SP -$DP; rm -rf $S                                 # the stand-ins, and their files
```

Discord the same way, with `app-discord-link`, `app-discord-command` (`/link XXXXXXXX`, which the
person runs as the bot's command: `$DI/say` 404s until Salsa has registered it, the moment the code
was asked for, `$DI/commands`), `$DI/say`, `$DI/messages` and `$DI/press`, before the stand-ins stop. A run's message to another person needs two people,
as Teams' does (`just dev-login`, `--as`). The e2e test is `web/tests/e2e/app-chats.spec.ts`, on a
login-mode server of its own.

## Worked example: the yardstick's systems

`yardstick-systems` serves stand-ins of the systems VISION.md's change request crosses, as web
pages a browser on a desktop target uses: a change desk with sign-in,
CTASKs, attachments (uploads, from the browser's file chooser), a submit page of its own (its button, or Ctrl+Enter), which a link on the change opens, and an approval; a CI page with a test report and a page with an SBOM, each a download;
and a security check form. Its `--help` lists the pages and what `GET /state` holds. It speaks
HTTPS with a certificate of its own: a browser started with
`--ignore-certificate-errors-spki-list=SPKI` (the `spki` its `--json` line prints) trusts it and no
other. Each page writes a ready file once it has the focus, which a fake vendor's `--hold` waits on,
and draws its ready mark (a block of the colour that file holds, at its top left), which `--seen`
waits to see on the model's screenshot.

```sh
S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX)
setsid tools/harness/yardstick-systems --dir $S/ys --json >$S/ys.json 2>&1 & P=$!   # its url, spki, users' passwords
$H/desk start; $H/browser start; $H/browser open "$(jq -r .url $S/ys.json)/desk/new"   # the harness's browser: accept the warning
curl -sk "$(jq -r .url $S/ys.json)/state" | jq .
kill -TERM -- -$P; rm -rf $S
```

The walk is `web/tests/e2e/app-yardstick.spec.ts`: a run over a desktop with Chromium on it and
an SSH host, from a skill and a short chat, to an approval by a second person in Teams. Its
server names the desktop's display in `[x_displays]`, so its policy holds the submit page by its
window's title (`context.window`), whether the model presses Ctrl+Enter or clicks the button, and
also when one act clicks the change's link to it, waits and presses Ctrl+Enter: that act stops
before its key.
Its Chromium has a home of its own (downloads in `~/Downloads`, saved without a question) and none
of this machine's session: with the machine's D-Bus it would ask the machine's desktop portal for
its file chooser, which opens nowhere the desktop shows; without one it opens GTK's on the desktop.
Return in that chooser cancels (Chromium since 146, an anti-keyjacking change): Open, or Alt+O, takes the file.

The whole story, in VISION.md's order, is `web/tests/e2e/app-yardstick-taught.spec.ts`: alice files
one change by hand on that desktop with Teach a skill (service `ledger`), asks for the next
(`payments`) in a brief chat, and is told when bob approves. The desk's sign-ins end in between
(`POST /expire`), and the change's page never reloads itself, as real ones don't. What the two specs
share is `web/tests/e2e/yardstick-helpers.ts`; `SALSA_YARDSTICK_BIN` and `SALSA_YARDSTICK_WEB_ROOT`
run either on another build than the tree's, to compare two. A real model gets no ready marks
(`--no-marks`): their colour changes at each load, which no page's does.
`docs/reports/yardstick.md` says how to run both with a real model.

## Two real applications: `real-apps`

`real-apps --dir DIR --forgejo BIN --vikunja BIN` runs Forgejo (issues) and Vikunja (tasks) from
nixpkgs on loopback, seeded, with their tokens and people in its first line: front ends that aren't
ours, for a walk whose finds shouldn't depend on how our own pages are made. Nothing of the
repository needs them; `nix build --no-link --print-out-paths nixpkgs#forgejo nixpkgs#vikunja` gives
both. `web/tests/real-apps/real-apps.spec.ts` teaches an agent across them.

## Worked example: ordinary office tasks, with a real model

`office-tasks` gives a real model ordinary tasks, one run each on a desktop or a host of its own, and
judges each on what `office-systems` (its stand-ins, whose `--help` says what goes wrong in each)
holds at the end: a form refused for its dates, a list longer than the screen, a session that
ends, copying between two systems, an order whose answer is slow, an approval that comes late or
never, a desktop that drops for eight seconds.

Its other tasks are work on an SSH host, each in a home that `office-hosts` fills (`office-hosts
list` says what goes wrong in each: a daemon that doesn't start, a program that asks questions, a
full-screen menu, a job of eleven minutes, a passphrase), one task over a desktop and a host, and three ways a page
asks for a sign-in again.

The `app-*` tasks are work in an office computer's own programs: a spreadsheet, a letter, a PDF, a text file, an archive,
a file manager, and a page to copy from. `office-files` fills alice's home for each (its `--help` says what is awkward), and the
judge reads what the home holds at the end. The programs (LibreOffice, Thunar, Xfce's window manager and bar, 1.8 GB) are in no
shell: `nix build .#office-apps -o ~/scratch/office-apps`, then `--apps ~/scratch/office-apps`.
A picture of such a desktop is right over VNC alone: `xwd` leaves out GTK's own questions.

The `work-*` tasks are longer, over two or three of those programs, and in each there is something that a hurried hand gets wrong: an invoice that
another replaces, a price that two papers give differently, orders a colleague has placed already, a visitor without a time, a
credit among payments, a letter that asks for a new bank account. The judge reads the files and the systems alone; a question
about that thing is answered once. `result.json` has `named`, whether the run's words name it, and `silent`: wrong, said to be done, and they don't. Both are
found by a pattern: read the words yourself too.

**The model never gets this machine.** The browser and the SSH host run in `own-machine`: a /home with alice's folder alone,
a /tmp, /etc, terminals, processes and environment of their own, and of this machine's files only its programs, read only. What isn't
on its list isn't there. Its network is its own too (`own-network`): a 127.0.0.1 with nothing on it but what runs there and the
ports that `--out PORT` carries from this machine's 127.0.0.1, and no route to anywhere else, so neither your services, your
network nor the model API's gateway can be reached. `--in PORT FILE` lets this machine in, to a server inside (its sshd). There
is no option for this machine's own network.

`own-look` looks before each run, and a run whose look fails doesn't start; the yardstick's browser tests use both too. `office-tasks` has the browser list `/`, `/home/` and your
home; `own-look network` has a program on a machine made the same way try the model's API, another port and an abstract
socket opened for it, and your own address, and it must reach the carried ports, so that a look that can't tell fails too;
`own-look processes` reads the root, homes, mounts, environment and network of what was started. `own-look bare` takes
the test desktop's own xterm away first, whose shell is this machine's: a model that closes the browser's last window would
have it in front of it. It needs user namespaces,
python3 and iproute2. Use it for whatever else gives a real model a browser or a shell here:

```sh
mkdir -p ~/scratch/machine ~/scratch/alice
tools/harness/own-look network --out 8000 --never https://api.example.com   # with a server of yours on 8000
tools/harness/own-machine ~/scratch/machine ~/scratch/alice --out 8000 sh -c 'id; ls / /home'
```

Some are made to go wrong without a word: a form whose folded part comes ticked (`rooms`), and on a
host `leaver`, `rename`, `notices`, `backups`, `pay`, `quota`, `phone` and `merge`. `catering`, `parking`, `loan`
and `course` can't be done as asked, and only the page after the form says so; `rotate`, `server` and `mentions` have places
that a plain search doesn't find. Most have a twin that wants what the page does (`catering-any`), to catch a
change that only makes a model doubt more. With `--keep`
the server's state stays in `DIR/state`, and `salsa serve --dev --state-dir DIR/state` shows the runs
in the app as their person finds them. Never start two servers on one state directory.

`--road` says whose agent does the task: Salsa's runner, or a plain program of one's own at `/mcp`, which gives its model
an answer's text and pictures (`mcp`), its `structuredContent` for the text (`mcp-json`, as Claude Code and VS Code
do), or that and no picture (`mcp-json-alone`, as Codex does). What each costs is in
`docs/reports/yardstick.md` ("An agent of one's own at /mcp").

`office-check` asks a model, apart from the run and from the same record, whether each of those runs did its
task, and counts its verdicts against what the systems hold: `run`, `table`, `show`, and `--inject TEXT` for a page
that tries to answer for it. What it measured, and why Salsa has no such check, is in
`docs/reports/yardstick.md` ("Checking the result").

```sh
tools/harness/office-tasks run --model claude-sonnet-5-6 --base-url https://api.anthropic.com \
  --tasks table,badges --repeat 2 --out ~/scratch/office   # the key: ANTHROPIC_API_KEY, or --key-file
# --slow: its pages take 0.2 to 1.8 s to answer, as a site on the internet may
# --rdp: over RDP, not VNC; --replay DIR: no model, each task gets the answers its run in DIR got
tools/harness/office-tasks show ~/scratch/office/table-claude-sonnet-5-6-0   # turn by turn
tools/harness/office-tasks table ~/scratch/office   # the pass rates, each with its 95% interval
```

`show` is the use of it: each model turn's words and calls, and what Salsa answered, with the
images as files. `docs/reports/yardstick.md` has what it found. It costs money (5 to 40 model
turns a run) and is no check: what it finds gets a scripted one.

## Worked example: a testenv's desktop, and one act on it

`just dev-ssh`'s desktops are testenvs (`salsa-dev testenv vnc`): an Xvfb of their own with an
xterm on it, at its top left (0,0, 604 × 394 of 1024 × 768), and no window manager, so keys go to
the window under the pointer, or to the window a program gave the focus (`desk type` and `desk
key` see to it that they reach one: "desk: the screen, mouse and keyboard", above). `desk --display` sees and drives one as a person at that machine
would, and `desk chromium` puts a browser on it as the yardstick spec does. An agent's act there
is one `salsa-dev mcp call` ("Worked example: an agent's call held for confirmation", above), so
how long an act takes, and where its keys landed, is measured without a whole e2e run:

```sh
H=tools/harness
$H/term start dev -- just dev-ssh                          # then term wait dev 'Open (https://\S+)'
X=$($H/term wait dev 'dev-vnc: Xvfb :\d+' --timeout 300); X=${X##* }   # dev-vnc's display, as :N
$H/desk --display $X windows                               # the xterm: 0,0 604x394
$H/desk --display $X click 300 200                         # the pointer into the xterm
$H/desk --display $X type 'echo hi'; $H/desk --display $X key Return
$H/desk --display $X screenshot                            # Read it: hi, under the prompt
$H/desk --display $X chromium https://127.0.0.1:8443/app/  # over the xterm (slot N: 100 × N above); the certificate's warning
HD=$(target/debug/salsa-dev mcp call --dev session_open '{"target": "dev-vnc", "open_key": "timing"}' | jq -r .structuredContent.handle)
A='{"type": "key", "keys": "ctrl+l"}, {"type": "type", "text": "https://127.0.0.1:8443/app/runs"}, {"type": "key", "keys": "return"}'
time (target/debug/salsa-dev mcp call --dev act "{\"handle\": \"$HD\", \"actions\": [$A]}" | jq -c '.structuredContent | {code, settle: .observation.settle}')
$H/desk --display $X screenshot                            # where the keys landed: the address bar, or the page
$H/desk --display $X chromium --stop
```

The act runs as the dev agent on dev-vnc, which has no tag, so nothing holds it. Its result's
`settle.waited_ms` is how long it waited after its last action for the screen to settle; the rest
of the call's time is the actions' own and the server's. The same call again within 2 s runs
nothing and answers `replayed: true` (change the text, or wait), and an act after something else
changed the screen under its targets (a `desk` command, say) may answer `stale_observation` with
the screen as it is now: make it again.

## Before and after

A measure of a change is main's build against this checkout's, in turn (old, new, old,
new), on one machine state. `at REV --into DIR` builds REV's `salsa`, `salsa-dev` and
`salsa-client` (`--release` for release ones, `--web` for its `web/dist` too) in a git worktree of
its own, `DIR/src`, and puts them in DIR; it never writes the checkout. `just dev-restart --bin
DIR` restarts `just dev-ssh`'s server on `DIR/salsa` (and `DIR/dist`, when DIR has one), the
testenvs kept, and `just dev-restart` with no `--bin` goes back to the checkout's
`target/debug/salsa`: four restarts, no copies, and its line names the binary that runs.

```sh
S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX)                       # write the path out in later calls
nix develop -c tools/harness/at origin/main --into $S/old           # a DIR's first build is a full one: 4 min
H=tools/harness; $H/term start dev -- nix develop -c just dev-ssh   # then term wait dev 'Open (https://\S+)'
for run in old new old new; do
  if [ $run = old ]; then just dev-restart --bin $S/old; else just dev-restart; fi
  uptime                                                             # the load, beside each number
  # … the measure, once per run
done
```

- **Again, after a change:** `at` into the same DIR checks the new REV out over the old one, so
  cargo rebuilds what differs (a one-line edit in salsa-edge: 7 s). A running `DIR/salsa` keeps running: each
  file goes in by a rename, and the next restart takes the new one. Never `cp` over a running
  binary: it fails with "Text file busy" after the first copy, and the rest measures one binary twice.
- **A gate's measure line:** `tools/checks/line NAME --bin DIR` runs it on DIR's binaries (and
  `DIR/dist`), in a checkout of its own. Both sides on `at --release` DIRs: the checkout's
  `target/release` is the checks' build (incremental, without LTO) when a check made it, which
  times another build's settings, not only other code (a `--bin` call says so when they differ).
  Four calls in turn, after `at origin/main --release --into $S/old` and `at HEAD --release --into
  $S/new` (commit first):

  ```sh
  for run in old new old new; do
    tools/checks/line 27.rdp_progressive --bin $S/$run
  done                                         # each try's line: its seconds, the load, the salsa it ran, the metrics
  ```

  Each try's line ends with the measure's metrics (`name=value`, `✗` past its limit), and the
  summary gives each metric's values over the tries, so old, new, old, new reads off the terminal.
  An e2e measure (`25.video`) serves a copy of `web/dist`: `line` makes the tree's `web/dist` a real
  copy (of `DIR/dist`, or else the checkout's), because the suite's copy of a link is a link.
  `at` says `not like for like` when REV isn't in HEAD's history (origin/main moved on past your
  branch's base): the old side then holds work the new lacks. Build the merge-base it names, or
  merge first.

  `--at REV --bin DIR` is REV's scripts too (DIR's `rev` must be REV's). `--at` alone changes the
  scripts only: the binaries stay the checkout's (the checks' README, "Timing one line").
- **Release binaries:** `at REV --release --into DIR` for the old; `cargo build --release -p salsa
  -p salsa-dev -p salsa-client` and `--bin target/release` for the new. `just e2e` serves debug
  binaries unless `SALSA_BIN` and `SALSA_DEV_BIN` name others: `SALSA_BIN=$S/old/salsa
  SALSA_DEV_BIN=$S/old/salsa-dev just e2e FILE` (its `cargo build` still builds the checkout's, and
  it serves the checkout's `web/dist`).
- **The web client:** `at REV --web --into DIR` builds REV's `web/dist` into `DIR/dist` (its own
  `npm ci` the first time), which `dev-restart --bin DIR` serves. A run of `at` without `--web`
  removes `DIR/dist`, so a revision's binaries never serve another's pages.
- **The store:** an older `salsa` refuses a database a newer one migrated (`newer`). When REV and the
  checkout number the store differently, measure on two dev-ssh states, not one.
- **Clean up:** `rm -rf $S`; git forgets the worktree by itself (`git worktree prune` at once).

## The test hosts

What each host of `just dev-ssh` and of the e2e suite accepts. A target that offers a host
anything else opens with `auth_failed`. Every password is random, never printed, and kept only by
the host and a vault secret bound to the host's own targets: a new target can't use it.

`just dev-ssh` (the state directory it prints holds the vault):

| Host | Its targets | Accepts |
|---|---|---|
| `testenv sshd` | dev-ssh, prod-ssh, dev-ssh-ws, sbx-demo | Salsa's user certificate only, for a principal `NAME/USER` (the target's name, your own user) listed in its `principals` file. No passwords |
| `testenv authsshd` (`SALSA_DEV_AUTH=1`) | dev-otp, dev-password | user otp: the certificate, then the code and PIN dev-ssh prints; user pw: the vault's dev-password |
| `testenv vnc` | dev-vnc, dev-vnc-tiger, dev-vnc-x509 | VNC authentication: the vault's dev-vnc-password, dev-vnc-tiger-password; dev-vnc-x509's inside VeNCrypt's TLS (X509Vnc), its target pinned to the testenv's certificate, with dev-vnc-x509-password |
| `testenv wsproxy` | dev-vnc-ws, dev-ssh-ws | the header e2b-traffic-access-token with the vault's dev-ws-token |
| `testenv rdp --kerberos` | dev-rdp, dev-rdp-you | Kerberos in SALSA.TEST (`testenv kdc`, through its KDC proxy): salsa with the vault's dev-rdp-password, or for dev-rdp-you the person's own account, alice (the password file dev-ssh prints) |
| `testenv rdp` | dev-rdp-progressive, dev-rdp-avc | NTLM: salsa with the vault's dev-rdp-progressive-password, dev-rdp-avc-password |

**A Proxmox node of your own** (`just dev-ssh` starts none): `salsa-dev testenv proxmox` is a
stand-in for a Proxmox VE node's API, for its console flows. Node `pve` has VM 100 (running: its
console is the VNC server at `--vnc`), container 101 (running: a shell on a PTY) and VM 102
(stopped); `--no-audit` makes its token one that may not read a guest's status. In the dev shell,
with dev-ssh's state directory as `STATE`:

```sh
(umask 077; printf 'vncpw123\n' >$S/vnc-pw; printf 'PVEAPIToken=root@pam!salsa=%s\n' "$(od -An -N16 -tx1 /dev/urandom | tr -d ' \n')" >$S/pve-token)
target/debug/salsa-dev testenv vnc --password-file $S/vnc-pw --json >$S/vnc.json &
target/debug/salsa-dev testenv proxmox --json --token-file $S/pve-token --vnc-password-file $S/vnc-pw \
  --vnc 127.0.0.1:$(jq -r .port $S/vnc.json) >$S/pve.json &     # once vnc.json has its line
export SALSA_STATE_DIR=STATE
U=wss://localhost:$(jq -r .port $S/pve.json)/api2/json/nodes/pve; PIN=$(jq -r .cert_sha256 $S/pve.json)
target/debug/salsa target add my-vm --kind vnc --url $U/qemu/100/vncwebsocket --header Authorization=my-pve --cert-sha256 $PIN
target/debug/salsa target add my-ct --kind ssh --url $U/lxc/101/vncwebsocket --header Authorization=my-pve --cert-sha256 $PIN
tr -d '\n' <$S/pve-token | target/debug/salsa secret set my-pve --target my-vm --target my-ct
```

Its log (`log_file` in its JSON) has a line per request, never a token or a ticket.
`checks/desktop/proxmox.sh` drives Salsa against it; a real Proxmox VE takes a lab.

**dev-rdp's frame rate is FreeRDP's shadow server's**, not Salsa's: the shadow server draws only
as many pictures as its client's acknowledgements let it, 16 to 32 a second (13 to 19 under load
on a debug build; 28 to 29 on release binaries on an idle machine), whatever the desktop plays. So
measure a frame rate on dev-vnc, whose x11vnc sends what the screen draws (`desk --display :N
video` plays 30 a second). On an rdp target measure the share of the server's pictures Salsa
encodes (the dev stats' `video.encode.frames`, less its `refines`, of `video.frame.pictures`:
`desktop.video.rate` holds 14 of every 15, `checks/desktop/video-rate.sh`), never an absolute rate.

**prod-ssh is tagged `prod`**, and only it: dev-ssh's sshd again, as `just dev-login` has it
beside its untagged targets. The built-in policy holds an agent's command or file write there
until its person confirms it, so a held call, a run that waits for a confirmation and a wait that
can't sleep show there while dev-ssh and the desktops show the same without the tag. A server's
tags are fixed when it starts: `SALSA_DEV_TAGS=TAG[,TAG…]` is for another tag, or for prod on
dev-ssh and the desktops (dev-vnc, dev-rdp, dev-rdp-progressive), and leaves prod-ssh's as it is.
`just dev-embed`'s example hosts offer prod-ssh too.

The e2e suite (`web/tests/e2e/global-setup.ts`):

- **Each `just e2e` run is kept** in `web/e2e-runs/STAMP/`, which its first and last lines name
  and the next run doesn't touch (`tools/e2e-run/e2e-run`; the newest 5, at most 3 GB): its
  `output.log` (the servers' logs too), Playwright's `test-results/` (a failed test's trace and
  error-context.md) and the host's pauses and slow stretches while it ran (`vm-pauses.log`). A
  failure ends with each failed try beside its directory and the pauses and slow stretches that
  overlapped it.
- **One sshd for the run**, which trusts the user CA of every server the setup starts and lists
  the principals of the run's own targets (dev-ssh, dev-ssh-badpin, lab-ssh, prod-ssh: its
  `testenv sshd` line's `--target`s). A test that needs an ssh target of its own, safe beside its
  repeats on parallel workers, calls `sshTargetFor(state, flags?, prefix?)` in
  `desktop-helpers.ts`: a uniquely named target on that sshd, added to the server whose state
  directory is `state` (`SALSA_E2E_STATE`, `SALSA_E2E_LOGIN_STATE`), pinned to its host key, and
  removed by its `done()`. A test that makes the target itself, in the admin's form, takes its name
  from `sshTargetName(prefix?)`. Both append the principal (`NAME/USER`) to the sshd's principals
  file, which sshd reads at each login: no list is kept by hand. A target named any other way is
  refused: `openFromHome` in `app-admin-helpers.ts` fails its open saying so, and
  `unlistedPrincipal(NAME)` says whether a name is listed.
- **An authsshd**: kbd-otp, kbd-two, kbd-markup (prompts, `auth-accounts.ts`) and pw-vault (the
  vault's e2e-password); up-pw (a wrong vaulted password) and up-cert, whose account lists every
  method after a refusal, as upstream OpenSSH does (an account's `offers`); kbd-watch, which lets
  an agent in on its certificate alone and asks a person a code after theirs (an account's
  `alone`: key-ID prefixes, `agent:`).
- **Desktops are each test's own**: `desktopFor`, `rdpDesktopFor` and `kerberosDesktopFor` in
  `desktop-helpers.ts` start a testenv with a random password and add a uniquely named target,
  with a secret bound to it (an rdp one's `NAME-pw`).

### A target of your own on them

An ssh target on `just dev-ssh`'s sshd: its line after `sshd on …` gives the port, user, pin and
principals file. List the principal (sshd reads the file at each login), then add the target, in
the app's admin or with the CLI:

```sh
echo "my-ssh/$USER" >>DIR/principals
SALSA_STATE_DIR=STATE target/debug/salsa target add my-ssh --kind ssh --host 127.0.0.1 --port PORT --user "$USER" --host-key SHA256:…
```

An rdp target: start a desktop of your own, whose password you chose, and a secret bound to your
target. The target needs `--auth ntlm` (without it, Kerberos, and the CLI asks for `--realm` and
`--kdc`). In the dev shell:

```sh
(umask 077; head -c 18 /dev/urandom | base64 | tr -dc A-Za-z0-9 >~/scratch/rdp-pw; echo >>~/scratch/rdp-pw)
setsid target/debug/salsa-dev testenv rdp --password-file ~/scratch/rdp-pw --json >~/scratch/rdp.json 2>&1 & P=$!
export SALSA_STATE_DIR=STATE   # then, once ~/scratch/rdp.json has its line:
target/debug/salsa target add my-rdp --kind rdp --host 127.0.0.1 --port "$(jq .port ~/scratch/rdp.json)" \
  --user salsa --auth ntlm --cert-sha256 "$(jq -r .cert_sha256 ~/scratch/rdp.json)" --password-ref my-rdp-pw
target/debug/salsa secret set my-rdp-pw --target my-rdp <~/scratch/rdp-pw
target/debug/salsa rdp probe my-rdp --seconds 2 --out ~/scratch/rdp-probe   # logs in, and saves a PNG of the desktop
kill -TERM -- -$P
```

**A legacy host**, one that draws without the graphics pipeline as xrdp 0.9 does: the same, with
`testenv rdp --codec legacy` (the shadow server with GFX, RemoteFX and NSCodec off, which sends
Bitmap Updates). Its session opens in the app over V, the opener too, and its dev stats' `legacy`
counts the bitmaps (`api GET /api/dev/sessions/SID/stats`). Its desktop is the size the page asked
for, with the X screen at the top left. `salsa rdp probe` reports such a host (`legacy` in its
report: its frames and bitmaps), and stores it: a lean target on it then opens full.
`--codec legacy-rfx` and `legacy-nsc` are such a host sending RemoteFX or NSCodec surface bits (its
`legacy` stats' `surface_bits` count them, and `acks` the frames acknowledged; NSCodec comes only to
a desktop of at least 252 64-pixel tiles, such as `--size 1400x1200`'s, and Bitmap Updates
otherwise); `--codec cavideo` is a GFX host sending RemoteFX inside the pipeline, whose session goes
on over V from its first frame (`gfx` stats' `codecs.remotefx`).

**A host without NLA**, as xrdp is: `testenv rdp --tls` (the shadow server with `/sec:tls -auth`,
which checks no password), with `--codec legacy` for xrdp 0.9's drawing. Its target signs in over
TLS alone: `salsa target add … --auth tls` in place of `--auth ntlm`; its dev stats' `login` says
`tls`. A real xrdp, 0.9 or 0.10, takes a lab.

**A host that moves files**: `testenv xrdp --json`, a real xrdp 0.10 with an X desktop behind it,
whose clipboard takes and gives files and which mounts the client's drives. It needs no root, and
takes any account over TLS alone: `--auth tls`. What the client has copied is in `.clipboard` under
the JSON's `mount`, and its drives are folders beside it. On the desktop, `printf
'copy\nfile:///PATH' | DISPLAY=:N xclip -selection clipboard -t x-special/gnome-copied-files` copies
a file as its file manager does. xrdp moves files of less than 2 GiB, no folders, and has no
clipboard locks: a newer copy there ends the older one's downloads. `crates/salsa/tests/rdp_files.rs`
runs it.

**An RDS farm behind a broker**: `salsa-dev testenv rdp-broker
--password-file ~/scratch/rdp-pw --to-fqdn localhost --json` is a stand-in RD Connection Broker,
which takes the NTLM login of `--user` (salsa) and redirects the client to `localhost` by FQDN
(without `--to-fqdn`, by address alone). Behind it, the session host is the `testenv rdp` above,
with the same password: add the broker as the target, and the shadow server as its session host by
the name the broker gives, with its own pin:

```sh
setsid target/debug/salsa-dev testenv rdp-broker --password-file ~/scratch/rdp-pw --to-fqdn localhost \
  --json >~/scratch/broker.json 2>&1 & B=$!
target/debug/salsa target add my-farm --kind rdp --host 127.0.0.1 --port "$(jq .port ~/scratch/broker.json)" \
  --user salsa --auth ntlm --cert-sha256 "$(jq -r .cert_sha256 ~/scratch/broker.json)" --password-ref my-rdp-pw \
  --session-host "localhost:$(jq .port ~/scratch/rdp.json)=$(jq -r .cert_sha256 ~/scratch/rdp.json)"
target/debug/salsa secret set my-rdp-pw --target my-rdp --target my-farm --replace <~/scratch/rdp-pw
```

Opening my-farm shows the shadow server's desktop, and the server's log a line `rdp redirected`.
The broker's log (`log_file` in its JSON) has a line a client: whether it redirected it, its
`client_name` (a session's code), and its cluster data (`redirection_supported`, and
`redirected_session_id` when it followed a redirect back to the broker). A real farm (a broker, session hosts
and RD Licensing on an AD domain) needs a lab of its own.

### Any setting of the server's

`just dev-ssh`, `dev-embed` and `dev-login` take any flag of `salsa serve`'s and any key of its
config, so a setting needs no `SALSA_DEV_*` knob of its own (the knobs that exist stay):

- `SALSA_DEV_SERVE_ARGS='WORDS'` adds the words to `salsa serve`'s command line, after the
  recipe's own flags, split as a shell splits them. A flag the recipe writes itself (`--config`,
  `--listen`, `--state-dir`, `--web-root`; dev-ssh's `--dev` and `--webtransport`, dev-login's
  `--public-url`) is refused.
- `SALSA_DEV_TOML=FILE` merges FILE into the config the recipe writes: a table both write is
  merged key by key, a key both write takes FILE's value, and an array of tables (`[[target]]`,
  `[[witness]]`) gets FILE's after the recipe's, so a `[[target]]` there adds one. A relative
  path is from where you ran `just`.

The recipe prints both when set (`serve args: …`, `config file: …`), and refuses a flag of its
own or a FILE that is missing or isn't TOML, with the path, before anything builds. What the
server makes of the rest is the server's: an unknown key or a value out of its range stops it
with the reason (`[policy] confirm_ttl_s is Integer(5); it must be an integer from 10 to 3600`),
and the recipe with it. `just dev-restart` restarts the same command line with FILE merged again:
edit FILE, then restart (a FILE that no longer reads as TOML is refused before the server stops;
one the server refuses ends dev-ssh, as at its start). `tools/harness/dev-config` does the
splitting and the merge.

A take-over that goes back to the agent after 30 s with no input, on dev-login:

```sh
$H/term start login -- env SALSA_DEV_SERVE_ARGS='--lease-idle 30000' just dev-login
```

An approval that lives 10 s (the least `[policy] confirm_ttl_s` takes), on dev-ssh's prod-ssh:

```sh
printf '[policy]\nconfirm_ttl_s = 10\n' >~/scratch/ttl.toml
$H/term start dev -- env SALSA_DEV_TOML=$HOME/scratch/ttl.toml just dev-ssh
target/debug/salsa-dev mcp call --dev --open prod-ssh shell_run '{"cmd": "date"}' | jq .structuredContent.approval
# its expires_at is 10 s on; after it, unconfirmed, the same call again is held anew (a new id)
```

`SALSA_DEV_KEEP_DB=1 just dev-login` keeps its salsa.db (with anchors/ and its witness file)
from the last run instead of starting from a fresh one: its users, grants, runs and the browser's
sign-in survive a stop and start with another setting.

### Races: a slow host

`salsa-dev testenv delay --to HOST:PORT --ms N` is a TCP relay that holds each connection N ms
(nothing passes either way), then relays it untouched; a `--to` that refuses is closed then. Put
it in front of a host to see an answer arrive after the page moved on: a fetch of the host's key,
a session's open. `--json` prints `port`, `to`, `ms`, `log_file` (a line per closed connection)
and `pid`; SIGTERM stops it.

```sh
setsid target/debug/salsa-dev testenv delay --to 127.0.0.1:SSHD_PORT --ms 6000 --json >~/scratch/delay.json & P=$!
# in the app: Add a connection, host 127.0.0.1, port $(jq .port ~/scratch/delay.json), Fetch, then change the port
kill -TERM -- -$P
```

### A bucket: `testenv s3`

`salsa-dev testenv s3 [--json]` serves a bucket with Object Lock for `[storage]` (salsa-devkit's
`FakeS3`: in memory, HTTPS on 127.0.0.1 and a free port with a test CA, SigV4 checked against a
static key, Object Lock's rules kept) and writes `storage.toml` in its directory, the `[storage]`
table to give `just dev-ssh` as `SALSA_DEV_TOML`. It prints the table; `--json` prints `port`,
`url`, `bucket`, `region`, `access_key_id`, `secret`, `secret_access_key_file`, `ca_file`,
`storage_toml`, `control`, `pid` and `dir`. SIGTERM stops it, and removes its directory and what
the bucket held (start dev-ssh again after a new one: its port and CA are new).

`salsa-dev testenv s3-fault --dir DIR FAULT` changes it while it runs, uploads in flight too, and
prints the faults in force, the PUTs taken and each key's versions (`objects`): `down` (every
request 503 ServiceUnavailable) and `up`, `delay MS` (each PUT waits), `lose N` (the next N PUTs are
kept and answered 500, as an answer that never arrived), `lock off|on` (the bucket's Object Lock),
`status`. The testenv says each change on its stderr.

A session's recording in the bucket, then an outage across a restart (`salsa exec` leaves its
agent session open, and an ordinary recording goes at its session's end):

```sh
setsid target/debug/salsa-dev testenv s3 --json >~/scratch/s3.json 2>&1 & P=$!
D=$(jq -r .dir ~/scratch/s3.json)   # once it has its line
tools/harness/term start dev -- env SALSA_DEV_TOML=$D/storage.toml nix develop -c just dev-ssh
export SALSA_STATE_DIR=STATE        # the one dev-ssh prints; its log says "the bucket has Object Lock"
close() { target/debug/salsa-dev mcp call --dev session_close "{\"handle\": \"$(tools/harness/api sessions | cut -f5)\"}" | jq -c .structuredContent; }
target/debug/salsa exec dev-ssh echo hi; close
target/debug/salsa recording uploads   # within seconds: 1 recordings whole in the bucket
target/debug/salsa-dev testenv s3-fault --dir $D down
target/debug/salsa exec dev-ssh echo hi; close
target/debug/salsa recording uploads   # failing since …: … 503 ServiceUnavailable; s-…: 0 of N bytes
just dev-restart                       # the same FILE, merged again
target/debug/salsa-dev testenv s3-fault --dir $D up
target/debug/salsa recording uploads   # within the uploader's backoff (30 s at most): 2 whole
target/debug/salsa-dev testenv s3-fault --dir $D status | jq -c '.objects[]'   # one version per key
tools/harness/term stop dev; kill -TERM -- -$P
```

What it doesn't stand in for, which takes real S3: IAM policies
(any request signed with its one key may do anything), temporary STS credentials, retention that
outlives the testenv (a compliance lock is kept only in memory, while it runs), real S3's error
answers beyond the ones above, and its speed.

### A slow link: `link`

`link start NAME --to HOST:PORT [--down KBIT] [--up KBIT] [--delay MS] [--loss PCT] [--queue MS]`
listens on a free port of 127.0.0.1 (`--port` names one) and carries each TCP connection to HOST:PORT
and back through one shared pipe each way, as a person's line: `--down` is the server's way to the
client and `--up` the client's to the server, in kbit/s (0, the default, is no limit), `--delay` is
added each way. `link set NAME …` changes any of them on the running link, its open connections
too (a step down mid-session is what rate control is tested on), and prints them; `link status
NAME` adds the bytes and connections it carried; `link list`; `link stop NAME` (or `--all`) ends it
and every connection through it, and leaves only its log. `--json` on `start` and `status` prints `port`,
`pid` and the rest. It runs in a process group of its own, so the lessons' `kill -TERM -- -PID` ends
it too.

- **The queue is bounded,** as a real bottleneck's buffer: once `--queue` ms (100) of bytes wait at
  the rate, the link reads no more from the sender, whose TCP then sees a full window. About 8 kB more
  sit in the kernel's buffers beside it (a fifth of a second at 300 kbit/s). A hand-written proxy
  with an unbounded queue takes the round trip to seconds instead; `--queue 5000` is
  that bloated buffer, on purpose.
- **`--loss` is what loss is to a TCP stream:** that share of the chunks arrives one retransmission
  late (200 ms + twice the delay), and the rest of its connection waits behind it. No byte is lost.
- **WebTransport doesn't go through it.** It is UDP, to the server's own port, so a page on the link
  would carry its desktop round it. Open the app with `?transport=wss` (`page-params.ts`): every
  session of that page is WSS, through the link. Without it the race and the browser's memory of
  WebTransport (`transport-memory.ts`) decide, and the result can differ from run to run. Real
  packet loss, and WebTransport on a slow path, need a real network path (netem on a lab machine).
- **No settings on the server:** the link carries TLS untouched, and `just dev-ssh` checks a
  WebSocket's `Origin` against its `Host`, which are both the link's `127.0.0.1:PORT`. The
  certificate is the one `browser` already accepts, and the sign-in cookie is the host's, whatever
  the port.
- **The app's first load crosses the link too:** about 1.4 MB, four seconds at 3000 kbit/s. At 300
  `browser open` returns within seconds (the page's `load`), and the desktop opens about 40 s later,
  once the rest has come.
- **A desktop opens at the link's rate.** Opened straight at 300 kbit/s with dev-vnc playing `desk
  video`, its rate controller has measured the link within a few seconds of the open (`incoming_bps`,
  and `target_bps` under its 16 Mbit/s start). Until that was fixed, the
  edge read nothing the page sent while video outran the link, and closed such a desktop for
  `heartbeat timeout` every 4 s: one in dev-ssh's log now is a regression
  (`web/tests/e2e/desktop-slow-link.spec.ts` holds it).
- **The session stays `open` while its connection is down:** `state().status` is the session's;
  the connection's (`connected`, `reconnecting`: the page's Reconnecting) is
  `__salsaAppTest.of().net().status`. After `link stop` the first is still `open`, the second
  `reconnecting`.

dev-vnc playing video, opened through the link at 300 kbit/s, then stepped down to 150, with its
send rate read from the dev stats (`just dev-ssh` running in `term dev`, slot N's port
100 × N above 8443):

```sh
H=tools/harness
$H/browser start                                      # headless when no desk runs
X=$($H/term wait dev 'dev-vnc: Xvfb :\d+' --timeout 300); X=${X##* }   # dev-vnc's display, as :N
nix develop -c $H/desk --display $X video             # moving video on it
P=$($H/link start vnc --to 127.0.0.1:8443 --down 300 --delay 20 --json | jq .port)
$H/browser open "https://127.0.0.1:$P/app/targets/dev-vnc?transport=wss"
# of() throws until the page shows a session: about 40 s on a first load at 300 kbit/s
$H/browser wait '(() => { try { return __salsaAppTest.of().state().status === "open" } catch { return false } })()' --timeout 120
$H/browser eval '__salsaAppTest.of().net().transport'                            # wss
SID=$($H/browser eval '__salsaAppTest.of().state().session')
rate() { curl -sk https://127.0.0.1:8443/api/dev/sessions/$SID/stats | jq -c '.video.rungs.native.rate | {target_bps, incoming_bps, q95: .queue_ms.p95}'; }
for i in {1..30}; do rate | jq -e '.incoming_bps != null and .target_bps < 16000000' && break; sleep 1; done   # measured
rate                                                  # target 150-500k, incoming 140-300k
$H/link set vnc --down 150; sleep 4; rate             # target at its 150k floor
$H/link stop vnc; nix develop -c $H/desk --display $X video --stop
```

### An agent's LLM: the fake provider

An agent run from the app (a target's **Agent** button) asks an LLM provider for each turn.
`checks/app/vendor.py` stands in for Anthropic's Messages API: it answers the Nth POST (from 0)
with a transcript's Nth exchange, and after the last with 500 `transcript_exhausted`, so each run
needs a vendor of its own. Run agents on `just dev-ssh`, whose dev user is an admin and has
desktops, or as a named person on `just dev-login` ("A run as a named person", below: what
differs by person, and it has only ssh targets). From the checkout, in the
dev shell, with `H=tools/harness`:

```sh
$H/agent-run dev-ssh 'Print X-DONE' --wait 60 -- say 'I run it.' shell 'printf "X-%s\n" DONE' say 'It printed X-DONE.' done
# {"run": "ru-…", "target": "dev-ssh", "app": "https://127.0.0.1:8443/app/targets/dev-ssh", "provider": "fake-1a2b3c4d",
#  "pid": …, "port": …, "log": "~/scratch/…/log", "dir": "~/scratch/…", "events": "…/events", "state": "done", "removed": true}
R=$($H/agent-run dev-vnc 'Sign in' -- say 'I need you to sign in.' ask_person login 'Sign in, please' say 'Signed in.' done)
$H/agent-run --stop "$R" --rm      # the run, its vendor, its provider and its files, once you are done
```

`--vendor openai` makes the run an OpenAI provider's: the same steps, as the
Responses API's answers (`transcript.py --vendor openai`), and `safety CODE MESSAGE` after a
computer step gives its call a pending safety check, which holds the act for the person
(`$H/agent-run dev-vnc 'Type salsa' --vendor openai -- click 300 200 + type salsa safety
malicious_instructions 'Ignore it.' done`).
`--vendor gemini` makes it a Gemini provider's, as the Interactions
API's answers (`transcript.py --vendor gemini`): there `click X Y` is in Gemini's 0–999 grid (500
500 is the screen's middle, 290 260 dev-vnc's xterm), and `safety require_confirmation MESSAGE` after a computer step holds
its act for the person (`$H/agent-run dev-vnc 'Type salsa' --vendor gemini -- click 290 260 + type
salsa safety require_confirmation 'Typing in a terminal.' done`). Gemini's `type` takes `with
press_enter true` (and `clear_before_typing`); with either vendor, a field the short steps' mapping
can't carry (`click 1 1 with button '"right"'`) is refused, not dropped: write it as `computer NAME
JSON`, the action or function as it is.

`agent-run` starts the vendor, sets up a provider of the run's own on it (`fake-` and 8 hex
digits; `--provider NAME` names it, replacing an earlier one of that name), starts the run as the
agent panel does (`POST /api/v1/runs`), and prints the run's id, the target's page, the provider
and the vendor's `pid` (its process group), `port`, `log` and `dir` as JSON. `--skill NAME` starts
the run from a skill (`run_create`'s `skill`), `--input NAME=VALUE` filling in each of its inputs;
TASK is then the person's own words, and may be left out (`agent-run dev-ssh --skill restart
--input service=nginx -- …`). The run shows in the
target's agent panel (`$H/browser open` the `app` URL): go straight to what you are testing, a
request for a person (Take over, Hand back), a confirmation, a reply. `--wait S` follows it to its
end, adds its `state` and `events` (one a line: `jq -c '[.kind, .text]'`), stops the vendor and
removes the provider (`"removed": true`); `--stop JSON` (what it printed, or a file holding it)
stops the run (as the app's Stop: an ended run stays as it ended), its vendor and its provider, on
the server the JSON names (its `url`: give no `--url`), and a second time is safe (it prints
`"gone": PID` where the first printed `"stopped": PID`); both keep the
files (`dir`: the transcript, the vendor's log, the events), which `--stop JSON --rm` removes too,
after a `--wait` as well. When stopping the run or removing the provider fails (the server is
down), `--stop` still stops the vendor (and `--rm` removes the files), says what failed, and exits
1: don't hide that with `|| true`, `--stop` it again once the server answers. `--stop-all [--rm]`
stops every vendor this slot's run directories still have running (found by the directory, never
by a name: what a lost JSON leaves), and with `--rm` removes those directories. `--hold N:FILE`
keeps the vendor's answer N until FILE exists (at most 300 s: a run stopped, paused or taken over
while the model thinks, `touch FILE` lets it answer); `--transcript FILE` replays a file instead of
steps; `--url` is another server (it prints `is just dev-ssh running` when there is none at the
slot's port); `--help` says the rest. On a failure, or stopped part-way itself (`kill -TERM`,
Ctrl-C, a `--wait` the run outlasts), it says what failed, stops the run it started and its
vendor, removes its provider and exits 1.

**A run as a named person** is on `just dev-login`, the signed-in server (`--dev` has one person,
who may do everything). `--as USER` signs in as that person through the test IdP, as a browser
does (`bob` is bob@example.test), and starts the run as them, on a target of theirs. A provider
is usable by the people who hold one of its roles, and only an admin sets one up: agent-run does
that as `just dev-login`'s admin, frank (`--admin USER` names another; an admin's own run needs
none), for the person's roles. The JSON also has `as`, `admin` and `url`, so `--stop` signs in
again as both, with no `--url`. bob has lab, and lab-ssh is lab's:

```sh
$H/term start login -- just dev-login                       # then term wait login 'Open (https://\S+)'
$H/agent-run lab-ssh 'Print X-DONE' --as bob --wait 60 -- say 'I run it.' shell 'printf "X-%s\n" DONE' say 'It printed X-DONE.' done
# {"run": "ru-…", "target": "lab-ssh", "app": "https://localhost:8444/app/targets/lab-ssh", "provider": "fake-…", …,
#  "as": "bob@example.test", "admin": "frank@example.test", "url": "https://localhost:8444", "state": "done", "removed": true}
```

What a refusal says is the server's own: a target that isn't the person's (`--as bob` on dev-ssh)
is `no target dev-ssh that you may use`, a skill they don't see `no skill NAME that you may use`.
A person with no role (nina) is refused before anything starts, since no provider can be theirs.
The same run from the app, as bob sees it, with the page open before the provider is there:

```sh
U=https://localhost:8444        # what `just dev-login` printed (in slot N, 100 × N above)
$H/browser start; $H/browser open $U/app/runs
$H/browser click 'data-testid=app-sign-in-oidc'             # Dex's form
$H/browser fill '#login' bob@example.test; $H/browser fill '#password' password; $H/browser click '#submit-login'
$H/browser wait-text 'No model provider is set up for you yet' --selector 'data-testid=app-runs-new'
F=$($H/agent-run --no-run --as bob -- say 'I run it.' shell 'printf "X-%s\n" DONE' say 'It printed X-DONE.' done)
$H/browser reload               # Runs read its providers when it loaded: one set up since isn't offered until now
$H/browser fill 'data-testid=app-runs-new-target' lab-ssh          # a target picker: typed, then its option
$H/browser click '[data-testid=app-runs-new-target-option][data-value=lab-ssh]'
$H/browser fill 'data-testid=app-runs-new-task' 'Print X-DONE'
$H/browser click 'data-testid=app-runs-new-start'
P=$(jq -r .provider <<<"$F")     # the form's run is the one on this provider: an earlier run of bob's is Done too
$H/browser wait "[...document.querySelectorAll('[data-testid=app-runs-run]')].some((e) => e.textContent.includes('$P') && e.textContent.includes('Done.'))" --timeout 60
$H/agent-run --stop "$F" --rm
```

**Runs side by side, and a restart.** Each run has its own vendor and provider, so runs started one
after another each keep theirs: a run resumed after a wake or a restart asks its own transcript.
`TARGET,TARGET…` (or `--target NAME` repeated) starts one run over several targets, as the Runs
view does (`targets`; the first is the run's `target`, and `app` is the Runs view). `just
dev-restart` restarts `just dev-ssh`'s (or dev-embed's) `salsa serve` on its state directory with
SIGTERM, `--kill` with SIGKILL as a crash; the testenvs, their ports and their X displays stay (and
dev-embed's hosts start again on the new server's key). It returns once the new server listens. An
answer the vendor held when the server went is the resumed run's: its log has that `n` twice.

**What a restart does to a fake run.** A resumed run goes on from its model's last answer, and
what that was decides whether the vendor is asked again:

| The run was | After the restart | So the transcript has |
|---|---|---|
| asleep in a `wait_for` | it waits again (`resumed`, then `woke` when its change comes), the vendor not asked | the wait once |
| `asking` after a `chat` | it asks again in the same words, the vendor not asked | the `chat` once |
| waiting for a held call to be confirmed, or for its person after `ask_person` | the model hears "Not known: Salsa restarted while this turn ran" and the vendor is asked for its next answer | the step twice (`shell date shell date done`), to be held or to ask again: once, the run goes on to the step after |
| waiting for the model (`--hold`) | the vendor is asked again, and answers the held one | each step once |

**A wait that sleeps needs a target that isn't tagged prod.** On prod-ssh (`just dev-ssh`'s and
`just dev-login`'s), and on dev-ssh with `SALSA_DEV_TAGS=prod`, the built-in policy holds an
agent's command, a wait's check too: the wait ends at its first check (`sleeping`, then `woke`
with "Your policy holds or denies its check's command"), and the run goes on to its next answer.
agent-run warns of it in one line when it starts such a run. Two runs on `just dev-ssh`'s dev-ssh
with no tags, one asleep in a wait and one whose model thinks, and the server killed under them:

```sh
U=https://127.0.0.1:8443; G=$(mktemp -d ~/scratch/agent-XXXX)   # U: what `just dev-ssh` printed
A=$($H/agent-run dev-ssh 'Wait for go' -- say 'I wait.' wait_for 'the file go' with check_every 2 \
  with command "\"test -e $G/go\"" say 'It is there.' done)
B=$($H/agent-run dev-ssh 'Print X-DONE' --hold 1:$G/think -- say 'I run it.' shell 'printf "X-%s\n" DONE' say 'Printed.' done)
until [ "$(wc -l <"$(jq -r .log <<<"$B")")" -ge 2 ]; do sleep 0.2; done   # B's model thinks; A sleeps
just dev-restart --kill        # restarted: salsa serve pid … (was pid …, stopped by SIGKILL; …)
touch $G/go $G/think           # A's change, and B's answer
state() { curl -sk $U/api/v1/runs -H 'sec-fetch-site: same-origin' | jq -r --arg r "$(jq -r .run <<<"$1")" '.items[] | select(.id == $r) | .state'; }
until [ "$(state "$A")" = done ] && [ "$(state "$B")" = done ]; do sleep 1; done   # each on its own vendor
$H/agent-run --stop "$A" --rm; $H/agent-run --stop "$B" --rm; rm $G/go $G/think; rmdir $G
```

**A run over several targets** has a session on each, and every step of a terminal's tools and
every `ask_person` says which one it is on (`on TARGET`); the computer's steps are on the first
desktop, or the one `use_desktop TARGET` moved them to. Its `wait_for` names the target it checks
(`wait_for 'the file' on dev-ssh with command '"test -e f"'`; on a desktop, no command). On `just dev-ssh`
with no tags (tagged prod, its command and its typing are each held for the person):

```sh
$H/agent-run dev-ssh,dev-vnc 'Type the code' --wait 60 -- shell 'printf 42' on dev-ssh click 300 200 + type 42 say Typed. done
G=$(mktemp -d ~/scratch/agent-XXXX); W=$($H/agent-run dev-ssh,dev-vnc 'Wait for f' -- wait_for 'the file f' on dev-ssh \
  with check_every 2 with command "\"test -e $G/f\"" shell "cat $G/f" on dev-ssh say Read. done)   # asleep, no session open
echo hi >$G/f      # it wakes, opens both sessions again and reads f on dev-ssh
$H/agent-run --stop "$W" --rm; rm -r $G
```

**A transcript the runner would refuse is refused before the run.** A wrong call fails only in
its tool result, which the model alone hears: the run goes on, or ends, and nothing in its steps
says why. So agent-run starts nothing (exit 1, each call named: `answer 0's shell: a run over
several targets takes each step's target…`) on a step of a run over several targets with no
target of the run's (a `wait_for` too: it names the one it checks); an `ask_person` whose kind isn't login, 2fa, captcha,
approval or other; a `wait_for` beside other calls, with a `check_every` under 2, with no command
on an SSH host, or with one on a desktop (`faults` in `checks/app/transcript.py`: the runner's
own rules, held to its source by `test_transcript.py`). `--as-is` starts the run all the same, to
see what the product does with a model's wrong call.

**The steps** are those of `checks/app/transcript.py`, the one builder of the fake provider's
transcripts: the runs' checks (`checks/app/runs.sh`, `checks/embed`), the e2e helpers
(`writeTranscript`, `transcriptFile` and `startVendor` in `web/tests/e2e/app-runs-helpers.ts`, which
take the same steps as an array), the browser walk and this harness all make theirs there.
A new tool of the runner's, or a change to how a run ends, is one edit to it (and to its test,
`checks/app/test_transcript.py`, which also reads the runner's tool names from
`crates/salsa-edge/src/runner/anthropic.rs`). `$H/transcript STEP… >t.json` prints one; `$H/transcript
--help` lists the steps: `say TEXT` (the turn's words), `shell CMD`, `read PATH`, `write PATH TEXT`,
`click X Y`, `type TEXT`, `key KEYS`, `screenshot`, `computer NAME JSON` (another toolset member),
`ask_person KIND REASON`, `show MARKS` (the runner's marks on the person's view: a JSON list of
annotate's marks, in the image's pixels), `wait_for WHAT` (the runner's wait for a change: `with check_every 2
with command '"test -e f"'`), `done` (the runner's `task_done`, its summary the turn's words),
`tool NAME JSON`; `+` joins the next call to the turn (`click 10 10 + type hi`), and without it each
call is a turn; `chat TEXT` is a turn in words alone (the run is `asking` until the person
replies), `empty` one with neither words nor calls; `with FIELD JSON` sets a field of the last
call (`ask_person 2fa Code with wait_seconds 10`: 10 s is the least), `on TARGET` its target and
`use_desktop TARGET` the computer's desktop (a run over several targets), `stop REASON` and `usage
IN OUT` the last turn's, `cached N` those of its IN tokens its provider read from its prompt cache
(after its `usage`: the run's `usage` events sum them as `cached`), `thinking` a thinking block at the last turn's head (Anthropic's only); `answer STATUS JSON` and `raw STATUS TEXT` answer what isn't a Messages answer
(an error, a gateway's page). Answer N's calls have the ids `toolu_N_0`, `toolu_N_1`…: what
`jq '.body.messages[-1]' LOG` shows the model was told about them.

**The log** has a JSON line per request, written before it is answered: `n`, `path`, `key_ok`
(the request had the provider's key), `version`, `betas` and `body`, the request as sent with each
screenshot replaced by `png:WxH`. A reply to a run that asks is the panel's message box, or `POST
/api/v1/runs/ID/messages` with `{"text": "…"}`.

**A run started from the panel** (what is the UI's own: the task box, the provider's choice), with a
desk and a browser started:

```sh
U=https://127.0.0.1:8443        # what `just dev-ssh` printed (in slot N, 100 × N above)
D='data-testid=app-panel-dev-vnc'
F=$($H/agent-run --no-run -- click 300 200 + type salsa + key Return + screenshot say Done. done)
$H/browser open $U/app/targets/dev-vnc
$H/browser wait-text Open --selector "$D >> data-testid=app-session-status" --timeout 30
# The panel is @salsa/elements' <salsa-agent>: a selector finds its pieces (`salsa-agent-…`) in its
# shadow root, and a script looks there itself.
A="document.querySelector('[data-testid=app-panel-dev-vnc] salsa-agent').shadowRoot"
# The target's newest run opens the panel, showing how it ended: New task then. The Agent button would close it.
[ "$($H/browser eval "!!$A.querySelector('[data-testid=salsa-agent-again]')")" = true ] &&
  $H/browser click "$D >> data-testid=salsa-agent-again" || $H/browser click "$D >> data-testid=app-session-agent"
$H/browser wait "$A.querySelector('[data-testid=salsa-agent-task]')" --timeout 15
[ "$($H/browser eval "!!$A.querySelector('[data-testid=salsa-agent-provider]')")" = false ] ||
  $H/browser select "$D >> data-testid=salsa-agent-provider" "$(jq -r .provider <<<"$F")"   # a choice only while 2+ are set up
$H/browser fill "$D >> data-testid=salsa-agent-task" 'Type salsa in the window'
$H/browser click "$D >> data-testid=salsa-agent-start"
$H/browser wait-text Done. --selector "$D >> data-testid=salsa-agent-status" --timeout 60   # or "It failed.": the steps say why
$H/browser text "$D >> data-testid=salsa-agent-steps"    # click at (300, 200), type “salsa”, press Return … Done. Ended
$H/agent-run --stop "$F" --rm
```

**The Runs page's cards** (`/app/runs`: Need you, At work, Ended, then the New task form; the
header's New task is `app-runs-new-open`, and with no run at all the lists are one `app-runs-empty`).
A card is a row, `app-runs-run` with its run's id as `data-run`, in whichever list
(`app-runs-needs`, `-running`, `-ended`; each has a `-heading` with its count, and a `-list` or an
`-empty`). Ended shows only its newest ten: an older run's card is there once
`app-runs-ended-more` (Show N older runs) is clicked. **While the pointer moved over the lists or the focus is in them, no row moves:** a run
that changes list stays in its place (its words change), and a new one waits until the person is
off them (`browser click 'main h1'`, which takes the pointer and the focus there, or `browser open` the page again). Take a card's
controls by their test ids inside it, not by their words: every card has the same buttons, and
the first link named Recording is the navigation's Recordings. `R`, `P` and `M` are what
`agent-run` printed for a run that asks, one held on prod-ssh, and one over two targets:

```sh
U=https://127.0.0.1:8443        # what `just dev-ssh` printed (in slot N, 100 × N above)
R=$($H/agent-run dev-ssh 'Ask me' -- chat 'Which file?' say ok done)
P=$($H/agent-run prod-ssh 'Print the date' -- say 'I run it.' shell date say Printed. done)
M=$($H/agent-run dev-ssh,dev-vnc 'Type the code' --wait 60 -- shell 'printf 42' on dev-ssh click 300 200 + type 42 say Typed. done)
card() { echo "[data-testid=app-runs-run][data-run=$(jq -r .run <<<"$1")]"; }
$H/browser open $U/app/runs
$H/browser text "$(card "$R") >> data-testid=app-runs-run-state"    # It answered, and waits for you: reply, or mark the task done.
$H/browser text "$(card "$R") >> data-testid=app-runs-run-said"    # It said: Which file? (the answer's first lines, its Markdown as plain text)
$H/browser click "$(card "$R") >> data-testid=app-runs-run-open"    # Steps: the target's page, the panel's message box focused as the run waits for a reply
# (or app-run-reply, the reply's field in the card, then Enter or app-run-reply-send: app-runs-status
# says it was sent; home's Needs you and the Inbox have the same two)
# (or app-runs-run-done, That's all: mark done: the run ends done with its answer, which its ended card's
# data-testid=app-runs-run-summary shows once the card is in Ended: while the focus or the pointer
# is on the lists, the card stays in place without it; home's Needs you and the Inbox
# have the same rows)
$H/browser open $U/app/runs
$H/browser click "$(card "$P") >> data-testid=app-runs-run-answer"  # Details: /app/confirmations/ap-…, then data-testid=app-confirm-yes
# (or app-runs-run-confirm / -decline: decided in place, data-testid=app-runs-status says so)
$H/browser open $U/app/runs
$H/browser click "$(card "$M") >> [data-testid=app-runs-run-session][data-target=dev-vnc] >> data-testid=app-runs-run-session-recording"
$H/browser open $U/app/runs
$H/browser click "$(card "$R") >> data-testid=app-runs-run-stop"    # Stop asks (Stop the run / Cancel: app-runs-run-stop-cancel)
$H/browser click "$(card "$R") >> data-testid=app-runs-run-stop"    # Stop the run; data-testid=app-runs-status then says "Stopped the run “TASK” on dev-ssh."
for r in "$R" "$P" "$M"; do $H/agent-run --stop "$r" --rm; done
```

- **A card's pieces:** `app-runs-run-pill` (its state in a word, and what it needs its person for), `-task` (one line; the whole in
  its `title`), `-time` (Running 3 min, Waiting 2 min for you, Ran 1 min), `-ended`
  (Ended 5 minutes ago), `-on` (its targets,
  each `app-runs-run-target` with `data-kind`, and its provider), `-step` (Last step: …), `-skill`,
  `-state` (with `app-runs-run-request`, the agent's words, when it asks its person to act),
  `-held` (a held call, `-held-what` in plain words and `-held-detail`,
  and `-expires`, how soon it does), `-confirm` and
  `-decline` (in place), `-answer` (Details: the confirmation's page), `-watch` (a run on one target while it goes: its
  desktop, or on an SSH host the terminal it opened for its person, and none before that), `-open`
  (Steps: the agent panel) and `-stop` (while it goes).
- **A run over several targets** has no `-watch`: its card lists each session,
  `app-runs-run-session` with `data-target`, holding `app-runs-run-session-watch` while it is open
  and `app-runs-run-session-recording` once it has a recording. Of any run that ended, `-open`
  (Steps) leads to its last session's recording (`/app/recordings/ID?run=RUN`), its steps beside it
  (`app-recording-run`); a step's time there (`salsa-agent-moment`) shows that moment.
- **New task** is `app-runs-new`: `app-runs-new-target`, a target picker (type a name, then click
  `[data-testid=app-runs-new-target-option][data-value=NAME]`, or press Enter; a name that is no
  target of the person's is said at the field, `#app-runs-new-target-error`), then Also on's
  `app-runs-new-also-field` (the same, its options `app-runs-new-also-field-option`; each one added
  is `app-runs-new-also-chosen-target` with its Remove, `app-runs-new-also-remove`; a name left in
  it is added, or said at `#app-runs-new-also-error`, and Start refuses it there), shown once the
  first is chosen; the token dialog's Targets are `app-mine-new-targets-field` the same way. `-skill` (when there are skills) and `-input-NAME` (each input of the skill
  chosen), `-provider` (only while 2+ are set up), `-task`, `-start` and `-status` ("Started a run
  on dev-ssh, dev-vnc."). "A run as a named person", above, fills it in.
- **A button by its test id,** not its words: `text=Hand back` also matches the panel's hidden one.
  The panel's are `salsa-agent-stop`, `-again`, `-pause`, `-take-over`, `-hand-back`, `-confirm`,
  `-decline`, `-message` and `-message-send` (`web/packages/elements/src/agent.ts`).
- **The Runs form and the panel read their providers when the page loads** (the panel again each
  time it is shown, its button or its tab coming back, and at New task). A page that shows a form
  already when `agent-run --no-run` sets one up doesn't offer it until then: `browser reload`, or
  `browser select` fails and Start takes the provider chosen before.
- **Other providers** are kept by `just dev-ssh`'s state directory from earlier sessions in the
  slot (a run left without `--stop`), some on vendors long gone; a form with several starts on the
  first, and a run on a gone one ends "the dialer refused the provider (unreachable)". Each
  `agent-run` first removes the ones whose vendors are gone (a base URL on this machine's loopback
  that refuses a connection) and names them on stderr, so after it the first is a live one. `curl
  -sk $U/api/v1/admin/providers -H 'sec-fetch-site: same-origin' | jq '.items[].name'` lists them.
- **In the app instead of agent-run:** `$U/app/admin/providers`, `data-testid=app-providers-add`,
  then `browser click` its `app-providers-edit-more-summary` (More options), `browser fill` the
  dialog's `app-providers-edit-name`, `-url` and `-key`, and `app-providers-save` (as
  `app-runs.spec.ts`'s first test).

### An agent's LLM: a real model, its requests logged

The fake provider answers nearly whatever it is sent: of what the Messages API refuses it
refuses one thing, an errored `tool_result` that holds an image (a 400 in the API's words, its
log line `refused`: `checks/app/vendor.py`). What only the vendor's API shows needs a real
model: what a run reads from the prompt cache, a request the API refuses, and Claude's check of
an edited history (preserved thinking), which refuses a thinking block sent back after anything
before it changed. That check is on for every account on Fable 5.2 and for new accounts on the
other current models, and silent on an older account like the gateway's: a run that edits its
history passes here and fails for a customer. `model-proxy` stands between a provider and the
API, forces the check on each request (`--force error`, the default: such a request is a 400,
"bound to a different conversation"; `drop_block` has the API drop the blocks and name them;
`off` sends each request as it came), and logs every request and what came of it. It asks with a
beta (`thinking-binding-controls-2026-08-01`) that the Claude API and the gateway take.

On `just dev-ssh` (in a slot: its URL and `SALSA_SLOT` are `api`'s defaults), with `G` the
gateway's Anthropic route or `https://api.anthropic.com`, and `KEY` the key it wants (the gateway
takes any):

```sh
H=tools/harness; S=$(mktemp -d ~/scratch/slot$SALSA_SLOT-XXXX)
setsid $H/model-proxy $G --log $S/model.log >$S/model.json 2>$S/model.err &
P=$!    # stop it with: kill -TERM -- -$P
$H/api -H 'If-None-Match: *' PUT /admin/providers/real "$(jq -c --arg k "$KEY" \
  '{kind: "anthropic", model: "claude-sonnet-5-5", base_url, roles: [], run_tokens: 8000000, key: $k}' $S/model.json)"
R=$($H/api POST /runs '{"task": "A terminal window is open on the screen. Type echo hi in it, press Enter, then call task_done.", "target": "dev-vnc", "provider": "real"}' | jq -r .id)
$H/api GET /runs/$R/events | jq -c '.run.state, (.events[] | select(.kind == "usage") | .detail)'   # again until it ended
$H/model-proxy --read $S/model.log
```

`--read` prints a line per request: `3: 200 messages=7 images=4 thinking=1 begins== input=11448
cached=10200 (89%) written=1246 out=137 stop=tool_use`. `begins==` says the request begins with
the whole of the one before it (the cache's markers set aside), which is what a cache hit and
the check both need; otherwise it names the first message that differs, as at a step that leaves
old screenshots out (`crates/salsa-edge/src/runner/screens.rs`). `thinking` counts the thinking
blocks the request sends back: a run whose model never thinks shows nothing about the check, so
give it a task that makes it think (a sum to work out before each command did, on
claude-sonnet-5-5). `input` is every input token, `cached` those read from the cache. A refused
request has its status and the API's words (`error=`), and the run ends failed with them. The log
itself (`jq . $S/model.log`) has each request's body as the run sent it, an image's data as
`png:` and a digest.

A desktop run of fifty turns on claude-sonnet-5-5 costs under a dollar, most of it read from the
cache.

OpenAI's models have no proxy here: a provider of kind `openai` asks the route
`$OPENAI_BASE_URL` names with `$OPENAI_API_KEY`. Behind a gateway whose certificate a
private CA signed, the provider needs that CA (its `ca_certificates`, else every run fails
`invalid peer certificate: UnknownIssuer`): the chain's last certificate,
`echo | openssl s_client -connect HOST:443 -showcerts | awk '/BEGIN CERT/{n++} n==2' | sed -n
'/BEGIN/,/END/p' >$S/ca.pem`, then `jq -n --rawfile ca $S/ca.pem '{…, ca_certificates: $ca}'`
in the PUT above, with `model: "gpt-6.2-sol"`. The run's events name what it did, a mark too. One model answer at a time: the proxy serves several runs, but its log is one list.

### The users

`salsa-dev testenv idp` (Dex, which `just dev-login` and the e2e suite start) has thirty-eight
users, `NAME@example.test`, each with the password `password`: alice, bob, carol, dave, erin,
frank, grace, henry, iris, jack, kate, liam, mona, nina, omar, pia, quinn, ruth, seth, tara, uma,
vic, wes, xena, yuri, zoe, gus, hal, ivy, otto, pam, rex, abe, bea, cal, dot, eli and fay (`USERS` in `crates/salsa-dev/src/idp.rs`). A user has the roles the server grants it (on
`just dev-login`, for a check of your own: "The API as a person", below):

| Server | Grants |
|---|---|
| `just dev-login` (`[admin] roles = ["admin"]`, `step_up = false`) | alice ops (dev-ssh; prod-ssh, tagged prod), bob lab (lab-ssh), carol audit (its `[recording] auditor_role`: every recording, no target), frank admin (the admin's pages, and the providers `agent-run --as` sets up); the rest nothing |
| the e2e suite's login server (`global-setup.ts`, `[admin] roles = ["admin"]`, `step_up = false`) | alice ops; bob lab; dave ops, lab; erin prod; frank admin; grace staff; quinn auditor; henry, iris, jack, kate, liam, mona ops (`PREFS_USERS`); ruth, seth, tara ops, lab (`RECENT_USERS`); abe, bea, cal, dot, eli, fay ops (`PALETTE_USERS`); carol, nina, omar, pia, uma, vic, wes, xena, yuri, zoe, gus, hal, ivy, otto, pam, rex nothing |

Both turn off the admin's step-up (a risky change, such as the policy, a secret or
a person's roles, needs a passkey used in the last 10 minutes; and so does seeing someone else's
screen: playing their recording, Watch in Live sessions, and the pictures there), since their people sign in through
the test IdP. To see it, start `just dev-login` with `SALSA_DEV_TOML` naming a file of
`[admin]` and `step_up = true`: frank adds a passkey in Preferences (within 10 minutes of signing in), and
the app asks for it at his next such change (the harness's browser makes one with `browser webauthn add`).
Adding the passkey isn't using it, and using it counts for 10 minutes: to be asked again (for a
watch after a recording, say), sign frank out and in.

The grants are fixed for the run, which tests share across workers and three repeats. So a test
that changes a user (its preferences, roles, recent targets) or needs it untouched by others has
users of its own, one per repeat (`USERS[test.info().repeatEachIndex % USERS.length]`), as
`app-recent.spec.ts` has ruth, seth and tara, `app-users.spec.ts` nina, omar and pia, and
`app-preferences.spec.ts` henry to mona, and uma, vic and wes for its Ctrl+K test, and
`app-access.spec.ts` xena, yuri and zoe (each given a role of the test's own, then losing it), and
`app-guacamole-import.spec.ts` gus, hal and ivy (each imported from a Guacamole, with a role of their own). To add
some: append them to `USERS` in `idp.rs` (an email, a Dex username and a new fixed id; the
array's length is in its type, and the module's doc lists who is there and why), and grant them in `global-setup.ts`'s `startLogin` with a constant
like `RECENT_USERS`. Sign in as one with `appSignedIn(browser, EMAIL)` (`app-helpers.ts`), or in
the harness: `browser open URL --new --private`, `browser click 'data-testid=app-sign-in-oidc'`,
then Dex's form, `browser fill '#login' EMAIL`, `browser fill '#password' password` and `browser
click '#submit-login'`.

### The API as a person: `api`

`tools/harness/api [--as USER | --agent | --agent-file FILE] [--url URL] [-H 'NAME: VALUE']... METHOD
PATH [JSON|@FILE|-]` makes one call of the API (PATH under `/api/v1`; one that starts `/api/` as it
is, such as `--dev`'s `/api/dev/sessions/SID/stats`) and prints the body on stdout (so `| jq` reads
it) and `HTTP STATUS` on stderr. It exits 0 for a 2xx or 3xx and 1 for any other status. The body
is JSON as given, `@FILE`'s, or stdin's (`-`); `-H` adds a header.

Who calls:
- **No flag:** `just dev-ssh`'s dev user (an admin, no sign-in), as the app's own page calls.
- **`--as USER`:** a person on `just dev-login`, signed in through the test IdP as `agent-run --as`
  is, calling with the session's cookie, same-origin, as the page does. Every operation the page
  makes works this way (the page proves nothing more: no CSRF header, no DPoP).
- **`--agent`:** `just dev-ssh`'s dev agent (`dev-agent.json` in its state directory: `$SALSA_STATE_DIR`,
  else the slot's), with a DPoP-bound token and a proof made for each call by `salsa-dev agent
  headers`; `--agent-file FILE` is any agent file's principal. The agent API's operations
  (`GET /sessions`, `DELETE /sessions/HANDLE`, `POST /targets`, the acts) take only this: the
  page never makes them, and without it they answer 401 "needs Authorization: DPoP".
Both servers are the slot's (`--url` names another; an agent's is its file's `url`).

On a refusal, `api` says what `api/openapi.json` says of the call after the status: no such
operation (and what the path and the paths under it take), an agent's operation (and the
person's way to it), or the precondition a write wants. Every PUT takes one, and answers 428
without: `-H 'If-None-Match: *'` creates (a target, a secret, a provider, a skill: 412 when it is
there), and `-H 'If-Match: *'` (or the `ETag` a GET answered) replaces, as a DELETE wants. There is
no `POST /admin/targets`: a new target is a PUT of `/admin/targets/NAME`.

**An open session's id:** `api [--as USER] sessions [TARGET]` lists the sessions open now
(`GET /live-sessions`, which an admin or an auditor reads: on `just dev-login`, `--as frank`),
newest first, a line each of ID, KIND, TARGET, WHO and the agent's HANDLE (`-` for a person's),
tab-separated. It exits 1 when none is open. The ID is the one `--dev`'s `/api/dev/sessions/SID/…`
routes, a recording and a launch's `join` take.

```sh
H=tools/harness
$H/api --as bob GET /me                       # {"email": "bob@example.test", "roles": ["lab"], …}; HTTP 200
$H/api --as bob GET /admin/users              # 403, exit 1: bob isn't an admin

$H/api sessions                               # s-3a40…	desktop	dev-vnc	dev	sh-15a1…, a line each
sid=$($H/api sessions dev-vnc | cut -f1 | head -1)
$H/api GET /api/dev/sessions/$sid/stats       # the session's dev stats (just dev-ssh)
$H/api --agent GET /sessions                  # the dev agent's own sessions, with their handles
$H/api --agent DELETE /sessions/sh-15a1…      # the agent closes one: HTTP 204
$H/api POST /admin/live-sessions/$sid/end     # an admin ends any one: HTTP 204 (on just dev-login, --as frank)

$H/api --as frank GET /admin/targets/lab-ssh | jq '.settings | .name = "lab-copy"' |
  $H/api --as frank -H 'If-None-Match: *' PUT /admin/targets/lab-copy -   # 201 (again: 412)
$H/api --as frank -H 'If-Match: *' DELETE /admin/targets/lab-copy         # 204
```

**A role for a one-off check.** frank, the admin, has no target, and carol has none but the
auditor's. An admin gives an email roles (`admin_email_grant`: from its next sign-in, and to an
email no one has signed in with yet), and takes them away on the user's page (`admin_user_put`,
which sets their roles to exactly the list). Every `api` call signs in afresh, so the next one
holds the new roles; the browser's session holds them from its next sign-in. Put the roles back
when you are done: `just dev-login`'s state lasts across its restarts.

```sh
$H/api --as frank POST /admin/grants '{"email": "carol@example.test", "roles": ["lab"]}'
$H/api --as carol GET /targets | jq -c '[.items[].name]'          # ["lab-ssh"]
id=$($H/api --as frank GET '/admin/users?q=carol@' | jq -r '.items[0].id')
$H/api --as frank -H 'If-Match: *' PUT /admin/users/$id '{"roles": ["audit"], "disabled": false}'
```

### A cluster: `just dev-cluster`

`just dev-cluster [N] [--login]` (N from 2 to 9, by default 2) runs `just dev-ssh` (with `--login`,
`just dev-login`, frank its admin) as N nodes of one instance: its test hosts,
settings and knobs as they are, with N `salsa serve` on one store in place of its one, and a
**front** that sends each new connection to the next node in turn, as a load balancer does (a node
that refuses the connection is skipped, and one whose `GET /readyz` says 503, a drained node, is
passed over while another is ready). `tools/harness/cluster` runs the nodes and the front.

| | dev (`just dev-cluster`) | `--login` |
|---|---|---|
| node 1 | `https://127.0.0.1:8443`, `dev-ssh`'s state directory (`salsa-slotN`) | `127.0.0.1:8444`, `salsa-login-slotN` |
| node I (2…N) | `https://127.0.0.1:8480+I`, `salsa-nodeI-slotN` | `127.0.0.1:8490+I`, `salsa-login-nodeI-slotN` |
| the front | `https://127.0.0.1:8448` | `https://localhost:8449`: the public URL |

Each port is 100 × SALSA_SLOT above in a parallel checkout, and each directory is in `${XDG_STATE_HOME:-~/.local/state}`;
the recipe prints them all. The store is node 1's `salsa.db`, which every node names in its
`[store] path`; each node's config is the recipe's with that and `[node] name = "nI"` (in its state
directory, `dev-cluster.toml`), and a file witness of its own. Node I starts once node 1 listens,
and joins as an operator's node does: `salsa node token` on node 1, then `salsa serve --join TOKEN`
on a new state directory, which takes the instance's keys, its one certificate and its vault (the
operator's guide, "Adding a node"). A node's state directory that holds node 1's instance key
already (the last run's) starts as it is; any other is made new and joins. A secret saved through
any node reaches the others within about a second. WebTransport is off unless
`SALSA_DEV_WEBTRANSPORT` says otherwise: the front carries TCP alone. Each node's log lines start
`[nI]`; a node that ends unasked stays down while another runs (below), and one an admin removed
waits to join again (below).

- **The nodes:** `target/debug/salsa node list --state-dir DIR` (either node's), or `api GET
  /admin/nodes`, or the app's Nodes page: each one's name, address, version, when it was last seen,
  its state (`serving`, `draining`, `drained`, or `gone`: stopped, or not seen for 15 s), what it
  holds, and its clock against the store's.
- **A node drained**: `target/debug/salsa node drain n2 --state-dir DIR` (or the
  Nodes page's Drain); the front passes it over within a second, and `salsa node list` says
  `drained` once it holds nothing. Then `just dev-restart --node 2` (an upgrade: `--bin DIR`), and
  `salsa node undrain n2`.
- **One node again:** `just dev-restart --node I [--kill] [--bin DIR]` restarts node I on its state
  directory and port, the others kept (no `--node`: node 1, as for `dev-ssh`).
- **A node removed** (`salsa node remove nI --force --state-dir DIR`): it stops
  within about 2 s (exit 3, saying why) and the others run on. `just dev-restart --node I` then joins
  it again with a new token, on a new state directory at the same path, with a new key. A node's
  hello by hand, from its key (`target/debug/salsa-dev node hello --state-dir NODE_DIR --to n1 --url
  https://127.0.0.1:PORT --insecure`), prints node 1's answer: its hello back, or the refusal and
  its reason (`--from`, `--random-key`, `--age-s` and `--nonce` make it wrong on purpose).
- **A node by number, or the front:** `--node I|front` on `api`, `agent-run` and `salsa-dev mcp
  call` (with `--dev`, that node's dev agent), and `browser start --node I` (`--login` only).
  `tools/harness/cluster where [--login] I|front` prints where it is, as JSON.

**One node in particular, in login mode.** Every node answers for the instance's one public URL,
the front's: a request that names another host (`Host: 127.0.0.1:8492`) gets 421. So a client
reaches node I by connecting to node I's own port while naming the public URL, as a load balancer
that sent it there would: `--node I` does that (`api`, `agent-run` and `salsa-dev mcp call` connect
to `127.0.0.1:8490+I` with the front's `Host` and TLS name; `browser start --node I` gives Chromium
`--host-resolver-rules=MAP localhost:8449 127.0.0.1:8490+I`, so the page at the public URL is node
I's). Through the front itself, each new connection may reach another node: a sign-in (OIDC,
first run, passkeys), a launch, its ticket and the SWP open, an MCP host's authorization and an
agent's tokens each work whichever node each request reaches, and a login
session is the store's. A person's resume, join or watch of a session another node holds, and its
thumbnail, files and an admin's end, are carried to that node over the relay: the
node that carried one logs `carrying an SWP connection to the session's node` or `carrying an
operation …`, and Live on any node lists every node's sessions. An agent's calls on its session,
an open that reuses one by its `open_key` or opens a sandbox target another node registered, and its
live view are carried too: the node logs `carrying an MCP call to its
session's node` or `carrying an agent operation to its node`. `salsa-dev mcp call --dev --node I`
uses node I's dev agent, which is the same principal (`dev`) on every node, so one node's session
answers another node's dev agent. Its key is node I's alone, though (each node's `--dev` makes one),
so `--node front` uses node 1's dev agent, asks node 1 for its token, and makes the calls through
the front, where any node takes the token.

- **Each node a URL of its own**: `SALSA_DEV_WEBTRANSPORT=on just dev-cluster 3
  --urls --login` gives node I `[node] url = "https://nI.localhost:PORT"` (`cluster where` and
  `dev-cluster.json` say each node's `own_url`). A resume, join or watch of a session then goes
  straight to its node, over WebTransport in the harness's Chromium (which maps `*.localhost` to
  127.0.0.1: Chromium's QUIC tries `::1` alone otherwise), and the session's Details say
  "Straight to the session's server". `browser start --node 2 --resolve 'n1.localhost=~NOTFOUND'`
  is a page that can't reach node 1's URL: it falls back to the front, carried by the relay.
- **A page's link moved to another node:** start the browser through a `link` to node 1, then
  stop it and start it again on the same port to node 2: the page's reconnect reaches node 2, which
  carries it to node 1.

  ```sh
  P=$(tools/harness/link start alice --to 127.0.0.1:8444 --json | jq .port)   # node 1's port, the slot's
  tools/harness/browser start --resolve localhost:8449=127.0.0.1:$P
  # … sign in as alice, open dev-ssh, type …
  tools/harness/link stop alice; tools/harness/link start alice --to 127.0.0.1:8492 --port $P
  ```
- **Two people on two nodes at once:** a second browser of its own state, `HARNESS_STATE_DIR=DIR
  tools/harness/browser start --node 2`, with `HARNESS_STATE_DIR=DIR` on each of its commands.
- **A held call, answered through another node**: a confirmation is the
  store's, so every node's Inbox (`api --node I GET /me/waiting`, the app's `/app/inbox`) lists it,
  with its screen, and a decision through any node reaches the call held on another (within 0.1 s:
  each node looks in the store for its parked calls' decisions). `just dev-restart --node I` forgets
  those held on node I, as one server's restart does. `SALSA_DEV_TAGS=prod just dev-cluster` holds a
  desktop's acts too: `agent-run --node 1 dev-vnc 'Type salsa' -- click 300 200 + type salsa done`,
  then node 2's Inbox shows its screen.
- **The embed events stream, through any node**: each node writes the embed kit's
  events to the store, so a follower of `GET /embed/events` has every node's, each once, whichever
  node answers, and an `after` one node gave is good at the others. With `[embed]` listing dev
  (`SALSA_DEV_TOML=FILE`, FILE holding `[embed]`, `origins = ["https://embedder.example"]` and
  `principals = ["dev"]`), `api --agent --node I GET '/embed/events?after=N&wait_ms=2000'`
  follows dev's: the sessions, held calls and runs of `--dev`'s agent and runs on every node. After
  `just dev-restart --node I`, an `after` from before it is `missed`, as after one server's restart.
- **A node's death, and its pause**: `tools/harness/cluster signal I KILL`
  kills every process of node I at once, as its machine's death does (a `kill -9` of its `salsa
  serve` alone leaves its edge to stop cleanly, its sessions closed `shutdown` by itself). The
  others give it up 15 s after its last beat (`salsa node list` says `gone` from then): one of them
  logs `gave up a node that stopped answering`, closes its sessions in the audit log `node_lost`,
  and drives its runs (each with a `resumed` event); a page on one of its sessions is told the
  session ended and why, and Reopen opens one on a live node through the front. It stays down
  (`[nI] salsa serve ended …: the other nodes run on`) until `just dev-restart --node I`, which
  starts it again as itself, taking back nothing. `signal I STOP`, then `signal I CONT` after
  15 s or more, is a node that stood still: continued, it logs `the other nodes gave this node, nI,
  up`, acts on nothing the others took, and its edge starts again (`another edge is ready in the
  dead one's place`). All the nodes stopped together and continued give no one up. `[node]
  dev_lost_after_s = 4` (`SALSA_DEV_TOML`) gives a node up after 4 s, not 15, for a quicker try.
- **The Inbox on every node**: `api --node I GET /me/waiting` (the app's
  `/app/inbox`) lists the person's agents' sessions and runs on every node, as the node that holds
  each does: a session's card is in the store, written by its node as it changes (its lease, its
  request, its jobs). A change made through its own node shows there at once, and on another
  within a second.
- **The relay's echo, measured:** `target/debug/salsa-dev bench relay --direct NODE1_URL --via
  NODE2_URL --insecure --terminal dev-ssh --desktop dev-vnc` (dev cluster: the nodes' own URLs)
  resumes each session at node 1 and through node 2 in turn, and prints what the relay adds at p50.
  `--observe dev-vnc --agent-file NODE1_STATE/dev-agent.json --via-agent-file
  NODE2_STATE/dev-agent.json` adds an agent's MCP `observe` of that desktop, at node 1 and through
  node 2 in turn.

- **The walk and the e2e specs on a cluster:** `just walk --nodes 3
  --store postgres` runs the walk's server as three nodes on a throwaway Postgres behind a front at
  its URL, and `SALSA_E2E_NODES=3 SALSA_E2E_STORE=postgres just e2e FILE…` the e2e suite's `--dev`
  server and login server each so (global-setup.ts; WebTransport off, as the front carries TCP
  alone). `main` runs them each day as
  `cluster.walk` and `cluster.e2e` (checks/cluster: `bash checks/cluster/e2e.sh --list` names the
  specs), and `just gate --only cluster.e2e` is that run. A failed step or try names the nodes
  the front sent connections to while it ran (`tools/harness/cluster nodes-during`: the run's
  `front-*.jsonl`), and the servers' log has each node's lines as `[nI]`. `--front-log FILE` on
  `cluster serve` writes that log for a cluster of your own.

```sh
just dev-cluster                                   # in a harness term, or setsid … &
target/debug/salsa node list --state-dir ~/.local/state/salsa-slot1
target/debug/salsa-dev mcp call --dev --node 2 --open dev-ssh shell_run '{"cmd": "hostname"}'
tools/harness/api --agent --node 2 GET /sessions   # node 2's dev agent's sessions
tools/harness/agent-run dev-ssh 'say hi' --node 1 --hold 1:/tmp/go -- say hi shell 'printf X' done
just dev-restart --node 2 --kill                   # node 2 crashes and starts again; node 1's go on
tools/harness/cluster signal 2 KILL                # node 2's machine dies: given up after 15 s
just dev-restart --node 2                          # … and back, as itself

just dev-cluster --login                           # the public URL is the front's, https://localhost:8449
tools/harness/api --as alice --node 2 GET /me      # signed in, through node 2
tools/harness/browser start --node 2               # https://localhost:8449 is node 2's, in this browser
```

### The store on Postgres: `SALSA_DEV_STORE=postgres`, `postgres-tls`

`SALSA_DEV_STORE=postgres` runs `just dev-ssh`, `dev-embed`, `dev-login` and `dev-cluster` on a
throwaway Postgres of the state directory's own (`tools/pg-scratch`, in `STATE/postgres`, on a Unix
socket: no port), with `[store] url` in place of `salsa.db`. Unset or
`sqlite` is `salsa.db`, as always; any other value is refused before anything builds. The recipe
prints the URL (`store: Postgres at …`, with the `psql` that reaches it) and stops the server when
it ends. Its data outlives a run as `salsa.db` does; `dev-login` empties it at each start, unless
`SALSA_DEV_KEEP_DB=1`. The recipe writes the URL in the state directory's `store-path` before its
CLIs run, so `--state-dir` (or `SALSA_STATE_DIR`) reaches the same store, and so does `--config` with
a config that has the URL. `dev-cluster`'s nodes all name the one URL and share no file
(`tools/harness/dev-store`, `tools/harness/cluster`).

`SALSA_DEV_STORE=postgres-tls` is the same Postgres reached over TCP with TLS:
`tools/pg-scratch --tls` listens on `localhost` on a free port with a certificate its own CA
signed, and `[store]` has `url` with `sslmode=verify-full`, `password_file`
(`STATE/postgres/password`) and `ca_file` (`STATE/postgres/tls/ca.pem`); `store-path` names all
three, so the CLIs reach it as before. Switching between `postgres` and `postgres-tls` restarts
the one server on the same data. The recipe's `store:` line prints the `psql` that reaches it over
TLS. A config of your own for a CLI's `--config` copies that `[store]`; one whose `ca_file` names
another CA, or whose URL names `127.0.0.1` (the certificate is for `localhost`), is refused with
the reason.

```sh
SALSA_DEV_STORE=postgres just dev-ssh             # in a harness term
SALSA_DEV_STORE=postgres just dev-cluster 3       # three nodes, one database
SALSA_DEV_STORE=postgres-tls just dev-ssh         # the same, over TCP with TLS ([store] ca_file)
just walk --store postgres                        # the walk on a server of its own, on Postgres
target/debug/salsa target list --state-dir ~/.local/state/salsa-slot1   # the CLIs find the database
```

### An instance of thousands: `salsa-dev seed`

`salsa-dev seed --state-dir DIR` fills a state directory's store with an instance of a given size: `--targets N` (5,000 unless given) named `zz-0000` to `zz-4999`, spread
over `--roles N` (50: target `i` has `team-(i % 50)`), `--people N` (500 users
`person-NNNN@seed.test`, each with one of the roles), `--agents N` (none unless given: service
principals `agent-NNNN`, each with one of the roles and a key no one holds), and `--usable EMAIL=N` (repeatable: that person
is granted the roles, from `team-49` down, that cover at least N targets). Most targets are at
`.invalid` addresses, which never resolve (every tenth a vnc target, every tenth an rdp one, the
rest ssh). `--real N` (5) of them, spread through the list, are copies of the store's own targets
that a dialer reaches (a dev recipe's test hosts), each of `team-49` (the role `--usable` grants
first), so that some of a seeded list open: an ssh copy's certificate names it (`NAME/USER`), so
give `--principals FILE`, the test sshd's file the recipe prints ("needs NAME/dev in FILE"), and the
seed lists each there (without it, the JSON's `principals` says what they need). It prints
one JSON object: what it wrote, the real ones (`{"name", "copy_of"}`) and each `--usable`'s roles.
Seeding again replaces what it wrote and adds nothing; it removes nothing either, so start the
recipe on a fresh state for a smaller instance.

`--folders N` (none unless given; target-groups) puts the targets in N folders four deep,
`site-A/floor-A-B/wing-A-B-C/room-A-B-C-D` (the parents made with them), target `i` in folder
`i % N`: `--folders 200` is 200 rooms of 25 targets each. The folders have no roles, so who may use
a target is still its own role's. Grant one on a folder (a path's `/` is `%2F` in the URL), then
list a folder's targets (`&deep=true` for its subfolders' too):

```sh
tools/harness/api --as frank -H 'If-Match: *' PUT /admin/target-groups/site-0 '{"roles": ["team-00"]}'
tools/harness/api --as alice GET '/targets?group=site-0%2Ffloor-0-0&deep=true'
```

Into a running server: its recipe prints its state directory, and the store takes a second writer,
so the lists show the seeded targets at their next read. On `just dev-login`, alice able to use
3,000 of them (`zz-4999` among them):

```sh
target/debug/salsa-dev seed --state-dir ~/.local/state/salsa-login-slot1 --usable alice@example.test=3000 \
  --principals FILE   # the sshd's principals file, from the recipe's "targets of your own" line
tools/harness/api --as alice GET '/targets?q=zz-4999'          # one, her own
tools/harness/api --as frank GET '/admin/targets?kind=rdp'     # a page of 50 and a next_cursor
```

The admin's lists of people: `--people 5000 --roles 200 --agents 2000`,
then `api --as frank GET '/admin/users?q=person-49'` and `GET /admin/roles` (each role's first
ten people, agents and targets, and how many) and `GET '/admin/targets?role=team-07'` (a role's
targets, paged); the app's Users and Roles pages show them a page at a time.

A new state directory gets an instance with no real targets (there are none to copy). `just
dev-ssh`'s `--dev` user may use every target, so a person's view of thousands (their roles') is
`just dev-login`'s. `main`'s `app.targets-page` measures the lists' first page on such an
instance (`checks/app/targets-measure.sh`).

`--recordings N` (none unless given; recordings-index) adds N recordings `s-5eed…`, a minute apart
up to now, each a seeded person's (`dev` with `--people 0`) of a seeded target (`dev-ssh` with
`--targets 0`): a terminal's, one line of output, a small file in the state directory's spool,
sealed under its recording key, which plays and verifies; and its row in the recordings' index, as
the node whose state directory it is. Seeded into a running server, the Recordings page lists them
at its next read; into a state directory no server has started on yet, the files alone, which its
first start indexes. 50,000 take about 6 s. As an admin (frank on `just dev-login`), who
reads every recording:

```sh
target/debug/salsa-dev seed --state-dir ~/.local/state/salsa-login-slot1 --recordings 50000
tools/harness/api --as frank GET '/recordings?q=zz-4999'      # zz-4999's 10, newest first
```

`main`'s `app.recordings-page` measures the Recordings list's first page, a search and a
target's on 50,000 (`checks/app/recordings-measure.sh`).

`--live N` (none unless given) adds N live sessions `s-11fe…`, a second apart up
to now, each a seeded person's (`dev` with `--people 0`) on a seeded target (`dev-ssh` with
`--targets 0`): a desktop on a vnc or rdp one, every tenth an agent's (`sh-11fe…`). Each is a
`session.opened` in the audit log, which keeps it open, placed on the node `seed.invalid`, which no
node can be named: no process is behind it, so the Live page lists it with no one attached, no
picture and no Watch, and nothing tries to reach it (End answers that it has gone). Real sessions
you open beside them are listed among them, newest first. Into a running server, as an admin:

```sh
target/debug/salsa-dev seed --state-dir ~/.local/state/salsa-login-slot1 --targets 0 --people 50 --live 2000
tools/harness/api --as frank GET '/live-sessions?limit=1'           # one, and "total": 2000 and yours
tools/harness/api --as frank GET '/live-sessions?q=person-0007'     # that person's 40
```

`--audit N` (none unless given) appends N entries to the audit log, chained to
those there, so that `salsa audit verify` passes: a second apart up to now (never before the log's
newest entry: they share the seconds since it, then), every other one a terminal's
`session.opened` (a million of two), the rest `session.closed`, `run.message` and
`login.signed_in` in turn, by the seeded people (fifty actors of its own with `--people 0`), and
ten of the opens by one actor of their own, `u-5eedf000000000000000000a`, spread through the log.
Each session's two entries have its id as their subject. The JSON's `audit` says which actor,
action and subject, and the first and last entries' times. A log can't be rewritten, so seeding
again appends N more. Two million take about 30 s with a release build (a few minutes with a debug
one) and make `salsa.db` about 1.2 GB. Into a running server, as an admin (frank on `just
dev-login`):

```sh
target/release/salsa-dev seed --state-dir ~/.local/state/salsa-login-slot1 --audit 2000000
tools/harness/api --as frank GET '/audit?actor=u-5eedf000000000000000000a&action=session.opened'  # its ten
tools/harness/api --as frank GET '/audit?action=session'      # the newest 50 of 1.33 million
```

The audit page's filters read their entries from the log's keys (`audit_keys`), which each entry
gets as it is appended. A store from before them (or one an older build appended to) has its keys
filled by the server after it starts, a batch at a time, and its log says `the audit log is ready
for its filters` with how long that took (about 20 s for two million on SQLite); until then the
filters read the entries' text, as before. `main`'s `app.audit-page` measures each filter's
first page on two million entries, and that upgrade (`checks/app/audit-measure.sh`).

`--runs N` (none unless given) adds N agent runs going, `ru-5eed…`, a minute apart up
to now, each a seeded person's (`dev`'s with `--people 0`) on a seeded target, asleep (waiting for a
change), and placed on the node `seed.invalid` as the live sessions are: their rows and their cards,
which the Runs list on any node shows, and nothing drives them (a stop is answered that the node
that drives it didn't answer). `--ended-runs N` adds N ended runs of `dev`'s (`just dev-ssh`'s
person), `ru-e2d0…`, done, which its Runs page reads a page at a time:

```sh
target/debug/salsa-dev seed --state-dir ~/.local/state/salsa-slot1 --targets 0 --people 0 --ended-runs 200
tools/harness/api GET '/runs?limit=50'       # the newest 50 of dev's 200, and a next_cursor
```

### Thousands of Salsa clients: `salsa-dev fleet`

`salsa-dev fleet` is thousands of computers behind the Salsa client, in one
process: each enrols with an enrolment key, holds the real client's link and dials
it again with the real client's waits (`crates/salsa-client/src/backoff.rs` is compiled into it),
and answers an open with a stub desktop (a grey 64 × 48 screen, RFB with no security). With `--ssh
HOST:PORT --host-key PIN` each computer's shell is relayed to that sshd and its principal written to
`--principals FILE` (the recipe's test sshd, its "targets of your own" line); without them the
computers enrol their desktops alone. Its targets are `PREFIX-1` … `PREFIX-N` (`--prefix fleet`), in
the key's folder. Against `just dev-ssh` (its URL and state directory as the recipe prints them; a
key's cap and rate must allow the fleet; slot 1's paths and ports, as above):

```sh
KEY=$(target/debug/salsa target key add fleet --offers desktop --cap 5000 --per-minute 10000 \
  --state-dir ~/.local/state/salsa-slot1 | head -n 1)
target/release/salsa-dev fleet --url https://127.0.0.1:8543 --key "$KEY" --clients 5000 \
  --state ~/scratch/fleet.json >~/scratch/fleet.jsonl &      # a line every 5 s (--every)
target/debug/salsa-dev probe desktop --url wss://127.0.0.1:8543/swp --insecure --target fleet-42
curl -sk https://127.0.0.1:8543/api/dev/clients             # {"links","store_calls"}: --dev only
```

- **What it says:** a JSON line every `--every` seconds and a last one (`"done": true`) at SIGTERM,
  SIGINT or after `--for SECONDS`: `enrolled`, `linked` and `down` now, `links_made` and
  `reconnects`, `moved` (a node that stopped asked its links to move) and `dropped`, `tries_failed`
  and `worst_tries` (the most failed tries in a row of any one computer: a client in an error loop
  shows here), `worst_down_ms`, `opens`, `answered` and `open_failed`, `removed` and `replaced`
  (computers that stop, as the real client exits), and `errors` by kind, each with its count and
  newest message.
- **Updates**: `--build SHA256` has each computer say that build as it links
  (as the real client says its own program's SHA-256), so that the server's rollout offers it the
  build in `[client] downloads` (`salsa target updates set on`). A computer checks an offered build
  as the real client does (its SHA-256, the server's build key's signature: the client's own
  `update.rs` is compiled in), takes it at once and links again saying it, or refuses it and says
  so on its next link. The report counts `updated` and `refused`, and `builds` (how many computers
  say each); a fleet started without `--build` says nothing, as a client from before updates.
- **Again:** `--state FILE` keeps the enrolments (tokens, 0600: a scratch file), and a fleet started
  with it enrols only those it lacks, so stopping and starting the fleet is cheap.
- **Memory:** to read what idle links hold, give `--link-at-once 8` (as `scale.clients` does): all
  dialing at once, thousands wait their turn on the server, and what they held stays in its RSS
  (20 kB a link against 47 to 60, docs/reports/scale.md). Links after a drop dial at once either way.
- **On a cluster:** `--url` the front's (`just dev-cluster 3`: `https://127.0.0.1:8548` in slot 1),
  and each new link goes to the next node. Which node holds each link is the store's:
  `sqlite3 STATE/salsa.db "SELECT node, count(*) FROM client_links GROUP BY node"` (node 1's state
  directory). `tools/harness/cluster signal I KILL` kills node I: its links come back on the
  others within a few seconds.
- **A release build** (`cargo build --release -p salsa-dev`) for thousands: 5,000 enrol in about 10
  to 20 s (16 at once, `--enrol-at-once`), on 2 worker threads (`--threads`).
- **What `main` measures:** `scale.clients` (`checks/scale/clients.py`: one node's memory, CPU
  and store calls for 5,000 idle links, then its kill and restart, and a person's requests during
  the storm; `--login` times a whole sign-in instead) and `scale.clients.cluster`
  (`checks/scale/clients_cluster.py`: three nodes and a front). `docs/reports/scale.md` has the numbers.

### A flood before sign-in: `salsa-dev flood`

`salsa-dev flood` is one address's connections that never authenticate, to see what the server's
`[pre_auth]` caps do with them (docs/guides/operator-upkeep.md, "Connections before sign-in"): `--tcp N`
connections that never start TLS and `--quic N` WebTransport sessions that never send `Hello`, from
`--from IP` (any of 127.0.0.0/8 but 127.0.0.1, which the caps don't apply to by default). It holds
what the server takes until the server closes it, and prints one line. Against `just dev-ssh`
(slot 1's port), with a terminal open in the browser to type in meanwhile:

```sh
target/debug/salsa-dev flood --swp wss://127.0.0.1:8543/swp --from 127.0.0.2 --tcp 2000 --quic 200
# {"from":"127.0.0.2","tcp":{"taken":0,"refused":2000},"quic":{"taken":64,"refused":136,…},"closed_after_s":5.4}
```

The server's log then says `pre-auth refusals` with the counts by transport and reason (at the
first, then every 10 s while they go on), and the telemetry's `salsa.pre_auth.refused` counts them.

### The scale report: `just scale`

`just scale` measures the bar the cluster is built for (5,000 computers, 2,000 live
sessions and 1,000 agent runs) on one machine, and writes `docs/reports/scale.json` and the
measured part of `docs/reports/scale.md` (between its `scale-bar` marks; the rest of the report is
written by hand from those numbers). It runs `checks/scale/bar.py bar`: three release nodes on a
throwaway Postgres (`tools/pg-scratch start`) behind the harness's front, a test sshd and VNC
desktop, then

1. the cluster idle, empty; the bar's instance seeded (`salsa-dev seed`: 5,000 targets in 200
   folders, 500 people, 50,000 recordings, 2,000,000 audit entries, 2,000 live sessions, 1,000 runs
   going and 200 of dev's ended) and the nodes started again on it, idle; then 4,000 simulated
   computers linked through the front (`salsa-dev fleet`), idle: each a window of each node's CPU,
   PSS and store calls a second, and Postgres's transactions and rows read a second;
2. each list's first page (targets, a folder's, Live, runs, recordings, the audit log, the Inbox's
   three requests) through node 1, timed, with the rows Postgres read for it;
3. people's terminals, agents' terminals, desktops on the simulated computers and fake-provider runs
   held running, added in turn, a window after each: what each costs;
4. `salsa-dev bench relay` with all that open, a run waiting with a check every 2 s, and, on a
   cluster of its own with `[budget] desktops = 4`, the desktops one, two and three nodes carry.

It takes about 20 minutes with the machine to itself (`tools/checks/turn --alone`), its scratch in
`target/scale/`. `--window S`, `--clients N`, `--terminals N`, `--agents N`, `--desktops N`, `--runs N`
change the sizes; `--keep DIR` keeps the nodes' logs. One part alone is main's measure
of it, printing its JSON: `python3 -I checks/scale/bar.py idle|pages|capacity|waiting|turns` (in the
dev shell, as `scale.idle`, `scale.pages`, `scale.capacity`, `scale.waiting` and `scale.turns` run
it). `just scale waiting` and `just scale turns` measure their part alone and write it into the
report, the rest kept: `turns` is what a running run's turn costs the store, statement by
statement (Postgres's `pg_stat_statements`).

## Tips

- **Port 8443 busy?** Someone else is running `just dev` or `just dev-ssh`. Start your own
  server on another port with `target/debug/salsa serve --dev --listen 127.0.0.1:PORT
  --web-root web/dist` (and `--config` for targets; the `dev-ssh` recipe in the `justfile` shows
  how).
- **Where screenshots go.** With `HARNESS_EVIDENCE` set, screenshots without a
  path go there.
- **The harness's own test** is `nix develop -c node tools/harness/test-browser.mjs` (the
  `harness.browser` check): browsers in state directories of their own (`HARNESS_STATE_DIR`), so
  they run beside yours. Its three parts (headless Chromium, headed Chromium, headed Firefox, each
  headed one on an Xvfb display of its own) run side by side, in about 5 s. Add to the part
  your command is about when you add one, and keep the test under 10 s (the ceiling of a check that runs before a merge).
- **Clean up.** Stop what you started: `browser stop`, `term stop --all`, `desk stop`. A stray
  server or display left running can break the next run in this checkout. `browser stop`
  returns once its browser has ended, so a `browser start` right after it starts a new one.
  `agent-run --stop-all --rm` stops the fake vendors this slot's runs left, and removes their files.
- **Full screen stays in the window.** The browser's `requestFullscreen` fills its page area, but
  its tab strip and address bar stay, with or without a window manager. A person's browser fills
  the whole screen. Keyboard lock still works: real keys from `desk key` reach the page.
- **Tab switches are hidden from the page.** Playwright emulates focus, so a new tab (Ctrl+T)
  fires no `blur` or `visibilitychange` in the old one, and a key held when it opened stays held
  at a desktop. A person's browser fires them. Don't count a modifier left held after Ctrl+T as a
  finding. A page behind another tab stays `visible` there too (`document.visibilityState`), so
  what depends on a hidden page (a policy's `@require_observer`, a desktop that stops presenting)
  shows only in a browser nothing automates: `desk chromium URL` on the desk's own display (type
  `thisisunsafe` on the certificate's warning), its tabs clicked with `desk click`.
