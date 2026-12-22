// Salsa's mark: ds/icon.svg's drawing, inline, in the theme's accent, so that it
// reads in both themes (the favicon is the file itself). `aria-hidden`: the app's name always
// stands beside it, or in the link's name.

export function Mark({ class: cls }: { readonly class: string }) {
  return (
    <svg class={cls} viewBox="0 0 32 32" aria-hidden="true" focusable="false">
      <circle cx="16" cy="16" r="14" />
      <path d="M10 20c2 2 10 2 12-2s-8-4-6-8 8-2 8-2" />
    </svg>
  );
}
