// @salsa/sdk's example: a shell job over REST, then a desktop over MCP, as an agent file's
// principal. With `just dev-ssh` running (its state directory in SALSA_STATE_DIR):
//
//   node web/packages/sdk/examples/desktop.ts                       dev-ssh, then dev-vnc
//   node web/packages/sdk/examples/desktop.ts --ssh T --desktop T --text 'echo hi' --click X,Y --json
//
// It runs `echo salsa-sdk-ts` on the ssh target, opens the desktop, clicks at X,Y of its screenshot
// (300,200 by default: inside dev-vnc's terminal, at its top left), types the text and presses Return, and says what
// each step did: a line each, or a JSON object each with --json. It exits 0 when all of it ran.

import { parseArgs } from 'node:util';

import { ApiError, Salsa, SalsaError } from '@salsa/sdk';

const { values } = parseArgs({
  options: {
    'agent-file': { type: 'string' },
    ssh: { type: 'string', default: 'dev-ssh' },
    desktop: { type: 'string', default: 'dev-vnc' },
    text: { type: 'string', default: 'echo salsa-sdk-ts' },
    click: { type: 'string', default: '300,200' },
    json: { type: 'boolean', default: false },
  },
});

function say(step: string, what: Record<string, unknown>): void {
  if (values.json) console.log(JSON.stringify({ step, ...what }));
  else console.log(`${step}: ${Object.entries(what).map(([k, v]) => `${k}=${typeof v === 'string' ? v : JSON.stringify(v)}`).join(' ')}`);
}

const salsa = await Salsa.connect(values['agent-file'] === undefined ? {} : { agentFile: values['agent-file'] });
try {
  // REST: a session on the ssh target, and a job on it.
  const session = await salsa.api.sessionOpen({ target: values.ssh, open_key: `sdk-ts-example-${process.pid}` });
  const job = await salsa.api.shellRun(session.handle, { cmd: 'echo salsa-sdk-ts', login: false });
  say('rest', { target: values.ssh, status: job.status, exit_code: job.exit_code, output: job.head.trim() });
  await salsa.api.sessionClose(session.handle);

  // MCP: the desktop, a look, and an act.
  const desk = await salsa.openDesktop(values.desktop);
  say('opened', { target: values.desktop, handle: desk.handle, image: desk.imageSize });
  const [x, y] = values.click.split(',').map(Number);
  const done = await desk.actAll(
    [
      { type: 'click', x, y },
      { type: 'type', text: values.text },
      { type: 'key', keys: 'Return' },
    ],
    { callId: `sdk-ts-${process.pid}` },
  );
  say('acted', { status: done.status, ran_actions: done.ranActions, screenshot: done.screenshot?.mimeType ?? null, next_step: desk.step });
  await desk.close();
  if (job.exit_code !== 0 || done.status !== 'ran') process.exitCode = 1;
} catch (e) {
  // MCP's refusals and the transport's are SalsaErrors; REST's, @salsa/api's ApiErrors.
  if (!(e instanceof SalsaError || e instanceof ApiError)) throw e;
  say('failed', { code: e.code, detail: e.detail });
  process.exitCode = 1;
} finally {
  salsa.close();
}
