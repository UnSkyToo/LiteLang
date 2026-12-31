"""External C1/C2/C3 verifier. Does not select a compiler or approve a release."""
import argparse
import re
import sys
from pathlib import Path

TOOLS = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(TOOLS))
from release06.integrity import describe_file, member, read_json, require
from release07.archives import compare, digest, save

TARGETS = ["checker", "lexer", "lite", "native", "parser", "resolver"]
SDK = ["bench", "codec", "runner"]
LOCK = "2e680c7ec581b542ffc9d68ba903ed3cea4ee2d7c80cdfe31de6f732ada8a1d6"
KIT = "c50b19c3844293471aba67fbb52465d7f761bd7d7ca325560ed539de56abc435"
NATIVE = "35832d5d949b3c0e752dbe7b58dbd3fbc6a97f99a3559d44de6c3bc31796cb07"
LITE = "d4c99f07df3a161bbfec521123c3c19618fecb1ec9119fc70d24541445f0b6a3"
TABLE = "selfhost/src/semantics/builtin/sources.lite"
FLAGS = "--profile release --optimize speed --debug none --linker lld --no-cache --no-gc --reproducible --locked --json --json-version 2".split()
TOOLS_IN_KIT = {"toolchain/bin/" + f for f in
                ("llc.exe", "opt.exe", "lld-link.exe", "lite-legacy.exe", "lite-jobs.exe", "llvm.txt")}
TOOLS_IN_KIT.update("toolchain/licenses/" + f + ".txt" for f in ("LLD", "LLVM", "THIRD-PARTY"))
TOOLS_IN_KIT.update("toolchain/lib/" + f for f in
                    ("lite_rt.lib", "lite_gc.lib", "lite_rt_test.lib", "lite_gc_test.lib", "runtime.txt"))
INSTALL = TOOLS_IN_KIT | {k + ".exe" for k in TARGETS + SDK} | {"builders.txt", "runner.txt", "bench.txt"}


def verified(path, expected):
    require(digest(path) == expected, f"unapproved input {path}")
    return read_json(path)


def check_actions(stage, receipt):
    labels = ["prepare", "embed"]
    labels += ["build-" + key for key in TARGETS] if receipt["stage"] == "C1" else ["build-all"]
    labels += ["probe-" + key for key in TARGETS] + ["client-probe", "run-client", "client-sdk"]
    labels += ["probe-" + key for key in SDK]
    require([a["name"] for a in receipt["actions"]] == labels, f"action sequence {stage}")
    for item in receipt["actions"]:
        label = item["name"]
        log = stage / "log" / label
        audit = verified(log / "audit.json", item["audit"])
        require(audit["status"] == "passed" and audit["code"] == 0 and audit["events"] > 0, log)
        for file in ("policy.json", "stdin", "command.json", "stdout", "stderr", "events.jsonl"):
            sha = digest(member(log, file))
            require(sha == audit["sha256"][file], f"changed {log}/{file}")
            if file not in ("policy.json", "stdin"):
                require(sha == item[file.split(".")[0]], f"wrong action pin {file}")
        cmd = read_json(log / "command.json")
        code = 42 if label == "run-client" else 0
        require(cmd["observer"] == "VA-2" and cmd["exit"] == cmd["expected"] == code
                and not (log / "stderr").stat().st_size, f"bad exit {log}")
        count = {"prepare": 1, "build-all": 6, "client-probe": 1, "client-sdk": 3}.get(
            label, int(label.startswith("build-")))
        require(item["builds"] == count == read_json(log / "policy.json")["builds"], f"build count {log}")
        if count:
            driver = receipt["install"]["lite.exe"] if label.startswith("client-") else (
                receipt["builders"]["native" if receipt["stage"] == "C1" else "lite"])
            require(cmd["sha256"] == driver and cmd["argv"][-len(FLAGS):] == FLAGS, f"wrong builder or flags {log}")
        elif label.startswith("probe-"):
            require(cmd["sha256"] == receipt["install"][label[6:] + ".exe"], f"wrong probe {log}")
        else:
            product = receipt["prepare"] if label == "embed" else receipt["clients"]["probe"]
            require(cmd["sha256"] == product["exe"]["sha256"], f"wrong generated program {log}")


def products(stage, receipt):
    require(sorted(receipt["targets"]) == TARGETS and set(receipt["clients"]) == set(SDK + ["probe"]),
            f"missing targets {stage}")
    groups = {"prepare": receipt["prepare"], **receipt["targets"], **receipt["clients"]}
    paths = set()
    result = {}
    for name, rows in groups.items():
        require(set(rows) == {"exe", "ir", "object", "instances", "map"}, f"artifacts {name}")
        root = {"prepare": "prepare", "probe": "clients/probe"}.get(name,
            "clients/sdk" if name in SDK else "source/selfhost")
        result[name] = {}
        for key, row in rows.items():
            path = Path(row["file"]).resolve(strict=True)
            require(path.is_relative_to(stage / root / ".lite") and path not in paths and
                    describe_file(path) == {"bytes": row["bytes"], "sha256": row["sha256"]} and row["bytes"] > 0,
                    f"wrong product {name}/{key}")
            paths.add(path)
            result[name][key] = path
        if name in TARGETS + SDK:
            require(rows["exe"]["sha256"] == receipt["install"][name + ".exe"], f"substituted {name}")
    return result


def check(chain, review, *, pilot=False):
    spec = verified(chain / "input.json", review["source"])
    require(spec["format"] == 2 and spec["version"] == "0.8.0" and not spec["coreOnly"] and
            spec["targets"] == TARGETS and spec["downstream"] == SDK and spec["flags"] == FLAGS,
            "wrong source or incomplete SDK")
    require(re.fullmatch("[a-f0-9]{64}", review["verdict"]) and sorted(review["records"]) == ["C1", "C2", "C3"],
            "missing V identity or receipts")
    require(TABLE not in spec["files"] and "knowledge/manifest.json" not in spec["files"], "external generated inputs")
    for key, sha in spec["files"].items():
        require(digest(member(chain / "S", key)) == sha, f"changed S member {key}")
    parent, builders = KIT, {"native": NATIVE, "lite": LITE}
    previous = None
    artifacts = {}
    records = {}
    for name in ("C1", "C2", "C3"):
        stage = chain / name
        record = verified(stage / "record.json", review["records"][name])
        require(record["format"] == 2 and record["version"] == "0.8.0" and record["stage"] == name
                and record["status"] == "complete" and record["source"] == review["source"]
                and record["parent"] == parent and record["builders"] == builders and record["audit"],
                f"wrong parent, stage or audit {name}")
        require(set(record["install"]) == INSTALL, f"wrong inventory {name}")
        for key, sha in record["install"].items():
            require(digest(member(stage / "install", key)) == sha, f"modified installation {name}/{key}")
        for key, sha in spec["runtime"].items():
            require(record["install"]["toolchain/lib/" + key] == sha, f"wrong target runtime {key}")
        require(digest(stage / "temporary.lock") == record["lock"] == digest(stage / "source/selfhost/lite.toolchain.lock")
                == digest(stage / "prepare/lite.toolchain.lock") == (previous["childLock"] if previous else LOCK),
                f"wrong parent lock {name}")
        require(digest(stage / "child.lock") == record["childLock"] == digest(stage / "clients/sdk/lite.toolchain.lock")
                == digest(stage / "clients/probe/lite.toolchain.lock"), f"wrong child lock {name}")
        require(digest(stage / "source" / TABLE) == spec["generated"] == record["generated"]["sources.lite"]
                and record["generated"]["std"] == spec["std"], f"wrong table {name}")
        check_actions(stage, record)
        artifacts[name] = products(stage, record)
        builders = {k: record["install"][k + ".exe"] for k in builders}
        parent, previous, records[name] = review["records"][name], record, record
    require(records["C2"]["jobs"] != records["C3"]["jobs"] and records["C2"]["reverse"] != records["C3"]["reverse"],
            "missing alternate order or job count")
    maps = {}
    for name, rows in artifacts["C2"].items():
        for key, path in rows.items():
            other = artifacts["C3"][name][key]
            if key == "map":
                maps[name] = {"C2": digest(path), "C3": digest(other)}
            else:
                compare(path, other)
    require(records["C2"]["install"] == records["C3"]["install"], "different C2/C3 installations")
    if not pilot:
        require(records["C2"]["install"] == review["installation"], "different M6 installation")
    return spec, {"version": "0.8.0", "source": review["source"], "verdict": review["verdict"],
                  "records": review["records"], "maps": maps, "debug": "none", "pdb": "separate"}


def arguments():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("chain", type=Path)
    parser.add_argument("review", type=Path)
    parser.add_argument("sha256")
    parser.add_argument("output", type=Path)
    return parser.parse_args()


def execute(operation, *, pilot=False):
    args = arguments()
    args.output = args.output.resolve()
    args.output.mkdir(parents=True)
    try:
        chain = args.chain.resolve(strict=True)
        review = verified(args.review, args.sha256)
        spec, result = check(chain, review, pilot=pilot)
        operation(chain, args.output, spec, result, review)
        save(args.output / "result.json", result)
    except Exception as error:
        save(args.output / "first-difference.json", {"review": args.sha256, "reason": str(error)})
        raise


if __name__ == "__main__":
    execute(lambda *_: None)
