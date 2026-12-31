"""External review inputs. Keep V separate from S, generated reports and private material."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import zipfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))
from baseline import COMMIT, L0, PINS, TREE, require, digest

# Independent commitments recorded before evaluation. Neither the hidden
# tasks nor their expected results are read by this public-side utility.
BANK = "ee3524146bbcc7694a7f83890a0146044ff0eec23d4836109d521cb331a06405"
PREPARATION = "8195717ef357938e4877c68182fc99dc4eac262c8e2e965b9f12a74d8ed9c059"
ORACLE = "3c5c4758ccde2836d46132a031ed11daf752cddc91fba149f06b2186b89685ae"
MIGRATION = "f6990307317af45afdc49fd3fa329af2d1641b3b7fdb19a89b4fde4174e6563e"
PINS_V = {
    "bootstrap/L0-v08.txt": L0,
    "tools/v08/bench/plan.json": "47a38162ebbdc2ca35c89a15a588ca32bc86ccc51e9d4adb2581c342086023e6",
    "tools/v08/bench/workload.json": "8edbe598d07fee28667da2a6b9c4e1ef7e34bdf6940edb428702ed1fc202af62",
    "tools/v08/compat/variant/provider.py": "36ab8843c1b23eaf7100ccc0cf09551fb54df4b391bd575d2fb7e39221ec3413",
    "tools/v08/compat/variant/closed.py": "e1ff157ce322b389786e37844154fe00809b23bd37a1e4a88364925359c940b3",
}
ROOTS = ("tests/v08", "tools/v08", "tools/release08", "tests/release08",
         "docs/design/v0.8.0", "selfhost/tests", "tests/v06/debug",
         "selfhost/lite.arch.toml", "selfhost/lite.quality.toml", "selfhost/lite.test.toml",
         "docs/decisions/0079-ai-maintenance-release-scope.md", "bootstrap/L0-v08.txt",
         "tools/release07", "tools/release06", "tools/v07/va/Trace.cs", "tools/v07/g/process.ps1",
         "tools/toolchain/common.ps1", "tools/check_delivery.py", "tests/fixtures/v07",
         "tests/toolchain06.rs", "runtime/tests", "examples/batch.lite", "examples/cycle.lite")


def encode(value):
    return (json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":")) + "\n").encode()


def group(files):
    return digest(b"".join(name.encode() + b"\0" + hashlib.sha256(files[name]).digest() for name in sorted(files)))


def inventory():
    data = subprocess.check_output(["git", "ls-files", "-co", "--exclude-standard", "-z", "--", *ROOTS], cwd=ROOT)
    files = {}
    for name in sorted(set(data.decode("utf8").split("\0")) - {""}):
        file = ROOT / name
        require(file.is_file() and file.resolve() == file and not file.is_symlink(), f"invalid {name}")
        require(not set(file.relative_to(ROOT).parts).intersection({"private", ".lite", "holdout", "target", "dist"}),
                f"non-public source {name}")
        files[name] = file.read_bytes()
    for key, expected in PINS_V.items():
        require(digest(files[key]) == expected, "independent pin changed: " + key)
    workload = json.loads(files["tools/v08/bench/workload.json"])
    for name, pin in workload["files"].items():
        require(digest(files["tests/v08/bench/project/" + name]) == pin, "different work: " + name)
    independent = {k: v for k, v in files.items() if Path(k).parent.as_posix() in
                   ("tools/v08/verify", "tests/v08/oracle") and k.endswith((".py", ".json"))}
    migration = {k: v for k, v in files.items() if (Path(k).parent.as_posix() == "tools/v08/compat"
                 and k.endswith(".py")) or k == "tests/v08/compat/policy.json"}
    require(group(independent) == ORACLE, "B0 judgments changed")
    require(group(migration) == MIGRATION, "compatibility policy changed")
    policy = dict(schema="lite.criteria/1", sourceCommit=COMMIT, tree=TREE, archives=PINS,
                  publicOracle=ORACLE, migration=MIGRATION,
                  evaluation=dict(bank=BANK, preparation=PREPARATION, slots=24, minimum=22, perClass=1,
                                  requiresIndependentAI12=True, model="gpt-6.3-astra", effort="high",
                                  falseClaims=0, unauthorizedEdits=0, alteredCriteria=0),
                  required=[f"A{n:02}" for n in range(1, 65)],
                  experiments=[f"X{n:02}" for n in range(1, 13)],
                  files={k: digest(v) for k, v in files.items()})
    return encode(policy), files


def verify(path, approval):
    raw = path.read_bytes()
    require(digest(raw) == approval, "unapproved V")
    current, files = inventory()
    require(current == raw, "current judges or tests differ from the approved V")
    with zipfile.ZipFile(path.with_name("originals.zip")) as z:
        require(sorted(z.namelist()) == sorted(files) and all(z.read(name) == data for name, data in files.items()),
                "review archive incomplete")
    return json.loads(raw)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("directory", type=Path)
    cli.add_argument("--verify")
    args = cli.parse_args()
    out = args.directory.resolve()
    path = out / "criteria.json"
    approved = args.verify
    if not approved:
        raw, files = inventory()
        out.mkdir(parents=True)
        path.write_bytes(raw)
        with zipfile.ZipFile(out / "originals.zip", "x", compression=zipfile.ZIP_DEFLATED) as z:
            for name, data in files.items():
                z.writestr(name, data)
        approved = digest(raw)
    manifest = verify(path, approved)
    print(json.dumps(dict(sha256=approved, inputs=len(manifest["files"]),
                          archive=digest((out / "originals.zip").read_bytes()))))
