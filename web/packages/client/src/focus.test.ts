import assert from 'node:assert/strict';
import { test } from 'node:test';

import { type ControlDocument, type FocusContainer, type FocusDocument, deepActive, focusIsFree, startingControl } from './focus.ts';

/** A node of a fake tree: `children` are what it contains. */
interface Fake {
  name: string;
  children: Fake[];
}

function node(name: string, ...children: Fake[]): Fake {
  return { name, children };
}

function within(parent: Fake, other: unknown): boolean {
  return parent === other || parent.children.some((c) => within(c, other));
}

/** A container whose root (the document, or a shadow root) has `inTree` focused. */
function container(c: Fake, inTree: Fake | null): FocusContainer {
  return {
    getRootNode: () => ({ activeElement: inTree }) as unknown as Node,
    contains: (other) => within(c, other),
  } as FocusContainer;
}

function doc(active: Fake | null, body: Fake): FocusDocument {
  return { activeElement: active, body } as unknown as FocusDocument;
}

test("a terminal being made takes the focus from nowhere, or from its own container's tree", () => {
  const body = node('body');
  const textarea = node('textarea');
  const box = node('box', node('canvas'), textarea);
  // Nowhere: the body, or no active element at all.
  assert.equal(focusIsFree(doc(body, body), container(box, body)), true);
  assert.equal(focusIsFree(doc(null, body), container(box, null)), true);
  // Its container (ghostty-web's element is the container itself, focused across a new terminal),
  // or inside it.
  assert.equal(focusIsFree(doc(box, body), container(box, box)), true);
  assert.equal(focusIsFree(doc(textarea, body), container(box, textarea)), true);
  // In a shadow root: the document's active element is the host, the root's is the container.
  const host = node('salsa-terminal');
  assert.equal(focusIsFree(doc(host, body), container(box, box)), true);
});

test('a terminal being made leaves the focus where the person or the host put it', () => {
  const body = node('body');
  const box = node('box', node('canvas'));
  // An agent's reply box, or its list of steps, in the same document.
  const reply = node('textarea');
  assert.equal(focusIsFree(doc(reply, body), container(box, reply)), false);
  const steps = node('ol');
  assert.equal(focusIsFree(doc(steps, body), container(box, steps)), false);
  // The container in a shadow root, the focus outside it: the root has no active element.
  assert.equal(focusIsFree(doc(reply, body), container(box, null)), false);
});

/** An element that a selector list `matches` when the list names `kind`, with an open shadow root
 * whose focused element is `inner` when given. */
function element(kind: string, inner?: Element | null): Element {
  const shadowRoot = inner === undefined ? null : { activeElement: inner };
  return { kind, shadowRoot, matches: (sel: string) => sel.split(',').some((s) => s.trim() === kind) } as unknown as Element;
}

test("the control whose press started a session is one it may take the keyboard from; a field isn't", () => {
  const at = (active: Element | null) => ({ activeElement: active }) as ControlDocument;
  // A host's Connect button, a link, a [role=button]: the focus is on what started it.
  const connect = element('button');
  assert.equal(startingControl(at(connect)), connect);
  const link = element('a[href]');
  assert.equal(startingControl(at(link)), link);
  assert.equal(startingControl(at(element('[role="button"]'))) !== null, true);
  // A field the person types in, a list, nowhere: none.
  assert.equal(startingControl(at(element('textarea'))), null);
  assert.equal(startingControl(at(element('input[type="text"]'))), null);
  assert.equal(startingControl(at(element('ol'))), null);
  assert.equal(startingControl(at(null)), null);
  // In a shadow root (a host's own custom element): its focused element, not the host.
  const inner = element('button');
  const host = element('host-toolbar', inner);
  assert.equal(deepActive(at(host)), inner);
  assert.equal(startingControl(at(host)), inner);
  assert.equal(startingControl(at(element('host-panel', element('textarea')))), null);
  // A shadow root with no focus inside: the host itself.
  const closed = element('section', null);
  assert.equal(deepActive(at(closed)), closed);
});
