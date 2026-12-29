"""Run streams.lite and the existing tests/v02/{scalars,views}.lite executables."""

import argparse
import os
from pathlib import Path
import re
import subprocess


def check(exe, data, code, stdout, stderr, probe):
    # Closing the read end before launch makes a failed Write or Flush deterministic.
    if stdout is None:
        reader, writer = os.pipe()
        os.close(reader)
        with os.fdopen(writer, "wb") as pipe:
            proc = subprocess.run([exe], input=data, stdout=pipe, stderr=subprocess.PIPE, timeout=10)
    else:
        proc = subprocess.run([exe], input=data, capture_output=True, timeout=10)
    expected = re.escape(stderr)
    if probe:
        expected += rb"lite:alloc calls=[0-9]+ live=0\r?\n"
    if (proc.returncode != code or proc.stdout != stdout
            or not re.fullmatch(expected, proc.stderr)):
        raise RuntimeError(
            f"{exe} input={data[:40]!r} size={len(data)} expected={(code, stdout, expected)!r} "
            f"actual={(proc.returncode, proc.stdout, proc.stderr)!r}"
        )


def scalars():
    text = "bad -1\nbyte 0 0 1 0\nbyte 255 255 256 -255\nbad 256\nbad -1\n"
    for n in (0, 255, 20013, 128161, 55295, 55296, 57343, 57344, 1114111, 1114112):
        if 0xD800 <= n <= 0xDFFF or n > 0x10FFFF:
            text += f"bad {n}\n"
        else:
            char = chr(n)
            text += f"char {n} {len(char.encode())} {char} {char}\n"
    return text.encode()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("streams", type=Path)
    parser.add_argument("scalars", type=Path)
    parser.add_argument("views", type=Path)
    parser.add_argument("--probe", action="store_true", help="require --test-runtime output")
    args = parser.parse_args()
    fixtures = [
        (b"", 4, b"", b"empty\n"),
        (b"A", 42, b"[1/1 65 true] A", b""),
        (b"\0", 42, b"[1/1 0 false] \0", b""),
        ("💡中\0\\\"".encode(), 42, "[10/5 240 false] 💡中\0\\\"".encode(), b""),
        (b"x\xe4\xb8!tail", 6, b"bad 1..3/8\n", b""),
        (b"\xf0\x9f\x92", 6, b"bad 0..3/3\n", b""),
        (b"A", 5, None, b""),
        (b"A" * 131072, 5, None, b""),
    ]
    for data, code, output, error in fixtures:
        check(args.streams.resolve(), data, code, output, error, args.probe)
    check(args.scalars.resolve(), b"", 0, scalars(), b"", args.probe)
    check(args.views.resolve(), b"", 0, "中\0💡\n中💡\n".encode(), b"", args.probe)
    print(f"passed {len(fixtures) + 2} builtin cases, probe={args.probe}")


if __name__ == "__main__":
    main()
