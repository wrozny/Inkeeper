"""Runs the window scenarios: `python tests/e2e/run.py [name-part ...]`."""

import concurrent.futures
import sys
import time
import traceback

import cases_mcp  # noqa: F401
import cases_setups  # noqa: F401
import cases_window  # noqa: F401  (importing registers the cases)
from harness import CASES, Env


def run(name):
    env, started, details = Env(), time.time(), ""
    try:
        details = CASES[name](env) or ""
        passed = True
    except Exception:
        passed, details = False, traceback.format_exc()
    try:
        env.close()
    except OSError as error:
        details += f" [cleanup: {error}]"
    return passed, details, time.time() - started


def main():
    sys.stdout.reconfigure(encoding="utf-8")
    parts = sys.argv[1:] or [""]
    names = [name for name in CASES if any(part in name for part in parts)]
    failed = 0
    with concurrent.futures.ThreadPoolExecutor(4) as pool:
        for name, (passed, details, seconds) in zip(names, pool.map(run, names)):
            failed += not passed
            print(f"{'PASS' if passed else 'FAIL'}  {name}  {seconds:.1f}s  {details}")
    print(f"{len(names) - failed}/{len(names)} passed")
    return 1 if failed or not names else 0


if __name__ == "__main__":
    sys.exit(main())
