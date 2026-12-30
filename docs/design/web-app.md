# Design: the web application

Salsa's default web application, **the app**, at `/app/`: sign-in, the targets a person may use,
and their sessions, in a shell that later screens grow into. This document records its stack, its
architecture and the conventions every screen keeps. Later screens are added to it, never built a second way.

## What the app is

The app is the web application a person uses Salsa through: they sign in, find a target by name,
and open a terminal or a desktop, with its status, full screen and close. It works from the
keyboard alone, in a light and a dark theme, and in a window as narrow as a tablet's (768 × 1024).
It is Salsa's only web page: the old page that it was built beside
is gone, and the server's root (`/`) opens the app.
The links the old page gave out open the app's view of the same thing (**Where it lives**, below).

**The product rules** hold for every screen, and each has a check:

| Rule | What it means | The check that keeps it |
|---|---|---|
| **The app is the first embedder.** | It shows sessions only through the published packages (`@salsa/elements`, `@salsa/client`), and reaches the server only through the documented API, `api/openapi.json`. Nothing in it is private to it. | `app.rules` (`checks/53-the-app-shell-design-system/gate.sh`): every import in `web/app/src` is relative or one of the three packages and the stack's own; nothing names `@salsa/client/internal`, `web/src` or `packages/`; `fetch` and its kin appear only in `sign-in.ts`, and the `/auth/` paths it names are exactly the nine sign-in routes the contract's description names (two of them an invitation's). `app-contract.spec.ts`: a full walk from a signed-out deep link to sign-out makes no request but an operation of the document, a sign-in route, the app's own files or `/swp`. |
| **Every action in the UI is an API call** an embedder could make. | A screen brings its API operations with it. | The same walk, and `@salsa/api` (generated from the document) as the app's only client: `app.rules` keeps `fetch` in `@salsa/api` to its `index.ts`. |
| **Built to last.** | The stack is decided once, on evidence, with few dependencies, pinned. The CSP stays as strict as it is. Every screen meets WCAG 2.2 AA, works from the keyboard alone, takes its strings from a message catalogue, and has light and dark themes and stable test ids. | `app.layout` (exact versions, licences, the tokens in both themes); `app.serve` (the CSP exactly as before); `app-a11y.spec.ts` (axe on every route, both themes); `app-keyboard.spec.ts`; `app.messages` (the lint); the gallery's screenshots. |
| **No test is lost.** | Each of the old page's tests moved to the app, under its title, before the page went. | `old-page.tests.listed` (`checks/old-page/`): every test the old page had is in the suite, unskipped, and opens the app; its files and its hook stay gone. The `e2e` check runs them. |

## The stack

**Preact 11.2.0, with JSX compiled by Vite's built-in Oxc transform, and nothing else at runtime.**
**The spike** (November 2026, on aarch64: Chromium 156, Node 24.21.0, Vite 8.3.5,
TypeScript 7.0.2). Each candidate built the same screen: a user's menu with the APG keys, a
filtered list of 200 targets, a custom element given a function property and an event, a modal
dialog, and both themes. Each was served with Salsa's exact CSP (`crates/salsa-edge/src/http.rs`,
which ends `require-trusted-types-for 'script'; trusted-types salsa`) and driven through 16
asserted steps in Chromium:

| Candidate | Under the exact CSP | TS 7 checks its templates | JS gzip | Runtime / build packages beyond Vite and TS | Health (npm) |
|---|---|---|---|---|---|
| none | clean, 16/16 | n/a (typed DOM calls) | 2.09 kB | 0 / 0 | — |
| Lit 3.3.3 | **renders nothing:** its `lit-html` policy is refused | **no** (lit-analyzer fails) | 8.51 kB | 4 / 0 | 2 releases in 12 months, 8 maintainers |
| **Preact 11.2.0** (10.29.8 the same) | **clean, 16/16** | **yes** | **7.47 kB** | **1 / 0** | 22 releases in 12 months, 6 maintainers, since 2015, MIT |
| Solid 1.9.20 | **renders nothing:** `innerHTML` with a string | yes | 8.40 kB | 1 / 55 (Babel) | 1 maintainer; 2.0 just shipped |
| Svelte 5.59.1 | **renders nothing:** its `svelte-trusted-html` policy is refused (clean with `fragments: 'tree'`) | **no** (svelte-check needs TS 5 or 6) | 20.54 kB | 1 / 5 | 86 releases, 3 maintainers |
| React 19.3.1 | clean, 16/16 | yes | **69.28 kB** | 3 / 1 | 29 releases, 2 maintainers |
| Vue 3.5.46 | works, one violation a load, and static markup hits `innerHTML` | **no** (vue-tsc fails) | 24.72 kB | 4 / 1 | 22 releases, 2 maintainers |

axe-core found nothing in any of them, since the markup was shared. Every one hosts the custom
element declaratively, and calls its `connect()` through a ref.

**The reasons:**
- **The CSP.** Only none, Preact and React keep Salsa's CSP exactly as it is, with no Trusted Types
  policy name added. A framework's own policy would also burden every embedder's CSP once the
  app's parts become elements.
- **The type check.** Only the JSX candidates' templates are type-checked by the repository's
  TypeScript 7, which has no compiler API for a framework's own checker. A template `tsc` can't
  read is where the app's bugs would hide.
- **Size and dependencies.** Between the two frameworks left, Preact is a tenth of React's size,
  and is one MIT package with no build plugin.
- **Against none.** It has no dependency at all, but the later screens (forms from a schema,
  tables, live lists, an agent's streaming steps) need declarative rendering. Without a framework
  the app would grow its own, which this project would then maintain alone.
- **Health.** Preact is mature (since 2015), with six maintainers who can publish and releases
  every few weeks; 11 is its current major.

**What the app uses of it:** exactly `preact`, `preact/hooks` and `preact/jsx-runtime` (which the
JSX transform names). No `preact/compat`, and no router, state, form or component library:
`app.rules` holds the list. `dangerouslySetInnerHTML` is never used, so the app never reaches
Preact's only HTML sink. `web/app/tsconfig.json` sets `"jsx": "react-jsx"` and
`"jsxImportSource": "preact"`, which the type check reads. The build writes the same JSX as Preact's
`h(type, props, ...children)` instead: `vite.app.config.ts` sets `oxc.jsx` to `{runtime: 'classic'}`
with the names that `web/scripts/preact-h.ts` imports into each `.tsx` module, so `preact/jsx-runtime`
isn't bundled (an element's children aren't a `children:` and a list: 1.09 kB less of the app's
JavaScript, gzipped). And the props its JSX names most (`data-testid`, `class`, a component's
`testId`…) are a letter each there (`web/scripts/short-props.ts`), which a hook on Preact's
`options.vnode`, set before anything else runs, names in full again as each element is made
(`web/app/src/short-props.ts`): every component and tag gets its props by the names its source
gave them (1.1 kB less, gzipped).

**The pre-agreed fallback: React 19.3.1**, with `react` and `react-dom` and the same JSX through Oxc
(`importSource: 'react'`): clean under the exact CSP, type-checked by `tsc`, and the same
components and hooks, since Preact's API is React's. It costs about 62 kB more on the entry. If the
choice is overturned without another being named, or Preact turns out unable to meet a line of
the app's specs, the switch amends this section and the entry's budget (`app_entry_js_kb`, to
120 kB) in the same change.

## Architecture

**Where it lives, and its build.**
- The app's source is `web/app/`: `index.html` (one module script and one stylesheet, nothing
  inline) and `src/`. Components and views are `.tsx`; what the unit tests import (`routes.ts`,
  `messages/`, `tickets.ts`, and `@salsa/api`) is `.ts` with no JSX and no DOM, since Node runs no
  `.tsx`.
- `web/vite.app.config.ts` builds it into `web/dist/app/` (base `/app/`), after the packages and
  the live view (`npm --prefix web run build`, which builds both beside `web/dist`, then writes
  into it only the files that changed and removes the rest: `web/scripts/build-dist.mjs`).
  Nothing is inlined (`assetsInlineLimit: 0`, no module-preload polyfill), so the CSP is
  unchanged.
- **Its place: `/app/`, and the server's root sends the browser there**. `/` is
  a 303 to `/app/`, and the links the old page gave out go to the app's view of the same thing:
  `/?confirm=ID` to `/app/confirmations/ID`, `/?consent=ID` to `/app/consent/ID`, `/?join=ID` to
  `/app/sessions/ID?kind=KIND` (the running session's kind, which the old link didn't carry),
  `/?play=ID` to `/app/recordings/ID` and `/?login_error=CODE` to the sign-in with its reason.
  The app stays under `/app/` rather than moving to `/`: every deep link it has given out (a join
  link, a confirmation's, `return_to`) keeps working unchanged, its paths never meet the server's
  own (`/api/`, `/auth/`, `/oauth/`, `/mcp`, `/embed/`, `/swp`), and an embedder's or a proxy's
  rule for `/app/` holds. Moving it to `/` would have made each of those a redirect too, and every
  unknown path at the root the app's page instead of a 404.
- `@salsa/elements` is imported lazily, beside the workspace (`workspace/workspace.tsx`), the first
  time a session route shows or once the page is idle, so home doesn't carry the client's 78 kB:
  the entry is about 53 kB gzip (budget 60), and the lazy chunks the rest. The workspace is in the
  person's views' chunk (`person-views.ts`, which home loads), and reads what it uses of the client
  at run time (`workspace/client.ts`, in the client's chunk) once the shell has loaded both: as a
  chunk of its own it was 2.3 kB more of `app_js_kb`, and the modules it shared with the person's
  views were 4.3 kB of the entry's. (The client's chunk was 225 kB while it
  carried ghostty-web's base64 copy of its WebAssembly, which no session loads; the client's
  build leaves it out, `web/scripts/ghostty-wasm.ts`.) The tabs' model (`workspace/model.ts`) and
  the banner's link are in the entry; they hold no DOM.
  `@salsa/client` and `@salsa/elements` are one chunk (a `codeSplitting` group in
  `vite.app.config.ts`): whoever loads the elements loads the client too, and as two they were
  0.7 kB more of `app_js_kb`. A recording's player loads it too.
- What a first paint doesn't need is in one of two chunks of views (`views/chunk.tsx`'s
  `personViews` and `adminViews`), loaded the first time one of their routes shows. What every
  person uses (the runs, the inbox and a confirmation, skills, Your agents, the consent page,
  home's task box with what needs the person, Recordings and a recording, Preferences with the
  passkeys and the notifications, first run, an invitation's page and the command palette) is
  `person-views.ts`; the admin's views, the oversight's (an auditor's too) and the gallery are
  `admin/views.tsx`. Each chunk costs `app_js_kb` its imports and the context gzip starts again
  without: as six chunks, the agents' views and what they share were 4 kB more
 , and the rest as chunks of their own 5 kB more
 . Home loads the person's chunk anyway. The workspace
  stays a chunk of its own, since it imports the client, which home's first paint doesn't need;
  once the page is idle, the shell loads it anyway, and the workspace calls the client's
  `prepareSessions()`, which starts a terminal's and a desktop's workers ahead, compiles their
  WebAssembly and makes the next session's key pair, so that an open from home waits for none
  of it.
  `when.ts` is in
  the design system's chunk, which the entry and nearly every view import. The shell gives each its root and heading, so the
  focus on navigation finds the heading while the body loads. The design system (`ds/`) is one
  chunk, with Preact and the entry's messages, which the entry imports and the lazy views share
  (`vite.app.config.ts`'s `codeSplitting` group): without it, each component that a few lazy views
  share was a chunk of a few hundred bytes. With them the entry went from 60.0 kB gzip to 54.3
  The group also holds every module of the app the entry imports statically, and
  `main.tsx` itself (as chunks of their own they were 0.18 and 0.33 kB more of `app_js_kb`;
  `index.html` loads the lists' chunk with a script of its own, before this one), and what several
  lazy chunks share, with the words several of them say: as two small
  chunks of their own they were 0.9 kB more of `app_js_kb`, for 2.7 kB more of the entry
 . The lists' modules are a group of their own, which
  the entry and the client load: the iframe page (`frame.html`) loads the client, never the
  entry's chunk, and a build in which it would fails. The lists' group holds the preload helper too,
  which the iframe page's one lazy chunk needs: at Guacamole's address (`/guacamole/`)
  the page loads `frame/guacamole.ts`, which launches through
  @salsa/api and the app's ticket source (`tickets.ts`), a group of their own (`api`) that the entry
  loads too. Its words are a catalogue of its own (`frame/messages/en.ts`), since the app's is in
  the entry's chunk. Each lazy `import()` links the chunk's own imports and stylesheets as it loads it,
  so they download side by side, through a smaller preload helper than Vite's
  (`web/scripts/preload-helper.ts`: no CSP nonce, no `vite:preloadError` event, which the app
  doesn't use); a stylesheet is waited for before the chunk runs.
- `just bundle-size` prints the app's three sizes against 53.bundle's limits, and the packages'
  and the WebAssembly's against 52.bundle's, exactly as the checks read them, with `NEAR` on one
  that has under 2% of its limit left. Then, from the bundle's
  graph, what each budget counts: its files (the entry's chunks, every chunk, the style sheets)
  and their largest modules, each one's gzip alone and about what moving it out of its chunk
  would save. A package's `dist/` file is opened into the sources it was built from, so a module
  that is in two chunks has a line with each copy's size (the app once carried three list
  elements twice, in two files of `@salsa/elements`). It takes a few seconds, so run it before a
  check run when a change adds to the app. `--all` lists every module, `--json` prints all of it.
  `--against REV` prints instead, for each budget, the files and modules that grew or shrank
  since the merge base with REV (where a change's bytes went).
- A change that takes a budget from 2% of room or more to under it fails `53.bundle.room` before
  it merges (`web/scripts/bundle-room.mjs`): it makes the room, or files the issue that will.
  A change that puts a module of over 0.5 kB in two chunks fails `53.bundle.once`.
  `checks/README.md`, "Room in the app's size budgets".

**How it is served** (`crates/salsa-edge/src/http.rs`): four public rows of the route table, in
both modes, from the binary's built-in client or from `--web-root DIR` (`DIR/app/`):

| Route | Answer |
|---|---|
| `GET /app` | 308 to `/app/` |
| `GET /app/` | `app/index.html`, `Cache-Control: no-cache` |
| `GET /app/{*path}` | the same, so every route of the app has a deep link; but 404 for a path under `assets/` |
| `GET /app/assets/{*path}` | the file, `public, max-age=31536000, immutable`; 404 for no file |
| `GET /app/sw.js` | the app's service worker, `Cache-Control: no-cache`; 404 from a build without it |
| `GET /app/manifest.webmanifest` | the app's web app manifest, `application/manifest+json`, `Cache-Control: no-cache`; 404 from a build without it |
| `GET /app/icons/{file}` | its icons, `app/icons/FILE` (a plain file name), `Cache-Control: no-cache`; 404 for no file. `/app/icons/` and deeper paths under it are 404 too, never the page |

Every answer carries every response's headers, the CSP among them. A build without the app
answers 404 at `/app/`.

**Compressed.** The built-in client's text and WebAssembly (`.html`, `.js`, `.css`, `.wasm`,
`.json`, `.webmanifest`, `.svg`, `.txt`) go as zstd to a browser whose `Accept-Encoding` takes it:
`Content-Encoding: zstd`, `Vary: Accept-Encoding`. The edge compresses each file once, on a
thread of its own as it starts (level 19, about a second for the whole client), and keeps the
result when it is smaller by a tenth; until a file's turn has come, to any other browser, and
from `--web-root`, a file goes as it is (`crates/salsa-edge/src/web_pack.rs`). A first open
with nothing cached fetched about 1.15 MB of the client before its first picture; compressed, it
is about a third of that.

**The client's assets.** `@salsa/client`'s six files (`net-worker.js`, `display-worker.js`,
`codec-worker.js`, `audio-worklet.js`, `ghostty-vt.wasm`, `salsa_codecs_bg.wasm`) keep their
fixed names, so the build copies them into `/app/assets/client-HASH/`, HASH the first 16 hex digits
of SHA-256 over each file's name, a NUL, its bytes and a NUL, in order. A name that changes with
the content is what makes `immutable` safe. The build hands the directory to the code as a
constant, and the session view sets it as each element's `assets`: the client's own default (the
directory of `salsa-client.js`) is wrong once the client is bundled into the app's chunk.

**Its parts.** The views (2) use the parts after them in this list (3–5), and none of those
reaches back up to a view. Routes (1) is plain data with no DOM and no state, used from anywhere:
the views, `navigate.ts` and `sign-in.ts` build their URLs with it, and it imports only the
messages (for the titles).
1. **Routes** (`routes.ts`, no DOM): the route a URL names, a route's URL and title, which routes
   need a user, and `return_to` by the server's own rule. `navigate.ts` moves between them with
   the History API.
2. **Views** (`views/`): the shell (`shell.tsx`: the banner, which is the side navigation with the
   user's menu, `nav.tsx`, and `main`; The shell, below), sign-in, home, preferences, the gallery,
   and the states (loading; and not found, forbidden, error with Retry and offline, each an icon,
   a sentence and the way on. Offline, `app-offline`, is the error state while
   `navigator.onLine` is false, and retries by itself at the browser's `online`). The admin's views are in `admin/` (Administration, below), and the session
   workspace's in `workspace/` (The workspace, below).
3. **Components** (`ds/`): the design system's tokens and its button, field (text, search,
   number, password), select, radio group, form, table, dialog, menu, tabs and toast. The question
   before a change ("Remove NAME?": its button, Cancel focused, busy while it runs, a refusal said
   under it) is one, `ConfirmDialog`, which each view gives its words, its change and an id its
   parts' test ids come from.
4. **The API client:** `@salsa/api`, generated from `api/openapi.json`, through the app's one
   instance (`api.ts`), which also turns an `ApiError` into a person's words. `sign-in.ts` is the
   only other code that reaches the server, through the nine sign-in routes (Conventions, "The
   sign-in routes"): `GET /auth/methods`, `GET /auth/oidc/start` (a link), `POST
   /auth/passkey/start` and `/auth/passkey/finish`, `POST /auth/setup/start` and
   `/auth/setup/finish`, `POST /auth/invite/start` and `/auth/invite/finish`, and `POST
   /auth/logout`. `webauthn.ts` (no DOM at import) wraps the
   browser's passkey JSON forms for it and for Preferences.
5. **The elements:** `<salsa-terminal>` and `<salsa-desktop>` from `@salsa/elements`, typed in
   Preact's JSX by `elements.d.ts`.

**Where state lives.**
- **The current user:** the shell loads `me` once, and holds it in a context (`views/user.ts`):
  loading, ready, signed out or an error. Any call that
  answers 401 tells the shell the browser is signed out (`api.ts`'s `onSignedOut`): no view handles it.
- **Each view's data:** in the view, by hooks. Home's search is the URL's `q`, kept there with
  `replaceState`; an older answer that comes after a newer one is dropped.
- **The workspace's tabs:** in the shell (`workspace/model.ts`'s `Workspace`), changed in the same
  render as the route at each navigation, so that sessions outlive navigation (The workspace,
  below). Nothing of them is stored: a reload starts with none.
- **The person's preferences**: kept by the server, per principal (`preferences_get`,
  `preferences_put` at `/api/v1/me/preferences`): the escape chord, the keyboard layout, Cmd as
  Ctrl, and whether new desktops start muted and new terminals in screen-reader mode. The shell
  reads them once after `me` into a context (`preferences.ts`); until then, or if the read fails,
  the schema's defaults are in force. A save's answer updates the context: the chord and Cmd as
  Ctrl reach open sessions at once, the rest the sessions opened afterwards. They follow the person
  to a new sign-in and another device. They also say which of the person's
  runs' news notifies them (`notify`).
- **Notifications**: `public/sw.js`, built to `/app/sw.js` (scope `/app/`), shows
  a Web Push message (`{kind, title, body, url, tag}`, the run's id its tag) as a notification and
  opens its `url`, a path in the app, when it is clicked; it handles no fetch. Preferences'
  Notifications (`views/notifications.tsx`, `notify.ts`) registers it (its URL a TrustedScriptURL
  from the page's `salsa` policy, `exactScriptUrl`), subscribes with the server's key
  (`push_subscription_list`'s `application_server_key`) and keeps the subscription at the server
  (`push_subscription_create`); off forgets it there (`push_subscription_delete`, its id the
  endpoint's hash) and ends the browser's, and so does the menu's Sign out, before the session
  ends (`offAtSignOut`): the person's runs' news isn't for whoever uses the browser next. The
  server's side is `crates/salsa-edge/src/notify.rs`.
- **Installable**: on an iPhone or iPad, Safari offers Web Push only to a
  web app added to the Home Screen. `public/manifest.webmanifest` (`id`, `start_url` and `scope`
  `/app/`, `display: standalone`) and `public/icons/` (192 and 512 px, the 512 also `maskable`, and
  the 180 px `apple-touch-icon.png`, which `index.html` links) make the app one; Chromium installs
  it too. The icons are drawn from `src/ds/app-icon.svg` (`rsvg-convert -w N -h N`). In Safari on
  an iPhone or iPad outside the Home Screen (`navigator.standalone === false`, and no Push),
  Preferences' Notifications stands at `install` and says how to add Salsa there: a Home Screen
  app keeps its own cookies, so the person signs in again there and turns notifications on.
- **The theme:** the browser's, not the server's: `localStorage`'s `salsa.theme` (`light`,
  `dark`, or no key for the system's), applied as `data-theme` on `<html>` before the first render,
  so it shows with no flash. It is the device's choice. Kept by the server it would flash at each
  load, and a test that set it would change it for every other test on the same shared user.
- **The navigation's form:** the device's too (The shell, below): `localStorage`'s `salsa.nav`
  for the pages and `salsa.nav.session` for a session, each `collapsed` or `expanded` (no key:
  the default), read before the first render.

**The shell** (`views/shell.tsx`, `views/nav.tsx`, `nav.ts`). The banner is a side
navigation beside `main`, where the app had a row of links across the top: ten links didn't fit a
tablet's width, and the person's work wasn't told from the server's administration. What this
document calls "the banner" elsewhere is that navigation.
- **Its parts:** at its head the button that collapses it (`app-nav-toggle`), then Salsa's mark
  (a link home, `app-nav-home`). The button is first, and in the one place whole, collapsed and
  opened over the page, so a second press where the first was undoes it: with the mark first it
  moved, and a place came under the pointer instead. Then the places, in two lists inside one `nav` named Main: the
  person's work (Targets, Sessions (N) while a tab is open, Runs, Inbox, Recordings, Skills) and,
  for an admin or an auditor, **Administration** (Live sessions, Audit log; for an admin also
  Connections, Users, Agents); and the user's menu at its foot (the theme, Preferences, Your
  agents, Sign out), which opens above its button. Each place has an icon and its name. The
  current one (`aria-current="page"`) has the accent, a stronger weight and a bar at its edge:
  more than its colour. The places keep their test ids (`app-nav-targets`, …).
- **Its forms** follow the window's width (`nav.ts`):
  - **1024 px and up:** a column 13 rem wide, or collapsed by its button to its icons (3.5 rem):
    each name is then out of sight, but is still the link's accessible name and its tooltip. The
    choice is kept on the device. There are two: one for the pages, whose default is whole, and
    one for a session (the workspace), whose default is collapsed, so that its screen has the
    room. What a person chooses in a session holds for sessions, and elsewhere for the pages.
    One choice for both was passed over: expanding on a page would have expanded every session
    too, with no way back to the default.
  - **640 to 1023 px:** always the icons, beside the page. The button opens the whole navigation
    over the page, and nothing is kept: a choice made in a wide window doesn't cramp a narrow one.
  - **Under 640 px:** a bar across the top with the mark and a menu button, which opens the
    navigation under it, over the page.
  - **Opened over the page,** it closes at Escape (the focus back on its button), a press
    outside it, the focus leaving it, a navigation, or a click on a place (the current one's too).
- **The counts:** Inbox's and Runs' are badges, each a box of one size whether it shows a number
  or not (at the icon's corner when collapsed), so nothing moves when something comes or goes.
  The link's name says each count in words, and a count that rises after the first read is said
  once in a polite live region (`app-nav-said`, `waiting.ts`'s `risen`): every part that counts
  something now. One that falls says nothing.
- **Keyboard:** a skip link (`app-skip`), the first thing Tab reaches and seen only with the
  focus, goes to the view's heading, where a navigation puts the focus too. The banner comes
  before `main`, so Shift+Tab from a view's heading reaches the user's menu.
- **A page with no user yet** (any page while signed out; sign-in, first run and an invitation's
  page until someone is known to be signed in) has the mark in a bar across the top, and no
  navigation, button or skip link (`data-layout="bare"`). Sign-in, first run and an invitation's
  page have no bar either: each is a welcome card in the window's middle
  (`states.tsx`'s `Welcome`), Salsa's mark and name over its heading, which takes the whole width
  under 30 rem. Someone signed in who opens an
  invitation's link has the navigation there: an admin trying a link goes on to Users from it.
- **What it costs a page:** beside the whole navigation a page is 1022 px wide at 1280, where it
  had 1230 under the banner. The tables' columns stand a step apart for it (their first and last
  a card's padding from the edges), a heading of words wraps before it widens its column, and
  the three tables that didn't fit wrap what is words or a name: the providers' tokens per run,
  the kills' names and reason at narrower measures, and the audit log's Who and Subject.
- **No flash:** the app renders in the browser, and the first render reads the window's width
  and the kept choice, so the navigation is never drawn in its other form first
  (`app-shell-nav.spec.ts` records every form the shell has from the first render on).

**Routing and deep links.**

| Path | View (root test id) | Title | Needs a user |
|---|---|---|---|
| `/app/` (`?q=`) | home (`app-home`) | `Targets · Salsa` | yes |
| `/app/sign-in` (`?return_to=`, `?login_error=`) | sign-in (`app-sign-in`) | `Sign in · Salsa` | no |
| `/app/targets/NAME` | the workspace (`app-session`), NAME's tab | `NAME · Salsa` | yes |
| `/app/sessions/ID?kind=terminal\|desktop` | the workspace (`app-session`), the joined session's tab | `Session ID · Salsa`; `TARGET (WHO) · Salsa` once a reader of the live sessions has read what it is | yes |
| `/app/preferences` | preferences (`app-preferences`) | `Preferences · Salsa` | yes |
| `/app/me/agents` | your agents (`app-mine`) | `Your agents · Salsa` | yes |
| `/app/consent/ID` | an app's authorization request (`app-consent`) | `Authorize an app · Salsa` | yes |
| `/app/inbox` | the inbox: your agents' confirmations and live sessions (`app-inbox`) | `Inbox · Salsa` | yes |
| `/app/confirmations/ID` | one confirmation, a held call's link (`app-confirmation`) | `Confirmation · Salsa` | yes |
| `/app/gallery` | gallery (`app-gallery`) | `Gallery · Salsa` | no |
| `/app/admin/targets` (`?q=`) | connections (`app-admin-targets`) | `Connections · Salsa` | an admin |
| `/app/admin/targets/new` (`?from=NAME`) | new target (`app-admin-target-new`) | `New target · Salsa` | an admin |
| `/app/admin/targets/NAME` | a target (`app-admin-target`) | `NAME · Salsa` | an admin |
| `/app/setup` (`#code=`) | first run (`app-first-run`) | `Set up Salsa · Salsa` | no |
| `/app/invite` (`#code=`) | an invitation's link (`app-invite`) | `Join Salsa · Salsa` | no |
| `/app/admin/users` (`?q=`) | users (`app-admin-users`) | `Users · Salsa` | an admin |
| `/app/admin/users/ID` | a user (`app-admin-user`) | `User ID · Salsa` | an admin |
| `/app/admin/roles` | roles (`app-admin-roles`) | `Roles · Salsa` | an admin |
| `/app/recordings` (`?q=`, `principal=`, `target=`, `kind=`, `from=`, `to=`) | recordings (`app-recordings`) | `Recordings · Salsa` | yes |
| `/app/recordings/ID` | a recording (`app-recording`) | `Recording ID · Salsa` | yes |
| `/app/live` | live sessions (`app-live`) | `Live sessions · Salsa` | an admin or an auditor |
| `/app/audit` (`?action=`, `actor=`, `subject=`, `from=`, `to=`) | audit log (`app-audit`) | `Audit log · Salsa` | an admin or an auditor |
| `/app/admin/agents` | service principals (`app-admin-agents`) | `Service principals · Salsa` | an admin |
| `/app/admin/agents/new` | a new service principal (`app-admin-agent-new`) | `Add a service principal · Salsa` | an admin |
| `/app/admin/policy` | the per-action policy (`app-admin-policy`) | `Policy · Salsa` | an admin |
| `/app/targets`, `/app/sessions` | replaced with `/app/` (the navigation's Targets) | | |
| `/app/confirmations` | replaced with `/app/inbox` | | |
| `/app/me`, `/app/consent` | replaced with `/app/me/agents` | | |
| `/app/admin` | replaced with `/app/admin/targets` for an admin (and, signed out, its sign-in); not found for anyone else | | |
| anything else under `/app/` | not found (`app-not-found`) | `Not found · Salsa` | no |

- Links are real links (`<a href>`); a click on one under `/app/` navigates in place, and Back
  and Forward work.
- Each navigation sets `document.title` (after `(N) ` while anything waits for the person: the
  inbox, below) and moves the focus to the view's `h1` (`tabindex="-1"`).
  A session's focus then goes into its element: at once when its session is open (a tab selected
  again by a link, Back or the banner's Sessions), else once it is ready. A tab selected from the
  tab list keeps the focus on the tab.
- A session route without a valid `kind` is not found.
- A section's own address (the rows that are replaced, with their last `/` or without) goes where
  the navigation's item for it goes, the address bar too, so that an address trimmed to go up a
  level lands on a page (`routes.ts`'s `sectionOf`; `app-shell-nav.spec.ts`). `/app/admin` waits
  for the user, and not found shows loading until then.
- Signed out (a 401), a view that needs a user replaces itself with
  `/app/sign-in?return_to=…` of where it was. A page that was signed in and finds itself signed out
  (a sign-out in another tab, or the sign-in's expiry) keeps its session tabs, and a session's
  route: the server detached their connections (close 4004), and each session says "You are
  signed out, so this session is paused" with a link to sign in in a new tab
  (`app-session-signed-out`). Its resume waits for the browser's next sign-in, which any tab of the
  app announces to the others (a `BroadcastChannel`), as this one finds when it is shown again; then
  it goes on where it was, however many of the app's tabs are open (a tab looks for the sign-in
  only while it is signed out, so the others' word that comes after redraws nothing). Signed in
  again as another person, the page closes those tabs and leaves a session's route. A tab whose
  open or join is refused so has no session to keep: it closes, and its route goes to sign-in, which
  comes back to it. Sign-in's link is `/auth/oidc/start?return_to=…`;
  the server keeps the path in the `__Host-salsa_return` cookie and comes back to it after the
  IdP, or to `/app/sign-in?login_error=CODE` when the sign-in fails. A signed-in user at sign-in
  goes on to `return_to`, else home.

**Sign-in and first run**.
- **The methods:** the sign-in view first reads `GET /auth/methods` (`{oidc, first_run}`) behind
  the loading state; on a failure it goes on as `{oidc: true, first_run: false}`. Under a line about
  what Salsa is, it offers the identity provider's link when there is one (primary, first), then
  **Sign in with a passkey** where the browser has passkeys (`webauthn.ts`'s
  `passkeysSupported()`; primary when there is no identity provider), and, while first run is
  open, the note "This server has no admin yet." with a link to `/app/setup`.
- **A failed sign-in** says why in the card (`app-sign-in-error`, an alert),
  with **Try again** (`app-sign-in-again`) where another try can help: a `login_error` but
  `login_unavailable` and `login_disabled` goes to the identity provider again; a passkey's failure
  (the browser's refusal, as a cancel; the server's; no answer) tries the passkey again, the focus
  moved to Sign in with a passkey as the alert goes.
- **The passkey sign-in:** `sign-in.ts`'s `signInWithPasskey()` runs `/auth/passkey/start`,
  `navigator.credentials.get` and `/auth/passkey/finish`, which sets the cookie; the shell then
  loads `me` and goes on as after the identity provider. A 403 is "An admin has turned off your
  account."; any other failure says the passkey sign-in didn't work.
- **First run** (`views/first-run.tsx`, in the entry): `salsa serve` prints
  `PUBLIC_URL/app/setup#code=CODE` on stderr while the server has no admin. The view reads the code
  from the fragment (`first-run.ts`, no DOM, which also normalizes a typed code) and takes it out of
  the URL with `replaceState`, so it isn't in the history. Its form (the code, the email, the name)
  runs `completeFirstRun()`: `/auth/setup/start`, `navigator.credentials.create`,
  `/auth/setup/finish`, which makes the first admin, a local account with the new passkey, and
  signs them in. A 400 shows at its field (the message's `email: ` or `name: `), a 403 at the code;
  once first run is closed the view says the server is set up, with a link to sign in. A
  signed-in person at `/app/setup` goes home. Its steps (`app-first-run-steps`)
  show where the admin is: Your admin passkey (this page), then Set up this server (home's
  checklist).
- **The checklist** (`views/checklist.tsx` with `checklist.ts`, no DOM, in the entry): home's
  "Set up this server" region for an admin who signed in (`me.admin`, `me.kind` `user`) while an
  item is open: a target (`admin_target_list` with `limit=1`), an
  LLM provider (`admin_provider_list`), and people with roles (a role of `admin_role_list`'s first page that isn't an
  admin's, with an email and a target). Its progress is in words ("1 of 3 done") and a
  `<progress>` named by its heading, and each item's state an icon beside its word. Hide keeps
  `localStorage`'s `salsa.checklist.hidden` as `1`. It needs no operation of its own, and a failed read shows nothing.

**Administration**. An admin (`me.admin`) has Connections in the banner, after Targets;
anyone else who reaches an admin route sees the forbidden state there (`app-forbidden`), and the
server answers 403 to them anyway.
- **A chunk of its own:** `admin/views.tsx` and what it imports (the form, `TargetSettingsSchema`)
  are imported with `import()` the first time an admin route shows (or the oversight's, or the
  gallery, which are in it too), so the entry carries neither.
- **Its views:** connections (`admin/connections.tsx`: the table, its search as the URL's `q`,
  Show more, a live count, the status line a save or a delete leaves, Duplicate and Delete); the
  editor (`admin/editor.tsx`: new, a copy with `?from=`, or one target; a config target's form is
  a disabled fieldset with a note); and the delete and secret dialogs (`admin/dialogs.tsx`).
- **At a glance**. Connections, a connection's editor, Users, a
  user and Roles have the page header: the title, a line on what the page is for, and the main
  action (Add a connection, Invite a person, Grant a role to an email). The header is the shell's
  (`Gate`'s `text` and `action`); an action that opens a dialog of the admin chunk asks its view
  through `admin/ask.ts`, which keeps the ask until the chunk's view listens. Their tables `wrap`
  (`Table`'s prop): a cell's text wraps anywhere, so no value the server takes widens the page.
  A connection's row has its kind as an icon and a word, its address in mono, its host trust as a
  pill (Pinned, for a key or a certificate; Host CA; Web CAs; or Not verified, for VNC over TCP), then
  Duplicate and the row menu (`app-admin-actions-NAME`: Edit, Duplicate, Delete). A user's status
  and an invitation's standing are pills; Invitations shows an empty state when none waits. The
  editor's form is in three sections (`SchemaForm`'s `sections`, by the settings' members: what it
  reaches, how Salsa signs in, its policy; a member none names goes in the last), and a variant is
  a segmented radio group (`RadioGroup`'s `segmented`). A destructive dialog's confirm is the
  danger button, its title naming what it removes.
- **The form is built from the schema,** never by hand: `admin/schema-form.ts` (no DOM) builds a
  tree from `@salsa/api`'s `TargetSettingsSchema` (objects, variants by a `const`
  discriminator, constants, strings with or without `enum`, nullable strings, integers, string
  lists and object lists), and throws at build on a keyword or shape it doesn't know. Its values
  are flat, by JSON Pointer; `toDocument` and `fromDocument` go between them and the document,
  `switchVariant` keeps the members two alternatives share, and `fieldFor` finds where a server
  error about a pointer shows (the field, or its nearest ancestor that is one). `schema-form.tsx`
  renders the tree with the design system: a variant is a radio group where its discriminator is
  among the members, a nested object a fieldset, an `enum` a select (a nullable one with a choice
  for null), an integer a number field, a list a text field separated by spaces, an object list a
  fieldset per item with Remove and Add. Labels are the catalogue's `target.field.<path>` (the
  pointer's members joined by `.`, list indices left out), choices `target.field.<path>.<value>`,
  help `target.field.<path>.help`; a unit test fails on a member without a label. Test ids are
  `admin-field-` and the pointer, `/` as `.`.
- **A secret reference** (`format: "secret-ref"`) is the editor's own field: a `<datalist>` of
  the vault's secrets bound to the form's name (the whole list is read once, every page, and
  filtered as the name is typed), New secret, Replace value for a listed secret, and a note when
  the named secret isn't bound to this target or doesn't exist. The secret dialog writes with
  `If-None-Match: *` or the list's `If-Match`; its value lives in the dialog's state alone and is
  dropped on save or cancel.
- **Validation is the server's.** The one check the browser makes is that a name is given, since
  the operation's path needs one. Each `FieldError` of a 400 shows at its field and in the summary
  (a path error about `name` at the name field); 412 `exists` at the name; 412 `stale` as an alert
  with Reload, which loads the current settings and drops the edits.
- **A target named `new`** has the URL `/app/admin/targets/%6Eew`, which isn't the new target's.
- **Users and Roles** load with the same chunk. An admin has Users in the banner after
  Connections (`app-nav-users`, current on the users', a user's and the roles' routes), and both
  views have the People sub-navigation (Users, Roles).
  - **Users** (`admin/users.tsx`): the people who have signed in, searched by email or name (the
    URL's `q`), with their sign-in (identity provider, or passkey only), roles, last sign-in and
    status; Show more and a live count.
  - **A user** (`admin/user.tsx`): their details (a `<dl>`), and a hand-made form (not the schema's:
    `UserSettings` has a boolean, and two fields need no generator): Roles, a text field of names
    separated by spaces, read-only with a note when the email isn't verified; Account, a radio
    group (Active, Turned off). Save sends `admin_user_put` with the tag the page read: 400s at
    their fields, a 403 (the self rule) in an alert with the server's words, a 412 in the stale
    alert with Reload. The page's heading is the user's name, else email, else id, set through the
    shell's `Heading` context so it stays the element that took the focus.
  - **Roles** (`admin/roles.tsx`): each role with whether it is an admin's, its people (emails),
    agents (service principals) and targets (links to their editors).
  - **People before their first sign-in** (`admin/invitations.tsx`): Users has
    Invite a person, a dialog (email, name, roles) whose Make the link (`admin_invitation_create`)
    shows the link once, read-only and selected, with Copy, forgotten on Done or Escape; and, below
    the users, Invitations, the ones not yet used (`admin_invitation_list`), with who made each and
    whether its link works (until when, expired, or `blocked`: its email has an account now, or who
    made it is no longer an admin), each with Withdraw through a dialog whose Cancel has the focus
    (`admin_invitation_withdraw` with the item's `etag`). After a withdrawal the focus goes to the
    Withdraw of the row now in its place (else the last row's, else the heading), and the status says
    what happened, a withdrawal another tab made first too. Roles has Grant a role to an email, a dialog (email, roles) that sends
    `admin_email_grant`, after which the list is read again. 400s show at their fields.
- **An invitation's link** (`views/invite.tsx`, in the entry): `/app/invite#code=`,
  which needs nobody. As first run's, the view takes the code from the fragment out of the URL (and
  again when the link is opened in the same tab, a fragment's change alone), then
  `POST /auth/invite/start` says who it invites and who invited them (`invited_by`: the admin's
  name, else email; null if they are gone), and the page says so with the server's address; Add a passkey and sign in asks the start again (so
  that a link withdrawn, used or blocked since is refused before the browser makes a passkey), makes
  the passkey, and `POST /auth/invite/finish` makes the account and signs the person in, and the app
  goes home. A used, withdrawn, expired or blocked link shows the server's reason, with a link to
  sign in (home, for someone signed in). A browser signed in already says as whom, and has Sign out
  in place of Add a passkey: joining would sign it in as the invited person.
- **Preferences' passkeys** (`views/passkeys.tsx`, in the entry): for a person who signed
  in, the list (`passkey_list`, every page), Add a passkey (`passkey_registration_start`,
  `navigator.credentials.create`, `passkey_create`) and Remove through a dialog whose Cancel has
  the focus (`passkey_delete` with the item's `etag`). The server's 403s show in the section's
  alert: a sign-in older than 600 s, or a local account's last passkey.

**The workspace**. The app's place for sessions: every open session is a tab, as in a
browser.
- **The model** (`workspace/model.ts`, no DOM, in the entry) is held by the shell, so that the
  banner and the routes see it. A target's tab is `t:NAME` and a joined session's `s:ID`: one tab
  per target, and one per joined session. Opening a route whose tab exists selects it. Closing a
  tab selects its right neighbour, else its left.
- **The cap:** eight sessions (`MAX_SESSIONS`). Each desktop holds a WebGL context, which Chromium
  force-loses beyond 16 a page (a lost one is recovered). The ninth target's route shows a
  note in place of a panel (`app-workspace-full`) and opens nothing.
- **The view** (`workspace/workspace.tsx`) is loaded lazily with the person's views, beside
  `@salsa/elements` and `@salsa/client`, the first time a session route shows, and stays mounted while any tab is open,
  hidden behind other routes. It is after the route's view in `main`, and has no `h1` while hidden,
  so the focus on navigation finds the shown view's heading. It renders the bar and a panel per tab
  (`app-panel-NAME`, `app-panel-join.ID`), each with its element and controls
  (`workspace/session.tsx`).
- **The bar** is one line above the screen, so that at 1280 × 800 the screen starts
  under 80 px down (it was 245 under four rows): the heading (`app-session-target`, the selected
  session's name, cut short with its whole in its tooltip), the tab list (`app-tabs`, the design
  system's tabs, each keeping its name whole up to 14rem, the list scrolling sideways when they
  don't fit, by the wheel, the keys or a swipe, with no scrollbar, which on Chromium on Linux and
  Windows would make the bar taller as the tabs start to scroll and so resize the screen; the
  selected tab is scrolled into view when it changes, a tab opens or the list's room changes, not
  when another closes), and at its end the selected panel's
  actions. A tab has its kind's icon, its name, a dot for its state (hollow and pulsing while it
  connects, green open, amber reconnecting, grey closed, red failed, the accent while it waits for
  an answer), and a close button (`app-tab-close-NAME`), which is the mouse's: `aria-hidden` and
  out of the Tab order, since a tablist holds tabs alone; Delete on the tab and the Session menu's
  Close are the keyboard's. A press on it doesn't take the focus: closing another tab than the
  selected one leaves the route and the focus where they were (the selected tab takes it if it was
  nowhere), and closing the selected one moves to its neighbour's session. The state's word is read with the tab's name ("dev-ssh, reconnecting")
  and shown only for "needs you". The actions are in the panel's DOM, after the tabs in the Tab
  order, drawn over the room the bar keeps for them (`--ws-actions`, their width, which the shown
  panel sets).
- **Hidden tabs.** Only the selected panel shows. Every element but the selected one has the
  `hidden` attribute, and every one has it while another route shows: the elements tell their
  sessions (`visible` false), and a background desktop presents nothing and says so to the gateway
  (`Visibility hidden`, then away after 60 s), as a hidden browser tab does. Shown again,
  it presents at once. A hidden terminal proposes no size, and a hidden rdp desktop asks for none.
- **Sessions outlive navigation.** Going home, to Connections or to Preferences, or by Back, keeps
  every tab's session open. The banner's **Sessions (N)** (`app-nav-sessions`, while N ≥ 1) links
  to the selected tab. A tab closes only by Close, by Delete on the tab, by the prompt dialog's
  Cancel, by sign-out here (or an open's or a join's 401), or by the page's unload; its element is removed, which
  closes its session. The last close goes home, with the focus in the search. Selecting a tab from
  the list replaces the URL; opening a target from home pushes.
- **The quick switcher** is the command palette (`palette/palette.tsx`): from any page, Ctrl+K
  (in a session that has the keyboard, after the escape chord, or the navigation's Search) and a
  few letters of a target's name find it among those the person may use (`target_list`), and
  Enter opens it beside the open tabs, or selects its tab when it is open; Escape gives the focus
  back where it was (`app-palette.spec.ts`, as a quick switcher).
- **The elements' settings** come from the preferences: `escapeChord` (and a desktop's `cmdCtrl`)
  now and at every saved change; a new desktop's `keyboardLayout` and `muted`, and a new terminal's
  `screenReader`. A session's own Mute and Screen reader mode change that session alone.
- **A session that ends by itself** keeps its tab, with what ended it over its screen; Reopen calls
  `connect()` (or `join()`) on the same element.
- **Join links** are `ORIGIN/app/sessions/ID?kind=terminal|desktop`, copied from the Session menu,
  for the same person in another window or on another device (a join is the opener's own). The
  kind decides the element before the join, since a join of the wrong kind fails with
  `wrong_kind`.
- **The ticket source** (`tickets.ts`) calls `launch_create` with the request (`{target}`,
  `{join}` or `{resume, viewer}`) and the browser's key (`jwk`): the server redeems the launch
  in the same request, and the answer has the ticket. A page that launches for itself needs no
  hand-off, and a second request (`ticket_redeem` with the code and the key, the design's
  one-time-code hand-off, which a page given someone else's code still makes) was a round trip
  before every session's connection. Its failures become the library's `TicketError` codes
  (`unknown_target`, `unknown_session`, `unauthenticated`, `busy`, `launch_failed`), so the
  library's retry rules hold.

**A session's controls** (`workspace/session.tsx`), in each panel, in this order:
- **The actions** (`role="toolbar"`, "Session"), at the end of the bar: Agent (a target's: shows
  and hides the agent panel), Full screen (the element's, the keyboard locked where the browser
  allows), each an icon with its name (the icon alone under 1024 px, the name read), and the
  Session menu (an icon button). The escape chord (`salsa-escape`) ends the element's own full
  screen (the library's, for a terminal and a desktop alike) and puts the focus on Full screen,
  with its ring even after a click; Tab from there is the Session menu, whose ArrowUp opens it on
  Close; Shift+Tab reaches Agent, then the tab list.
- **The Session menu**, in every state: while the session is open, for a desktop this tab
  controls, Send Ctrl+Alt+Del, Send the Windows key, Send Alt+Tab and Paste from this computer
  (the clipboard read in the click); Mute (a checkbox) for a desktop with sound; Screen reader mode
  (a checkbox) for a terminal; Copy join link; a desktop's Zoom; then always Details (a checkbox)
  and Close. The focus returns to the element after a key, Paste, Mute or Screen reader item.
- **The hint:** "CHORD leaves the session", with the person's chord: the Session menu's foot (its
  description, and a desktop's), and Full screen's tooltip, not a line of its own. The first
  session a browser opens says it once, as a toast at the screen's top end, under Full screen, for
  the toasts' 5 s (`app-session-tip`; `salsa.hint.chord` in its storage): not at the window's foot
  with the other toasts, where it took the clicks meant for the screen's corner as it opened.
- **Before the actions, in the bar:** who watches while two or more are attached ("Watching (2):
  dev (in control, you), …") and the recording's paused input while it lasts, each cut short with
  its whole in its tooltip (both the open attachment's: an ended or failed one, a join of the wrong
  kind, shows neither). In the bar, so that a viewer joining never moves (and so resizes) the
  controller's screen. While another run needs the person, a link to it (`app-session-next`), which
  goes through them all (`nextNeed`).
- **The strip**, under the bar while it has something to say: an agent session's lease and
  request; for a run of the person's, its last step, Steps, Stop, a word for the agent at the
  hand-back, and what it waits for, answered there. The status in words (`role="status"`) is there for a screen reader; the eye has the
  tab's dot and the screen.
- **The state, over the screen:** while it connects (and while its target's kind is read), a
  skeleton of the screen with the target's name and the state (`app-session-skeleton`); while it
  reconnects, a line over the screen's top that hides nothing else (`app-session-reconnecting`);
  once closed or failed, a card over the screen's top: "The session on NAME ended." (or
  "failed."), the error (`role="alert"`) when there is one, and Reopen, which takes the keyboard
  when the session ended under it. The last screen stays under it, dimmed, to be read, selected
  and scrolled (a terminal's skipped lines' markers too). An error while the session is still up shows over the screen's
  top.
- **The details** (a `<dl>`, over the screen's top corner, with its own Hide): the session, the
  role, the transport, and a desktop's egress, display, keyboard and sound (`DesktopDetails`).
- **The toasts:** policy notices (`workspace/notices.ts` maps a `NoticeDetail` to the old page's
  words), "NAME started watching", a refused clipboard write with **Copy it here** (the text lives in
  that toast's state alone, and goes with it), a terminal's clipboard write, the join link, and a
  refused Full screen or Paste.
- **The prompt dialog** for the selected tab's sign-in questions: a background tab's round waits,
  and its tab says "needs you". Every string the target sent is set as text, never as markup.

**Recordings** (`recordings/`). Everyone signed in has Recordings in the banner, after
Sessions (N): everyone has their own.
- **The two views** are one chunk (`recordings/views.tsx`), imported the first time either route
  shows. Recordings lists what the person reads, newest first, with the scope above it ("Every
  recording on this server." for `me.auditor`, else "Your recordings and your agents'."), a table
  (Started, Target, Who, Kind, Length, State), Show more (which keeps the filters it listed with)
  and a live count. Who links to the list filtered by that principal.
- **The filters are the URL's query:** Who or target (`q`), Target, Kind, From and To; Find pushes
  the URL, and the list reads it again. From and To are the person's local days: `recordings.ts`
  (no DOM) turns them into `recording_list`'s instants, `since` the local midnight that starts From
  and `until` the one that ends To. A To before From isn't asked (the server refuses it): the To
  field says "To can't be before From.".
- **A recording** shows its details, its verification (`recording_get`: "Verified: N segments, K
  anchored by anchor A.", or an alert that it fails, and then no player), and its player: a
  `<salsa-player>` whose source is the app's, `@salsa/api`'s `recordingCast` and
  `recordingRecords`, with the app's own toolbar (Play or Pause, Speed, the position, the time, and
  Download for a terminal's or an agent's cast, or Zoom for a desktop's: Fit, the default, scales
  it down to fit the player whole, and Actual size (100%) shows it one pixel a pixel, scrolling). The position's keys are the app's: the arrows a
  second, Page Up and Page Down a tenth, Home and End the ends.
- **The calls** beside a desktop's player: an agent's calls and the recording's marks from the
  records' timeline, each a button that pauses and seeks there, the one the position has reached
  `aria-current`.
- A 403 or 404 reads alike: "This recording doesn't exist, or you may not read it." A hidden page
  pauses the player, and leaving the route disposes it.

**The skipped lines** (`workspace/skipped.tsx`). A terminal's `--- N lines skipped ---`
marker stands for lines a congested viewer was spared. A click on one (the element's `salsa-gap`),
or the session menu's Skipped lines… (for a terminal with a gap: the newest), opens a dialog that
reads the lines from the live session with `recording_lines`, a page of 1,000 at a time, with a
select of the session's gaps. The recording is the element's `status.recording`: the session's
own id, or for an agent's tty job, joined by `HANDLE/JOB`, its watch session's, which `Joined`
names (its tag 5); every watcher of the job reads it, an admin by their watch's step-up. A page the recording doesn't reach yet (a live recording's tail
isn't durable for about 250 ms) is `complete: false`: the dialog says so and keeps More,
which asks again. The lines are an `<ol start>` whose gutter is sized to its widest number (a gap
past line 1,000 would otherwise show only the last digits), and More stays, busy, while its page
loads, so a keyboard's focus stays in the dialog. A marker that matches no gap, a session that has ended, or a 409
`history_unavailable` points to the session's recording instead. Close puts the focus back in the
terminal.

## Conventions

**Components.**
- Complete from the keyboard, with an accessible name, and a visible focus ring
  (`:focus-visible`, 2 px in `--salsa-color-focus`) on every control. Native elements first
  (`<button>`, `<input>`, `<a href>`); ARIA only where HTML has none (the menu).
- Test ids are stable: `app-…` in the app's views, `gallery-…` in the gallery. A test finds
  things by them, never by text or class.
- **The button** is a native `<button>`; `disabled` is the native attribute; `busy` sets
  `aria-busy` and `aria-disabled`, keeps the focus and ignores activation. Its looks are in "The
  look", below: `primary`, `secondary`, `quiet` and `danger`, a `small` size, an `icon` before its
  text, and `iconOnly`, whose `label` is its accessible name and its tooltip (`title`).
- **The field** is a labelled `<input>` (text or search, and number or password: below) with a
  visible `<label for>`; its description and error are tied by `aria-describedby`, and an error
  sets `aria-invalid`.
- **The menu** is the WAI-ARIA APG menu button: Enter, Space or ArrowDown opens it on the first
  item, ArrowUp on the last; ArrowDown and ArrowUp move, wrapping; Home and End; Enter or Space
  chooses and closes, the focus back on the button; Escape closes and returns the focus; Tab, or
  a click outside, closes it. Its list stays rendered (hidden while closed) so that the key
  handler that opens it focuses an item at once: focusing from an effect raced fast keys in the
  spike. Items have a roving `tabindex`.
- **Field** also takes `number` (`inputmode="numeric"`) and `password` (`autocomplete=
  "new-password"`), `required` (`aria-required`) and `readOnly`. **Select** is a native `<select>`
  with Field's label, description and error. **Radio group** is native radios in a `<fieldset>`
  with its `<legend>`: Tab enters at the checked radio and leaves, the arrows move the choice, and
  Space chooses the focused radio.
- **The form** is `<form novalidate>` with a submit button, busy while saving. When errors come,
  a summary above the fields (`role="alert"`, `tabindex="-1"`, "There is 1 problem" / "There are
  N problems") takes the focus; each error is a link (`href="#ID"`) that focuses its field, and
  each field shows its own error with `aria-invalid` and `aria-describedby`.
- **The table** is a native `<table>`: a `<caption>`, `<th scope="col">` headings, each row's
  first cell a `<th scope="row">`, and an optional last cell of actions, each named for its row
  (`Delete NAME`). It sits in its own region (`role="region"`, `tabindex="0"`, named by the
  caption) that scrolls sideways when the table is wider than the page, which never does.
- **The dialog** is a native `<dialog>` opened with `showModal()`, named by its heading and
  described by its message. The focus goes to its first field on open, or to Cancel in a
  destructive one; on close it returns to the control that opened it (or to the field the dialog
  filled, or to the heading when the opener is gone), at once rather than in the `close` event a
  task later, which would take the focus from a control a person had moved to meanwhile. Escape closes it as Cancel does, heard in
  the `cancel` event so a quick key can't reopen it first; a click outside doesn't, so typed text
  isn't lost. It follows its `open` prop in a layout effect: a plain effect waits for an animation
  frame, which a busy or hidden page may hold back.
- **The menu's checkbox items** (`kind: 'checkbox'`) are `menuitemcheckbox` with
  `aria-checked`. Choosing one toggles it and closes the menu, the focus back on the button.
- **The tabs** (`ds/tabs.tsx`) are the WAI-ARIA APG tabs, horizontal, with automatic
  activation: a named `tablist`, each tab a `<button role="tab">` with `aria-selected` and
  `aria-controls` and a roving `tabindex`, each panel a `tabpanel` labelled by its tab and hidden
  unless selected. ArrowLeft and ArrowRight move and select, wrapping; Home and End; Delete closes
  the focused tab when the caller allows it (the newly selected tab takes the focus, unless the
  caller moves it on); Enter and Space call the caller's `onEnter`. The caller keeps the selection.
  A tab's label may add a status word, read with it ("dev-ssh, reconnecting"). A panel is outside
  the Tab order unless `focusable` (one with nothing focusable in it, as the gallery's).
- **The toast** (`ds/toast.tsx`) is a named region holding a `role="status"` list, so
  each toast is announced as it comes. A toast has its text, an optional action button, and
  Dismiss (an icon-only button, named "Dismiss"). One without an action hides after 5 s, but not while the pointer is over it or the focus
  is in it; one with an action stays until it is acted on or dismissed. At most three show (a
  fourth replaces the oldest), and a toast never takes the focus. The caller keeps the list.
- **The icon** (`ds/icon.tsx`) is inline SVG, `aria-hidden`, in the text's colour and at its
  size. The icons are Lucide's (ISC), vendored unchanged with their licence in `ds/icons/`, only
  those the app draws. `web/scripts/icons.mjs` makes `ds/icons.ts` of them, a constant each
  (`chevron-down.svg` is `chevronDown`), which a caller imports by name so that a chunk carries
  only its own; `ds/icons/README.md` says how to add one.
- **The status pill** (`ds/pill.tsx`) says a state in a word, with its tone's colour behind it:
  `success`, `warning`, `danger`, `info` or `neutral`. The word says it; the colour repeats it.
  **The badge** is a count beside a name, `accent` when it counts what needs the person.
  **The card** (`ds/card.tsx`) is a raised surface around what belongs together; `needs` marks
  one that waits for the person, by its edge.
- **The page header** (`ds/page-header.tsx`) is a page's title (its `<h1>`, which takes the focus
  on navigation), one line that says what the page is for, and the page's main action at its
  end. **The empty state** (`ds/empty-state.tsx`) is what a list shows when it has nothing: an
  icon, a sentence, and the action that fills it. **The skeleton** (`ds/skeleton.tsx`) is a
  list's loading: one `role="status"` named "Loading…", drawn as the shapes of the rows to come.
  The screens take these three as the `ux-*` items re-lay them out.
- Every component is shown in its states in **the gallery** (`/app/gallery`), which needs no user
  and is static so that its screenshots are stable. A new component joins the gallery in the
  change that adds it.

**Tokens and themes** (`web/app/src/ds/tokens.css`). CSS custom properties on `:root`, one set for
`[data-theme="light"]` and one for `[data-theme="dark"]`, each with its `color-scheme`:
- the neutrals: `--salsa-color-bg` (the page), `-surface` (the raised surface), `-sunken` (the
  sunken one), `-text`, `-text-muted`, `-border` (a control's boundary) and `-border-subtle` (a
  line between rows or around a card);
- the accent: `--salsa-color-accent`, `-accent-text` (text on it) and `-accent-subtle` (a tint
  behind the current place); and `--salsa-color-focus`, the focus ring;
- the statuses: `--salsa-color-success`, `-warning`, `-danger` and `-info`, each with `-text`
  (text on it as a fill) and `-subtle` (a background the colour itself is text on);
- type: `--salsa-font-family`, `--salsa-font-family-mono`, `--salsa-font-size-1` to `-5`,
  `--salsa-font-weight-medium` and `-strong`, `--salsa-line-height` and `-tight`;
- spacing: `--salsa-space-1` to `-6`; the radius scale `--salsa-radius-sm`, `--salsa-radius`,
  `-lg` and `-full`; the two shadows `--salsa-shadow` and `--salsa-shadow-lg`, deeper in the dark
  theme so that they still show; and `--salsa-motion`, a transition's time.

Text meets 4.5:1 on the page, on the raised and the sunken surface and on its own subtle
background, a text-on colour 4.5:1 on its fill, and the focus ring and the controls' border 3:1,
in both themes. Styles use the tokens alone, never a colour of their own (a dialog's backdrop
aside, which no custom property reaches in every browser). The names are kept: the embedder's
guide documents those the elements read, and a host sets them. A value that changes, changes in
the elements' defaults and in the guide in the same commit (`checks/embed/theme.py`).

**The look** (lean and functional, with a
modern look). The rules every screen's styles keep:
- **Three layers of calm neutrals.** The page (`bg`); a raised surface (`surface`) for what
  groups: the navigation, cards, panels, tables, menus, dialogs, buttons; a sunken one (`sunken`) for
  what is typed or quoted: fields, code, a command, a table's head, and what the pointer is on.
  Light lines (`border-subtle`) part rows and outline cards. The stronger `border` is kept for a
  control's boundary, which has to show at 3:1.
- **One accent,** for a view's primary action and for the current place (the navigation's
  current link, the selected tab's underline, a card that waits for the person). Nothing else is
  accent-coloured but a link.
- **Status has a colour and a word.** Success, warning, danger and info, as a pill, an error's
  box or a note's edge. The colour never says it alone.
- **Type.** The scale's five sizes, headings in the strong weight on a tight line, controls and
  dense text (tables, the navigation, labels) at `font-size-1` in the medium weight. Numbers that
  line up are tabular (tables, counts, times). Ids, addresses and commands are in the mono font.
- **Space and shape.** Spacing on the scale. Controls have `radius`, cards and tables
  `radius-lg`, pills and badges `radius-full`. A control is 2.25 rem tall, a small one 1.75 rem.
- **A shadow means it floats.** Menus and toasts (`shadow`) and dialogs (`shadow-lg`) have one;
  nothing in the page's flow does.
- **Links** are underlined in running text (a sentence, a list's line) and under the pointer.
  Navigation, buttons, tabs and a table's names aren't.
- **Buttons.** `primary`, once in a view, for its main action; `secondary` for the rest; `quiet`
  (no box until the pointer or the focus is on it) for what repeats in a row or a toolbar;
  `danger` for what destroys. An icon-only button has its name as its tooltip.
- **Icons** stand beside a name, or in a control that has one. Never alone as the only sign.
- **Motion** is one short time (`--salsa-motion`, 140 ms): a colour's change under the pointer,
  and a menu, a dialog or a toast coming from where it opened. None of it under
  `prefers-reduced-motion`.

The elements (`<salsa-targets>`, `<salsa-recordings>`, `<salsa-confirmations>`, `<salsa-agent>`)
draw themselves in their shadow roots with the same rules on the same tokens (`ui.ts`), so the
app's home, recordings list and agent panel, and an embedder's page, have the look too.

The agent panel (`<salsa-agent>`) is where a person oversees a run, and is laid
out as a conversation: the run's state as a status pill on top, in one row with its provider and
target and its controls (`danger` for Stop; icons with their names for the lease's and the link
that watches); the person's words on their side and the agent's on its own; an action as a row
with an icon for its kind, its detail a click away; and what waits for the person in the warning
colour (the agent's request, and an action held for a decision as a card pinned to the foot of the
steps). The package's README has its rules.

**Messages** (`web/app/src/messages/`). Every string a person sees (text, `aria-label`s, titles,
placeholders, status and error words) comes from `en.ts`, the English catalogue, through
`t(key, params)`. Keys are dotted lowercase (`home.search.label`); a value is a string with
`{name}` placeholders, or a plural `{one, other}` chosen by `Intl.PluralRules('en')`. A missing
param throws in tests and shows `{name}` in production. Data stays data: target names, emails and
the server's codes. A server code is shown through the catalogue's word for it when there is one
(`has(key)`), else a fallback that names the code. `web/scripts/messages-lint.mjs` (`npm --prefix
web run lint:messages`, the gate's `app.messages`) fails on JSX text with a letter, a string of
two words or more, and a user-text attribute or property given a literal, outside `messages/`,
tests and comments; it has no way to switch itself off. The app's build bundles the catalogue as a tree of
its keys' parts, which flattens back into the same object as it loads (`web/scripts/catalogue-tree.ts`:
the keys spelled out whole were a third of it gzipped). It also splits it
(`web/scripts/catalogue-split.ts`): the entry keeps only the keys its own modules name (179 of
about 1,500), and the rest load with the chunk of the views that use them, as a module each of
those views' modules imports first, so a view's words are there before it draws. Before the split
the catalogue was 20 kB of the entry's 59. A message is still added to `en.ts`
alone; the build finds who uses it, from a key's literal, a literal head ending in a dot
(`'kind.' + kind`, `` `kind.${kind}` ``) or `codeText(PREFIX, …)`. A `t()` or `has()` of a key
built with no such head fails the build, and a key no module names stays in the entry. A key
that every module names only as the literal a `t()` call takes (`t('nav.home')`, `t(c ? 'a' :
'b')`) is a number in the build, its call `t(12)` and its message in a list with no key (the keys
spelled out were a quarter of the words and of the calls gzipped: 6 kB of `app_js_kb`). A key named any other way (in an object or a list, by `has()`, under a prefix) keeps
its name, and the build fails when a numbered key's literal is left anywhere but a `t()` call.
Numbered keys of one message share its number when the entry's list or their own chunk's has it
(`Cancel` was eighteen keys: 0.7 kB of `app_js_kb`). The numbers follow the modules, each one's
keys in its source's order, so a view's calls say numbers that follow one another (0.4 kB). And
a numbered message takes its params by position where every call of it writes them in place, as
an object of exactly its placeholders: the list says `Removed {0}.` and the call gives the one
param as itself (`t(431, name)`), or several as a list in the message's order, a plural's `count`
first (1.3 kB: the params' names were said at each call and in each message). `t()` fills a
placeholder from either; a message one of whose calls gives its params another way keeps their
names, in the build too.

**The API's conventions** (the document's description, "Conventions"), for every operation the app
brought and each one since:
- **Errors** are RFC 9457 problem details, `application/problem+json`, with every member always
  present: `type` (`about:blank`), `title` (the status's reason phrase), `status`, `detail` (for
  people), `code` (the agent API's error codes, `busy`, and the edits' `precondition_required`,
  `stale` and `exists`), `retryable`, and `errors`: a list of
  `{in, name, detail}` exactly when `code` is `invalid_request`, naming the query or path parameter,
  or a JSON Pointer into the body. Clients switch on `code`.
- **Lists** answer `{items, next_cursor}`: `limit` (1–200, default 50) and an opaque `cursor`
  (a previous `next_cursor`, at most 512 bytes; null when there is no more), in a stable order the
  operation documents. A cursor used with other filters is 400 naming `cursor`.
- **Filters** are query parameters named after the field (`kind`), and `q` searches text. An
  unknown or repeated parameter is 400 naming it, and so is any query on an operation that takes
  none (`me`, `target_get`, `launch_create`, `ticket_redeem`, `preferences_get`,
  `preferences_put`, and the admin's but its lists).
- **Edits**: a resource's `GET` answers a strong `ETag` (`"` + 32 lowercase hex digits +
  `"`), and its representation repeats it in an `etag` member, a list's items included, so a client
  edits from a list without reading each item. A `PUT` that creates sends `If-None-Match: *`; one
  that replaces, and a `DELETE`, send `If-Match` with the tag read (`*` matches any existing
  resource; a weak tag or a list never matches). Without either it is 428
  `precondition_required`, with an old tag 412 `stale`, and a create whose name is taken 412
  `exists`. A missing header is never read as `*`. The check and the write are one store
  transaction, or one request to the keys process for a secret. An edit through the `session`
  scheme needs `Sec-Fetch-Site: same-origin`.
- **Administration lives under `/api/v1/admin/`**: the inventory's targets
  (`admin_target_*`, each one `TargetSettings` document) and the vault's secrets
  (`admin_secret_*`, never read back; every write carries its value). Only an admin calls them:
  `--dev`'s browser and dev principal, and in login mode a user or service principal holding a role
  the config's `[admin] roles` names (`me.admin` says so); a hosted MCP client or a connector token
  never is. Everyone else is 403 before anything else is read. Later admin screens put
  their operations under the same prefix.
- The agent API's thirteen earlier operations keep their envelope (`{"error": {code, message,
  retryable}}`), as does an unknown path's 404. The gate's `api.conventions` finds the operations
  that follow the conventions by their errors' media type, so a new one is checked without
  editing it.

**The `session` scheme.** A browser's sign-in is a second security scheme of `/api/v1`: the cookie
`__Host-salsa_session` from a same-origin page (`Sec-Fetch-Site: same-origin`, or `none` for a
`GET`; a missing header is cross-site). With `--dev`, a same-origin request with no credentials is
the dev user. Only the operations whose own `security` names it take it: `me`, `target_list`,
`target_get`, `launch_create`, `preferences_get`, `preferences_put`, the eleven under
`/admin/` so far, and the four passkey operations under `/me/passkeys`, which take it alone
(`checks/06-interactive-jobs/openapi.py` lists
each operation's `security`, and checks the document against it). An `Authorization` header is
authenticated by itself alone, never the cookie, and kills and `[limits]` stay the agents'. **When to add an operation:** for every
action a new screen takes, in the same change, under the conventions, with `security` naming
`dpop` too unless only a browser can make the call (a launch needs the browser's own key); then
`just sdk-gen` regenerates `@salsa/api` and the Python SDK, and `openapi.py` lists it.

**The sign-in routes**. Signing in isn't an API operation: each route answers a browser
and sets or reads its cookie, in login mode only, with its errors in the envelope
`{"error": {code, message, retryable}}`. `sign-in.ts` names exactly these nine, and the contract's
"Browsers" paragraph names each (`checks/53-the-app-shell-design-system/rules.py` holds both): `GET /auth/methods`,
`GET /auth/oidc/start` (and the IdP's return to `/auth/oidc/callback`), `POST /auth/passkey/start`
and `/auth/passkey/finish`, `POST /auth/setup/start` and `/auth/setup/finish` (first run, while
the server has no admin), `POST /auth/invite/start` and `/auth/invite/finish` (an invitation's
link), and `POST /auth/logout`. Without `[oidc]` the OIDC routes send the
browser to sign-in with `login_error=login_unavailable`.

**A person's passkeys** are API operations under `/me/passkeys` (`passkey_list`,
`passkey_registration_start`, `passkey_create`, `passkey_delete`), with the `session` scheme alone:
WebAuthn needs a person at a browser. A passkey is found by the caller's user id (another's is
404), deleted with `If-Match`, and a local account's last one is refused (403).

**Recordings** (the contract's "Recordings" paragraph).
- **Who reads which:** a person reads their own recordings and their hosted clients' and connector
  tokens'; a service principal its own; `--dev`'s browser and dev principal, an admin and a holder
  of `[recording] auditor_role` read every one (one rule, `plays`, for the old page's routes and the
  operations). `me.auditor` says whether the caller reads every one: it is a capability, true for
  an admin as for an auditor, and an auditor who isn't an admin changes nothing.
- **Binary answers:** `recording_cast` (`application/x-asciicast`) and `recording_records`
  (`application/vnd.salsa.records`) are the contract's first non-JSON successes. The generator
  gives such an operation as `Promise<Response>` in `@salsa/api` (the body unread, for the
  player's source to stream; a failure is an `ApiError` as any other's) and as `bytes` in the
  Python SDK.
- **The player's source:** `RecordingPlayer` and `<salsa-player>` name no URL. The host answers a
  `RecordingRequest` (`cast`, or `records` from `fromMs`) with a `Response`; the app's source calls
  `@salsa/api`. A desktop's player draws in a display worker of its own, an offline desktop
  session that never connects.
- **`--dev`'s browser** keeps the `Sec-Fetch-Site` rule too: a request that names another site is
  403; a tool's, which names none, is the dev user.

**People** (the contract's "People" paragraph).
- **Roles go to an email:** a user's roles are their verified email's grants, so `admin_user_put`
  changes the email's grants (as `salsa user grant` and `revoke` do), audited as the caller, and a
  user without a verified email can be given none. A role taken away (from the person or from a
  target), or a removed target, ends within about a second the sessions it alone allowed, theirs
  and their agents' (the server's access sweep; SWP `Closed` with `access_revoked`, which the app
  shows as "An admin took away your access to this target, which ended this session.", or with
  `target_removed`, "An admin removed this target, which ended this session."); the user form says
  so under Roles before Save, and the connection form's Roles help says it too. Such an end, as a
  turned-off account's, offers no Reopen, which could only fail and would clear the screen: its
  card's one button is Back to Targets, with the focus, and the screen it last showed stays under
  it.
- **The self rule:** an admin can't turn off their own account, or take away their own last admin
  role (403), checked by the verified email as well as the id; another admin, or the CLI, can.
- **Turning a user off** ends, at once: their sign-in sessions and any new sign-in; their roles,
  and with them targets and admin rights; their hosted clients' and connector tokens' calls; and
  every live session they or their agents have open (SWP `Closed` with `revoked`, which the app
  shows as "An admin turned off or removed your account, which ended this session.": removing
  a user ends the same). Turning them on undoes
  only the refusal: their grants were kept.
- **Roles are derived** from what holds them (grants, service principals, targets): a role exists
  while something holds it.

**Tests.**
- **Unit** (`node --test`, `web/app/src/**/*.test.ts`): what has no DOM — routes and `return_to`,
  messages, the ticket source, the schema-driven form's model, the workspace's model, the escape
  chord (`workspace/chord.ts`, its grammar on a corpus against the schema's pattern) and notices'
  words; and `@salsa/api`'s transport.
- **End to end** (`web/tests/e2e/app-*.spec.ts`, tagged `@app`): every route by deep link, the
  shell, sign-in on the login server's IdP, home by role, the sessions, the escape chord, the
  keyboard-only demo at 768 × 1024 in the dark theme, and the contract's walk; the admin's
  (`app-admin*.spec.ts`): targets of each kind added and opened, a role's user finding one, a
  stale edit, a copy and its secret's binding, the server's errors at their fields, the
  forbidden state, the admin's own contract walk, and its keyboard-only walk; the workspace's
  (`app-workspace*.spec.ts`, `app-session-controls.spec.ts`, `app-preferences.spec.ts`): three
  sessions in tabs, hidden tabs told to the gateway, sessions that outlive navigation, a drop and
  its resume, a join link, each control of the old page's session panel, preferences across a new
  sign-in and a stale save, the keyboard-only walk, axe, and the contract's walk. A test with more
  than one tab locates inside its panel (`app-panel-…`). Only the preferences tests change a
  preference, each as its own user for `repeatEachIndex`, and each puts the defaults back.
- **axe** (`app-a11y.spec.ts`): WCAG 2.0–2.2 A and AA and best practice, on every route in both
  themes, in a `bypassCSP` context (axe's own code needs DOM sinks the CSP forbids). A failing rule
  is fixed in the markup or the tokens, never turned off.
- **Screenshots** (`app-gallery.spec.ts`): the whole gallery in both themes against the baselines
  in `app-gallery.spec.ts-snapshots/`, made on aarch64 Linux with the gate's Chromium. Update them
  only for a deliberate change of the design system (`--update-snapshots`), and commit both, so the
  diff shows the change.
- **The measure** (`app-perf.spec.ts`, `@app-perf`): home's first list (the
  `salsa-app-home` mark) and a terminal's first picture from a click, and the bundles' budgets.

**Live sessions and the audit log** (`oversight/`). An admin and an auditor
(`me.auditor`) have Live sessions and Audit log in the banner, after Recordings; anyone else who
opens either route sees the forbidden state ("…an admin's or an auditor's."). Both views are one
chunk (`oversight/views.tsx`).
- **Live sessions** reads `live_session_list` (every page) every 2 s, so the list follows sessions
  as they start and end: Since, Screen, Who, Target, Kind (an agent's says so) and Attached (the
  participant list, the controller marked "in control"), with a live count. For an admin each row
  has **Watch** (a person's session: a link to the workspace's join route, `/app/sessions/ID`, so
  the admin attaches as a viewer and the session's participant list names them; the server audits
  `session.watched`; the tab, the heading and the page's title name it `TARGET (WHO)`, which the
  join's tab reads from `live_session_list` once, and anyone who may not read that sees
  `Session ID`) and **End** (a confirmation dialog, Cancel focused, then
  `admin_live_session_end`; its people see "An admin ended this session."). An auditor sees no
  actions column. **Screen** is the session's thumbnail (`oversight/thumbnail.tsx`), read with
  `live_session_thumbnail` every second while the row is shown: a desktop's newest still (an
  image, its alt naming whose desktop it is) or a terminal's screen as text (in tiny monospace,
  named the same way), with its age under it ("Now", "3 s ago") from `Salsa-Age-Ms`. A session
  with no screen (an agent's shell session) or no picture yet says "No screen to show".
- **What is live now:** an admin's home reads the list once and says how many sessions are live,
  with a link to the list.
- **The audit log** lists `audit_list`'s entries newest first (When, Who, What, Subject, Detail),
  with Show more and a live count. Detail is the entry's `detail` as `KEY: VALUE`, with an `owner`
  the entry's `names` knows shown as who that is (its id the title), as Who shows the actor. Its
  filters are the URL's query, as Recordings' are: What (an
  action, or a family ending in a dot), Who (an email or an id), Subject, From and To (local days,
  `audit.ts`). **Export as JSON Lines** saves what the same filters find as `audit.jsonl`
  (`audit_export`, which the server audits as `audit.exported`).

**Agents' access** (`agents/`, in the admin's chunk). An admin has Agents in the banner, after
Users, with a sub-navigation of Service principals and Policy; anyone else sees the forbidden state.
- **Service principals** lists `admin_principal_list` (every page): Name, Roles, Key (its
  thumbprint's start), Added and State (Active, or Killed and when), with Roles (a dialog that saves
  the roles by the row's `etag`), Kill (a dialog with an optional reason; `admin_agent_kill`
  answers once the kill is enforced, and the focus goes to the row's Lift), Lift
  (`admin_agent_lift`; the focus goes to the row's Kill) and Remove (a dialog, Cancel focused, by
  the `etag`). Under it, **Agents killed now** lists `admin_kill_list`: every agent whose calls are
  refused, a person's apps and connector tokens too, each with who killed it (`by_who`: an email,
  not a user's id) and Lift.
- **A new service principal** (`/app/admin/agents/new`): a name, roles, and the CA file its agent
  file names when the server's certificate isn't from a public CA. **Make the key and add it**
  makes a P-256 key with WebCrypto (`agents.ts`), sends only its public JWK
  (`admin_principal_put`, `If-None-Match: *`), then offers `NAME-key.pem` (PKCS#8 PEM) and
  `NAME-agent.json` (`url` from the page's origin with its port, `principal`, `key_file`, and
  `ca_file` when given) to save, says `chmod 600` and the `salsa exec` to run. The key lives in the
  view's state alone: Done, or leaving, forgets it.
- **Policy** reads `admin_policy_get`: the version in force and who set it (`set_by_who`), its policies' ids, its
  text in a monospaced field, and the schema in a disclosure. **Check** (`admin_policy_check`)
  lists the problems, or counts the policies; **Save as the next version** (`admin_policy_put`, by
  the tag read) says the version now in force, lists a policy's problems, or says someone set it
  meanwhile.

**Your agents** (`mine/`, in `person-views.ts`'s chunk), from the user's menu after Preferences in login
mode (`--dev`'s browser is no person: no menu item, and the view says so): what acts for the
signed-in person, read at once, after each change and every 5 s while the page is visible
(an app allowed in another tab shows with no reload).
- **Connected apps** lists `app_list`: the hosted MCP clients they consented to, with the client
  ID, since, last used, the targets the consent narrowed it to, its open sessions and running jobs,
  and its state. **Connector tokens** lists `connector_token_list` the same way, with its tools,
  targets and expiry.
- Each row has **Kill** (`agent_kill`, no dialog: Lift undoes it; the answer comes once the kill is
  enforced, the status line says what closed, and the focus goes to the row's Lift), **Lift the
  kill** (`agent_lift`; the focus goes to Kill) and **Revoke** (a dialog, Cancel focused:
  `app_revoke` or `connector_token_revoke`; the focus then goes to the table's heading). A kill an
  admin made says who (`by_who`) and that only an admin can lift it, with no Lift.
- **New connector token** opens a dialog: a name, the tools and the person's targets as checkbox
  groups (`ds/checkbox-group.tsx`), and a lifetime (an hour, eight, a day). **Make the token**
  (`connector_token_create`) shows it once, read-only and selected, with Copy and where to send it;
  Done or Escape forgets it. It is never in a URL, storage or the console.

**The consent page** (`/app/consent/ID`, `mine/consent.tsx`, in `person-views.ts`'s chunk), where
`/oauth/authorize` sends the browser with a hosted MCP client's authorization request; signed out,
sign-in's `return_to` brings the person back to it. It reads the request
(`authorization_request_get`): a `redirect` (a remembered consent's code, or an error for the app)
leaves at once; `refused` says why the app can't be used, and nothing goes back to it; `consent`
shows "APP wants to use Salsa as EMAIL", the app's ID, where its identity comes from, where it
returns, a warning for a loopback redirect, and the person's targets as a checkbox group, every box
checked, or a narrowed grant's (`app_list`'s `targets`). **Allow** and **Deny**
(`authorization_request_decide`, by `fetch`) then `location.assign` the answer's location: with
every box checked the grant covers every target the person may use, else the checked ones; with
none, Allow says so on the group and sends nothing. A decided or expired request says so. The old
page's `/?consent=ID`, which Salsa once gave out, opens the same request here.

**The inbox** (`/app/inbox`, `confirms/views.tsx`, in `person-views.ts`'s chunk).
Everyone signed in has **Inbox** in the banner, after Recordings, with a badge counting what waits
for them: the confirmations, and their agents' requests for a person that no one has taken yet
(`request_human`'s, `pending`). The link's name says each in words
(`Inbox 1 confirmation waits for you, 1 agent asks for you`), and while anything waits the tab's
title starts with the badge's count (`(2) Targets · Salsa`), as the old page's did, so that it
shows from another tab. One poller (`confirms/waiting.ts`) follows `waiting_get` (the
confirmations, the agents' sessions and the runs in one read) while the page is visible, wherever
the person is in the app: asked with the version it read last, the read waits up to 25 s for a
change and answers as soon as one comes, so a page where nothing changes asks once every 25 s
(salsa-no-heavier-than-guacamole-for-the: three reads every 2 s were about 7 kbit/s each way). It
reads at once after each decision and each lease change of the Inbox's rows; the badge's box is the same size
whether it shows a number (`99+` at most) or nothing, so the banner, and a session beside it, never
move when a confirmation comes or goes (the old page's box did).
- **Confirmations**, newest first, each a card (`confirms/card.tsx`, which holds no state and calls
  nothing, so the embed kit can lift it): what (`AGENT (KIND) · ACTION · TARGET`), the detail (the
  command after its shell, directory and environment; a path; a signal; a desktop act's actions),
  why in the agent's words under a label saying whose they are, the model's safety checks, a desktop
  act's screen (`approval_screen`) with a numbered mark on each place it acts and what the
  confirmation binds, and when it expires; **Confirm** and **Decline** (`approval_decide`) in
  place. Every text from the API is text, never markup. After a decision the focus goes to the
  next card's Confirm, else the list's heading.
- **Your agents' sessions** (`agent_session_list`, every 5 s): when it opened, the agent, the
  target, the kind, who is in control and the agent's request for a person, and **Watch**: the
  workspace's join of a desktop, or of each tty job of a terminal, as a watcher (the tab's lease bar
  has Pause, Take over and Hand back).

**A confirmation** (`/app/confirmations/ID`): the link a held MCP call gives (`approvals::url`);
signed out, sign-in's `return_to` brings the person back to it. It reads `approval_get` at once and
every 2 s while pending, so a decision made elsewhere shows; its state in words (waiting,
confirmed, declined, confirmed and done, stale, expired), the card, and a link to the inbox. One
that isn't the person's, or no longer kept, says there is no such confirmation of theirs. The old
page's `/?confirm=ID`, which Salsa once gave out, opens it here too.

**Dependencies.** Pinned exactly in `web/package.json`, with licences that suit Apache-2.0 for
anything that ships (`app.layout` checks both). Each new one is argued here first. Today the app
ships Preact (MIT) beside the packages' own; axe-core (MPL-2.0) is a test tool that never ships.

## What isn't there yet

- **With Connections in depth: groups, test connection and host trust:** groups, the targets'
  tree of folders with grants on a folder; testing a connection, with what `salsa rdp probe`
  finds; an SSH host's key or an RDP host's certificate fetched and shown, then pinned; the
  per-target audio setting; renaming a target, and the SSH user CA shown in the app; `salsa target`
  and `salsa secret` going through the HTTP API.
- **With Watching in depth: admins, tty jobs, lease timeouts and the take-over clipboard:** a join
  link another person opens, with its grant and its audit. A join link is the opener's own today.
- **Not planned yet:** two sessions on the same target in one workspace; tabs restored after a
  reload or shared between windows; several sessions shown at once as tiles.
- **With Agents' access for admins: hosted clients, every person's tokens, and the settings
  read-only:** the hosted clients (registered and CIMD) with their grants, every person's connector
  tokens, and the budgets and the server's settings shown read-only. Until then the CLI has them
  (`salsa client`, `salsa agent`, the configuration file).
- **With Operability: telemetry, audit export and step-up:** the identity provider set from the
  app instead of the config file; removing a user (the app turns one off); step-up and separate admin
  roles; an audit entry's proof checked in the page; and a dashboard of what needs an admin.
- **With The embed kit: Salsa inside another application:** the tokens documented for
  embedders, and the app's parts as elements.
- **Still to do by hand:** the screen-reader pass in a real screen reader. The old page is gone
  and its whole browser suite runs against the app.
- **With the old page's routes going, route by route:** `/api/session` and `/api/targets` went:
  what called them asks the contract's `me` and
  `target_list`. The old page's `/api/launch` went: what called it,
  salsa-dev's `ticket` and the clients it drives included, asks the contract's `launch_create`;
  `/api/ticket` stays beside `ticket_redeem`. The old page's `/api/recordings…` routes went:
  what called them, the checks and salsa-dev's benches, asks the
  contract's `recording_list`, `recording_cast`, `recording_records` and `recording_lines`. Its
  approvals and agents routes went: what called them asks the
  contract's `approval_list`, `approval_get`, `approval_decide` and `approval_screen`; a person's
  agents' `app_list` and `connector_token_list`, `agent_kill` and `agent_lift`; and
  `agent_session_list` and `agent_session_lease`. Its passkey and OAuth routes went:
  what called them, the checks and the Rust tests, asks the
  contract's `passkey_list`, `passkey_registration_start`, `passkey_create` and `passkey_delete`;
  `connector_token_list`, `connector_token_create` and `connector_token_revoke`; and `app_list`,
  `app_revoke`, `authorization_request_get` and `authorization_request_decide`. The sign-in routes
  (`/auth/passkey/*`, `/auth/oidc/*`) stay.
- **Translations:** only English ships. The catalogue's shape lets a language be added; none
  is planned yet.
