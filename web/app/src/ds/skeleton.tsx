// The skeleton: a list's loading, as the grey shapes of the rows to come, so
// that the page doesn't jump when they do. It is one `role="status"` named by `label` ("Loading…"):
// the shapes are decoration.

export function Skeleton({ label, rows = 3, testId }: { readonly label: string; readonly rows?: number; readonly testId?: string }) {
  return (
    <div class="ds-skeleton" role="status" aria-label={label} data-testid={testId}>
      {Array.from({ length: rows }, (_, k) => (
        <span key={k} />
      ))}
    </div>
  );
}
