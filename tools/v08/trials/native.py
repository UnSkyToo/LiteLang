"""Fixed native operations for a trusted external operator, never a command shell."""

from base64 import b64encode
import os
from pathlib import Path
import re
import subprocess
from time import monotonic_ns

from audit import Rejected, digest, encode, fields, identity, parse, pin, require
from candidate import layout, logical, plain


DISCOVERY = {"version", "help", "capabilities", "learn", "spec", "doc"}
EXECUTION = {"test", "runner", "bench", "bootstrap", "run"}
NATIVE = DISCOVERY | EXECUTION | {"check", "build", "context", "explain", "arch", "lint", "fmt"}
COMPILER = {"lite.exe", "toolchain/bin/llc.exe", "toolchain/bin/opt.exe",
            "toolchain/bin/lld-link.exe", "toolchain/lib/lite_rt.lib"}


def validate(config, tools, visible):
    if not NATIVE.intersection(tools):
        require(config == {}, "commands")
        return
    fields(config, "sdk pins entry target lib")
    require(type(config["pins"]) is dict and "lite.exe" in config["pins"], "sdk")
    layout(config["pins"])
    for key in config["pins"].values():
        pin(key)
    require(type(config["lib"]) is list, "lib")
    for directory in [config["sdk"], *config["lib"]]:
        require(";" not in directory, "lib")
        plain(Path(directory), directory=True)
    entry, target = logical(config["entry"]), config["target"]
    require(entry in visible and not entry.startswith("-"), "entry")
    if Path(entry).name == "lite.toml":
        require(type(target) is str and re.fullmatch("[A-Za-z][A-Za-z0-9_]*", target),
                "target")
    else:
        require(target is None and entry.endswith(".lite") and "bootstrap" not in tools,
                "entry")
    require("run" not in tools or "build" in tools, "run")
    if (EXECUTION | {"build"}).intersection(tools):
        require(COMPILER <= config["pins"].keys(), "sdk")


def token(request, field):
    fields(request, "tool " + field)
    value = request[field]
    require(type(value) is str and len(value) <= 128 and
            re.fullmatch(r"[A-Za-z][A-Za-z0-9_-]*(?:\.[A-Za-z][A-Za-z0-9_-]*)*", value),
            "selector")
    return value


def argv(config, op, request=None):
    if request is None:
        request = {"tool": op}
    entry, target = config["entry"], config["target"]
    scope = ["--project", entry, "--target", target] if target else [entry]
    if op in ("learn", "doc", "spec"):
        field, flag = {"learn": ("topic", ["--topic"]), "doc": ("symbol", []),
                       "spec": ("rule", [])}[op]
        return [op, *flag, token(request, field), "--json"]
    if op == "capabilities" and "operation" in request:
        return [op, "--operation", token(request, "operation"), "--json"]
    if op == "explain" and "rule" in request:
        return [op, token(request, "rule")]
    if op in ("context", "explain"):
        if "diagnostic" in request:
            fields(request, "tool diagnostic")
            ref = request["diagnostic"]
            require(type(ref) is str and re.fullmatch(r"d2:sha256:[0-9a-f]{64}", ref),
                    "diagnostic")
            selection = ["--diagnostic", ref]
            if op == "context":
                selection += ["--intent", "fix"]
        else:
            fields(request, "tool symbol intent")
            require(op == "context" and request["intent"] in ("implement", "change-signature"),
                    "intent")
            symbol = token(dict(tool=op, symbol=request["symbol"]), "symbol")
            selection = ["--symbol", symbol, "--intent", request["intent"]]
        return [op, *scope, "--no-gc", *selection, "--json", "--json-version", "2",
                "--max-bytes", "4096"]
    fields(request, "tool")
    if op in ("version", "help"):
        return ["--" + op]
    if op == "capabilities":
        return [op, "--json"]
    if op in ("arch", "lint", "fmt"):
        return [op, *scope] + ([] if op == "lint" else ["--check"]) + ["--json"]
    if op == "bootstrap":
        return ["verify", "--bootstrap", "--stage", "full", "--project", entry,
                "--locked", "--json"]
    if op in ("test", "runner"):
        return ["test", "--jobs", "1", "--json"]
    if op == "bench":
        return ["bench", "--json"]
    require(op in ("check", "build"), "operation")
    args = [op, *scope]
    if op == "build":
        args += ["--profile", "dev", "--linker", "lld", "--no-cache"]
    return args + ["--no-gc", "--json", "--json-version", "2"]


def verify_inputs(inputs, files, config):
    entry = config["entry"]
    parent = Path(entry).parent
    require(inputs, "inputs")
    seen = set()
    for key, value in inputs.items():
        path = logical(key.replace("\\", "/"))
        require(path not in seen, "inputs")
        seen.add(path)
        if re.fullmatch(r"std\.[a-z][a-z0-9_]*", path):
            expected = config["pins"].get(path.replace(".", "/") + ".lite")
        else:
            expected = files.get((parent / path).as_posix())
        require(expected == pin(value), "inputs")
    if not config["target"]:
        require(Path(entry).name in seen, "entry")


def receipt(stdout, work, files, config, raw):
    try:
        report = parse(stdout)
        output = Path(report["output"])
        item, = report["outputs"]
        key = pin(report["sha256"]["exe"])
        require(report["command"] == "build" and report["version"] == 2
                and report["truncated"] is False and report["cache"]["enabled"] is False
                and report["ok"] is True and report["publication"] == "published"
                and report["status"] == "built" and report["stage"] == "complete"
                and item["sha256"]["exe"] == key and item["output"] == str(output)
                and (config["target"] is None or report["target"] == config["target"])
                and report["artifacts"]["exe"] == item["artifacts"]["exe"] == str(output)
                and output.name == "program.exe" and output.is_relative_to(work)
                and ".lite" in output.parts[len(work.parts):]
                and ".." not in output.parts, "report")
        verify_inputs(report["inputs"], files, config)
        require(digest(plain(output).read_bytes()) == key, "artifact")
        return dict(path=str(output), sha256=key, candidate=identity(files), proof=raw)
    except (ValueError, OSError, TypeError, AttributeError, KeyError):
        raise Rejected("build-report") from None


def display(data, roots):
    try:
        text = data.decode("utf-8")
    except UnicodeError:
        return dict(base64=b64encode(data).decode("ascii"))
    for directory, label in roots:
        text = text.replace(str(directory), label).replace(
            str(directory).replace("\\", "\\\\"), label)
    return text


def execute(host, request, permit):
    """The caller must separately isolate native children and protect the archive."""
    op = request["tool"]
    config, state = host.policy["commands"], host.state
    if op == "run":
        fields(request, "tool build")
    else:
        args = argv(config, op, request)
    files = state["files"]
    candidate = identity(files)
    if op == "build":
        state["build"] = None
    if op == "run":
        build = state["build"]
        require(build and request["build"] == identity(build)
                and candidate == build["candidate"], "stale-build")
    discovery = op in DISCOVERY or (op == "explain" and "rule" in request)
    if op in EXECUTION or (config["target"] and not discovery):
        require(permit == candidate, "approval-required")
    if not discovery and op != "run":
        require(config["entry"] in files, "entry")

    sdk = Path(config["sdk"])
    work = plain(host.root / "jobs", directory=True) / str(len(host.events))
    work.mkdir()
    if op == "run":
        try:
            original = plain(Path(build["path"])).read_bytes()
        except FileNotFoundError:
            raise Rejected("artifact-changed") from None
        require(digest(original) == build["sha256"], "artifact-changed")
        executable = work / "program.exe"
        executable.write_bytes(original)
        require(digest(plain(executable).read_bytes()) == build["sha256"], "artifact-changed")
        args = []
    else:
        for file, expected in config["pins"].items():
            require(digest(plain(sdk / file).read_bytes()) == expected, "sdk-changed")
        executable = sdk / "lite.exe"
        if not discovery:
            host.materialize(work)
    temp = work / ".tmp"
    temp.mkdir()
    env = {"TEMP": str(temp), "TMP": str(temp)}
    if os.name == "nt":
        env["SystemRoot"] = os.environ["SystemRoot"]
        env["PATH"] = str(Path(env["SystemRoot"]) / "System32")
    if op != "run":
        env["LIB"] = os.pathsep.join(config["lib"])
    cwd = work
    if op in ("test", "runner", "bench"):
        cwd = work / Path(config["entry"]).parent
    started = monotonic_ns()
    outcome, code = "completed", None
    try:
        result = subprocess.run([str(executable), *args], cwd=cwd, env=env, shell=False,
                                stdin=subprocess.DEVNULL, capture_output=True,
                                timeout=min(host.remaining_seconds(), 600))
        code, out, err = result.returncode, result.stdout, result.stderr
    except subprocess.TimeoutExpired as exc:
        outcome, out, err = "timeout", exc.stdout or b"", exc.stderr or b""
    except OSError:
        outcome, out, err = "launch-failed", b"", b""
    duration = monotonic_ns() - started
    evidence = dict(candidate=candidate, permit=permit, operation=op, argv=[str(executable), *args],
                    env=env, cwd=str(cwd), ns=duration, status=outcome, exit=code,
                    stdout=host.save(out), stderr=host.save(err))
    if op == "run":
        evidence["build"] = build
    raw = host.save(encode(evidence))
    roots = [(work, "<job>"), (sdk, "<sdk>")]
    reply = dict(status=outcome, exit=code, stderr=display(err, roots))
    if op == "build" and code == 0:
        try:
            build = receipt(out, work, files, config, raw)
        except Rejected:
            reply.update(status="invalid-report")
        else:
            state["build"] = build
            reply.update(build=identity(build), sha256=build["sha256"],
                         output=Path(build["path"]).relative_to(work).as_posix())
    else:
        reply["stdout"] = display(out, roots)
    if op == "check":
        passed = False
        if code == 0:
            try:
                report = parse(out)
                inputs = {row["file"]: row["fingerprint"].removeprefix("sha256:")
                          for row in report["inputs"]}
                verify_inputs(inputs, files, config)
                passed = (report["ok"] is True and report["version"] == 2
                          and report["command"] == "check" and report["coverage"]["complete"] is True
                          and len(inputs) == len(report["inputs"])
                          and report["page"]["truncated"] is False)
            except (Rejected, KeyError, TypeError, AttributeError):
                passed = False
            if not passed:
                reply["status"] = "invalid-report"
        host.event("static", dict(candidate=candidate, passed=passed, proof=raw))
    return reply, raw
