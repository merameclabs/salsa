// The props the app's JSX names most, written short in its build (scripts/short-props.ts):
// `<p data-testid="x">` is `h("p", { t: "x" })` there, `<Button testId="y">` `h(Button, { k: "y" })`,
// and Preact's `options.vnode` hook, which sees every element as it is made, before a component
// reads its props or Preact the DOM's, names each one in full again. A minifier keeps a property's
// name: about 630 `"data-testid":`, 270 `testId:` and 700 `class:` were among the app's chunks, and
// the table below is 1.1 kB less of app_js_kb, gzipped.
// A prop made outside JSX, or after a spread, keeps its name.

import type { Options } from 'preact';

/** Each prop written short, by its short name: one letter, which gzip takes for less than a `$`
 * or a digit among the minified code's names (0.2 kB less than `$0`, `$1`…), and none a prop that
 * the app's JSX names (`<Since s={…}>`, an SVG path's `d`: the build fails on one). Not `key` or
 * `ref`, which Preact takes out of the props before the hook. */
export const SHORT_PROPS: ReadonlyMap<string, string> = new Map([
  ['t', 'data-testid'],
  ['l', 'aria-label'],
  ['b', 'aria-labelledby'],
  ['h', 'aria-hidden'],
  ['i', 'aria-describedby'],
  ['k', 'testId'],
  ['a', 'label'],
  ['n', 'description'],
  ['m', 'message'],
  ['v', 'variant'],
  ['e', 'error'],
  ['c', 'onClick'],
  ['z', 'class'],
  ['o', 'role'],
  ['w', 'title'],
  ['u', 'value'],
  ['f', 'busy'],
  ['g', 'onInput'],
  ['j', 'onChange'],
  ['C', 'href'],
  ['I', 'icon'],
  ['E', 'errorAlert'],
  ['T', 'tabIndex'],
  ['R', 'required'],
  ['O', 'onClose'],
  ['N', 'onCancel'],
  ['Y', 'onRetry'],
  ['D', 'disabled'],
  ['S', 'onSubmit'],
  ['H', 'choices'],
  ['A', 'actions'],
  ['F', 'initialFocus'],
  ['U', 'returnFocus'],
]);

/** Sets `options.vnode` to name each short prop of an element in full, before the hook it had. */
export function namesInFull(options: Options): void {
  const before = options.vnode;
  options.vnode = (vnode) => {
    // A text's vnode has its text as its props.
    const props = vnode.props as Record<string, unknown> | string | number;
    if (typeof props === 'object') {
      for (const short in props) {
        const name = SHORT_PROPS.get(short);
        if (name !== undefined) {
          props[name] = props[short];
          delete props[short];
        }
      }
    }
    before?.(vnode);
  };
}
