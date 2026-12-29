"""Check the four compiled collections fixtures, in alphabetical order."""

import argparse
import os
from pathlib import Path
import re
import subprocess


# Removing 8 then inserting it again leaves 3, 5, 8. The spread
# ignores the duplicate 3 and appends 9. Dictionary keys are not indices.
EXPECTED = {
    "entries": b"2=zz\n1=cd\n0=ab\n5=next\n3\n5\n8\n9\n",
    "keys": b"",
    "slices": b"ab\ncd\ncd\n",
    "views": b"",
}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in EXPECTED:
        parser.add_argument(name, type=Path, help=f"executable built from {name}.lite")
    parser.add_argument("--probe", action="store_true", help="require --test-runtime counters")
    args = parser.parse_args()
    env = os.environ.copy()
    env.pop("LITE_TEST_COPIES", None)
    env.pop("LITE_TEST_LIST", None)
    stderr = rb"lite:alloc calls=[1-9][0-9]* live=0\r?\n" if args.probe else b""
    for name, output in EXPECTED.items():
        exe = getattr(args, name).resolve(strict=True)
        proc = subprocess.run([exe], env=env, capture_output=True, timeout=10)
        if proc.returncode != 42 or proc.stdout != output or not re.fullmatch(stderr, proc.stderr):
            raise RuntimeError(
                f"{name} expected={(42, output, stderr)!r} "
                f"actual={(proc.returncode, proc.stdout, proc.stderr)!r}"
            )
    print(f"passed {len(EXPECTED)} collections cases, probe={args.probe}")


if __name__ == "__main__":
    main()
