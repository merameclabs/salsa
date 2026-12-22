import assert from 'node:assert/strict';
import { test } from 'node:test';

import { LAYOUTS, LAYOUT_CODES, SKIP, detectLayout, isLayoutId, layoutName } from './layouts.ts';
import { KEYBOARD_LAYOUTS } from './swp/control.ts';

/** A map that types each layout's base layer, with `·` keys typing `fill` (as a real keyboard's
 * dead key or Zenkaku key would report something). */
function mapOf(base: string, fill = '^'): Map<string, string> {
  const chars = [...base];
  return new Map(LAYOUT_CODES.map((code, i) => [code, chars[i] === SKIP ? fill : chars[i]!]));
}

test("each layout's base layer identifies it, and no other", () => {
  assert.equal(LAYOUT_CODES.length, 48);
  for (const layout of LAYOUTS) {
    assert.equal([...layout.base].length, 48, `${layout.id}'s base layer`);
    assert.equal(detectLayout(mapOf(layout.base)), layout.id, layout.id);
    // Whatever the skipped keys type.
    assert.equal(detectLayout(mapOf(layout.base, 'x')), layout.id, layout.id);
  }
  // Each identifies itself, never an earlier one: no two rows agree on every compared key.
  for (const [i, a] of LAYOUTS.entries()) {
    for (const b of LAYOUTS.slice(i + 1)) {
      const map = mapOf(b.base);
      const ca = [...a.base];
      const matches = LAYOUT_CODES.every((code, k) => ca[k] === SKIP || map.get(code) === ca[k]);
      assert.equal(matches, false, `${b.id}'s keyboard also matches ${a.id}`);
    }
  }
  // Chromium's real US map on the harness's desk: IntlBackslash types `<`, which `us` skips.
  const desk = mapOf(LAYOUTS[0]!.base);
  desk.set('IntlBackslash', '<');
  assert.equal(detectLayout(desk), 'us');
  // A Windows US map: `\`.
  desk.set('IntlBackslash', '\\');
  assert.equal(detectLayout(desk), 'us');
  // German's dead keys, as Chromium reports them.
  const de = mapOf(LAYOUTS[2]!.base, 'Dead');
  assert.equal(detectLayout(de), 'de');
  assert.equal(layoutName('de'), 'German');
  assert.equal(layoutName('jp'), 'Japanese (JIS)');
});

test('a map that differs in one compared key, lacks one, or is empty identifies no layout', () => {
  assert.equal(detectLayout(new Map()), null);
  for (const layout of LAYOUTS) {
    const chars = [...layout.base];
    for (const [i, code] of LAYOUT_CODES.entries()) {
      if (chars[i] === SKIP) continue;
      const differs = mapOf(layout.base);
      differs.set(code, '☃');
      const got = detectLayout(differs);
      assert.notEqual(got, layout.id, `${layout.id} with ${code} changed`);
      // A key that differs matches no other layout either: the table's rows differ elsewhere.
      assert.equal(got, null, `${layout.id} with ${code} changed gave ${got}`);
      const lacks = mapOf(layout.base);
      lacks.delete(code);
      assert.equal(detectLayout(lacks), null, `${layout.id} without ${code}`);
    }
  }
  // Uppercase letters (getLayoutMap gives lowercase): no match.
  const upper = new Map([...mapOf(LAYOUTS[0]!.base)].map(([k, v]) => [k, v.toUpperCase()]));
  assert.equal(detectLayout(upper), null);
  // A Mac German ISO keyboard reports Backquote and IntlBackslash the other way round: `^` and
  // `<` swap, and `de` compares IntlBackslash.
  const mac = mapOf(LAYOUTS[2]!.base);
  mac.set('Backquote', '<');
  mac.set('IntlBackslash', '^');
  assert.equal(detectLayout(mac), null);
});

test("the layout ids are the wire's", () => {
  assert.deepEqual(
    LAYOUTS.map((l) => l.id),
    [...KEYBOARD_LAYOUTS],
  );
  assert.deepEqual([...KEYBOARD_LAYOUTS], ['us', 'gb', 'de', 'fr', 'es', 'it', 'se', 'jp']);
  assert.deepEqual(
    LAYOUTS.map((l) => l.name),
    ['English (US)', 'English (UK)', 'German', 'French', 'Spanish', 'Italian', 'Swedish', 'Japanese (JIS)'],
  );
  for (const id of KEYBOARD_LAYOUTS) assert.ok(isLayoutId(id));
  for (const other of ['xx', '', 'US', 'auto', 'translated']) assert.ok(!isLayoutId(other), other);
});
