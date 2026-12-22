// Whether a terminal that is being made may take the keyboard: only when
// the focus is nowhere (the page's body) or already in the session's own container, as when a
// terminal is made again in the same element. Focus anywhere else on the page was put there by
// the person or by the host (an agent's reply box, a search field, a list of steps), and a terminal
// that took it as its session opened would send the person's next keys to the host's shell, where
// Enter runs them. A host that wants the keyboard in the session asks for it with the session's
// `focus()` (before the terminal is made, it takes effect as the terminal is made, if the focus
// hasn't moved since), or gives it at `ready`, as it does a desktop's.
//
// One more place is free: the button (or link) whose press started the session, while the focus
// is still on it (`startingControl`, read as `open()` or `join()` is called). A host's Connect
// that calls `connect()` alone, as the elements README's quickstart does, gives the terminal the
// keyboard so; a field the person types in never counts, nor does a control the focus has left.

/** What `focusIsFree` reads of the document. */
export type FocusDocument = Pick<Document, 'activeElement' | 'body'>;

/** What `focusIsFree` reads of the session's container. */
export type FocusContainer = Pick<HTMLElement, 'getRootNode' | 'contains'>;

/** Whether the focus is nowhere, or in `container` (in its shadow root when it is in one). */
export function focusIsFree(doc: FocusDocument, container: FocusContainer): boolean {
  const active = doc.activeElement;
  if (active === null || active === doc.body) return true;
  // The focused element of the container's own tree: the document's, or its shadow root's (whose
  // host is then the document's active element). Null when the focus is outside that tree.
  const root = container.getRootNode() as Partial<DocumentOrShadowRoot>;
  const inTree = root.activeElement ?? null;
  return inTree !== null && (inTree === container || container.contains(inTree));
}

/** What `startingControl` reads of the document. */
export type ControlDocument = Pick<Document, 'activeElement'>;

/** What a control may start a session: a button or a link, never a field that takes typing. */
const STARTING = 'button, a[href], input[type="button"], input[type="submit"], input[type="image"], [role="button"], [role="link"], [role="menuitem"]';

/** The focused element, through open shadow roots to the one inside them. */
export function deepActive(doc: ControlDocument): Element | null {
  let active = doc.activeElement;
  while (active?.shadowRoot?.activeElement != null) active = active.shadowRoot.activeElement;
  return active;
}

/** The control that has the focus as a session starts (a host's Connect button, pressed), or null
 * when the focus is on anything else: a session made while the focus is still on it takes it. */
export function startingControl(doc: ControlDocument): Element | null {
  const active = deepActive(doc);
  return active !== null && typeof active.matches === 'function' && active.matches(STARTING) ? active : null;
}
