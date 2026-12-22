// A Playwright reporter for tools/e2e-run: a JSON line in $SALSA_E2E_FAILURES for each try that
// ended other than expected (failed, timed out, interrupted), with its test, place, times (seconds
// since the epoch) and output directory. e2e-run prints each one beside the host's pauses that
// overlapped it. It prints nothing itself: the `list` reporter beside it does.
import { appendFileSync } from 'node:fs';
import path from 'node:path';

export default class FailuresReporter {
  onTestEnd(test, result) {
    const file = process.env['SALSA_E2E_FAILURES'];
    if (!file || result.status === test.expectedStatus || result.status === 'skipped') return;
    const start = result.startTime.getTime() / 1000;
    // The test's outputDir is where its trace and error context are.
    const own = result.attachments.find((a) => a.path && (a.name === 'trace' || a.name === 'error-context'));
    const any = result.attachments.find((a) => a.path);
    const at = own ?? any;
    // The root, the project and the file are the title path's first three; the file is in `place`.
    const titles = test.titlePath().slice(3);
    appendFileSync(
      file,
      `${JSON.stringify({
        title: titles.join(' >> '),
        place: `${path.relative(process.cwd(), test.location.file)}:${test.location.line}`,
        status: result.status,
        repeat: test.repeatEachIndex,
        retry: result.retry,
        start,
        end: start + result.duration / 1000,
        dir: at ? path.dirname(at.path) : null,
      })}\n`,
    );
  }

  printsToStdio() {
    return false;
  }
}
