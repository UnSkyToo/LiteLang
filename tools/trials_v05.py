"""A27 operator CLI. See tests/ai_v05/README.md for the experiment protocol."""
import argparse
import json
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
BASE = ROOT / "target/v05/ai-design"
sys.dont_write_bytecode = True
sys.path.insert(0, str(ROOT / "tests/ai_v05"))
from packets import TASKS, digest, interaction, load, prepare, require, write


def prompt(suite, trial):
    require(trial in load(suite / "manifest.json")["rounds"], "unknown trial")
    script = (suite / trial / "entry/ask.py").relative_to(ROOT).as_posix()
    return (f"独立黑盒任务。只能用该轮只读入口。先执行 python -I {script} start，"
            "再按需仅把 start 换成列出的单个命令。PowerShell 可在命令前设置 "
            "[Console]::OutputEncoding=[Text.Encoding]::UTF8。不得浏览目录、读写文件、访问其他上下文、"
            "搜索、派发或使用其他工具。仅根据入口输出完成任务，最终只回复一份原始 JSON，不加围栏。")


def compiler(path):
    version = subprocess.check_output([path, "--version"], timeout=20).decode().strip()
    expected = tomllib.loads((ROOT / "Cargo.toml").read_text(encoding="utf8"))["package"]["version"]
    require(version == f"lite {expected}", version)
    return dict(version=version, path=str(path), sha256=digest(path.read_bytes()))


def freeze(root):
    return {p.relative_to(root).as_posix(): digest(p.read_bytes())
            for p in sorted(root.rglob("*")) if p.is_file() and p.name not in ("reads.jsonl", "sealed")}


def create(args):
    suite = BASE / args.suite
    suite.mkdir(parents=True)
    identity = compiler(args.lite)
    rounds = {}
    for arm in args.arm:
        for key in args.case or TASKS:
            name = f"{key}-{arm}"
            folder = suite / name
            prepare(args.lite, folder, key, arm)
            rounds[name] = freeze(folder)
            print(f"{name}  python -I {(folder / 'entry/ask.py').relative_to(ROOT)} start", flush=True)
    require(identity == compiler(args.lite), "compiler changed during setup")
    write(suite / "manifest.json", dict(compiler=identity, rounds=rounds))


def read_round(suite, name):
    manifest = load(suite / "manifest.json")
    require(name in manifest["rounds"], "unknown trial")
    folder = suite / name
    for file, expected in manifest["rounds"][name].items():
        require(digest((folder / file).read_bytes()) == expected, f"modified input {name}/{file}")
    record = load(folder / "record.json")
    return folder, record, interaction(folder, record)


def judge(lite, identity, folder, record, metrics, raw, mode, where):
    from hidden.oracle import evaluate
    write(where / "reply.txt", raw)
    result = dict(mode=mode, compiler=identity, trial=folder.name, reply_bytes=len(raw),
                  reply_sha256=digest(raw), metrics=metrics, passed=False)
    try:
        evaluate(lite, where / "work", record, metrics, raw, result)
        result["passed"] = True
    except (ValueError, KeyError, TypeError, IndexError) as exc:
        result["first_difference"] = str(exc)
    except (RuntimeError, OSError, subprocess.SubprocessError) as exc:
        result["passed"] = None
        result["tool_error"] = result["first_difference"] = str(exc)
    if compiler(lite) != identity:
        result["passed"] = None
        result["tool_error"] = result["first_difference"] = "compiler changed during grading"
    write(where / "result.json", result)
    print(where / "result.json", "PASS" if result["passed"] else result["first_difference"])
    return result


def grade(args):
    suite = BASE / args.suite
    identity = compiler(args.lite)
    folder, record, metrics = read_round(suite, args.trial)
    raw = args.reply.read_bytes()
    message = args.prompt.read_bytes() if args.prompt else prompt(suite, args.trial).encode()
    feedback = args.feedback.read_bytes() if args.feedback else None
    results = suite / "grades" / args.trial
    number = len(list(results.glob("attempt-*"))) + 1
    require((number == 1) == (args.feedback is None), "retries require the exact extra prompt via --feedback")
    where = results / f"attempt-{number:02d}"
    where.mkdir(parents=True)
    if number == 1:
        write(folder / "entry/sealed", b"sealed\n")
    write(where / "instruction.txt", message)
    metrics["instruction_bytes"] = len(message)
    metrics["initial_bytes"] = len(message) + metrics["first_bytes"]
    if feedback is not None:
        write(where / "feedback.txt", feedback)
        metrics["feedback_bytes"] = len(feedback)
        metrics["feedback_sha256"] = digest(feedback)
    write(where / "operator.json", dict(model=args.model, effort=args.effort, thread=args.thread,
                                        instruction_sha256=digest(message), custom_prompt=bool(args.prompt),
                                        attempt=number, input=load(suite / "manifest.json")["compiler"]))
    result = judge(args.lite, identity, folder, record, metrics, raw, "blind" if number == 1 else "retry", where)
    return result["passed"]


def replay(args):
    suite = BASE / args.suite
    identity = compiler(args.lite)
    out = Path(tempfile.mkdtemp(dir=BASE, prefix="replay-"))
    rounds = load(suite / "manifest.json")["rounds"]
    trials = [args.trial] if args.trial else [k for k in rounds if (suite / "grades" / k).exists()]
    if not args.trial:
        missing = {k.rsplit("-", 1)[0] for k in rounds} - {k.rsplit("-", 1)[0] for k in trials}
        require(not missing, f"missing trials: {sorted(missing)}")
    summary = {}
    for name in trials:
        folder, record, metrics = read_round(suite, name)
        attempts = sorted((suite / "grades" / name).glob("attempt-*"))
        require(attempts, f"{name} has no graded reply")
        rows = []
        for saved in attempts:
            original = load(saved / "result.json")
            operator = load(saved / "operator.json")
            require(digest((saved / "instruction.txt").read_bytes()) == operator["instruction_sha256"],
                    "changed instruction")
            if "feedback_sha256" in original["metrics"]:
                require(digest((saved / "feedback.txt").read_bytes()) == original["metrics"]["feedback_sha256"],
                        "changed feedback")
            raw = (saved / "reply.txt").read_bytes()
            require(digest(raw) == original["reply_sha256"] and metrics["events"] == original["metrics"]["events"],
                    f"{name} response or reads changed")
            result = judge(args.lite, identity, folder, record, original["metrics"], raw,
                           "replay", out / name / saved.name)
            rows.append(dict(original=original["passed"], replay=result["passed"],
                             original_difference=original.get("first_difference"),
                             difference=result.get("first_difference"), operator=operator,
                             reply_bytes=len(raw), feedback_bytes=original["metrics"].get("feedback_bytes", 0),
                             instruction_bytes=original["metrics"]["instruction_bytes"]))
        summary[name] = dict(first_success=rows[0]["original"], attempts=rows,
                             final=rows[-1]["replay"], metrics=metrics)
    write(out / "summary.json", dict(mode="replay", compiler=identity, trials=summary,
                                      skipped=[k for k in rounds if k not in trials]))
    print(out / "summary.json")
    return all(r["final"] and all(a["original"] == a["replay"] for a in r["attempts"]) for r in summary.values())


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--lite", type=Path, default=ROOT / "target/debug/lite.exe")
    parser.add_argument("--suite", default="blind")
    sub = parser.add_subparsers(dest="action", required=True)
    make = sub.add_parser("prepare")
    make.add_argument("--arm", nargs="+", choices=["base", "plus"], default=["plus"])
    make.add_argument("--case", nargs="+", choices=list(TASKS))
    sub.add_parser("prompt").add_argument("trial")
    score = sub.add_parser("grade")
    score.add_argument("trial")
    score.add_argument("reply", type=Path)
    score.add_argument("--thread", required=True)
    score.add_argument("--model", default="gpt-6.3-astra")
    score.add_argument("--effort", default="high")
    score.add_argument("--feedback", type=Path)
    score.add_argument("--prompt", type=Path, help="exact dispatch text if different from 'prompt'")
    sub.add_parser("replay").add_argument("trial", nargs="?")
    sub.add_parser("export")
    sub.add_parser("recorded").add_argument("--out", type=Path, required=True)
    sub.add_parser("controls")
    args = parser.parse_args()
    require(re.fullmatch(r"[a-zA-Z0-9_-]+", args.suite), "invalid suite")
    args.lite = args.lite.resolve()
    BASE.mkdir(parents=True, exist_ok=True)
    if args.action == "prepare":
        create(args)
    elif args.action == "export":
        import recorded
        recorded.export(BASE / args.suite, read_round)
    elif args.action == "recorded":
        import recorded
        passed = recorded.replay(BASE, args.lite, compiler(args.lite), judge, args.out)
        sys.exit(0 if passed else 1)
    elif args.action == "prompt":
        sys.stdout.buffer.write(prompt(BASE / args.suite, args.trial).encode())
    elif args.action == "controls":
        from hidden.controls import controls
        controls(args.lite, Path(tempfile.mkdtemp(dir=BASE, prefix="controls-")), compiler(args.lite))
    else:
        sys.exit(0 if (grade(args) if args.action == "grade" else replay(args)) else 1)


if __name__ == "__main__":
    main()
