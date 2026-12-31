"""Negative controls use an already replayed archive. Never adjust real expectations."""
from copy import deepcopy
from pathlib import Path
import tempfile
import zipfile

from evidence import archive, check_inputs, digest, encode, lines, read_archive, require, same


def controls(work, path, context, result, replay):
    root = work / "restored"
    failures = {}
    with zipfile.ZipFile(path) as z:
        events = list(lines(z.read("events.jsonl")))
        ids = {r["key"]: r["id"] for r in events if r["event"] == "launch"}
        require(len(ids) == len(events) // 2 - 1, "invalid denominator")
        inputs = {n[6:]: z.read(n) for n in z.namelist() if n.startswith("input/")}
        inputs["tests/v07/oracle/numeric.json"] = b"{}"
        try:
            check_inputs(inputs)
        except ValueError as exc:
            require("changed historical input" in str(exc), str(exc))
            failures["changed-assertion"] = str(exc)
        else:
            raise ValueError("accepted changed assertion")

        def inject(label, reason, edit=None, case=None, mutate=None):
            rows = deepcopy(events)
            changed = {}
            if edit:
                edit(rows)
            if case:
                i = ids[case]
                member = f"raw/{i}/stdout"
                changed[member] = mutate(z.read(member))
                # Rebind content so semantic faults must be caught by the independent assertions.
                rows[2*i+2]["stdout"] = digest(changed[member])
            changed["events.jsonl"] = b"".join(encode(r) for r in rows)
            verdict = result(context, root, lambda n: changed[n] if n in changed else z.read(n))
            require(verdict["status"] == "failed" and reason in verdict["first_difference"],
                    f"{label}: wrong verdict {verdict['first_difference']}")
            failures[label] = verdict["first_difference"]
            folder = work / label
            folder.mkdir()
            (folder / "result.json").write_bytes(encode(verdict))
            for name, data in changed.items():
                p = folder / name
                p.parent.mkdir(parents=True, exist_ok=True)
                p.write_bytes(data)
            return changed, verdict

        inject("wrong-stage", "run identity", lambda a: a[0].update(stage="C3" if context["stage"] != "C3" else "C2"))
        inject("mixed-subject", "run identity", lambda a: a[0].update(subject="foreign"))
        inject("changed-criteria", "run identity", lambda a: a[0].update(criteria="foreign"))
        inject("duplicate", "launch", lambda a: a.__setitem__(slice(3, 5), a[1:3]))
        inject("missing-terminal", "event count", lambda a: a.pop())
        inject("wrong-program", "launch", lambda a: a[1].update(binary=context["programs"]["parser"]))
        inject("wrong-exit", "finish", lambda a: a[2].update(exit=42))
        inject("unconfirmed-cleanup", "finish", lambda a: a[2].update(clean=False))
        inject("extra-output", "lexer event count", case="lex/assignment", mutate=lambda b: b + b"{}\n")
        inject("missing-LF", "incomplete JSONL", case="lex/assignment", mutate=lambda b: b[:-1])
        inject("truncated", "Expecting", case="lex/assignment", mutate=lambda b: b[:8] + b"\n")
        inject("wrong-phase", "diagnostic stage", case="reject/v2/zero",
               mutate=lambda b: b.replace(b'"phase":"type"', b'"phase":"parse"'))
        inject("false-success", "CLI status", case="reject/v2/zero",
               mutate=lambda b: b.replace(b'"ok":false', b'"ok":true'))
        inject("wrong-location", "diagnostic position", case="reject/v2/zero",
               mutate=lambda b: b.replace(b'"start":25', b'"start":24'))
        inject("external-claim", "write protection", case="rename/4096",
               mutate=lambda b: b.replace(b'"unverified"', b'"guaranteed"'))
        inject("lexer-as-all", "selection", case="rename/full",
               mutate=lambda _: z.read(f"raw/{ids['rename/lexer']}/stdout"))
        inject("missing-summary", "missing summary", case="lexer/resolver/detail",
               mutate=lambda b: b.rsplit(b"\n", 2)[0] + b"\n")
        inject("count-drift", "count-only vs detail", case="lexer/resolver/count",
               mutate=lambda b: b.replace(b'"uses":1189', b'"uses":1188'))
        inject("duplicate-summary", "extra event", case="lexer/checker/detail",
               mutate=lambda b: b + b.rsplit(b"\n", 2)[1] + b"\n")
        changed, failed = inject("first-difference", "lexer event 0", case="lex/assignment",
                                 mutate=lambda b: b.replace(b'"start":0', b'"start":1', 1))
        changed["result.json"] = encode(failed)
        # Build a complete failure archive independent of the original path.
        bad = work / "failure.zip"
        class Members:
            def __iter__(self):
                return (n for n in z.namelist() if n != "index.json")

            def __getitem__(self, key):
                return changed[key] if key in changed else z.read(key)

        bad_key = archive(bad, Members())
        (work / "failure.sha256").write_text(bad_key + "\n", encoding="ascii")
        with tempfile.TemporaryDirectory(dir=work) as scratch:
            same(failed, replay(Path(scratch), bad, bad_key, context), "first difference replay")
        require(not Path(scratch).exists(), "scratch cleanup")
        same(failed, replay(work / "清理后 恢复", bad, bad_key, context), "post-cleanup replay")

    for label, body, reason in (("index-only", {}, "missing member"),
                                ("wrong-content", {"source": b"other"}, "damaged member")):
        small = work / (label + ".zip")
        with zipfile.ZipFile(small, "x") as out:
            out.writestr("index.json", encode({"source": digest(b"needed")}))
            for name, content in body.items():
                out.writestr(name, content)
        try:
            read_archive(small, digest(small.read_bytes()))
        except ValueError as exc:
            require(reason in str(exc), str(exc))
            failures[label] = str(exc)
        else:
            raise ValueError("accepted " + label)
    (work / "controls.json").write_bytes(encode(failures))
    print("rejections", len(failures), "failure archive", bad_key)
