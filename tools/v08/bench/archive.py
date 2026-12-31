"""X05 independent prototype. Never feeds a digest or archive to the compiler."""
from hashlib import sha256
import argparse
import json
from pathlib import Path
from struct import unpack_from
from time import perf_counter_ns


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def inspect(data):
    require(data.startswith(b"!<arch>\n") and len(data) <= 64 << 20, "archive header")
    at, objects = 8, 0
    while at < len(data):
        header = data[at:at + 60]
        require(len(header) == 60 and header[58:] == b"\x60\n", "member header")
        size = header[48:58].strip(b" ")
        require(size.isdigit(), "member size")
        n = int(size)
        at += 60
        require(n <= len(data) - at, "member extent")
        if header[:2] not in (b"/ ", b"//"):
            require(n >= 20, "short COFF header")
            machine = unpack_from("<H", data, at)[0]
            if machine == 0 and data[at + 2:at + 4] == b"\xff\xff":
                machine = unpack_from("<H", data, at + 6)[0]
            require(machine in (0, 0x8664), "not AMD64")
            objects += 1
        at += n + n % 2
    require(objects and at == len(data), "empty or truncated archive")
    return objects


def verify(read, expected, fused, *, measure=False):
    """Both variants reopen the archive before publication. No cross-call cache."""
    events = []

    def phase(name, action):
        start = perf_counter_ns() if measure else None
        value = action()
        elapsed = perf_counter_ns() - start if measure else None
        events.append(dict(phase=name, ns=elapsed, read_bytes=len(value) if name.endswith("read") else 0))
        return value

    counts = []
    for point in ("discover", "publish"):
        raw = phase(point + ".read", read)
        digest = phase(point + ".digest", lambda: sha256(raw).hexdigest())
        require(digest == expected, point + " digest changed")
        if not fused:
            raw = phase(point + ".format.read", read)
        counts.append(phase(point + ".format", lambda: inspect(raw)))
    require(counts[0] == counts[1], "objects changed")
    return dict(objects=counts[0], events=events, read_bytes=sum(e["read_bytes"] for e in events))


def experiment(lib, *, measure=False):
    a = lib / "lite_rt.lib"
    b = lib / "lite_rt_test.lib"
    data = a.read_bytes()
    expected = sha256(data).hexdigest()
    damaged = data[:66] + b"!!" + data[68:]
    results = {name: verify(a.read_bytes, expected, fused, measure=measure)
               for name, fused in (("separate", False), ("fused", True))}
    require(results["separate"]["read_bytes"] == 4 * len(data), "reference workload")
    require(results["fused"]["read_bytes"] == 2 * len(data), "fused workload")
    failures = {}
    for label, after, digest, reason in (
            ("swapped", b.read_bytes(), expected, "publish digest changed"),
            ("changed", damaged, expected, "publish digest changed"),
            ("bad_format", damaged, sha256(damaged).hexdigest(), "member header")):
        before = data if label != "bad_format" else damaged
        try:
            verify(iter([before, after]).__next__, digest, True)
        except ValueError as error:
            require(str(error) == reason, f"{label} wrong failure: {error}")
            failures[label] = str(error)
        else:
            raise ValueError(label + " wrongly accepted")
    return dict(scope="isolated archive reads only", sha256=expected, file_bytes=len(data),
                results=results, rejected=failures, production_change=False)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("library_directory", type=Path)
    args = parser.parse_args()
    print(json.dumps(experiment(args.library_directory), indent=2))
