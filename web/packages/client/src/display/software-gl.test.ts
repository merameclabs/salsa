import assert from 'node:assert/strict';
import { test } from 'node:test';

import { chooseCompositor, composeParam, rendererOf, softwareRenderer } from './software-gl.ts';

test('software rasterizers are known by the names browsers give them', () => {
  for (const name of [
    'ANGLE (Google, Vulkan 1.3.0 (SwiftShader Device (Subzero) (0x0000C0DE)), SwiftShader driver)',
    'Google SwiftShader',
    'llvmpipe (LLVM 15.0.7, 256 bits)',
    'Mesa/X.org, llvmpipe (LLVM 17.0.6, 256 bits)',
    'softpipe',
    'ANGLE (Microsoft, Microsoft Basic Render Driver Direct3D11 vs_5_0 ps_5_0, D3D11)',
    'Apple Software Renderer',
    'Software Rasterizer',
  ]) {
    assert.equal(softwareRenderer(name), true, name);
  }
  for (const name of [
    'ANGLE (NVIDIA, NVIDIA GeForce RTX 3060 Direct3D11 vs_5_0 ps_5_0, D3D11)',
    'ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)',
    'ANGLE (Intel, Mesa Intel(R) UHD Graphics 620 (KBL GT2), OpenGL 4.6)',
    'Apple GPU',
    'WebKit WebGL',
    'Mozilla',
  ]) {
    assert.equal(softwareRenderer(name), false, name);
  }
});

test("the renderer's name is the unmasked one, or RENDERER where the extension is hidden", () => {
  const gl = (extension: boolean) => ({
    RENDERER: 1,
    getExtension: (name: string) => (extension && name === 'WEBGL_debug_renderer_info' ? { UNMASKED_RENDERER_WEBGL: 2 } : null),
    getParameter: (p: number) => (p === 2 ? 'llvmpipe' : 'WebKit WebGL'),
  });
  assert.equal(rendererOf(gl(true)), 'llvmpipe');
  assert.equal(rendererOf(gl(false)), 'WebKit WebGL');
});

test('salsa.compose names a compositor, and anything else none', () => {
  assert.equal(composeParam('gl'), 'gl');
  assert.equal(composeParam('2d'), '2d');
  for (const other of [null, undefined, '', 'webgl', '2D']) assert.equal(composeParam(other), null);
});

test('the 2D compositor draws where WebGL is software: by its name, or by the caveat alone', () => {
  let asked = 0;
  const hardware = (answer: boolean) => () => {
    asked += 1;
    return answer;
  };
  // A software name settles it: no context is asked of the canvas.
  assert.equal(chooseCompositor(null, 'Google SwiftShader', hardware(true)), '2d');
  assert.equal(asked, 0);
  // A hidden or generic name: the caveat decides.
  assert.equal(chooseCompositor(null, 'WebKit WebGL', hardware(false)), '2d');
  assert.equal(chooseCompositor(null, 'WebKit WebGL', hardware(true)), 'gl');
  assert.equal(asked, 2);
  // Hardware by both signs: WebGL2.
  assert.equal(chooseCompositor(null, 'ANGLE (Apple, ANGLE Metal Renderer: Apple M2, Unspecified Version)', hardware(true)), 'gl');
});

test("the page's salsa.compose wins over both signs, and nothing draws without WebGL2", () => {
  const never = () => assert.fail('the canvas is not asked');
  assert.equal(chooseCompositor('gl', 'Google SwiftShader', never), 'gl');
  assert.equal(chooseCompositor('2d', 'Apple GPU', never), '2d');
  assert.equal(chooseCompositor(null, null, never), null);
  assert.equal(chooseCompositor('2d', null, never), null);
});
