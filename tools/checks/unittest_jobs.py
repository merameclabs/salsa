"""A directory's unittest tests, N at a time, each test in one of N worker processes:

    python3 -I tools/checks/unittest_jobs.py --jobs N DIR [PATTERN]    (PATTERN: test_*.py)

What `python3 -I -m unittest discover -s DIR -p PATTERN` runs, and as it reports it: each test as
it ends (ok, FAIL, ERROR or skip, its seconds, its id), then each failure in full, `Ran N tests`,
and OK or FAILED; exit 0 only when every test passed and there was at least one. A module that
doesn't import fails as unittest's discovery says it does.

For tests that each start processes and wait for them (checks/harness/gate.sh's agent-run.unit:
67 tests, 15 s one at a time, most of it in the processes they start). A worker is a process, not a
thread, because a test may change its process's environment or sys.argv while it runs (desk's
tests do): within a worker the tests run one after another, as they do under unittest. So a test
may not count on running alone on the machine (a port, a display, a path of its own, never a fixed
one): each test here makes its own, as a test beside other checks already must.
"""

from __future__ import annotations

import argparse
import multiprocessing
import os
import sys
import time
import traceback
import unittest
from concurrent.futures import ProcessPoolExecutor, as_completed
from concurrent.futures.process import BrokenProcessPool


def _start(top: str) -> None:
    if top not in sys.path:
        sys.path.insert(0, top)


def _run(test_id: str) -> tuple[str, str, list[tuple[str, str]], float]:
    """One test, by its id, in this worker: (id, status, [(kind, text)], seconds)."""
    started = time.monotonic()
    result, escaped = unittest.TestResult(), []
    try:
        unittest.defaultTestLoader.loadTestsFromName(test_id)(result)
    except BaseException:  # noqa: BLE001  what unittest's own machinery let through
        escaped.append(("ERROR", traceback.format_exc()))
    bad = escaped + [("ERROR", text) for _, text in result.errors] + [("FAIL", text) for _, text in result.failures]
    bad += [("FAIL", f"unexpected success: {t}") for t in result.unexpectedSuccesses]
    status = bad[0][0] if bad else ("skip" if result.skipped and not result.testsRun - len(result.skipped) else "ok")
    return test_id, status, bad, time.monotonic() - started


def _ids(suite: unittest.TestSuite) -> list[str]:
    out: list[str] = []
    for t in suite:
        out += _ids(t) if isinstance(t, unittest.TestSuite) else [t.id()]
    return out


def main(argv: list[str]) -> int:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--jobs", type=int, default=4, help="worker processes, tests at a time (default 4)")
    p.add_argument("dir", help="the directory to discover tests in, as unittest's -s")
    p.add_argument("pattern", nargs="?", default="test_*.py", help="as unittest's -p (default test_*.py)")
    a = p.parse_args(argv)
    if a.jobs < 1:
        p.error(f"--jobs takes a whole number from 1, not {a.jobs}")
    top = os.path.abspath(a.dir)
    if not os.path.isdir(top):
        p.error(f"no directory {a.dir}")
    _start(top)
    loader = unittest.TestLoader()
    suite = loader.discover(top, pattern=a.pattern, top_level_dir=top)
    if loader.errors:  # a module that doesn't import: unittest's discovery says so, and fails
        for text in map(str, loader.errors):
            print(text, end="" if text.endswith("\n") else "\n")
        print(f"FAILED (discovery errors={len(loader.errors)})")
        return 1
    ids = _ids(suite)
    started = time.monotonic()
    done: list[tuple[str, str, list[tuple[str, str]], float]] = []
    # forkserver: each worker imports the test modules itself, from a process that started no test
    # and no thread; a test's changes to its process stay in its worker. A worker that dies (a test
    # that kills its own process) fails the run with the tests it left, rather than hang it.
    ctx = multiprocessing.get_context("forkserver")
    with ProcessPoolExecutor(min(a.jobs, max(1, len(ids))), mp_context=ctx, initializer=_start, initargs=(top,)) as pool:
        futures = {pool.submit(_run, i): i for i in ids}
        for f in as_completed(futures):
            try:
                r = f.result()
            except BrokenProcessPool as e:
                r = (futures[f], "ERROR", [("ERROR", f"its worker process died: {e}")], 0.0)
            done.append(r)
            print(f"{r[1]:<5} {r[3]:5.2f} s  {r[0]}", flush=True)
    bad = [(test_id, kind, text) for test_id, _, rows, _ in done for kind, text in rows]
    skipped = sum(1 for r in done if r[1] == "skip")
    for test_id, kind, text in bad:
        print(f"\n{'=' * 70}\n{kind}: {test_id}\n{'-' * 70}\n{text}", end="" if text.endswith("\n") else "\n")
    print(f"\n{'-' * 70}\nRan {len(done)} tests in {time.monotonic() - started:.3f}s, {a.jobs} at a time\n")
    if bad:
        print(f"FAILED (failures and errors={len(bad)})")
        return 1
    if not done:
        print(f"NO TESTS RAN: none in {a.dir} matching {a.pattern}")
        return 1
    print("OK" + (f" (skipped={skipped})" if skipped else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
