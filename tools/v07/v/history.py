"""v0.6.0 wire evidence, independent copies of the unchanged historical corpora."""
from hashlib import sha256
import json
from shutil import copyfile
from zipfile import ZipFile

from evidence import ALL, OLD, REPORTS, ROOT, digest, load, platform, require, save


def historical_inputs(a):
    from v06_events import REPORT, index
    events = load(REPORTS / "events-current.json")
    with ZipFile(ROOT / "dist/lite-0.6.0-windows-x64.zip") as kit, \
            ZipFile(ROOT / "dist/lite-samples-0.6.0-windows-x64.zip") as sample:
        for name in ALL:
            origin = kit if name in ("native", "lite") else sample
            origin.extract(name + ".exe", a.bin)
        a.pin(a.exe("lite"), a.release["compiler_sha256"])
        a.pin(a.exe("native"), a.release["native_sha256"])
        sources = {p.relative_to(a.suite / "selfhost").as_posix(): digest(p)
                   for p in (a.suite / "selfhost/src").rglob("*.lite")}
        require(len(sources) == 127, "historical source count")
        sources["lite.toml"] = digest(a.suite / "selfhost/lite.toml")
        require(sources == events["sources"], "old source records")
        for name, want in sources.items():
            require(sha256(kit.read("selfhost/" + name)).hexdigest() == want, name)
        for name, want in events["standard_library"].items():
            require(digest(a.suite / "std" / name) == want == sha256(kit.read("std/" + name)).hexdigest(), name)
        for tool in REPORT:
            cases = index(load(REPORTS / REPORT[tool]), tool)
            require(len(cases) == events["totals"][tool], f"{tool} inventory")
        lock = load(ROOT / "docs/experiments/kickoff-inputs-v0.6.0.json")
        raw = "".join(f"{k}={v}\n" for k, v in sorted(lock["initial"].items())).encode()
        require(sha256(raw).hexdigest() == lock["controlLock"], "changed lock rehearsal")
        (a.work / "old-lock-observation.txt").write_bytes(raw)
        _, libs = platform()
        paths = dict(opt="bin/opt.exe", llc="bin/llc.exe", link="bin/lld-link.exe",
                     rt="lib/lite_rt.lib", rt_test="lib/lite_rt_test.lib",
                     gc="lib/lite_gc.lib", gc_test="lib/lite_gc_test.lib")
        for k, path in paths.items():
            require(sha256(kit.read("toolchain/" + path)).hexdigest() == lock["initial"][k], k)
        if a.args.mode == "old-clients":
            for item in kit.infolist():
                if not item.is_dir() and item.filename.startswith("toolchain/"):
                    kit.extract(item, a.bin)
                    a.pin(a.bin / item.filename, sha256(kit.read(item)).hexdigest())
            a.env["LITE_TOOLCHAIN"] = str(a.bin / "toolchain")
            a.log["environment"]["LITE_TOOLCHAIN"] = a.env["LITE_TOOLCHAIN"]
        for key, want in lock["initial"].items():
            if key.startswith("lib."):
                a.pin(next(folder / key[4:] for folder in libs if (folder / key[4:]).is_file()), want)
    return dict(totals=events["totals"], sources=sources, old_lock=lock["controlLock"])


def previous(a, bindir, label):
    from v06_events import REPORT, audit_targets, index
    directory = a.work / label
    directory.mkdir()
    records = load(REPORTS / "events-current.json")
    names = load(REPORTS / REPORT["resolver"])
    types = load(REPORTS / REPORT["checker"])
    for t in (*OLD, "all"):
        selection = ["--all-targets"] if t == "all" else ["--target", t]
        for tool in ("resolver", "checker"):
            for count in (False, True):
                slug = t + "-" + tool + ("-count" if count else "")
                args = [bindir / (tool + ".exe"), "--project", "lite.toml", *selection]
                if tool == "checker":
                    args.append("--no-gc")
                if count:
                    args.append("--count-only")
                code, out, err = a.call(label + "/" + slug, args, a.suite / "selfhost")
                require(code == 0 and not err.stat().st_size, f"{slug} exit {code}")
                if tool == "resolver" and count:
                    with (directory / f"{t}-resolver.jsonl").open("rb") as stream:
                        for last in stream:
                            pass
                    require(json.loads(last) == load(out), f"{slug} summary")
                else:
                    copyfile(out, directory / (slug + ".jsonl"))
    stats = audit_targets(index(names, "resolver"), index(types, "checker"), names["zlib_base64"],
                          OLD, records["sources"], None, directory)
    require(stats == records["targets"] and stats["all"]["files"] == 135
            and stats["all"]["Binding"] == 16964, "frozen totals")
    save(directory / "targets.json", stats)
    return stats
