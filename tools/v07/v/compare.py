"""A29 raw comparison of two full --all-targets v2 build transcripts."""
from pathlib import Path

from evidence import ALL, require, save
from v06_oracle import parse


def first_delta(left, right):
    start = 0
    with left.open("rb") as a, right.open("rb") as b:
        while True:
            x, y = a.read(1 << 20), b.read(1 << 20)
            if x != y:
                pos = next((i for i, (u, v) in enumerate(zip(x, y)) if u != v), min(len(x), len(y)))
                return dict(offset=start + pos, left=x[pos:pos+32].hex(), right=y[pos:pos+32].hex())
            if not x:
                return None
            start += len(x)


def members(a, path):
    a.pin(path)
    report = parse(path.read_bytes())
    require(report["version"] == 2 and report["ok"] is True and report["backend"] == "selfhost"
            and report["publication"] == "published" and report["status"] == "built"
            and report["cache"]["enabled"] is False and report["diagnostics"] == [], str(path))
    rows = report["targets"]
    require(rows == report["outputs"] and sorted(r["target"] for r in rows) == sorted(ALL),
            "missing or repeated target")
    result = {}
    for row in rows:
        config = row["config"]
        for k, want in dict(profile="release", optimize="speed", debug="none", linker="lld",
                            locked=True, reproducible=True, no_gc=True, test_runtime=False).items():
            require(config[k] == want, f"{row['target']} expected {k}={want}")
        files = row["artifacts"]
        require(row["publication"] == "published" and row["cache"] == "disabled"
                and files["exe"] == row["output"] and set(files) >= {"exe", "ir", "object", "instances", "map"},
                f"incomplete target {row['target']}")
        for kind, name in files.items():
            if kind == "pdb" and not name:
                continue
            file = Path(name)
            require(file.is_absolute() and file.stat().st_size and file.resolve() not in result.values(),
                    f"empty, relative or aliased file {file}")
            a.pin(file, row["sha256"][kind])
            result[row["target"] + "/" + kind] = file.resolve()
    return result


def compare(a):
    left, right = (members(a, path) for path in a.args.pair)
    require(left.keys() == right.keys(), f"unpaired {left.keys() ^ right.keys()}")
    evidence = {}
    mismatch = None
    for name, file in left.items():
        other = right[name]
        require(not file.samefile(other), f"reused stage file {name}")
        delta = first_delta(file, other)
        evidence[name] = dict(left=file, right=other, delta=delta)
        if delta and name.split("/")[1] not in ("map", "pdb") and not mismatch:
            mismatch = f"{name} first difference {delta}"
    save(a.work / "artifacts.json", evidence)
    require(not mismatch, mismatch)
    return dict(files=len(left), auxiliary_differences=[k for k, v in evidence.items() if v["delta"]])
