"""Read-only package review for local 0.8.0 builds. Never signs a release or runs ZIP contents."""
from argparse import ArgumentParser
import json
from pathlib import Path
import sys
from zipfile import ZipFile

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "tools/v08/boot"))
from compare import INSTALL, TABLE, TARGETS, verified
from pack import DEVELOPER, SAMPLES, INDEX, check_vocabulary
from release06.integrity import describe_file, inventory, member, require
from release07.archives import PROGRAMS, compare, digest
from check_delivery import checksum_list, links


def inspect(path, pin):
    require(describe_file(path) == {k: pin[k] for k in ("bytes", "sha256")}, "wrong archive " + path.name)
    with ZipFile(path) as z:
        names = inventory(z)
        require(len(names) == pin["members"], "member count")
        require(z.read("SHA256SUMS") == checksum_list(z), "file checksums")
        require(links(names, z.read) == pin["links"], "documentation links")
        return {k: digest(z.read(k)) for k in names if k != "SHA256SUMS"}


def review(directory, receipt, approved_s, approved_v, check_tree):
    report = verified(member(directory, "result.json"), receipt)
    require(report["version"] == "0.8.0" and report["scope"] == "local archives only", "wrong package scope")
    require(report["source"] == approved_s and report["verdict"] == approved_v, "wrong source or judges")
    require(set(report["archives"]) == {"C2", "C3"} and
            set(report["records"]) == {"C1", "C2", "C3"} and len(set(report["records"].values())) == 3,
            "missing or repeated stage")
    for name in (DEVELOPER, SAMPLES):
        compare(member(directory / "C2", name), member(directory / "C3", name))
    for stage, archives in report["archives"].items():
        require(set(archives) == {DEVELOPER, SAMPLES}, "wrong package list")
        developer = member(directory / stage, DEVELOPER)
        kit = inspect(developer, archives[DEVELOPER])
        check_vocabulary(kit)
        samples = inspect(member(directory / stage, SAMPLES), archives[SAMPLES])
        require(kit["bootstrap/source.json"] == approved_s and kit[INDEX] == report["knowledge"],
                "source or knowledge substitution")
        with ZipFile(developer) as z:
            source = json.loads(z.read("bootstrap/source.json"))
        require(source["version"] == "0.8.0" and not source["coreOnly"] and
                source["targets"] == TARGETS and source["downstream"] == ["bench", "codec", "runner"],
                "wrong source scope")
        expected = set(source["files"]) | set(source["copies"]) | INSTALL | {TABLE, "bootstrap/source.json", INDEX}
        require(expected == set(kit), "missing or extra kit members")
        require(kit[TABLE] == source["generated"], "changed generated table")
        for filename, sha in source["files"].items():
            require(kit[filename] == sha, "wrong source: " + filename)
        for name, original in source["copies"].items():
            require(kit[name] == source["files"][original], "wrong public copy: " + name)
        for name, sha in source["runtime"].items():
            require(kit["toolchain/lib/" + name] == sha, "wrong runtime: " + name)
        programs = {name + ".exe" for name in PROGRAMS}
        utilities = {t + ".exe" for t in TARGETS if t != "lite"}
        require(set(samples) == programs | utilities, "wrong samples inventory")
        for name in utilities:
            require(kit[name] == samples[name], "mismatched companion " + name)
    changed = [name for name in source["files"] if not (ROOT / name).is_file()
               or digest(ROOT / name) != source["files"][name]]
    if not (ROOT / TABLE).is_file() or digest(ROOT / TABLE) != source["generated"]:
        changed.append(TABLE)
    # Detect newly added code under an already approved source root as well.
    added = [f.relative_to(ROOT).as_posix() for base in ("std", "selfhost/src", "sdk/src", "selfhost/tests")
             for f in (ROOT / base).rglob("*.lite") if ".lite" not in f.parts and f.relative_to(ROOT).as_posix() not in kit]
    if check_tree:
        require(not changed and not added, f"workspace source drift: {changed + added}")
    return dict(version=report["version"], scope=report["scope"], source=approved_s, verdict=approved_v,
                release_authorized=False, reviewed_packages=report["archives"]["C2"],
                workspace_changes=sorted(changed + added))


if __name__ == "__main__":
    cli = ArgumentParser(description=__doc__)
    cli.add_argument("--packages", type=Path, required=True)
    cli.add_argument("--receipt", required=True)
    cli.add_argument("--source", required=True)
    cli.add_argument("--verdict", required=True)
    cli.add_argument("--require-current", action="store_true")
    args = cli.parse_args()
    print(json.dumps(review(args.packages.resolve(strict=True), args.receipt, args.source, args.verdict,
                            args.require_current), ensure_ascii=False, indent=2))
