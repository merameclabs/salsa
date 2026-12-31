// Names, with no DOM: the server's rule for one, and a list of them as a person types it.

/** The rule of a name (the server's): a target's, a folder's, a role's, a skill's and a model
 * provider's, and a registered client's ID. */
export const NAME = /^[a-z0-9][a-z0-9-]{0,62}$/;

/** A list as a person types it, with white space or commas between its items: the items, in the
 * order typed. */
export function splitList(text: string): string[] {
  return text.split(/[\s,]+/).filter((item) => item !== '');
}

/** `splitList`, each item once. */
export function splitOnce(text: string): string[] {
  return [...new Set(splitList(text))];
}
