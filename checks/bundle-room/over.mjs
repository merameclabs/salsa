// bundle-room.size's second run: `just bundle-size` on the build as it is, with one budget's limit a
// byte under its size.
//
//   node checks/bundle-room/over.mjs KEY
//
// The limits are the gates' own lines, and nothing but this turns one down: so that a budget over
// its limit is seen as the command says it (its line, and the exit code, which is the command's
// own: `cli`), on a build that is within every limit.

import { cli, everyLimit, measure, measurePackages } from '../../web/scripts/bundle-size.mjs';

const key = process.argv[2];
const sizes = { ...measure(), ...measurePackages() };
const budget = everyLimit().map((b) => (b.key === key ? { ...b, limit: (Math.round(sizes[b.field] * 1000) - 1) / 1000 } : b));
if (!budget.some((b) => b.key === key)) {
  console.error(`over.mjs: no budget is named ${key}`);
  process.exit(2);
}
await cli([], { budget });
