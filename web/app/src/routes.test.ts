// The app's routes and return_to.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type Route, VIEWS, href, isAdmin, isAgents, isPeople, isWorkspace, match, needsUser, returnTo, sectionOf, signInFor, titleOf } from './routes.ts';

test('each route matches its paths, and anything else under /app/ is not found', () => {
  assert.deepEqual(match('/app/'), { view: 'home', q: '' });
  assert.deepEqual(match('/app/', '?q=dev%20vnc'), { view: 'home', q: 'dev vnc' });
  assert.deepEqual(match('/app/sign-in'), { view: 'sign-in', returnTo: null, loginError: null });
  assert.deepEqual(match('/app/sign-in', '?return_to=%2Fapp%2Ftargets%2Fdev-ssh&login_error=login_denied'), {
    view: 'sign-in',
    returnTo: '/app/targets/dev-ssh',
    loginError: 'login_denied',
  });
  // A return_to the server would refuse is dropped.
  assert.deepEqual(match('/app/sign-in', '?return_to=%2F%2Fevil.example'), { view: 'sign-in', returnTo: null, loginError: null });
  assert.deepEqual(match('/app/targets/dev-ssh'), { view: 'session', target: 'dev-ssh' });
  assert.deepEqual(match('/app/targets/a%20b'), { view: 'session', target: 'a b' });
  assert.deepEqual(match('/app/gallery'), { view: 'gallery' });
  for (const path of ['/app/targets/', '/app/targets/a/b', '/app/targets/%zz', '/app/gallery/', '/app/nope', '/app/sign-in/x', '/app', '/', '/apps/']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  // Each route's URL matches it again.
  for (const route of [
    { view: 'home', q: '' },
    { view: 'home', q: 'a b&c' },
    { view: 'home', q: '', folder: 'floor-3/east' },
    { view: 'home', q: 'pc', folder: 'floor-3' },
    { view: 'sign-in', returnTo: '/app/targets/x?y=1', loginError: 'login_failed' },
    { view: 'sign-in', returnTo: null, loginError: null },
    { view: 'session', target: 'dev ssh/x' },
    { view: 'gallery' },
  ] as const) {
    const url = new URL(href(route), 'https://h');
    assert.deepEqual(match(url.pathname, url.search), route);
  }
  assert.equal(href({ view: 'session', target: 'dev-ssh' }), '/app/targets/dev-ssh');
  // A run's Reply and Steps: the target's agent panel with the focus; any other value is the plain route.
  assert.equal(href({ view: 'session', target: 'dev-ssh', focus: 'agent' }), '/app/targets/dev-ssh?focus=agent');
  assert.deepEqual(match('/app/targets/dev-ssh', '?focus=agent'), { view: 'session', target: 'dev-ssh', focus: 'agent' });
  assert.deepEqual(match('/app/targets/dev-ssh', '?focus=nope'), { view: 'session', target: 'dev-ssh' });
  // A run's Steps and Reply name the run, which needn't be the target's newest.
  const run = 'ru-0123456789abcdef01234567';
  assert.equal(href({ view: 'session', target: 'dev-ssh', focus: 'agent', run }), `/app/targets/dev-ssh?focus=agent&run=${run}`);
  assert.deepEqual(match('/app/targets/dev-ssh', `?focus=agent&run=${run}`), { view: 'session', target: 'dev-ssh', focus: 'agent', run });
  assert.deepEqual(match('/app/targets/dev-ssh', '?focus=agent&run=nope'), { view: 'session', target: 'dev-ssh', focus: 'agent' });
  assert.deepEqual(match('/app/targets/dev-ssh', `?run=${run}`), { view: 'session', target: 'dev-ssh' });
  assert.equal(href({ view: 'home', q: 'vnc' }), '/app/?q=vnc');
  // A folder is the query's `folder`; an empty one is none.
  assert.equal(href({ view: 'home', q: 'vnc', folder: 'floor-3/east' }), '/app/?folder=floor-3%2Feast&q=vnc');
  assert.deepEqual(match('/app/', '?folder='), { view: 'home', q: '' });
  assert.deepEqual(
    ['home', 'sign-in', 'session', 'gallery', 'not-found'].map((v) => needsUser(match(v === 'home' ? '/app/' : v === 'session' ? '/app/targets/x' : `/app/${v}`))),
    [true, false, true, false, false],
  );
  assert.deepEqual(titleOf({ view: 'session', target: 'dev-ssh' }), { text: 'dev-ssh' });
  assert.deepEqual(titleOf({ view: 'home', q: '' }), { key: 'home.title' });
});

test("the admin's routes: the list, a new target (or a copy), and a target", () => {
  assert.deepEqual(match('/app/admin/targets'), { view: 'admin-targets', q: '' });
  assert.deepEqual(match('/app/admin/targets', '?q=lab'), { view: 'admin-targets', q: 'lab' });
  assert.deepEqual(match('/app/admin/targets/new'), { view: 'admin-new', from: null });
  assert.deepEqual(match('/app/admin/targets/new', '?from=lab-vnc'), { view: 'admin-new', from: 'lab-vnc' });
  assert.deepEqual(match('/app/admin/targets/lab-ssh'), { view: 'admin-target', name: 'lab-ssh' });
  for (const path of ['/app/admin', '/app/admin/', '/app/admin/targets/', '/app/admin/targets/a/b', '/app/admin/targets/%zz', '/app/admin/x']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  for (const route of [
    { view: 'admin-targets', q: '' },
    { view: 'admin-targets', q: 'a b&c' },
    { view: 'admin-targets', q: '', folder: 'floor-3/east' },
    { view: 'admin-targets', q: 'pc', folder: 'floor-3' },
    { view: 'admin-new', from: null },
    { view: 'admin-new', from: 'lab-vnc' },
    { view: 'admin-target', name: 'lab-ssh' },
    // A target named new isn't the new target's form.
    { view: 'admin-target', name: 'new' },
  ] as const) {
    const url = new URL(href(route), 'https://h');
    assert.deepEqual(match(url.pathname, url.search), route);
    assert.equal(needsUser(route), true);
  }
  assert.deepEqual(titleOf({ view: 'admin-targets', q: '' }), { key: 'admin.title' });
  assert.deepEqual(titleOf({ view: 'admin-new', from: 'x' }), { key: 'admin.new.title' });
  assert.deepEqual(titleOf({ view: 'admin-target', name: 'lab-ssh' }), { text: 'lab-ssh' });
});

test('a return_to is a path under /app/, and anything else is refused', () => {
  for (const ok of ['/app/', '/app/targets/dev-ssh', '/app/targets/dev-ssh?x=1&y=%2F', '/app/?q=a..b', '/app/a.b/c..d', `/app/${'a'.repeat(1019)}`]) {
    assert.equal(returnTo(ok), ok, ok);
  }
  for (const bad of [
    '', '/app', '/apps/', '/', 'app/', '//evil.example/app/', 'https://evil.example/app/', '/app//x', '/app/x#y',
    '/app/x\\y', '/app/a b', '/app/é', '/app/../index.html', '/app/./x', '/app/x/..', '/app/%2e%2e/x', '/app/.%2E/x',
    '/app/%2F%2Fevil.example', '/app/%2f/x', '/app/x%5Cy', '/app/x%5c',
    '/app/\u007f', `/app/${'a'.repeat(1020)}`,
  ]) {
    assert.equal(returnTo(bad), null, bad);
  }
  assert.equal(signInFor('/app/targets/dev-ssh'), '/app/sign-in?return_to=%2Fapp%2Ftargets%2Fdev-ssh');
  assert.equal(signInFor('//evil'), '/app/sign-in');
});

test('the session, join and preferences routes round-trip, and a join needs its kind', () => {
  assert.deepEqual(match('/app/sessions/abc-1', '?kind=terminal'), { view: 'join', session: 'abc-1', kind: 'terminal' });
  assert.deepEqual(match('/app/sessions/abc-1', '?kind=desktop'), { view: 'join', session: 'abc-1', kind: 'desktop' });
  assert.deepEqual(match('/app/preferences'), { view: 'preferences' });
  // A join without a valid kind, or with a bad id, is not found.
  for (const [path, search] of [
    ['/app/sessions/abc-1', ''],
    ['/app/sessions/abc-1', '?kind=ssh'],
    ['/app/sessions/abc-1', '?kind='],
    ['/app/sessions/', '?kind=terminal'],
    ['/app/sessions/a/b', '?kind=terminal'],
    ['/app/sessions/%zz', '?kind=terminal'],
    ['/app/sessions', '?kind=terminal'],
    ['/app/preferences/', ''],
  ] as const) {
    assert.deepEqual(match(path, search), { view: 'not-found' }, `${path}${search}`);
  }
  for (const route of [
    { view: 'session', target: 'dev-ssh' },
    { view: 'session', target: 'dev-ssh', focus: 'agent' },
    { view: 'session', target: 'dev-ssh', focus: 'agent', run: 'ru-0123456789abcdef01234567' },
    { view: 'join', session: 'abc-1', kind: 'terminal' },
    { view: 'join', session: 'a b/c', kind: 'desktop' },
    { view: 'join', session: 'abc-1', kind: 'desktop', unlisted: true },
    { view: 'preferences' },
  ] as const) {
    const url = new URL(href(route), 'https://h');
    assert.deepEqual(match(url.pathname, url.search), route);
    assert.equal(needsUser(route), true);
  }
  assert.equal(href({ view: 'join', session: 'abc-1', kind: 'terminal' }), '/app/sessions/abc-1?kind=terminal');
  // Invisible monitoring: an admin's unlisted watch says so, and only `1` does.
  assert.equal(href({ view: 'join', session: 'abc-1', kind: 'terminal', unlisted: true }), '/app/sessions/abc-1?kind=terminal&unlisted=1');
  assert.deepEqual(match('/app/sessions/abc-1', '?kind=terminal&unlisted=true'), { view: 'join', session: 'abc-1', kind: 'terminal' });
  assert.equal(href({ view: 'preferences' }), '/app/preferences');
  assert.deepEqual(titleOf({ view: 'join', session: 'abc-1', kind: 'desktop' }), { key: 'workspace.join.title', params: { id: 'abc-1' } });
  assert.deepEqual(titleOf({ view: 'preferences' }), { key: 'prefs.title' });
});

test("the first-run, users, user and roles routes round-trip, and the admin's need an admin", () => {
  const ID = 'u-0123456789abcdef01234567';
  assert.deepEqual(match('/app/setup'), { view: 'first-run' });
  // The code is the fragment's, never the route's: a query is ignored.
  assert.deepEqual(match('/app/setup', '?code=X'), { view: 'first-run' });
  assert.deepEqual(match('/app/admin/users'), { view: 'admin-users', q: '' });
  assert.deepEqual(match('/app/admin/users', '?q=alice'), { view: 'admin-users', q: 'alice' });
  assert.deepEqual(match(`/app/admin/users/${ID}`), { view: 'admin-user', id: ID });
  assert.deepEqual(match('/app/admin/roles'), { view: 'admin-roles' });
  for (const path of ['/app/setup/', '/app/setup/x', '/app/admin/users/', '/app/admin/users/alice', '/app/admin/users/u-0123', `/app/admin/users/${ID}/x`, `/app/admin/users/${ID.toUpperCase()}`, '/app/admin/roles/', '/app/admin/roles/ops']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  for (const route of [
    { view: 'admin-users', q: '' },
    { view: 'admin-users', q: 'a b&c' },
    { view: 'admin-user', id: ID },
    { view: 'admin-roles' },
  ] as const) {
    const url = new URL(href(route), 'https://h');
    assert.deepEqual(match(url.pathname, url.search), route);
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), true);
    assert.equal(isPeople(route), true);
  }
  const setup = { view: 'first-run' } as const;
  assert.deepEqual(match(href(setup)), setup);
  assert.equal(href(setup), '/app/setup');
  assert.equal(needsUser(setup), false);
  assert.equal(isAdmin(setup), false);
  // Connections' routes are the admin's, but not the people's.
  for (const route of [{ view: 'admin-targets', q: '' }, { view: 'admin-new', from: null }, { view: 'admin-target', name: 'x' }, { view: 'admin-keys' }] as const) {
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), true);
    assert.equal(isAgents(route), false);
    assert.equal(isPeople(route), false);
  }
  assert.equal(href({ view: 'admin-users', q: 'nina' }), '/app/admin/users?q=nina');
  assert.deepEqual(titleOf(setup), { key: 'first-run.title' });
  // An invitation's link: its code is the fragment's too, and it needs nobody.
  const invite = { view: 'invite' } as const;
  assert.deepEqual(match('/app/invite'), invite);
  assert.deepEqual(match('/app/invite', '?code=X'), invite);
  assert.deepEqual(match('/app/invite/x'), { view: 'not-found' });
  assert.equal(href(invite), '/app/invite');
  assert.equal(needsUser(invite), false);
  assert.equal(isAdmin(invite), false);
  assert.deepEqual(titleOf(invite), { key: 'invite.title' });
  assert.deepEqual(titleOf({ view: 'admin-users', q: '' }), { key: 'users.title' });
  assert.deepEqual(titleOf({ view: 'admin-user', id: ID }), { key: 'users.user.title', params: { id: ID } });
  assert.deepEqual(titleOf({ view: 'admin-roles' }), { key: 'roles.title' });
});

test("the agents and policy routes round-trip, are the admin's, and the banner's Agents", () => {
  assert.deepEqual(match('/app/admin/agents'), { view: 'admin-agents' });
  assert.deepEqual(match('/app/admin/agents/new'), { view: 'admin-agent-new' });
  assert.deepEqual(match('/app/admin/policy'), { view: 'admin-policy' });
  for (const path of ['/app/admin/agents/', '/app/admin/agents/x', '/app/admin/agents/new/x', '/app/admin/policy/', '/app/admin/policy/check']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  for (const route of [{ view: 'admin-agents' }, { view: 'admin-agent-new' }, { view: 'admin-policy' }] as const) {
    assert.deepEqual(match(href(route)), route);
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), true);
    assert.equal(isAgents(route), true);
    assert.equal(isPeople(route), false);
  }
  for (const route of [{ view: 'admin-targets', q: '' }, { view: 'admin-roles' }, { view: 'home', q: '' }] as const) {
    assert.equal(isAgents(route), false);
  }
  assert.equal(href({ view: 'admin-policy' }), '/app/admin/policy');
  assert.deepEqual(titleOf({ view: 'admin-agents' }), { key: 'agents.title' });
  assert.deepEqual(titleOf({ view: 'admin-agent-new' }), { key: 'agents.new.title' });
  assert.deepEqual(titleOf({ view: 'admin-policy' }), { key: 'policy.title' });
});

test("agents' access for admins' routes round-trip, are the admin's, and the banner's Agents", () => {
  assert.deepEqual(match('/app/admin/clients'), { view: 'admin-clients' });
  assert.deepEqual(match('/app/admin/providers'), { view: 'admin-providers' });
  assert.deepEqual(match('/app/admin/connector-tokens'), { view: 'admin-tokens' });
  assert.deepEqual(match('/app/admin/settings'), { view: 'admin-settings' });
  for (const path of ['/app/admin/clients/', '/app/admin/clients/x', '/app/admin/connector-tokens/ct-1', '/app/admin/settings/x']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  for (const route of [{ view: 'admin-clients' }, { view: 'admin-tokens' }, { view: 'admin-settings' }] as const) {
    assert.deepEqual(match(href(route)), route);
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), true);
    assert.equal(isAgents(route), true);
    assert.equal(isPeople(route), false);
  }
  assert.equal(href({ view: 'admin-tokens' }), '/app/admin/connector-tokens');
  assert.deepEqual(titleOf({ view: 'admin-clients' }), { key: 'clients.title' });
  assert.deepEqual(titleOf({ view: 'admin-providers' }), { key: 'providers.title' });
  assert.equal(href({ view: 'admin-providers' }), '/app/admin/providers');
  assert.deepEqual(titleOf({ view: 'admin-tokens' }), { key: 'tokens.title' });
  assert.deepEqual(titleOf({ view: 'admin-settings' }), { key: 'settings.title' });
});

test('the recordings and recording routes round-trip with their filters', () => {
  const none = { q: null, principal: null, target: null, kind: null, from: null, to: null };
  assert.deepEqual(match('/app/recordings'), { view: 'recordings', filter: none });
  assert.deepEqual(match('/app/recordings', '?target=dev-vnc&kind=desktop&from=2026-11-23&to=2026-11-23'), {
    view: 'recordings',
    filter: { ...none, target: 'dev-vnc', kind: 'desktop', from: '2026-11-23', to: '2026-11-23' },
  });
  const id = 's-0123456789abcdef01234567';
  assert.deepEqual(match(`/app/recordings/${id}`), { view: 'recording', id });
  // Only `s-` and 24 lowercase hex digits are a recording.
  for (const path of ['/app/recordings/s-0123', '/app/recordings/S-0123456789ABCDEF01234567', `/app/recordings/${id}/`, '/app/recordings/', `/app/recordings/${id}x`]) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  for (const route of [
    { view: 'recordings', filter: none },
    { view: 'recordings', filter: { q: 'a b&c', principal: 'u-0123456789abcdef01234567', target: 'dev ssh', kind: 'agent', from: '2026-11-01', to: '2026-11-30' } },
    { view: 'recordings', filter: { ...none, principal: 'ct-1/for:u-1' } },
    { view: 'recording', id },
  ] as const) {
    const url = new URL(href(route), 'https://salsa.example');
    assert.deepEqual(match(url.pathname, url.search), route, href(route));
  }
  assert.equal(href({ view: 'recordings', filter: none }), '/app/recordings');
  assert.equal(href({ view: 'recording', id }), `/app/recordings/${id}`);
  // Both need a user; neither is an admin's.
  for (const route of [{ view: 'recordings', filter: none }, { view: 'recording', id }] as const) {
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), false);
  }
  assert.deepEqual(titleOf({ view: 'recordings', filter: none }), { key: 'recordings.title' });
  assert.deepEqual(titleOf({ view: 'recording', id }), { key: 'recording.title', params: { id } });
});

test("a person's own agents' route round-trips and needs a user, and isn't the admin's", () => {
  assert.deepEqual(match('/app/me/agents'), { view: 'mine' });
  for (const path of ['/app/me/agents/', '/app/me', '/app/me/agents/x']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  assert.equal(href({ view: 'mine' }), '/app/me/agents');
  assert.equal(needsUser({ view: 'mine' }), true);
  assert.equal(isAdmin({ view: 'mine' }), false);
  assert.equal(isAgents({ view: 'mine' }), false);
  assert.deepEqual(titleOf({ view: 'mine' }), { key: 'mine.title' });
});

test("the consent page's route round-trips, needs a user, and is a sign-in's way back", () => {
  const id = 'Abc-_0123456789abcdefghijklmnopqrstuvwxyzABC';
  assert.deepEqual(match(`/app/consent/${id}`), { view: 'consent', id });
  for (const path of ['/app/consent', '/app/consent/', `/app/consent/${id}/x`]) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  assert.equal(href({ view: 'consent', id }), `/app/consent/${id}`);
  assert.equal(needsUser({ view: 'consent', id }), true);
  assert.equal(isAdmin({ view: 'consent', id }), false);
  assert.deepEqual(titleOf({ view: 'consent', id }), { key: 'consent.title' });
  assert.equal(signInFor(`/app/consent/${id}`), `/app/sign-in?return_to=%2Fapp%2Fconsent%2F${id}`);
});

test("the inbox's and a confirmation's routes round-trip, need a user, and are a sign-in's way back", () => {
  const id = 'ap-0123456789abcdef01234567';
  assert.deepEqual(match('/app/inbox'), { view: 'inbox' });
  assert.deepEqual(match(`/app/confirmations/${id}`), { view: 'confirm', id });
  for (const path of ['/app/inbox/', '/app/confirmations', '/app/confirmations/', `/app/confirmations/${id}/x`]) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  assert.equal(href({ view: 'inbox' }), '/app/inbox');
  assert.equal(href({ view: 'confirm', id }), `/app/confirmations/${id}`);
  assert.equal(href({ view: 'confirm', id: 'a/b' }), '/app/confirmations/a%2Fb');
  for (const route of [{ view: 'inbox' }, { view: 'confirm', id }] as const) {
    assert.equal(needsUser(route), true);
    assert.equal(isAdmin(route), false);
    assert.equal(isWorkspace(route), false);
  }
  assert.deepEqual(titleOf({ view: 'inbox' }), { key: 'inbox.title' });
  assert.deepEqual(titleOf({ view: 'confirm', id }), { key: 'confirm.title' });
  // The link a held call gives, signed out: sign-in, then back to it.
  assert.equal(signInFor(`/app/confirmations/${id}`), `/app/sign-in?return_to=%2Fapp%2Fconfirmations%2F${id}`);
  assert.deepEqual(match('/app/sign-in', `?return_to=%2Fapp%2Fconfirmations%2F${id}`), {
    view: 'sign-in',
    returnTo: `/app/confirmations/${id}`,
    loginError: null,
  });
});

test("the runs view's route round-trips, needs a user, and is a sign-in's way back", () => {
  assert.deepEqual(match('/app/runs'), { view: 'runs' });
  for (const path of ['/app/runs/', '/app/runs/ru-0123456789abcdef01234567']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  assert.equal(href({ view: 'runs' }), '/app/runs');
  assert.equal(needsUser({ view: 'runs' }), true);
  assert.equal(isAdmin({ view: 'runs' }), false);
  assert.equal(isWorkspace({ view: 'runs' }), false);
  assert.deepEqual(titleOf({ view: 'runs' }), { key: 'runs.title' });
  assert.equal(signInFor('/app/runs'), '/app/sign-in?return_to=%2Fapp%2Fruns');
});

test("the skills' route round-trips, needs a user, and is a sign-in's way back", () => {
  assert.deepEqual(match('/app/skills'), { view: 'skills' });
  for (const path of ['/app/skills/', '/app/skills/restart']) {
    assert.deepEqual(match(path), { view: 'not-found' }, path);
  }
  assert.equal(href({ view: 'skills' }), '/app/skills');
  assert.equal(needsUser({ view: 'skills' }), true);
  assert.equal(isAdmin({ view: 'skills' }), false);
  assert.deepEqual(titleOf({ view: 'skills' }), { key: 'skills.title' });
  assert.equal(signInFor('/app/skills'), '/app/sign-in?return_to=%2Fapp%2Fskills');
});

test('VIEWS names every view once, as the routes match them (app-a11y.spec.ts runs axe on each)', () => {
  assert.equal(new Set(VIEWS).size, VIEWS.length);
  assert.equal(VIEWS.length, 35);
  for (const path of ['', 'sign-in', 'setup', 'invite', 'gallery', 'inbox', 'runs', 'skills', 'admin/settings', 'audit', 'nothing/here']) {
    assert.ok(VIEWS.includes(match(`/app/${path}`).view), path);
  }
});

test("each view whose route is the view alone has its path and its title, both ways", () => {
  const plain = [
    ['gallery', 'gallery', 'gallery.title'],
    ['first-run', 'setup', 'first-run.title'],
    ['invite', 'invite', 'invite.title'],
    ['preferences', 'preferences', 'prefs.title'],
    ['mine', 'me/agents', 'mine.title'],
    ['inbox', 'inbox', 'inbox.title'],
    ['runs', 'runs', 'runs.title'],
    ['skills', 'skills', 'skills.title'],
    ['admin-roles', 'admin/roles', 'roles.title'],
    ['admin-agents', 'admin/agents', 'agents.title'],
    ['admin-agent-new', 'admin/agents/new', 'agents.new.title'],
    ['admin-policy', 'admin/policy', 'policy.title'],
    ['admin-clients', 'admin/clients', 'clients.title'],
    ['admin-providers', 'admin/providers', 'providers.title'],
    ['admin-tokens', 'admin/connector-tokens', 'tokens.title'],
    ['admin-settings', 'admin/settings', 'settings.title'],
    ['admin-nodes', 'admin/nodes', 'nodes.title'],
    ['admin-operations', 'admin/operations', 'ops.title'],
    ['admin-keys', 'admin/enrolment-keys', 'keys.title'],
    ['live', 'live', 'live.title'],
  ] as const;
  for (const [view, path, key] of plain) {
    assert.equal(href({ view }), `/app/${path}`, view);
    assert.deepEqual(match(`/app/${path}`), { view }, path);
    assert.deepEqual(match(`/app/${path}`, '?q=x'), { view }, path);
    assert.deepEqual(titleOf({ view }), { key }, view);
  }
  // A plain path with more after it is no route of its own.
  assert.deepEqual(match('/app/live/x'), { view: 'not-found' });
  assert.deepEqual(match('/app/me/agents/'), { view: 'not-found' });
  assert.deepEqual(match('/app/admin/enrolment-keys/ek-1'), { view: 'not-found' });
});

test("a section's own address goes to the page its navigation's item opens, and every route's prefix is a page or a section", () => {
  assert.equal(sectionOf('/app/targets'), '/app/');
  assert.equal(sectionOf('/app/targets/'), '/app/');
  assert.equal(sectionOf('/app/sessions'), '/app/');
  assert.equal(sectionOf('/app/confirmations/'), '/app/inbox');
  assert.equal(sectionOf('/app/consent'), '/app/me/agents');
  assert.equal(sectionOf('/app/me'), '/app/me/agents');
  assert.equal(sectionOf('/app/admin'), '/app/admin/targets');
  assert.equal(sectionOf('/app/admin/'), '/app/admin/targets');
  // The admin's page is the admin's: the shell sends no one else there.
  assert.ok(isAdmin(match('/app/admin/targets')));
  for (const path of ['/app/', '/app//', '/app/targets//', '/app/nothing', '/app/constructor', '/app/admin/x', '/admin', '/apps/targets']) {
    assert.equal(sectionOf(path), null, path);
  }
  // A route of every view: each prefix of its path, under /app/, is a page of its own or a section,
  // never not found.
  const routes: readonly Route[] = [
    { view: 'session', target: 'dev-ssh' },
    { view: 'join', session: 'abc', kind: 'terminal' },
    { view: 'consent', id: 'ar-1' },
    { view: 'confirm', id: 'ap-1' },
    { view: 'admin-new', from: null },
    { view: 'admin-target', name: 'dev-ssh' },
    { view: 'admin-user', id: `u-${'0'.repeat(24)}` },
    { view: 'recording', id: `s-${'0'.repeat(24)}` },
    { view: 'admin-users', q: '' },
    { view: 'admin-targets', q: '' },
    ...(['mine', 'admin-roles', 'admin-agent-new', 'admin-keys', 'admin-nodes', 'admin-settings', 'admin-tokens'] as const).map((view) => ({ view })),
  ];
  for (const route of routes) {
    const parts = new URL(href(route), 'https://h').pathname.split('/').slice(2, -1);
    for (let n = 1; n <= parts.length; n += 1) {
      const prefix = `/app/${parts.slice(0, n).join('/')}`;
      assert.ok(match(prefix).view !== 'not-found' || sectionOf(prefix) !== null, prefix);
    }
  }
});
