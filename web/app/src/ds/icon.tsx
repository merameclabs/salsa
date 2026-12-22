// An icon: one of ds/icons/ (Lucide's, vendored with their licence), drawn as
// inline SVG in the text's colour and at its size. It is `aria-hidden`: an icon always stands
// beside a visible name, or in a control with an accessible one. A caller imports the icons it
// draws from icons.ts by name (`import { plus } from '../ds/icons.ts'`), so that a chunk carries
// only those.

import type { Shapes } from './icons.ts';

export function Icon({ icon }: { readonly icon: Shapes }) {
  return (
    <svg class="ds-icon" viewBox="0 0 24 24" aria-hidden="true" focusable="false">
      {icon.map(([Shape, attrs]) => (
        <Shape {...attrs} />
      ))}
    </svg>
  );
}
