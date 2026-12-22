// The theme: light, dark or the system's, kept in localStorage under
// `salsa.theme` as `light`, `dark` or `system` (no key: `system`). `applyTheme()` sets
// `data-theme` on <html> before the first render, and follows the system's while that is chosen.

export type ThemeChoice = 'light' | 'dark' | 'system';
export type Theme = 'light' | 'dark';

export const THEME_KEY = 'salsa.theme';
const DARK = '(prefers-color-scheme: dark)';

/** The choice kept, or `system`. */
export function storedTheme(): ThemeChoice {
  let value: string | null = null;
  try {
    value = localStorage.getItem(THEME_KEY);
  } catch {
    // Storage refused (a sandboxed frame, say): the system's.
  }
  return value === 'light' || value === 'dark' ? value : 'system';
}

/** The theme a choice shows now. */
export function resolve(choice: ThemeChoice): Theme {
  if (choice !== 'system') return choice;
  return matchMedia(DARK).matches ? 'dark' : 'light';
}

let following: MediaQueryList | null = null;
const listeners = new Set<(choice: ThemeChoice) => void>();

function show(choice: ThemeChoice): void {
  document.documentElement.dataset.theme = resolve(choice);
}

function onSystem(): void {
  if (storedTheme() === 'system') show('system');
}

/** Shows the kept choice, and follows the system's while it is chosen. */
export function applyTheme(): void {
  show(storedTheme());
  if (following === null) {
    following = matchMedia(DARK);
    following.addEventListener('change', onSystem);
  }
}

/** Keeps `choice` (`system` removes the key) and shows it. */
export function setTheme(choice: ThemeChoice): void {
  try {
    if (choice === 'system') localStorage.removeItem(THEME_KEY);
    else localStorage.setItem(THEME_KEY, choice);
  } catch {
    // Not kept, but shown.
  }
  show(choice);
  for (const listener of listeners) listener(choice);
}

/** Calls `listener` at each change of the choice; the returned function stops it. */
export function onTheme(listener: (choice: ThemeChoice) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
