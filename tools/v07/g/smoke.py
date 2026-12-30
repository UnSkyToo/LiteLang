"""Independent public-entry checks. No compilation aids are placed in the test roots."""
import argparse
from pathlib import Path
import json
import os
import shutil
import subprocess
import sys
import tempfile

ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "tools"))
from release07.archives import TARGETS, digest, run, save, environment, require, read_json, unique

QUESTIONS = [
    {"id": "def", "kind": "definition", "offset": 603},
    {"id": "call", "kind": "type", "span": [596, 648], "why": True},
    {"id": "borrow", "kind": "ownership", "offset": 615},
]
COMMAND = ["query", "--batch", "q.json", "--json", "--json-version", "2"]


def inventory(root):
    return {str(p.relative_to(root)): digest(p) for p in sorted(root.rglob("*")) if p.is_file()}


def check(args, work):
    app = args.bin / "lite.exe"
    project = args.source / "selfhost"
    temp = work / "原始 输入"
    temp.mkdir()
    env = environment(work, args.bin)
    bare = environment(work)
    expected = digest(app)
    source = (ROOT / "examples/batch.lite").read_bytes()
    require(len(source) == 674 and source[596:610] == b"batch.ReportTo" and source[615:620] == b"total", "source drift")
    (temp / "batch.lite").write_bytes(source)
    save(temp / "q.json", dict(version=2, entry="batch.lite", questions=QUESTIONS))
    outcomes = {}
    evidence = dict(status="running", compiler=expected, version="0.7.0", calls=outcomes,
                    input=digest(source), project=inventory(project / "src"), manifest=digest(project / "lite.toml"))
    path = work / "result.json"
    save(path, evidence)

    def invoke(label, argv, *, cwd=temp, code=0, limit=None, binary=app, compile=False):
        before = {} if compile else inventory(cwd)
        data = run(work / "calls" / label, binary, argv, cwd, env if compile else bare, code=code)
        require(data.endswith(b"\n") and b"\r" not in data and (code == 2 or not limit or len(data) <= limit), label)
        require(compile or inventory(cwd) == before, f"read command wrote files: {label}")
        obj = json.loads(data, object_pairs_hook=unique)
        outcomes[label] = dict(exit=code, stdout=digest(data), bytes=len(data), app=digest(binary))
        return obj

    def identity(label, exe, word, input_dir=temp):
        raw = run(work / "calls" / label, exe, ["--version"], input_dir, bare)
        require(raw == f"{word} 0.7.0\n".encode(), label)

    try:
        identity("version", app, "lite")
        identity("native", args.bin / "native.exe", "native")
        require(b"query --batch" in run(work / "calls/help", app, ["--help"], temp, bare), "usage")
        raw = invoke("three", COMMAND)
        heads = raw["results"]
        require(raw["ok"] and raw["work"] == dict(reads=1, listings=1, parses=1, analyses=1, body_checks=4), "repeated work")
        require([row["id"] for row in heads] == [q["id"] for q in QUESTIONS], "order")
        require(heads[0]["result"]["symbol"]["definition"] == {"file": "batch.lite", "start": 219, "end": 227},
                "definition")
        call = heads[1]["result"]
        require(call["call"]["owner_type_arguments"] == ["int"] and call["call"]["method_type_arguments"] == ["Total"]
                and call["dispatches"][0]["implementation"]["definition"]["start"] == 120, "missing dispatch")
        require(heads[2]["result"]["ownership"]["argument_mode"] == "mut", "lost write borrow")
        require(all(r["reliability"] == "known" for r in heads), "imprecise successful result")
        words = ((["definition", "batch.lite", "--offset", "603"]),
                 (["type", "batch.lite", "--span", "596..648", "--why"]),
                 (["ownership", "batch.lite", "--offset", "615"]))
        for row, argv in zip(heads, words):
            single = invoke("one-" + row["id"], argv + ["--json", "--json-version", "2"])
            require(row["result"] == single["result"] and row["selection"] == single["selection"]
                    and single["snapshot"] == raw["snapshot"], argv)
        minimum = invoke("too-small", COMMAND + ["--max-bytes", "1"], code=2)["required_bytes"]
        require(minimum > 1, "minimum")
        invoke("minimum", COMMAND + ["--max-bytes", str(minimum)], limit=minimum)
        require(outcomes["minimum"]["bytes"] == minimum, "LF budget")
        token = None
        cursor = []
        offset = 0
        reconstructed = {q["id"]: {} for q in QUESTIONS}
        for index in range(64):
            doc = invoke("page-" + str(index), COMMAND + ["--max-bytes", "4096", *cursor], limit=4096)
            require(doc["work"] == raw["work"] and doc["coverage"] == raw["coverage"], "changed analysis on page")
            page = doc["page"]
            require(page["start"] == offset and page["returned"] > 0 and page["total"] == raw["page"]["total"], "page")
            offset += page["returned"]
            for delivered, complete in zip(doc["results"], heads):
                require(delivered["id"] == complete["id"] and delivered["resolution"] == complete["resolution"], "lost item")
                dest = reconstructed[delivered["id"]]
                for key, value in delivered["result"].items():
                    if isinstance(value, list) and complete["result"][key]:
                        dest.setdefault(key, []).extend(value)
                    else:
                        require(key not in dest, f"duplicate fact {key}")
                        dest[key] = value
            if not page["truncated"]:
                require(offset == page["total"], "missing rows")
                break
            token = page["next_cursor"]
            cursor = ["--cursor", token]
        require(token and all(r["result"] == reconstructed[r["id"]] for r in heads), "page contents")
        invoke("changed-budget", COMMAND + ["--max-bytes", "4097", *cursor], code=2)
        invoke("changed-policy", COMMAND + ["--max-bytes", "4096", *cursor, "--no-gc"], code=2)
        other = work / "lite.exe"
        shutil.copyfile(app, other)
        with other.open("ab") as f:
            f.write(b"probe: changed executable identity")
        identity("same-version", other, "lite")
        invoke("wrong-builder", COMMAND + ["--max-bytes", "4096", *cursor], code=2, binary=other)
        for i, bad in enumerate([
            b'{"version":2,"version":2}', b'{"version":2,"\\u0076ersion":2}', b'{"id":"\\ud800"}',
            b'{"x":"\\udfff"}', b'{"x":"\x00"}', b'\xff', b'{"version":02}', b"[" * 66 + b"]" * 66,
            b'{"version":2,"questions":[],"entry":"batch.lite"} garbage',
        ]):
            (temp / "q.json").write_bytes(bad)
            invoke("malformed-" + str(i), COMMAND, code=2)
        for i, changes in enumerate([{"questions": QUESTIONS * 2}, {"entry": "../batch.lite"}, {"version": 1},
                                     {"entry": str(temp / "batch.lite")}, {"apply": True},
                                     {"questions": [dict(QUESTIONS[0], kind="rename")]}]):
            save(temp / "q.json", {"version": 2, "entry": "batch.lite", "questions": QUESTIONS, **changes})
            invoke("invalid-" + str(i), COMMAND, code=2)
        selected = ["checker", "lexer"]
        shutil.copytree(project / "src", temp / "src")
        shutil.copyfile(project / "lite.toml", temp / "lite.toml")
        target = dict(id="def", kind="definition", file="src/cmd/lexer/main.lite", offset=4479)
        save(temp / "q.json", dict(version=2, project="lite.toml", targets=selected, questions=[target, dict(target, id="again")]))
        answer = invoke("group", COMMAND)
        require(answer["targets"] == selected and answer["work"]["analyses"] == 1 and
                answer["results"][0]["result"] == answer["results"][1]["result"] and
                answer["results"][0]["result"]["symbol"]["qualified"] == "syntax.scanner.Next", "target projection")
        save(temp / "q.json", dict(version=2, project="lite.toml", targets=sorted(TARGETS), questions=[target]))
        files = inventory(temp)
        with subprocess.Popen([app, *COMMAND], cwd=temp, env=bare, stdin=subprocess.DEVNULL,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE) as task:
            try:
                task.wait(timeout=.01)
                raise RuntimeError("batch finished before cancellation")
            except subprocess.TimeoutExpired:
                task.kill()
                stdout, stderr = task.communicate(timeout=10)
                require(task.returncode and not stdout and not stderr and inventory(temp) == files, "cancellation")
                evidence["cancelled"] = dict(pid=task.pid, exit=task.returncode)
        after = invoke("fresh-after-cancel", COMMAND)
        require(after["coverage"]["complete"] and after["work"]["analyses"] == 1, "poisoned next request")
        for label, text, code in [("base", b"42", 42), ("change", b"43", 43), ("restore", b"42", 42),
                                  ("wrong-return", b"false", 1)]:
            case = work / label
            case.mkdir()
            (case / "main.lite").write_bytes(b"int Main() { return " + text + b"; }\n")
            status = int(code == 1)
            invoke(label + "-check", ["check", "main.lite", "--json"], cwd=case, code=status)
            command = ["build", "main.lite", "--no-gc", "--no-cache", "--linker", "lld", "--json", "--json-version", "2"]
            obj = invoke(label + "-build", command, cwd=case, code=status, compile=True)
            if status:
                require(not obj["ok"] and not obj.get("output") and not list(case.rglob("*.exe")), "bad input published")
                continue
            program = Path(obj["output"])
            require(obj["publication"] == "published" and obj["sha256"]["exe"] == digest(program), "wrong output")
            require(not run(work / "calls" / (label + "-run"), program, [], case, bare, code=code), label)
        require(digest(app) == expected, "compiler changed")
        evidence["status"] = "passed"
    except BaseException as e:
        evidence["status"] = "failed"
        evidence["first_difference"] = str(e)
        raise
    finally:
        save(path, evidence)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("--bin", type=Path, required=True)
    parser.add_argument("--source", type=Path, required=True)
    options = parser.parse_args()
    options.bin = options.bin.resolve(strict=True)
    options.source = options.source.resolve(strict=True)
    base = ROOT / "target/v07/G/smoke"
    base.mkdir(parents=True, exist_ok=True)
    folder = Path(tempfile.mkdtemp(dir=base))
    print(folder, flush=True)
    check(options, folder)
