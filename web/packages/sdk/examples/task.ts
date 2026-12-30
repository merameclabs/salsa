// Gives an agent a task, follows it, answers it, and prints its result.
//
//   node web/packages/sdk/examples/task.ts desk-1 'Which version of Firefox is installed here?'
//
// The agent's questions and the actions the policy holds are asked here, on the terminal. A task it
// answers in words alone waits for your reply too: an empty one takes the answer as the result.

import { createInterface } from 'node:readline';

import { Salsa, SalsaError } from '@salsa/sdk';

const [target = '', task = ''] = process.argv.slice(2);
const terminal = createInterface({ input: process.stdin });
const lines = terminal[Symbol.asyncIterator]();
/** The line typed after `question`: none at the input's end. */
const ask = async (question: string): Promise<string> => {
  process.stdout.write(question);
  return (await lines.next()).value ?? '';
};
try {
  using salsa = await Salsa.connect();
  const run = await salsa.startRun(task, { target });
  const result = await run.result({
    onQuestion: async (text) => (await ask(`${text}\n> `)) || null,
    onConfirmation: async (text) => (await ask(`${text}\nLet it? [y/N] `)) === 'y',
    onEvent: (event) => console.log(`  ${event.kind}: ${event.text}`),
  });
  console.log(result);
} catch (e) {
  if (!(e instanceof SalsaError)) throw e;
  console.error(e.message);
  process.exitCode = 1;
} finally {
  terminal.close();
}
