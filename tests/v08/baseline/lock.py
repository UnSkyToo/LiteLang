"""Check the new lock against the frozen originals, independently of the Rust fixture."""
import argparse
from hashlib import sha256
import json
from pathlib import Path
import subprocess
import uuid

ROOT = Path(__file__).resolve().parents[3]


def check(value, reason):
    if not value:
        raise ValueError(reason)


def digest(data):
    return sha256(data).hexdigest()


def verify(stage, approved, src):
    raw = (stage / "record.json").read_bytes()
    check(digest(raw) == approved, "stage receipt changed")
    record = json.loads(raw)
    check(record["status"] == "complete" and record["audit"] is True, "incomplete stage")
    kit = stage / "install"
    for name, expected in record["install"].items():
        path = (kit / name).resolve()
        check(path.is_relative_to(kit) and digest(path.read_bytes()) == expected, "unapproved " + name)
    manifest = (stage.parent / "input.json").read_bytes()
    check(digest(manifest) == record["source"], "different source")
    spec = json.loads(manifest)
    modules = sorted(p.stem for p in (src / "std").glob("*.lite") if p.name != "option.lite")
    check(spec["standard"] == modules and len(modules) > 8, "incomplete module list")
    expected = {}
    raw = bytearray()
    for name in modules:
        key = f"std/{name}.lite"
        data = (src / key).read_bytes()
        check(digest(data) == spec["files"][key], f"changed {name}")
        expected[f"std.{name}.lite"] = f"{len(data)}:{digest(data)}"
        raw.extend(data)
    expected["std"] = digest(raw)
    check(expected["std"] != "401f6a97f7e9c155754ae94c8c07becee0b036a073609d6b10286463e16eefcc",
          "historical standard library selected")
    folder = ROOT / "target/v08/G/lock" / str(uuid.uuid4())
    folder.mkdir(parents=True)
    print(folder)
    args = [str(kit / "lite.exe"), "toolchain", "lock", "--linker", "lld", "--json"]
    lock = folder / "lite.toolchain.lock"
    for attempt in ("new", "repeat", "stale"):
        result = subprocess.run(args, cwd=folder, stdin=subprocess.DEVNULL, capture_output=True, timeout=90)
        (folder / (attempt + ".stdout")).write_bytes(result.stdout)
        (folder / (attempt + ".stderr")).write_bytes(result.stderr)
        current = lock.read_bytes()
        if attempt == "stale":
            check(result.returncode == 2 and current == stale, "lock replaced without authorization")
            check(b"std" in result.stdout.lower() and not result.stderr, "wrong failure for stale std")
            break
        check(result.returncode == 0 and not result.stderr and json.loads(result.stdout)["ok"] is True,
              "lock command failed")
        rows = current.decode().splitlines()
        fields = dict(line.split("=", 1) for line in rows)
        # The order is by UTF-8 key. Sorting complete records puts std. before std=.
        ordered = sorted(rows, key=lambda row: row.split("=", 1)[0].encode())
        check(len(rows) == len(fields) and current == ("\n".join(ordered) + "\n").encode(),
              "noncanonical lock")
        check({k: v for k, v in fields.items() if k == "std" or k.startswith("std.")} == expected,
              "different content, order or member boundary")
        check(fields["version"] == "0.8.0" and fields["format"] == "2"
              and all(fields[n] == record["install"][n + ".exe"] for n in ("native", "lite")),
              "wrong tool pair")
        if attempt == "new":
            original = current
            (folder / "expected.lock").write_bytes(original)
        else:
            check(current == original, "non-idempotent lock")
            stale = original.replace(expected["std.binary.lite"].encode(),
                                     b"1043:43df81aee3fd188a8b91f6ff30fc93a58d750660642f733429a55a6337708804")
            check(stale != original, "ineffective fault")
            lock.write_bytes(stale)
    print(json.dumps({"stage": record["stage"], "source": record["source"], "modules": len(modules),
                      "std": expected["std"], "lock": digest(original), "stale_rejected": True}))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("stage", type=Path)
    parser.add_argument("receipt")
    parser.add_argument("source", type=Path)
    options = parser.parse_args()
    verify(options.stage.resolve(), options.receipt, options.source.resolve())
