"""Differential inventory for a frozen compiler project, including failed targets."""
import argparse
import json
from pathlib import Path
import subprocess
import tomllib


def first_diff(before, after, path=""):
    if type(before) is type(after):
        if isinstance(before, dict) and before.keys() == after.keys():
            for key in sorted(before):
                if before[key] != after[key]:
                    return first_diff(before[key], after[key], f"{path}/{key}")
        elif isinstance(before, list):
            for i, (x, y) in enumerate(zip(before, after)):
                if x != y:
                    return first_diff(x, y, f"{path}/{i}")
            return first_diff(len(before), len(after), path + "/length")
    return dict(path=path, reference=str(before)[:300], candidate=str(after)[:300])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("exe", type=Path)
    parser.add_argument("reference", type=Path, help="Frozen official v0.6.0 lite.exe")
    parser.add_argument("manifest", type=Path)
    parser.add_argument("run", type=int)
    args = parser.parse_args()
    out = Path(__file__).resolve().parents[3] / "target/v07/QC/project" / f"{args.run:04d}"
    out.mkdir(parents=True)
    manifest = args.manifest.resolve(strict=True)
    names = sorted(tomllib.loads(manifest.read_text(encoding="utf8"))["targets"])
    reports = []
    for target in [None, *names]:
        selected = ["--target", target] if target else ["--all-targets"]
        for command in ("check", "api"):
            argv = [command, "--project", str(manifest), *selected, "--no-gc", "--json-version", "2"]
            prefix = f"{len(reports):02d}-{command}"
            pair = []
            for role, exe in (("reference", args.reference), ("candidate", args.exe)):
                stem = out / f"{prefix}-{role}"
                process = subprocess.run([exe.resolve(strict=True), *argv], capture_output=True, timeout=180)
                stem.with_suffix(".stdout").write_bytes(process.stdout)
                stem.with_suffix(".stderr").write_bytes(process.stderr)
                assert process.returncode in (0, 1) and not process.stderr, stem
                obj = json.loads(process.stdout)
                assert obj["targets"] == ([target] if target else names), stem
                assert obj["ok"] == (process.returncode == 0), stem
                # Compare ordered locations and affected targets even on a
                # broken tree. Wording and snapshot/tool-bound tokens differ.
                entries = [{key: item[key] for key in ("code", "primary", "phase", "targets")}
                           for item in obj["diagnostics"]]
                for module in obj["result"].get("modules", []):
                    if "stdlib_version" in module:
                        expected = "0.6.0" if role == "reference" else "0.7.0"
                        assert module.pop("stdlib_version") == expected
                entry = dict(status=process.returncode, diagnostics=entries, result=obj["result"],
                             inputs=obj["inputs"])
                if process.returncode == 0:
                    entry["envelope"] = {key: value for key, value in obj.items()
                                         if key not in ("diagnostics", "result", "snapshot", "inputs")}
                pair.append(entry)
            old, new = pair
            differences = {name: first_diff(old[name], new[name]) for name in old if old[name] != new[name]}
            record = dict(args=argv, status=new["status"], inputs=len(new["inputs"]),
                          diagnostics=len(new["diagnostics"]), differences=differences)
            reports.append(record)
            print(prefix, target, new["status"], len(new["inputs"]), len(new["diagnostics"]),
                  {name: item["path"] for name, item in differences.items()}, flush=True)
            (out / "summary.json").write_text(json.dumps(reports, ensure_ascii=False, indent=2), encoding="utf8")
    assert not any(row["differences"] for row in reports), out


if __name__ == "__main__":
    main()
