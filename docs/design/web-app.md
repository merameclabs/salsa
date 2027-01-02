# Design: the web application

Salsa's web application, **the app**, is the page a person uses Salsa through, served at `/app/`.
This page is for someone who wants to know how it is put together, or who is about to change it:
what it is made of, where its parts are, and the conventions every screen keeps. What a person
does in it is in the [user's guide](../guides/user.md) and the
[administrator's guide](../guides/admin.md).

## What the app is

A person signs in, finds a target by name and opens a terminal or a desktop in a tab. From the
same page they give an agent a task, follow its runs, answer what it asks, confirm or decline the
actions it holds, watch it work and take over, and play recordings. An admin adds connections,
people, roles and agents' access, and watches live sessions and the audit log. The app is Salsa's
only web page: the server's root (`/`) redirects to it.

It works from the keyboard alone, in a light and a dark theme, and from a wide window down to a
phone's.

**Four rules** hold for every screen, and each has a check:

| Rule | What it means | The check |
|---|---|---|
| **The app is the first embedder.** | It shows sessions only through the published packages (`@salsa/elements`, `@salsa/client`) and reaches the server only through the documented API (`api/openapi.json`). Nothing in it is private to it. | `app.rules` (`checks/53-the-app-shell-design-system/rules.py`): every import in `web/app/src` is relative, one of the three `@salsa` packages' public entries, or Preact; `fetch` and its kin appear only in `sign-in.ts`. `app-contract.spec.ts` walks the app from a signed-out deep link to sign-out and fails on a request that isn't an operation of the document, a sign-in route, one of the app's own files or `/swp`. |
| **Every action in the UI is an API call** an embedder could make. | A screen brings its API operations with it. | The same walk; `@salsa/api`, generated from the document, is the app's only client. |
| **Few dependencies, a strict CSP, accessible.** | Dependencies are pinned and permissively licensed. The Content-Security-Policy is the same on every response. Every screen meets WCAG 2.2 AA, works from the keyboard, takes its words from a message catalogue, and has both themes and stable test ids. | `app.layout` (exact versions, licences, the tokens in both themes), `app.serve` (the CSP), `app-a11y.spec.ts` (axe on every route in both themes), `app-keyboard.spec.ts`, `app.messages` (the lint). |
| **Small.** | The JavaScript a first load needs stays under a budget, and so does the whole app. | `checks/53-the-app-shell-design-system/gate.sh`'s `bundle` budgets, gzipped: 60 kB for what `/app/` loads before any session, 350 kB for all of the app's JavaScript (the client's workers and WebAssembly aside), 16 kB of CSS. |

## The stack

**Preact 11, with JSX compiled by Vite's built-in Oxc transform, and nothing else at run time.**
TypeScript checks it; Vite builds it. There is no router, state, form or component library, and no
`preact/compat`: `app.rules` allows exactly `preact`, `preact/hooks` and `preact/jsx-runtime`.

Why Preact, among the candidates tried (no framework, Lit, Preact, Solid, Svelte, React, Vue; each
built the same screen and was served under Salsa's exact CSP):

- **The CSP.** Salsa's policy ends `require-trusted-types-for 'script'; trusted-types salsa`
  (`crates/salsa-edge/src/http.rs`). Lit, Solid and Svelte rendered nothing under it without a
  Trusted Types policy of their own, and Vue raised a violation on every load. Only Preact, React
  and no framework ran clean. A framework's own policy would also be one more name in the CSP of
  every site that embeds Salsa's elements.
- **The type check.** JSX is checked by the repository's own `tsc`. Lit's, Svelte's and Vue's
  templates need a checker of their own, which didn't run on the TypeScript version Salsa uses.
- **Size.** Preact was about 7 kB gzipped against React's 69, and is one MIT package with no build
  plugin.
- **Against no framework.** Forms drawn from a schema, tables, live lists and an agent's
  streaming steps need declarative rendering. Without a framework the app would have grown its
  own.

React is the fallback if Preact ever can't do what a screen needs: the components and hooks are
the same API, at about 62 kB more.

The app never uses `dangerouslySetInnerHTML` or any other HTML sink (`app.rules` fails on one), so
text from a target, an agent or the API is always set as text.

## Architecture

### Where it lives, and its build

- The source is `web/app/`: `index.html` (one module script and one stylesheet, nothing inline),
  `frame.html` (the iframe page an embedder frames, served at `/embed/frame`) and `src/`.
  Components and views are `.tsx`. Anything the unit tests import (`routes.ts`, `messages/`,
  `tickets.ts`, the models beside each view) is `.ts` with no JSX and no DOM, since Node runs the
  tests.
- `web/vite.app.config.ts` builds it into `web/dist/app/` (base `/app/`), after the packages
  (`npm --prefix web run build`). Nothing is inlined, so the CSP needs no exception.
- The build is tuned for size, and `vite.app.config.ts`'s opening comment lists each measure with
  what it saves. The main ones: JSX compiles to Preact's `h()` calls; `@salsa/client` and
  `@salsa/elements` are bundled from their sources, so a module the app and an element share is
  there once; the message catalogue is split so each chunk carries only its own words.
- `just bundle-size` prints the three budgets as the check reads them, the files each counts and
  their largest modules; `--against REV` shows where a change's bytes went.

**The chunks.** What a first paint needs is the entry: the shell, the design system, sign-in and
home. The rest loads on first use (`views/chunk.tsx`):

| Chunk | What is in it | Loaded |
|---|---|---|
| The person's views (`person-views.ts`) | Runs, the Inbox and a confirmation, Skills, Recordings, Preferences, Your agents, the consent page, home's task box, the workspace, the command palette | at the page's start, beside `me`, on every page for a signed-in person but a session's |
| The admin's views (`admin/views.tsx`) | Connections, Users, Agents, Nodes, Operations, Live sessions, the Audit log, the gallery | the first time one of their routes shows |
| The client (`@salsa/client` with `@salsa/elements`) | the terminal and desktop elements and the code behind them | the first time a session route shows, or once the page is idle |

Once the page is idle the shell loads the client anyway and calls its `prepareSessions()`, which
starts the workers, compiles the WebAssembly and makes the next session's key pair, so that
opening a target from home waits for none of it.

**The client's assets.** `@salsa/client`'s workers and WebAssembly files keep fixed names, so the
build copies them into `/app/assets/client-HASH/`, where HASH is taken from their content. The
session view hands that directory to each element as its `assets`.

### How it is served

The edge serves the app from the binary's built-in copy, or from `--web-root DIR` during
development (`crates/salsa-edge/src/http.rs`):

| Route | Answer |
|---|---|
| `GET /` | 303 to `/app/`, and `/?login_error=CODE`, where a sign-in that failed lands, to `/app/sign-in?login_error=CODE`. |
| `GET /app` | 308 to `/app/` |
| `GET /app/` and `GET /app/{*path}` | `index.html`, `Cache-Control: no-cache`, so every route of the app has a deep link. A path under `assets/` with no file is 404, never the page. |
| `GET /app/assets/{*path}` | the file, `public, max-age=31536000, immutable`: each name carries a hash of its content |
| `GET /app/sw.js`, `/app/manifest.webmanifest`, `/app/icons/{file}` | the service worker, the web app manifest and its icons, `no-cache` |

Every answer carries the CSP. The built-in copy's text and WebAssembly go as zstd to a browser
that accepts it, compressed once as the edge starts (`crates/salsa-edge/src/web_pack.rs`): about a
third of the bytes on a first load.

The app stays under `/app/` rather than at `/`, so its paths never meet the server's own (`/api/`,
`/auth/`, `/oauth/`, `/mcp`, `/embed/`, `/swp`), and an unknown path at the root is a 404, not the
app's page.

### Its parts

The views use the parts below them in this list; none of those reaches back up to a view.

1. **Routes** (`routes.ts`, no DOM): the route a URL names, a route's URL and title, which routes
   need a user, and `return_to` by the server's own rule. `navigate.ts` moves between them with
   the History API.
2. **Views:** the shell (`views/shell.tsx`, `views/nav.tsx`), and a directory for each area:
   `views/` (sign-in, first run, an invitation, home, Preferences, the states), `workspace/`
   (sessions), `runs/`, `skills/`, `confirms/` (the Inbox), `recordings/`, `mine/` (Your agents,
   the consent page), `palette/`, and for admins `admin/`, `agents/` and `oversight/`.
3. **The design system** (`ds/`): the tokens and the components (Conventions, below).
4. **The API client:** `@salsa/api`, generated from `api/openapi.json`, through the app's one
   instance (`api.ts`), which also turns an error into a person's words, tells the shell when a
   call finds the browser signed out, and asks for a passkey when the server wants a step-up
   (`step-up.ts`). `sign-in.ts` is the only other code that reaches the server, through the
   sign-in routes.
5. **The elements:** `<salsa-terminal>`, `<salsa-desktop>`, `<salsa-player>`, `<salsa-targets>`,
   `<salsa-recordings>` and `<salsa-agent>` from `@salsa/elements`, typed for JSX by
   `elements.d.ts`. They are the same elements an embedder gets
   ([the embedding guide](../guides/embedding.md)).

### Where state lives

- **The current user:** the shell loads `me` once and holds it in a context (`views/user.ts`). A
  call that answers 401 tells the shell the browser is signed out; no view handles that itself.
- **Each view's data:** in the view, by hooks. A list's search and filters are the URL's query, so
  a filtered list has a link and Back works.
- **What waits for the person:** one poller for the whole app (`confirms/waiting.ts`) follows
  `waiting_get`, a long poll that answers as soon as something changes and otherwise every 25 s.
  The navigation's counts, the tab's title, home, Runs and the Inbox all read it.
- **The workspace's tabs:** in the shell (`workspace/model.ts`), so that sessions outlive
  navigation. They aren't stored: a reload starts with none.
- **Preferences:** kept by the server per person (`preferences_get`, `preferences_put`), so they
  follow the person to another device: the escape chord, the keyboard layout, Cmd as Ctrl, whether
  Ctrl+K opens the search, sound in new desktops, screen-reader mode in new terminals, whether
  a click or a key on a desktop an agent is using takes it over, recent targets on home, and
  which news of their runs notifies them. Until they are read, the schema's
  defaults are in force.
- **The device's own choices** are in `localStorage`: the theme (`salsa.theme`, applied before
  the first render so it never flashes), whether the navigation is collapsed (`salsa.nav`,
  `salsa.nav.session`), hints already shown, the setup checklist hidden, Read aloud, Live
  sessions' view, and what the last connection learnt of WebTransport here
  (`salsa.transport.*`).
- **What a person typed but hasn't sent** (a task, a skill's changes) survives a sign-in that
  leaves the page, in the tab's `sessionStorage` for a short time (`kept.ts`). A skill's input
  values, any of which may be a secret, are never written.
- **Notifications:** `public/sw.js` shows a Web Push message as a notification and opens its link
  in the app; it handles no fetch. Preferences registers it and keeps the subscription at the
  server; turning notifications off, or signing out, removes it there. The manifest and icons make
  the app installable, which Safari on an iPhone or iPad requires before it offers Web Push.

### The shell

The navigation is a column beside the page (`views/nav.tsx`, `nav.ts`):

- **Its places:** Targets, Sessions (N) while a tab is open, Runs, Inbox, Recordings and Skills;
  under **Oversight**, Live sessions and Audit log for an admin or an auditor; and under
  **Administration**, for an admin, Connections, Users, Agents, Nodes and Operations. At its head are the button that
  collapses it, Salsa's mark (a link home) and the search (the command palette, also Ctrl+K). At
  its foot is the user's menu: the theme, Preferences, Your agents, Third-party notices and Sign
  out.
- **Its forms** follow the window's width. From 1024 px it is a column with names, which its
  button collapses to icons; the choice is kept on the device, separately for sessions (collapsed
  by default, so the screen has the room) and for every other page. From 640 px it is always the
  icons, and the button opens the whole navigation over the page. Under 640 px it is a bar across
  the top with a menu button.
- **The counts** on Runs and Inbox are badges whose box is the same size with or without a
  number, so nothing moves when something arrives. A count that rises is said once in a polite
  live region.
- **Keyboard:** a skip link is the first thing Tab reaches. Each navigation sets `document.title`
  (with `(N) ` in front while anything waits for the person) and moves the focus to the view's
  `h1`; a session's focus then goes into its element.
- **The states** every view shares (`views/states.tsx`): loading (the design system's skeleton), not found, forbidden, error
  with Retry, and offline, which retries by itself when the browser is back online.
- **Signed out,** a page has no navigation. Sign-in, first run and an invitation's page are each a
  card in the middle of the window.

### Routes

Every view has a deep link. `routes.ts` is the source; `routes.test.ts` keeps `match` and `href`
inverse.

| Path | View | For |
|---|---|---|
| `/app/` (`?q=`, `?folder=`) | home: Targets, with the task box, what needs the person and what runs now | a user |
| `/app/sign-in` (`?return_to=`, `?login_error=`) | sign-in | anyone |
| `/app/setup`, `/app/invite` (each `#code=`) | first run; an invitation's link | anyone |
| `/app/targets/NAME` (`?focus=agent`, `&run=`) | the workspace, NAME's tab | a user |
| `/app/sessions/ID?kind=terminal\|desktop` | the workspace, the joined session's tab | a user |
| `/app/runs`, `/app/inbox`, `/app/skills` | Runs, the Inbox, Skills | a user |
| `/app/confirmations/ID` | one confirmation: the link a held call gives | a user |
| `/app/recordings` (filters), `/app/recordings/ID` (`?run=`, `&at=`) | Recordings; a recording | a user |
| `/app/preferences`, `/app/me/agents` | Preferences; Your agents | a user |
| `/app/consent/ID` | an app's authorization request | a user |
| `/app/live`, `/app/audit` (filters) | Live sessions; the Audit log | an admin or an auditor |
| `/app/admin/targets` (`?q=`, `?folder=`), `/new` (`?from=`), `/NAME` | Connections; a new connection; one connection | an admin |
| `/app/admin/enrolment-keys` | Enrolment keys | an admin |
| `/app/admin/users` (`?q=`), `/app/admin/users/ID`, `/app/admin/roles` | Users; a user; Roles | an admin |
| `/app/admin/agents`, `/agents/new`, `/policy`, `/clients`, `/providers`, `/connector-tokens`, `/settings` | Agents: the agents (service principals), the policy, Apps (hosted clients), model providers, connector tokens, the server's settings | an admin |
| `/app/admin/nodes`, `/app/admin/operations` | Nodes; Operations | an admin |
| `/app/gallery` | the design system's gallery | anyone |
| anything else under `/app/` | not found | |

- Links are real links (`<a href>`). A click on one under `/app/` navigates in place, and Back and
  Forward work.
- A section's bare address (`/app/admin`, `/app/targets`, `/app/me`) goes where the navigation's
  item for it goes, so a URL trimmed to go up a level lands on a page.
- A view that needs a user and finds none replaces itself with `/app/sign-in?return_to=…`. The
  server applies the same rule to `return_to` as `routes.ts` does: a path under `/app/`, nothing
  else.
- Someone who isn't an admin sees the forbidden state at an admin route; the server answers 403
  to them anyway.

### Sign-in and first run

- **Sign-in** reads `GET /auth/methods` and offers the identity provider's link when there is one
  (**Continue with single sign-on**), and **Use a passkey** where the browser has passkeys. A
  failed sign-in says why, with Try again where another try can help. While first run is open
  nobody can sign in yet: the card says the server is new, and its primary action is **Set up
  this server**.
- **First run:** while the server has no admin, `salsa serve` prints
  `PUBLIC_URL/app/setup#code=CODE`. The view takes the code out of the URL at once, so it isn't in
  the history's addresses (the entry's state keeps it, for a reload), and doesn't ask for it: its
  form asks for an email and a name, and makes the first admin, a local account with a new
  passkey. Opened without a code, or with one the server refuses, it has a field for it. Home then
  shows that admin a checklist (a connection, a model provider, people with roles) until it is done
  or hidden.
- **An invitation's link** (`/app/invite#code=`) works the same way: the page says who is invited
  and by whom, and Add a passkey and sign in makes the account.
- **Step-up:** when the server refuses an admin's risky change, or a look at someone else's
  screen, with `step_up_required`, the shell's dialog asks for the person's passkey and the call
  is sent once more (`step-up.ts`, `views/step-up.tsx`).
- **A sign-in that ends while sessions are open** (a sign-out in another tab, or its expiry) keeps
  the workspace's tabs. Each session says it is paused, with a link to sign in in a new tab; the
  app's tabs tell each other of a sign-in over a `BroadcastChannel`, and the sessions resume.
  Signed in again as someone else, the page closes those tabs.

### The workspace

Every open session is a tab, as in a browser (`workspace/`).

- **The model** (`workspace/model.ts`, no DOM): one tab per target and one per joined session.
  Opening a route whose tab exists selects it. At most eight sessions are open at once
  (`MAX_SESSIONS`): each desktop holds a WebGL context, and Chromium discards the oldest beyond 16
  a page.
- **Sessions outlive navigation.** Going home, to Preferences or anywhere else keeps every tab's
  session open; the navigation's **Sessions (N)** leads back. A tab closes by its close button,
  Delete on the tab, the Session menu's Close, sign-out, or the page's unload.
- **Hidden tabs** tell their sessions so: a background desktop presents nothing and says so to
  the gateway, as a hidden browser tab does. Shown again, it presents at
  once.
- **The bar** is one line above the screen: the tab list and the selected session's actions. The
  selected tab says the session's name; the page's heading has it too, for a screen reader, and
  takes no room. A tab shows its kind, its name and a dot for its state (connecting, open,
  reconnecting, closed, failed, or waiting for the person); the state is read with the tab's name
  by a screen reader.
- **The actions:** Agent (shows the agent panel beside a target's session), Files (shows the
  target's files in the same place: one of the two at a time), Ask (a question about
  a desktop's screen), Full screen, and the **Session menu**, in four groups: what goes to the
  computer (Send Ctrl+Alt+Del, Send the Windows key, Send Alt+Tab and Paste from this computer for
  a desktop; Upload files… and Download files…), how the screen shows (Full
  screen with the mouse locked, Mute sound and Zoom for a desktop; Screen reader mode and Skipped
  lines… for a terminal), showing it to others (Copy join link and Share a watch link for people, a
  desktop's Teach a skill for an agent), and Details and Close. The escape
  chord leaves the session's full screen and gives the keyboard back to the page; the menu's foot
  says which chord it is.
- **The strip** under the bar appears when there is something to say: who watches, an agent
  session's lease with Pause, Take over and Hand back, an agent's request for a person, and for
  the person's own run its last step, Steps and Stop.
- **A desktop smaller than its pane** (one that keeps its own size) stands in the pane's middle,
  on whole device pixels (`@salsa/client`'s `middle`), with what is drawn over it (the pointer,
  marks). Around it is the page's colour, not a band of another; in full screen it is dark.
- **While it connects** the screen's place says so in one line, "Connecting to NAME…".
- **Over the screen:** a skeleton while it connects, a line while it reconnects, and once it has
  ended a card that says why, with Reopen (or Back to Targets when a reopen could only fail). The
  last screen stays under the card, dimmed.
- **The agent panel** is `<salsa-agent>`: the task and the provider, the run's state, its steps
  as a conversation, a held action's card with Confirm and Decline, and Stop.
- **Tickets.** The ticket source (`tickets.ts`) calls `launch_create` with the request and the
  browser's key; the server redeems the launch in the same request, so a session's connection
  waits for one round trip. Its failures become the library's `TicketError` codes, so the
  library's retry rules hold.
- **Join links** are `ORIGIN/app/sessions/ID?kind=terminal|desktop`. The kind is in the link
  because it decides the element before the join.

### The other views

Each is ordinary: it reads a list or a resource through `@salsa/api`, draws it with the design
system, and edits with the tag it read. The opening comment of each view's file says what it
shows and which operations it calls. What is particular:

- **Home** draws the targets with `<salsa-targets>`, the picker an embedder gets. Above them are
  the task box ("What should an agent do?"), what needs the person, what runs now, and the
  person's recent targets.
- **The Inbox** lists confirmations as cards (`confirms/card.tsx`): who wants to do what, on which
  target, why in the agent's own words, a desktop action's screen with a mark where it acts, and
  Confirm and Decline. In the list a card is compact: a long detail is its first lines, with the
  whole a press away, and the screen is a small picture that a press enlarges. A confirmation
  also has a page of its own, which a held call links to, where both are whole.
- **Recordings** verifies a recording before it plays it: `recording_get` says how many segments
  verify and by which anchor, and a recording that fails has no player. The player is
  `<salsa-player>`, fed by `@salsa/api`; beside an agent's recording are its calls, each a seek.
- **A connection's form is built from the schema,** never by hand: `admin/schema-form.ts` builds
  a tree from `@salsa/api`'s `TargetSettingsSchema` and fails the build on a keyword it doesn't
  know, and `schema-form.tsx` draws it. Labels are the catalogue's `target.field.<path>`; a unit
  test fails on a member without one. Validation is the server's: each field error of a 400 shows
  at its field and in the form's summary.
- **Secrets are never read back.** A secret's value lives in its dialog's state and is dropped on
  save or cancel. The same holds for a new service principal's key (made in the browser with
  WebCrypto; only the public key is sent), a connector token and an invitation's link, each shown
  once.
- **Live sessions** reads its list again every 1.5 s and each shown row's thumbnail every
  second. Watch is the workspace's join route, so the admin attaches as a viewer whom the
  session's participants see, and the server audits it.
- **The command palette** (`palette/`) finds targets, runs, the navigation's places and actions
  from a few letters, from any page.

## Conventions

### Components

- Every control is complete from the keyboard, has an accessible name and shows a focus ring
  (`:focus-visible`). Native elements come first (`<button>`, `<input>`, `<a href>`, `<dialog>`,
  `<table>`, `<select>`); ARIA only where HTML has nothing (the menu, the tabs).
- Test ids are stable: `app-…` in the views, `gallery-…` in the gallery. A test finds things by
  them, never by text or class.
- Every component is shown in its states in **the gallery** (`/app/gallery`), which is static so
  that its screenshots are stable. A new component joins the gallery in the change that adds it.

| Component (`ds/`) | What it keeps |
|---|---|
| Button | A native `<button>`. `busy` sets `aria-busy`, keeps the focus and ignores activation. `primary`, `secondary`, `quiet`, `danger`; an icon-only button's label is its accessible name and tooltip. |
| Field, Select, Radio group, Checkbox group | A visible label; the description and error tied by `aria-describedby`; an error sets `aria-invalid`. |
| Form | `<form novalidate>`. When errors come, a summary above the fields takes the focus, and each error links to its field. |
| Table | A native table with a caption, column and row headers, and actions named for their row (`Delete NAME`). It scrolls sideways in its own focusable region; the page never does. |
| Dialog | A native `<dialog>` opened with `showModal()`. The focus goes to its first field, or to Cancel in a destructive one, and returns to the opener on close. Escape cancels; a click outside doesn't, so typed text isn't lost. |
| Menu | The WAI-ARIA menu button pattern, with radio and checkbox items. |
| Tabs | The WAI-ARIA tabs pattern with automatic activation; Delete closes a tab where the caller allows. |
| Toast | A `role="status"` list. A toast hides after 5 s unless the pointer or the focus is on it, or it has an action; at most three show; none takes the focus. |
| Pill, Badge, Card | A state in a word with its tone's colour; a count; a raised surface. |
| Page header, Empty state, Skeleton | A page's `h1` with a line on what the page is for and its main action; what an empty list shows; a list's loading. |
| Icon | Inline SVG, `aria-hidden`. The icons are Lucide's (ISC), vendored in `ds/icons/` with their licence, only those the app draws. |

### Tokens and themes

`web/app/src/ds/tokens.css` defines CSS custom properties, one set for `[data-theme="light"]` and
one for `[data-theme="dark"]`: the neutrals (`--salsa-color-bg`, `-surface`, `-sunken`, `-text`,
`-text-muted`, `-border`, `-border-subtle`), the accent and the focus ring, the four statuses
(success, warning, danger, info, each with a text-on and a subtle variant), type, spacing, radius,
two shadows, and one motion time and its curve.

Text meets 4.5:1 on each surface, and the focus ring and a control's border 3:1, in both themes
(`ds/tokens.test.ts` computes them). Styles use the tokens alone, never a colour of their own.
The names are a contract: the elements read the same tokens, an embedding page sets them, and the
[embedding guide](../guides/embedding.md) documents them (`checks/embed/theme.py` holds the guide
to the elements' defaults).

### The look

- **Three layers of calm neutrals.** The page; a raised surface for what groups or is typed in
  (the navigation, cards, tables, menus, dialogs, buttons, fields); a sunken one for what is quoted
  or can't be changed (code, a read-only or disabled field, a segmented control's track). Light
  lines part rows and outline cards; the stronger border is a control's boundary.
- **One accent,** for a view's primary action and the current place. Nothing else is
  accent-coloured but a link.
- **Status has a colour and a word.** The colour never says it alone.
- **Type.** Five sizes: 13, 14, 16, 20 and 24 px at the browser's default. The body is the second;
  controls' labels, tables and dense text are the smallest, in the medium weight; a page's title
  is the fourth. Numbers that line up are tabular. Ids, addresses and commands are in the mono
  font.
- **Fields.** The surface inside the control's border, which darkens under the pointer and takes
  the focus ring's colour with the focus. A segmented control's chosen part is raised to the
  surface, neutral.
- **Focus.** A ring on a control a keyboard reached. A page's heading, focused when the page
  opens so that a screen reader starts there, shows none.
- **A shadow means it floats:** menus, toasts and dialogs, and nothing in the page's flow.
- **Buttons.** `primary` once in a view, for its main action; `secondary` for the rest; `quiet`
  for what repeats in a row or a toolbar; `danger` for what destroys.
- **Icons** stand beside a name, or in a control that has one. Never alone as the only sign.
- **Motion** is one short time (140 ms) on one curve, for a hover, a press and what opens, and none
  under `prefers-reduced-motion`.

The elements draw themselves in their shadow roots by the same rules on the same tokens, so an
embedder's page has the look too.

### Messages

Every string a person sees (text, `aria-label`s, titles, placeholders, errors) comes from
`web/app/src/messages/en.ts` through `t(key, params)`. Keys are dotted lowercase
(`home.search.label`); a value is a string with `{name}` placeholders, or a plural `{one, other}`
chosen by `Intl.PluralRules`. Data stays data: target names, emails and the server's codes. A
server's code is shown through the catalogue's word for it when there is one, else a fallback that
names the code.

`web/scripts/messages-lint.mjs` (`npm --prefix web run lint:messages`, the check `app.messages`)
fails on text in JSX, or a literal given to a user-text attribute, outside `messages/`. It has no
way to switch itself off. A message is added to `en.ts` alone; the build works out which chunk
needs it.

### The API

The app's operations follow the conventions that `api/openapi.json`'s description sets out, and
the check `api.conventions` holds every operation to them:

- **Errors** are RFC 9457 problem details with a `code` to switch on; a 400's `errors` name the
  parameter or the JSON Pointer at fault, which is how a form puts an error at its field.
- **Lists** answer `{items, next_cursor}` and take `limit` and an opaque `cursor`. Filters are
  query parameters named after the field, and `q` searches text. An unknown parameter is a 400.
- **Edits** are conditional. A `GET` answers a strong `ETag`, which the representation repeats in
  an `etag` member (a list's items too). A create sends `If-None-Match: *`; a replace or a delete
  sends `If-Match`. Without either the answer is 428; with an old tag 412 `stale`, which the app
  shows as an alert with Reload.
- **Administration** is under `/api/v1/admin/`, and answers 403 to anyone who isn't an admin
  before it reads anything else.

**The `session` scheme.** A browser's sign-in is a security scheme of the API: the cookie
`__Host-salsa_session` from a same-origin page (`Sec-Fetch-Site: same-origin`, or `none` for a
`GET`; a missing header counts as cross-site). An operation takes it only if its own `security`
names it. An `Authorization` header is authenticated by itself alone, never with the cookie.

**Adding an operation.** Every action a new screen takes gets an operation in the same change,
under the conventions, with `security` naming `dpop` too unless only a browser can make the call.
Then `just sdk-gen` regenerates `@salsa/api` and the Python SDK.

**The sign-in routes** aren't API operations: each answers a browser and sets or reads its
cookie. `sign-in.ts` names exactly these, and `app.rules` holds the list: `GET /auth/methods`,
`GET /auth/oidc/start`, `POST /auth/passkey/start` and `/finish`, `POST /auth/setup/start` and
`/finish` (first run), `POST /auth/invite/start` and `/finish`, `POST /auth/step-up/start` and
`/finish`, and `POST /auth/logout`.

### Tests

- **Unit** (`node --test`, `web/app/src/**/*.test.ts`): everything with no DOM: routes and
  `return_to`, messages, the ticket source, the schema form's model, the workspace's model, and
  the models beside each view.
- **End to end** (`web/tests/e2e/app-*.spec.ts`, Playwright): every route by deep link, sign-in
  through the test server's identity provider, sessions in tabs, each view's actions,
  keyboard-only walks, and the contract's walk. A test with more than one tab locates inside its
  panel.
- **axe** (`app-a11y.spec.ts`): WCAG 2.0 to 2.2 A and AA and best practice, on every route in
  both themes. A failing rule is fixed in the markup or the tokens, never turned off.
- **Screenshots** (`app-gallery.spec.ts`): the whole gallery in both themes against committed
  baselines. Update them only for a deliberate change of the design system, and commit both.
- **The measure** (`app-perf.spec.ts`): home's first list and a terminal's first picture from a
  click, against limits, and the bundles' budgets.

### Dependencies

Pinned exactly in `web/package.json`, with licences that suit what ships (`app.layout` checks
both). The app ships Preact (MIT) beside Salsa's own packages; axe-core (MPL-2.0) is a test tool
that never ships. A new dependency needs a reason that would stand in this page.

## What isn't there yet

- **Translations.** Only English ships. Every string is in the catalogue, so a language can be
  added, but none is.
- **More than one session on a target in one workspace.** A target has one tab.
- **Tabs that survive a reload.** A reload starts with no tabs. Tabs aren't shared between
  windows, and several sessions can't be shown side by side.
- **More than eight sessions in a window.**
- **The identity provider and the server's settings set from the app.** Settings shows what the
  server started with, read-only; only the mail server is set there. The configuration file and
  `salsa serve`'s flags are the source.
- **An audit entry's proof checked in the page.** The Audit log lists and exports entries;
  verifying the chain is the CLI's.
