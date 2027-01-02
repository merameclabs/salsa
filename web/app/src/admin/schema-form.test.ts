// The schema-driven form's model, on @salsa/api's
// TargetSettingsSchema: what the generator wrote from api/openapi.json.

import assert from 'node:assert/strict';
import { test } from 'node:test';

import { TargetSettingsSchema } from '@salsa/api';

import { has } from '../messages/index.ts';
import {
  type Json,
  type Node,
  addItem,
  build,
  fieldFor,
  fieldId,
  isPin,
  fields,
  fromDocument,
  initial,
  labelPaths,
  pathOf,
  withoutPointer,
  removeItem,
  switchVariant,
  toDocument,
} from './schema-form.ts';

const schema = TargetSettingsSchema as unknown as Record<string, unknown>;
const tree = build(schema);

/** Every member of a schema's objects, by pointer pattern (`*` for a list index), in every
 * alternative: read from the JSON Schema itself, not from the tree. */
function schemaMembers(): Set<string> {
  const defs = schema.$defs as Record<string, Record<string, unknown>>;
  const out = new Set<string>();
  const walk = (s: Record<string, unknown>, pointer: string): void => {
    if (typeof s.$ref === 'string') return walk(defs[s.$ref.replace('#/$defs/', '')] ?? {}, pointer);
    if (Array.isArray(s.oneOf)) {
      for (const alt of s.oneOf as Record<string, unknown>[]) walk(alt, pointer);
      return;
    }
    if (s.type === 'object') {
      for (const [key, member] of Object.entries(s.properties as Record<string, Record<string, unknown>>)) {
        out.add(`${pointer}/${key}`);
        walk(member, `${pointer}/${key}`);
      }
      return;
    }
    if (s.type === 'array' && typeof s.items === 'object') walk(s.items as Record<string, unknown>, `${pointer}/*`);
  };
  walk(schema, '');
  return out;
}

/** The pointer patterns the tree has a field for, in every alternative. */
function treeMembers(node: Node, pointer = '', out = new Set<string>()): Set<string> {
  switch (node.kind) {
    case 'object':
      for (const { key, node: member } of node.members) {
        out.add(`${pointer}/${key}`);
        treeMembers(member, `${pointer}/${key}`, out);
      }
      break;
    case 'variant':
      for (const alt of node.alternatives) treeMembers(alt.node, pointer, out);
      break;
    case 'objects':
      treeMembers(node.item, `${pointer}/*`, out);
      break;
    default:
      break;
  }
  return out;
}

const SSH_PIN: Json = {
  name: 'web-1',
  kind: 'ssh',
  address: { type: 'tcp', host: '10.0.0.5', port: 22 },
  user: 'deploy',
  host_trust: { type: 'pin', sha256: `SHA256:${'A'.repeat(43)}` },
  password_ref: null,
  max_sessions: 10,
  sudo_path: '/usr/bin/sudo',
  osc52: 'deny',
  osc8_schemes: ['http', 'https'],
  files: 'both',
  roles: ['ops'],
  tags: [],
};

const DOCUMENTS: Json[] = [
  SSH_PIN,
  {
    name: 'web-2',
    kind: 'ssh',
    address: {
      type: 'websocket',
      url: 'wss://gw.example/ssh',
      headers: [
        { name: 'X-Token', secret_ref: 'web-2-token' },
        { name: 'X-Other', secret_ref: 'web-2-other' },
      ],
      cert_sha256: null,
    },
    user: 'root',
    host_trust: { type: 'ca', public_key: 'ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMqqnkVzrm0SdG6UOoqKLsabgH5C9okWi0dh2l9GKJl' },
    password_ref: 'web-2-password',
    max_sessions: 4,
    sudo_path: '/bin/sudo',
    osc52: 'allow-write',
    osc8_schemes: [],
    files: 'off',
    roles: ['lab', 'ops'],
    tags: ['edited'],
  },
  {
    name: 'desk-1',
    kind: 'vnc',
    address: { type: 'tcp', host: 'desk', port: 5900 },
    user: null,
    password_ref: 'desk-1-password',
    cert_sha256: null,
    cert_ca: null,
    clipboard: { mode: 'to-remote', max_bytes: 4096, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    roles: [],
    tags: [],
  },
  {
    name: 'win-1',
    kind: 'rdp',
    address: { type: 'tcp', host: 'win1.corp.example', port: 3389 },
    cert_sha256: 'a'.repeat(64),
    login: {
      auth: { type: 'kerberos', realm: 'CORP.EXAMPLE', kdc: 'tcp://kdc.corp.example:88', kdc_cert_sha256: null, spn_host: null },
      credentials: { type: 'vault', user: 'svc', password_ref: 'win-1-password' },
      logon: 'restricted-admin',
    },
    clipboard: { mode: 'both', max_bytes: 1048576, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    audio: 'on',
    class: 'full',
    session_hosts: [],
    roles: ['ops'],
    tags: [],
  },
  {
    name: 'win-2',
    kind: 'rdp',
    address: { type: 'tcp', host: '10.0.0.9', port: 3389 },
    cert_sha256: 'b'.repeat(64),
    login: { auth: { type: 'ntlm' }, credentials: { type: 'prompt' }, logon: 'delegate' },
    clipboard: { mode: 'off', max_bytes: 1, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    audio: 'off',
    class: 'lean',
    session_hosts: [],
    roles: [],
    tags: [],
  },  {
    name: 'mac-1',
    kind: 'vnc',
    address: { type: 'tcp', host: 'mac1.lan', port: 5900 },
    user: 'Ada Example',
    password_ref: 'mac-1-password',
    cert_sha256: null,
    cert_ca: null,
    clipboard: { mode: 'both', max_bytes: 1048576, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    roles: [],
    tags: [],
  },
  {
    name: 'tiger-1',
    kind: 'vnc',
    address: { type: 'tcp', host: 'tiger1.lan', port: 5901 },
    user: null,
    password_ref: 'tiger-1-password',
    cert_sha256: 'b'.repeat(64),
    cert_ca: null,
    clipboard: { mode: 'both', max_bytes: 1048576, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    roles: [],
    tags: [],
  },
  // A CA in place of a pin: its PEM's lines kept.
  {
    name: 'lab-1',
    kind: 'vnc',
    address: { type: 'tcp', host: 'lab1.lan', port: 5900 },
    user: null,
    password_ref: null,
    cert_sha256: null,
    cert_ca: '-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----',
    clipboard: { mode: 'both', max_bytes: 1048576, formats: 'text-html-image', max_image_bytes: 8388608 },
    files: 'both',
    files_via: null,
    roles: [],
    tags: [],
  },
];

test('the form model covers every member of TargetSettingsSchema, and each has a label', () => {
  // Every member of every alternative is in the tree, and nothing else.
  assert.deepEqual([...treeMembers(tree)].sort(), [...schemaMembers()].sort());
  // Each label the rendering asks for is in the catalogue: fields, nested objects, choices, items.
  const paths = labelPaths(tree);
  for (const path of paths) assert.ok(has(`target.field.${path}`), `target.field.${path} is in the catalogue`);
  for (const pointer of schemaMembers()) {
    const path = pathOf(pointer.replaceAll('*', '0'));
    // A discriminator's const is labelled as its variant's radio group.
    assert.ok(paths.includes(path), `${pointer} has a label`);
  }
  for (const choice of ['kind.ssh', 'kind.vnc', 'kind.rdp', 'address.type.websocket', 'login.logon.null', 'clipboard.mode.off']) {
    assert.ok(paths.includes(choice), choice);
  }
  // A keyword or shape the model doesn't know throws at build.
  assert.throws(() => build({ type: 'object', additionalProperties: false, properties: { a: { type: 'string', minProperties: 1 } }, required: ['a'] }), /minProperties/);
  assert.throws(() => build({ type: 'object', additionalProperties: false, properties: { a: { type: 'number' } }, required: ['a'] }), /shape/);
  assert.throws(() => build({ type: 'object', properties: {} }), /additional properties/);
  // A member a write may leave out says what it then is.
  const optional = (member: object) => build({ type: 'object', additionalProperties: false, properties: { a: { type: 'string', ...member } }, required: [] });
  assert.throws(() => optional({}), /no default/);
  assert.deepEqual(fromDocument(optional({ default: 'x' }), {}), { '/a': 'x' });
  assert.throws(() => build({ oneOf: [{ type: 'object', additionalProperties: false, properties: { a: { type: 'string' } }, required: ['a'] }] }), /const/);
  // Test ids by pointer.
  assert.equal(fieldId('/address/host'), 'admin-field-address.host');
  assert.equal(fieldId('/address/headers/0/name'), 'admin-field-address.headers.0.name');
  // The pins, which their fields show monospaced and whole: each of the settings' digests.
  for (const pointer of ['/address/cert_sha256', '/host_trust/sha256', '/cert_sha256', '/login/auth/kdc_cert_sha256']) {
    assert.ok(isPin(pointer), pointer);
  }
  for (const pointer of ['/name', '/address/host', '/host_trust/type', '/host_trust/public_key', '/login/auth/kdc']) {
    assert.ok(!isPin(pointer), pointer);
  }
});

test("a document round-trips through the form model, and a variant's switch keeps the members it shares", () => {
  for (const doc of DOCUMENTS) assert.deepEqual(toDocument(tree, fromDocument(tree, doc)), doc);

  // A new form: the defaults, and each variant's first alternative.
  const fresh = initial(tree);
  assert.equal(fresh['/kind'], 'ssh');
  assert.equal(fresh['/address/type'], 'tcp');
  assert.equal(fresh['/max_sessions'], '10');
  assert.equal(fresh['/osc8_schemes'], 'http https');
  assert.equal(fresh['/port'], undefined);
  assert.equal(fresh['/address/port'], '');
  const blank = toDocument(tree, fresh) as Record<string, Json>;
  assert.equal(blank.password_ref, null);
  assert.deepEqual(blank.roles, []);
  assert.equal(initial(tree, { '/kind': 'rdp' })['/login/auth/type'], 'kerberos');

  // ssh → vnc keeps the name, the address, the user (a vnc target's is for Apple Remote Desktop)
  // and the password secret; back again, the rest is initial.
  const ssh = fromDocument(tree, DOCUMENTS[1] as Json);
  const vnc = switchVariant(tree, ssh, '/kind', 'vnc');
  assert.equal(vnc['/name'], 'web-2');
  assert.equal(vnc['/address/type'], 'websocket');
  assert.equal(vnc['/address/url'], 'wss://gw.example/ssh');
  assert.equal(vnc['/address/headers/1/secret_ref'], 'web-2-other');
  assert.equal(vnc['/password_ref'], 'web-2-password');
  assert.equal(vnc['/clipboard/mode'], 'both');
  assert.equal(vnc['/user'], 'root');
  assert.equal(vnc['/max_sessions'], undefined);
  const back = switchVariant(tree, vnc, '/kind', 'ssh');
  assert.equal(back['/user'], 'root');
  assert.equal(back['/max_sessions'], '10');
  assert.equal(back['/host_trust/type'], 'pin');
  // To rdp: its address is TCP alone, which keeps the host and port it had.
  const tcp = switchVariant(tree, fromDocument(tree, SSH_PIN), '/kind', 'rdp');
  assert.deepEqual((toDocument(tree, tcp) as Record<string, Json>).address, { type: 'tcp', host: '10.0.0.5', port: 22 });
  // A nested variant: TCP → WebSocket keeps nothing of TCP's but what both have.
  const ws = switchVariant(tree, fromDocument(tree, SSH_PIN), '/address/type', 'websocket');
  assert.deepEqual((toDocument(tree, ws) as Record<string, Json>).address, { type: 'websocket', url: '', headers: [], cert_sha256: null });

  // Lists: split on spaces and commas; an object list's items added and removed.
  const listed = { ...fromDocument(tree, SSH_PIN), '/roles': ' ops,lab  dev ' };
  assert.deepEqual((toDocument(tree, listed) as Record<string, Json>).roles, ['ops', 'lab', 'dev']);
  const one = removeItem(tree, ssh, '/address/headers', 0);
  assert.equal(one['/address/headers'], '1');
  assert.equal(one['/address/headers/0/name'], 'X-Other');
  assert.equal(one['/address/headers/1/name'], undefined);
  const two = addItem(tree, one, '/address/headers');
  assert.deepEqual(((toDocument(tree, two) as Record<string, Json>).address as Record<string, Json>).headers, [
    { name: 'X-Other', secret_ref: 'web-2-other' },
    { name: '', secret_ref: '' },
  ]);
  // An integer's text that isn't one goes as it is, for the server to refuse at its pointer.
  assert.equal((toDocument(tree, { ...fromDocument(tree, SSH_PIN), '/max_sessions': 'ten' }) as Record<string, Json>).max_sessions, 'ten');
  // The fields shown follow the choices, the discriminator where its const is.
  assert.deepEqual(
    fields(tree, fromDocument(tree, DOCUMENTS[4] as Json)).map((f) => f.pointer),
    ['/name', '/kind', '/address/host', '/address/port', '/cert_sha256', '/login/auth/type', '/login/credentials/type', '/login/logon', '/clipboard/mode', '/clipboard/max_bytes', '/clipboard/formats', '/clipboard/max_image_bytes', '/files', '/files_via', '/audio', '/class', '/session_hosts', '/roles', '/tags'],
  );
});

test('a field error finds its field by pointer, or the nearest ancestor that has one', () => {
  assert.equal(fieldFor(tree, '/address/port'), '/address/port');
  assert.equal(fieldFor(tree, '/name'), '/name');
  assert.equal(fieldFor(tree, '/kind'), '/kind');
  assert.equal(fieldFor(tree, '/address/type'), '/address/type');
  assert.equal(fieldFor(tree, '/host_trust/public_key'), '/host_trust/public_key');
  assert.equal(fieldFor(tree, '/login/auth/kdc_cert_sha256'), '/login/auth/kdc_cert_sha256');
  assert.equal(fieldFor(tree, '/login/credentials/user'), '/login/credentials/user');
  assert.equal(fieldFor(tree, '/address/headers/3/name'), '/address/headers/3/name');
  assert.equal(fieldFor(tree, '/address/headers'), '/address/headers');
  // Deeper than a field: the field.
  assert.equal(fieldFor(tree, '/roles/2'), '/roles');
  assert.equal(fieldFor(tree, '/address/headers/1'), '/address/headers');
  assert.equal(fieldFor(tree, '/address/headers/1/value'), '/address/headers');
  assert.equal(fieldFor(tree, '/osc8_schemes/0'), '/osc8_schemes');
  // No field: null.
  assert.equal(fieldFor(tree, ''), null);
  assert.equal(fieldFor(tree, '/address'), null);
  assert.equal(fieldFor(tree, '/login'), null);
  assert.equal(fieldFor(tree, '/nonsense'), null);
  assert.equal(fieldFor(tree, '/address/headers/x/name'), '/address/headers');

  // Every pointer the server's checks name (the rules' table's too) is a
  // field: a field the server names that the form lacks fails here.
  for (const pointer of [
    '/name', '/kind', '/address/type', '/address/host', '/address/port', '/address/computer', '/address/url', '/address/headers',
    '/address/headers/0/name', '/address/headers/0/secret_ref', '/address/cert_sha256', '/user', '/host_trust/type',
    '/host_trust/sha256', '/host_trust/public_key', '/password_ref', '/max_sessions', '/sudo_path', '/osc52',
    '/osc8_schemes', '/files', '/files_via', '/roles', '/tags', '/cert_sha256', '/cert_ca', '/clipboard/mode', '/clipboard/max_bytes', '/clipboard/formats', '/clipboard/max_image_bytes', '/login/auth/type',
    '/login/auth/realm', '/login/auth/kdc', '/login/auth/kdc_cert_sha256', '/login/auth/spn_host',
    '/login/credentials/type', '/login/credentials/user', '/login/credentials/password_ref', '/login/logon', '/audio', '/class',
  ]) {
    assert.equal(fieldFor(tree, pointer), pointer, pointer);
  }
});

test('an error beside its field’s label doesn’t name the field’s pointer too', () => {
  const user = '/login/credentials/user';
  assert.equal(withoutPointer(`${user} must be USER`, user), 'must be USER');
  assert.equal(withoutPointer(`${user}s must be USER`, user), `${user}s must be USER`);
  assert.equal(withoutPointer('already taken', user), 'already taken');
  assert.equal(withoutPointer(' odd', ''), ' odd');
});
