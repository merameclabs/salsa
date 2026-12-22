# The app's icons

Each `.svg` here is an icon of [Lucide](https://lucide.dev) 1.84.0, copied unchanged from the npm
package `lucide-static` (`icons/NAME.svg`), under the ISC licence in `LICENSE` (the package's own
file). Only the icons the app uses are here: no font, no CDN, no runtime dependency.

`../icons.ts` is made from these files: `node web/scripts/icons.mjs` writes it, and its test
(`../icons.test.ts`) fails when it is stale. To add an icon, copy its file from the same version of
the package (`npm pack lucide-static@1.84.0`, in a scratch directory), run the script, and add the
icon to the gallery's list (`ICONS` in `views/gallery.tsx`), which its test counts.

`<Icon icon={plus} />` (`../icon.tsx`) draws one as inline SVG, `aria-hidden`: it always stands
beside a visible or accessible name. Each icon is a constant of `../icons.ts` (`chevron-down.svg` is
`chevronDown`), imported by name, so that a chunk carries only the icons it draws.
