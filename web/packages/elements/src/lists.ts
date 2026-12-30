// @salsa/elements/lists: the list elements, `<salsa-targets>`,
// `<salsa-recordings>` and `<salsa-confirmations>`, without the sessions: this entry takes `shown`
// alone from @salsa/client, whose copy is in it (build-package.mjs), so a page that shows only the lists (Salsa's own home, before a session opens) loads
// none of the terminal's or the desktop's code. The package's main entry exports and defines them
// too, built with a copy of its own: it is one file a host serves alone. `<salsa-agent>` is the main
// entry's alone: an agent goes with the session it drives, so a page with the agent loads the
// sessions anyway, and the lists' pages (the app's first) don't carry it.

// The confirmations last: the main entry bundles the agent after the lists (index.ts), and the
// confirmations' code and words are the most like the agent's, within gzip's reach of it there.
import { SalsaRecordingsElement } from './recordings.ts';
import { SalsaTargetsElement } from './targets.ts';
import { SalsaConfirmationsElement } from './confirmations.ts';

export {
  CONFIRMATIONS_MESSAGES,
  type ConfirmationDecide,
  type ConfirmationItem,
  type ConfirmationKind,
  type ConfirmationOpen,
  type ConfirmationSource,
  type ConfirmationsMessages,
  type Decision,
  SalsaConfirmationsElement,
  type SalsaConfirmationsElementEventMap,
} from './confirmations.ts';
export {
  RECORDINGS_MESSAGES,
  type RecordingItem,
  type RecordingListSource,
  type RecordingPage,
  type RecordingsMessages,
  SalsaRecordingsElement,
  type SalsaRecordingsElementEventMap,
  durationText,
} from './recordings.ts';
export {
  SalsaTargetsElement,
  type SalsaTargetsElementEventMap,
  TARGETS_MESSAGES,
  type TargetItem,
  type TargetPage,
  type TargetQuery,
  type TargetSource,
  type TargetsMessages,
} from './targets.ts';

declare global {
  interface HTMLElementTagNameMap {
    'salsa-targets': SalsaTargetsElement;
    'salsa-recordings': SalsaRecordingsElement;
    'salsa-confirmations': SalsaConfirmationsElement;
  }
}

// Importing it defines the three tags, skipping one that is already defined (by the main entry, say);
// a build that defines __SALSA_ELEMENTS_CONFIRMATIONS__ false (Salsa's app) leaves the inbox out.
if (customElements.get('salsa-targets') === undefined) customElements.define('salsa-targets', SalsaTargetsElement);
if (customElements.get('salsa-recordings') === undefined) customElements.define('salsa-recordings', SalsaRecordingsElement);
if ((typeof __SALSA_ELEMENTS_CONFIRMATIONS__ === 'undefined' || __SALSA_ELEMENTS_CONFIRMATIONS__) && customElements.get('salsa-confirmations') === undefined) customElements.define('salsa-confirmations', SalsaConfirmationsElement);
