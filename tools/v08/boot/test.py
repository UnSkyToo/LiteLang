"""Exercise the raw inputs and public projection without issuing a stage receipt."""
import argparse
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import TABLE, check, verified
from pack import (NODE_TABLES, check_docs, check_project, compare, deterministic_zip, digest,
                  payload, require, save, unpack, verify_zip)


def reject(test, reason):
    try:
        test()
    except ValueError as exc:
        require(reason in str(exc), f"wrong rejection {exc}")
        return str(exc)
    raise ValueError(f"accepted invalid control {reason}")


def project_controls(source, spec, table, files):
    negative = {}
    for name in ("selfhost/lite.arch.toml", "selfhost/lite.quality.toml", "selfhost/lite.test.toml",
                 "tools/setup-runtime.ps1", "tools/toolchain/common.ps1", "std/generator.lite"):
        omitted = dict(files)
        del omitted[name]
        negative[name] = reject(lambda: check_project(omitted), "missing SDK inputs")
    missing = dict(files)
    del missing[next(name for name in files if name.startswith("selfhost/tests/"))]
    negative["registration"] = reject(lambda: check_project(missing), "test registration mismatch")
    extra = dict(files)
    extra["selfhost/tests/unit/extra.test.lite"] = files["examples/add.lite"]
    negative["extra"] = reject(lambda: check_project(extra), "test registration mismatch")
    forged = dict(spec, copies={**spec["copies"], "examples/extra.lite": "examples/add.lite"})
    negative["copies"] = reject(lambda: payload(source, forged, table), "unexpected public copies")
    return negative


def exercise(chain, sha, receipt, work):
    spec = verified(chain / "input.json", sha)
    prepared = verified(chain / "C1/record.json", receipt)
    require(prepared["status"] == "prepared" and prepared["source"] == sha and prepared["audit"], "expected C1 preparation")
    require(not (chain / "S" / TABLE).exists(), "expected no precomputed table")
    negative = {}
    bad = {"records": {"C1": receipt, "C2": receipt, "C3": receipt}, "source": sha, "verdict": "1" * 64}
    negative["partial"] = reject(lambda: check(chain, bad), "wrong parent, stage or audit C1")
    make = lambda table: payload(chain / "S", spec, table)
    table = chain / "C1/source" / TABLE
    negative["table"] = reject(lambda: make(chain / "S/bootstrap/embed.lite"), "wrong generated standard library")
    files = make(table)
    negative.update(project_controls(chain / "S", spec, table, files))
    count = check_docs(files)
    for name in NODE_TABLES:
        missing = dict(files)
        del missing[name]
        negative["omit/" + name] = reject(lambda: check_docs(missing), "missing syntax vocabulary " + name)
        swapped = dict(files)
        swapped[name] = files[next(other for other in NODE_TABLES if other != name)]
        negative["swap/" + name] = reject(lambda: check_docs(swapped), "changed syntax vocabulary " + name)
    extra = dict(spec, files={"tests/v08/syntax-events/extra.txt": "0" * 64})
    negative["unlisted"] = reject(lambda: payload(chain / "S", extra, table), "non-public member")
    for i in (1, 2):
        archive = work / f"source-{i}.zip"
        members = files if i == 1 else dict(reversed(files.items()))
        deterministic_zip(archive, members, checksums=True)
        verify_zip(archive, files)
    compare(work / "source-1.zip", work / "source-2.zip")
    recovered = unpack(work / "source-1.zip", work / "含 空格", files)
    require(count == check_docs(recovered), "unexpected link count")
    lost = dict(files)
    del lost["std/binary.lite"]
    negative["members"] = reject(lambda: verify_zip(work / "source-2.zip", lost), "wrong members")
    changed = dict(files)
    changed["examples/docs/read-u16.lite"] = files["examples/add.lite"]
    negative["examples"] = reject(lambda: check_docs(changed), "changed example")
    fake = dict(spec, files={"private/secret.json": "0" * 64})
    negative["private"] = reject(lambda: payload(chain / "S", fake, table), "non-public member")
    return {"scope": "public source projection only", "links": count, "source": sha, "prepared": receipt,
            "members": len(files), "zip": digest(work / "source-1.zip"), "negative": negative}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("chain", type=Path)
    parser.add_argument("source")
    parser.add_argument("prepared")
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    args.output.mkdir(parents=True)
    try:
        save(args.output / "projection.json", exercise(args.chain.resolve(), args.source, args.prepared, args.output))
    except Exception as error:
        save(args.output / "first-difference.json", {"reason": str(error)})
        raise
