// The table: a native <table> with its <caption> (seen, or with `captionHidden` a screen reader's
// alone, where the heading over the table says the same), `<th scope="col">`
// headers, each row's first cell a `<th scope="row">`, and an optional last cell of actions (links
// and buttons). It scrolls sideways inside its own region (`role="region"`, `tabindex="0"`,
// labelled by the caption, its test id the table's id and `-region`) when it is wider than the page,
// which never does. A table of values the server takes from people (names, addresses, emails)
// `wraps`: its cells' text wraps between words, a long word after its
// punctuation and a part of it still too long anywhere (`words.ts`), never inside a short word, so
// no value widens it past the page; the actions stay on one line. Where it has less room than its
// columns' whole words want (a tablet's width, base.css's container query; or wherever its rows
// would scroll sideways, `data-fold`), its cells stand closer and an
// action marked `ds-table-spare` (one the row's menu has too) goes.

import { cloneElement, isValidElement, type ComponentChildren } from 'preact';
import { useLayoutEffect, useRef } from 'preact/hooks';

import { pieces } from './words.ts';

export interface TableRow {
  readonly key: string;
  /** The row's header cell (its name). */
  readonly header: ComponentChildren;
  readonly cells: readonly ComponentChildren[];
  readonly actions?: ComponentChildren;
}

export interface TableProps {
  readonly id: string;
  readonly caption: string;
  /** The columns' headings: the row header's first, then the cells'. */
  readonly columns: readonly string[];
  /** The actions' column heading, when rows have actions. */
  readonly actions?: string;
  readonly rows: readonly TableRow[];
  /** Its test id: its `id` unless named here. */
  readonly testId?: string;
  /** Its cells' text wraps, between words and inside a long one. */
  readonly wraps?: boolean;
  /** Its caption is for a screen reader alone: for a table under a heading that says the same. */
  readonly captionHidden?: boolean;
  /** On a phone (its region under 30rem wide) each row is a block: its name, then each cell on a
   * line of its own after its column's heading. For a table of settings or details, whose columns
   * can't share a phone's width. The roles are written out, so it stays a table to a screen reader. */
  readonly stacks?: boolean;
}

/** `node` with a chance to break (`<wbr>`) between the pieces of each long word of its text, and
 * anywhere inside a piece still too long (`.ds-table-long`), the text of the elements in it too. */
function breakable(node: ComponentChildren): ComponentChildren {
  if (typeof node === 'string') {
    const split = pieces(node);
    if (split.length === 1 && !split[0]?.long) return node;
    return split.map((piece, k) => [
      k > 0 && <wbr key={`b${k}`} />,
      piece.long ? (
        <span key={k} class="ds-table-long">
          {piece.text}
        </span>
      ) : (
        piece.text
      ),
    ]);
  }
  if (Array.isArray(node)) return node.map(breakable);
  if (isValidElement(node)) {
    const children = (node.props as { readonly children?: ComponentChildren }).children;
    return children === undefined ? node : cloneElement(node, undefined, breakable(children));
  }
  return node;
}

/** Folds a wrapping table's `region` (`data-fold`) when its rows, unfolded, would scroll sideways. */
function fit(region: HTMLElement): void {
  delete region.dataset.fold;
  if (region.scrollWidth > region.clientWidth) region.dataset.fold = '';
}

export function Table({ id, caption, columns, actions, rows, testId = id, wraps = false, captionHidden = false, stacks = false }: TableProps) {
  const role = (name: 'table' | 'rowgroup' | 'row' | 'columnheader' | 'rowheader' | 'cell') => (stacks ? name : undefined);
  const captionId = `${id}-caption`;
  const region = useRef<HTMLDivElement>(null);
  const width = useRef<HTMLDivElement>(null);
  // Fitted after each render (its rows changed), when its room's width changes (watched on an
  // empty line of the region's width, which folding never resizes: watching the region itself
  // would resize what it watches), and once the fonts are in.
  useLayoutEffect(() => {
    if (wraps && region.current) fit(region.current);
  });
  useLayoutEffect(() => {
    const box = region.current;
    const line = width.current;
    if (!wraps || box === null || line === null) return undefined;
    let gone = false;
    void document.fonts.ready.then(() => {
      if (!gone) fit(box);
    });
    const watch = new ResizeObserver(() => fit(box));
    watch.observe(line);
    return () => {
      gone = true;
      watch.disconnect();
    };
  }, [wraps]);
  return (
    <div class={`ds-table${wraps ? ' wraps' : ''}${stacks ? ' stacks' : ''}`} role="region" tabIndex={0} aria-labelledby={captionId} data-testid={`${id}-region`} ref={region}>
      {wraps && <div class="ds-table-width" ref={width} />}
      <table id={id} data-testid={testId} role={role('table')}>
        <caption id={captionId} class={captionHidden ? 'visually-hidden' : undefined}>
          {caption}
        </caption>
        <thead role={role('rowgroup')}>
          <tr role={role('row')}>
            {columns.map((column) => (
              <th key={column} scope="col" role={role('columnheader')}>
                {column}
              </th>
            ))}
            {actions !== undefined && (
              <th scope="col" role={role('columnheader')}>
                {actions}
              </th>
            )}
          </tr>
        </thead>
        <tbody role={role('rowgroup')}>
          {rows.map((row) => (
            <tr key={row.key} role={role('row')}>
              <th scope="row" role={role('rowheader')}>
                {wraps ? breakable(row.header) : row.header}
              </th>
              {row.cells.map((cell, k) => (
                <td key={k} role={role('cell')} data-label={stacks ? columns[k + 1] : undefined}>
                  {wraps ? breakable(cell) : cell}
                </td>
              ))}
              {actions !== undefined && (
                <td role={role('cell')}>
                  <div class="ds-table-actions">{row.actions}</div>
                </td>
              )}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
