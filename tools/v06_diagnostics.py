"""A13. Check original programs and independent rewrites without running user code."""

import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[1]
CASES = ROOT / "tests/v06/diagnostics"
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tests/checker"))
from protocol.compare import difference, project
from protocol.verify import Inputs, decode, require, validate


def save(path, value):
    path.write_text(json.dumps(value, indent=2, ensure_ascii=False) + "\n", encoding="utf8", newline="\n")


def layout(src):
    src = re.sub(rb"\bb\b", b"accumulator", src)
    src = src.replace(b".Count", b" . Count").replace(b"    ", b"\t")
    return "// 变体 🌱\r\n".encode() + src.replace(b"\n", b"\r\n")


def cases():
    for name, expected in json.loads((CASES / "expected.json").read_bytes()).items():
        src = (CASES / (name + ".lite")).read_bytes()
        yield name, src, expected

        # Rebase the authored spans through edits to the input bytes. Never
        # infer locations, types or causes from either implementation.
        def rebase(row):
            a, b, *tail = row
            return [len(layout(src[:a])), len(layout(src[:b])), *tail]

        yield name + "-layout", layout(src), {
            **expected, "primary": rebase(expected["primary"]),
            "related": list(map(rebase, expected["related"])),
            "expressions": list(map(rebase, expected["expressions"])),
        }
        if name == "yield":
            grouped = src.replace(b"x = {", b"x = ({").replace(b"};", b"});")
            yield "grouped-yield", grouped, {
                **expected, "primary": [73, 74], "related": [[34, 75]],
                "expressions": [[34, 75, "blocked", "int"], [63, 65, "known", "int"]],
            }
            yield "nested-yield", src.replace(b"yield 42;", b"yield {yield 42;};"), {
                **expected, "primary": [81, 82], "related": [[34, 82]],
                "expressions": [[34, 82, "blocked", "int"], [62, 73, "known", "int"],
                                [69, 71, "known", "int"]],
            }
        if name == "moved":
            yield "grouped-receiver", src.replace(b"b.Count", b"(b).Count"), {
                **expected, "primary": [172, 173],
                "expressions": [[171, 174, "error", "ListBuilder<int>"], [171, 180, "blocked", "int"],
                                [171, 185, "blocked", "int"], [183, 185, "known", "int"]],
            }


def location(row):
    require(row["file"] == "main.lite", row)
    return [row["start"], row["end"]]


def diagnostic(row, expected, reason=True):
    require(row["code"] == expected["code"], row)
    if reason:
        require(row["reason"] == expected["reason"], row)
    require(location(row.get("primary", row)) == expected["primary"], row)
    require(list(map(location, row["related"])) == expected["related"], row)
    for fix in row.get("fixes", []):
        require(not fix["edits"] and fix["applicability"] != "automatic", fix)


def check_events(run, label, src, expected):
    inputs = Inputs({"main.lite": src}, {"main.lite": "main"}, {"main": {"main.lite"}})
    detail = run(label, label)
    rows, summary = validate(detail.splitlines(True), inputs, 1)
    count = run(label + "-count", label, extra=["--count-only"])
    require(decode(count) == summary and count == detail.splitlines(True)[-1], "wrong count-only result")
    require(summary["errors"] == 1 and summary["blocked"] == 0, summary)
    issues = [r for r in rows if r["event"] == "Diagnostic"]
    diagnostic(issues[0], expected)
    for a, b, status, ty in expected["expressions"]:
        hits = [r for r in rows if r["event"] == "Expression" and location(r) == [a, b]]
        require(len(hits) == 1 and hits[0]["status"] == status and hits[0]["type"] == ty,
                {"expected": [a, b, status, ty], "actual": hits})
    if expected["code"] == "E0501":
        effects = [r for r in rows if r["event"] == "Effects"]
        require(len(effects) == 1 and effects[0]["requires_gc"] and
                list(map(location, effects[0]["path"])) == [expected["primary"]], effects)
    if expected["code"] == "E0205":
        a, b, *_ = expected["expressions"][1]
        bindings = [r for r in rows if r["event"] == "Binding" and r["end"] == b]
        require(len(bindings) == 1 and bindings[0]["status"] == "known" and
                bindings[0]["declaration"] == {"builtin": "ListBuilder<int>.Count"}, bindings)
        reads = [r for r in rows if r["event"] == "Access" and location(r) == [a, b]]
        require(len(reads) == 1 and reads[0]["mode"] == "read" and
                location(reads[0]["related"]) == expected["related"][0], reads)
    return project(rows, "main")[0]


def check_cli(run, expected, native):
    def request(name, command, version=2, extra=(), binary="lite"):
        flags = ["--json", *extra]
        if version == 2:
            flags.extend(["--json-version", "2"])
        reply = decode(run(name, binary, command, flags))
        require(reply["version"] == version and reply["ok"] is False, reply)
        require(len(reply["diagnostics"]) == 1, reply)
        issue = reply["diagnostics"][0]
        if binary == "native":
            require(reply["backend"] == "selfhost" and reply["status"] == "source_error" and
                    reply["publication"] == "not_published" and not reply["phases"], reply)
            # MDiagnostics carries the machine reason as its message.
            require(issue["message"] == expected["reason"] or issue.get("reason") == expected["reason"], issue)
        diagnostic(issue, expected, reason=version == 2 and binary == "lite")
        if expected["code"] == "E0501" and binary == "lite":
            require([location(s["site"]) for s in issue["gc_path"]] == [expected["primary"]], issue)
        return reply

    request("v1", "check", 1)
    report = request("v2", "check")
    ref = report["diagnostics"][0]["diagnostic_ref"]
    require(ref.startswith("d2:") and not report["page"]["truncated"], report)
    coverage = report["coverage"]
    require(not coverage["complete"] and coverage["blocked_total"] == 1 and
            location(coverage["blocked"][0]["location"]) == expected["primary"], coverage)
    query = ["--intent", "fix", "--diagnostic", ref]
    context = request("context", "context", extra=query)["result"]
    require(context["diagnostic"]["diagnostic_ref"] == ref and context["behavior_verified"] is False, context)
    require(location(context["diagnostic"]["primary"]) == expected["primary"], context)
    evidence = [location(e["site"]) for e in context["evidence"] if "site" in e]
    require(all(related in evidence for related in expected["related"]), evidence)
    # Identical bytes under a different source root cannot authorize a fix.
    stale = decode(run("stale", "lite", "context", [*query, "--json"], exit_code=2))
    require(stale["diagnostics"][0]["reason"] == "stale_reference", stale)
    fix = request("fix", "fix")["result"]
    require(not fix["applied"] and not fix["changeset"]["files"], fix)
    request("build", "build", 1)
    request("build-v2", "build")
    if native:
        request("native-build", "build", binary="native")


def traps(root):
    probe = root / "trap.exe"
    subprocess.run(["rustc", "--edition=2024", CASES / "trap.rs", "-o", probe], cwd=root,
                   check=True, timeout=90)
    require(subprocess.run([probe], cwd=root, timeout=10).returncode == 97 and
            probe.with_suffix(".invoked").exists(), "probe self-test failed")
    folder = root / "toolchain/bin"
    folder.mkdir(parents=True)
    env = {"LITE_TOOLCHAIN": str(folder.parent)}
    for var, tool in [("OPT", "opt"), ("LLC", "llc"), ("LINK", "link"), ("LLD", "lld-link")]:
        path = folder / (tool + ".exe")
        shutil.copyfile(probe, path)
        env["LITE_" + var] = str(path)
    return env


def exercise(folder, binaries, env, src, expected):
    folder.mkdir()
    save(folder / "expected.json", expected)
    logs = []

    def run(label, binary, command=None, extra=(), exit_code=1):
        work = folder / ("v2" if label == "context" else label)
        source = work / "main.lite"
        if label != "context":
            work.mkdir()
            source.write_bytes(src)
        args = [str(binaries[binary])]
        if command:
            args.append(command)
        args.extend(["main.lite", "--no-gc", *extra])
        entry = {"argv": args, "cwd": str(work)}
        logs.append(entry)
        save(folder / "commands.json", logs)
        with (folder / (label + ".stdout")).open("wb") as out, (folder / (label + ".stderr")).open("wb") as err:
            proc = subprocess.run(args, env={**os.environ, **env}, cwd=work, timeout=60,
                                  stdin=subprocess.DEVNULL, stdout=out, stderr=err)
        entry["exit"] = proc.returncode
        save(folder / "commands.json", logs)
        require(not list((folder.parent / "toolchain/bin").glob("*.invoked")), f"{label}: tool invoked")
        require(proc.returncode == exit_code and not (folder / (label + ".stderr")).stat().st_size, entry)
        require(source.read_bytes() == src and [p for p in work.rglob("*") if p.is_file()] == [source],
                f"{label}: changed input or created an artifact")
        return (folder / (label + ".stdout")).read_bytes()

    left = check_events(run, "checker", src, expected)
    right = check_events(run, "reference", src, expected)
    diff = difference(left, right)
    require(diff is None, diff)
    check_cli(run, expected, "native" in binaries)
    return {"events": len(left), "commands": len(logs)}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("checker", "reference", "lite", "native"):
        parser.add_argument("--" + key, type=Path, required=key != "native")
    parser.add_argument("--work", type=Path, default=ROOT / "target/v06/diagnostics")
    args = parser.parse_args()
    args.work.mkdir(exist_ok=True, parents=True)
    root = Path(tempfile.mkdtemp(dir=args.work.resolve(), prefix="a13-"))
    binaries = {k: p.resolve(strict=True) for k, p in vars(args).items() if k != "work" and p}
    hashes = {str(p): hashlib.sha256(p.read_bytes()).hexdigest() for p in binaries.values()}
    require(len(set(hashes.values())) == len(binaries), "expected independent executables")
    env = traps(root)
    save(root / "inputs.json", {"environment": env, "sha256": hashes})
    report = {"root": str(root), "native": "native" in binaries, "passed": {}, "failed": {}}
    for case, src, expected in cases():
        try:
            report["passed"][case] = exercise(root / case, binaries, env, src, expected)
        except (OSError, ValueError, KeyError, IndexError, TypeError, subprocess.TimeoutExpired) as error:
            report["failed"][case] = str(error)
        save(root / "report.json", report)
    require(all(hashlib.sha256(Path(path).read_bytes()).hexdigest() == digest
                for path, digest in hashes.items()), "candidate changed during verification")
    print(json.dumps(report))
    return int(bool(report["failed"]))


if __name__ == "__main__":
    sys.exit(main())
