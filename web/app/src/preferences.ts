// The person's preferences, as the app holds them: the shell reads
// `preferences_get` once after `me` into this context, which the workspace's sessions use; the
// preferences view reads them again, and a save's answer updates the context. Until they load, or
// when the read fails, the schema's defaults are in force. The theme isn't among them: it stays in
// the browser (theme.ts).

import { type Preferences, PreferencesSchema, type UserPreferences } from '@salsa/api';
import { createContext } from 'preact';

/** The schema's defaults: the server's, and the view's Reset. */
export const DEFAULTS: Preferences = {
  escape_chord: PreferencesSchema.properties.escape_chord.default,
  keyboard_layout: PreferencesSchema.properties.keyboard_layout.default,
  cmd_as_ctrl: PreferencesSchema.properties.cmd_as_ctrl.default,
  muted: PreferencesSchema.properties.muted.default,
  screen_reader: PreferencesSchema.properties.screen_reader.default,
  recent_targets: PreferencesSchema.properties.recent_targets.default,
  notify: PreferencesSchema.properties.notify.default,
  palette_key: PreferencesSchema.properties.palette_key.default,
  input_takes_over: PreferencesSchema.properties.input_takes_over.default,
};

export interface PreferencesContext {
  /** The preferences in force. */
  readonly preferences: Preferences;
  /** A save's (or a read's) answer: the new preferences apply. */
  readonly loaded: (answer: UserPreferences) => void;
  /** The read after `me` has answered, or failed. A new session waits for it, since it takes the
   * preferences once: a session made before them kept the defaults. */
  readonly read: boolean;
}

export const Prefs = createContext<PreferencesContext>({ preferences: DEFAULTS, loaded: () => {}, read: true });
