// Runs' New task, the page header's main action: the focus
// to the first field of the form over the lists (runs/new-run.tsx's `app-runs-new`), which brings
// it into view. A module of the entry's, so that the shell's header and the runs view's chunk share
// it.

/** Puts the focus on the New task form's first field, if the form is shown. */
export function newTask(): void {
  document.getElementById('app-runs-new')?.querySelector<HTMLElement>('select, textarea, input')?.focus();
}
