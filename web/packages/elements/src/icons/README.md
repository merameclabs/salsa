# The elements' icons

Each `.svg` here is an icon of [Lucide](https://lucide.dev) 1.84.0, copied unchanged from the npm
package `lucide-static` (`icons/NAME.svg`), under the ISC licence in `LICENSE` (the package's own
file): the same version as the app's set (`web/app/src/ds/icons/`), which the elements can't take from,
since `@salsa/elements` is a package an embedder loads without the app (the app takes theirs). Only the icons
`<salsa-agent>`, `<salsa-targets>` and `<salsa-recordings>` draw are here: no font, no CDN, no runtime dependency.

`../icons.ts` is made from these files: `node web/scripts/icons.mjs elements` writes it, and its
test (`../icons.test.ts`) fails when it is stale, or when an icon here is drawn nowhere. To add an
icon, copy its file from the same version of the package (`npm pack lucide-static@1.84.0`, in a
scratch directory) and run the script.

Each element draws one as inline SVG (`draw()`), `aria-hidden`: it always stands beside a visible or
accessible name.
