"""Independent A31 2–5 constraints. No fault sites or reference outputs are inputs."""
import re
from pathlib import Path


def check(ok, msg):
    if not ok:
        raise ValueError(msg)


def cases(n, src):
    # (exit, stdout, argv length); list releases and live heap counts are separate.
    if n == 2:
        yield "boundary", src, [(0, "ok 0\n", 0), (13, "visit 1\nbad\n", 1),
                               (42, "visit 2\nok 42\n", 2)], 2, ()
        traced = src.replace(b"if (n == 1)", b'print("step"); if (n == 1)').replace(
            b"b.Add(Step(n)?);", b'b.Add(Step(n)?); print("added");')
        yield "trace", traced, [(0, "ok 0\n", 0), (13, "visit 1\nstep\nbad\n", 1),
                                (42, "visit 2\nstep\nadded\nok 42\n", 2)], 2, ()
    elif n == 3:
        fail = "step\nargument\n"
        ok = "step\ntake\n42\n"
        throw = "step\ntake\ncallee\n"
        yield "pending", src, [(0, fail, 0)], 2, ()
        yield "again", src.replace(b"in [1]", b"in [1, 0, 2, 1]"), [(0, fail + ok + throw + fail, 0)], 5, ()
    elif n == 4:
        yield "calls", src, [(42, "", 0), (22, "", 1)], None, ()
        yield "capture", Path(__file__).with_name("capture.lite").read_bytes(), [
            (42, "first 21\nok 42 41\n", 0), (22, "first 21\nbad 19\n", 1)], None, ()
    else:
        yield "nested", src, [(42, "", 0)], 0, (3, 0)
        loops = Path(__file__).parents[1] / "oracle/roots.lite"
        yield "loops", loops.read_bytes(), [(42, "20\n22\n", 0)], None, (0,)


def invalid(n, src):
    if n == 2:
        return src.replace(b"return values[0];", b"return b.Count;"), "E0205", (390, 391)
    if n == 3:
        bad = Path(__file__).parents[2] / "checker/hand/cleanup_moved/main.lite"
        return bad.read_bytes(), "E0205", (214, 215)
    if n == 4:
        return src.replace(b"return f(n)?;", b"return f(true)?;"), "E0104", (227, 231)
    return src, "E0501", (135, 150)


def probe(raw, releases, gc):
    prefix = b"".join(f"lite:gc live={x}\r\n".encode() for x in gc)
    check(raw.startswith(prefix), f"expected GC {gc}, got {raw!r}")
    result = re.fullmatch(rb"lite:copy bytes=(\d+)\r\nlite:list copies=(\d+) retains=(\d+) releases=(\d+)"
                          rb"\r\nlite:alloc calls=(\d+) live=0\r\n", raw[len(prefix):])
    check(result, f"unbalanced or malformed probe {raw!r}")
    _, copies, retains, drops, alloc = map(int, result.groups())
    check(releases is None or (copies, retains, drops) == (0, 0, releases), f"list counts {raw!r}")
    check(alloc >= max(gc or (1,)), "missing allocation evidence")


def one(values):
    value, = values
    return value


def body(graph, name):
    inst = one(x["identity"]["instance"] for x in graph["instances"] if x["identity"]["function"] == name)
    return one(b for b in graph["bodies"] if b["instance"] == inst)


def branch(b, block):
    code = []
    seen = set()
    while True:
        check(block not in seen, "cycle before expected continuation")
        seen.add(block)
        current = one(k for k in b["blocks"] if k["block"] == block)
        code.extend(b["code"][current["first"]:current["end"]])
        term = current["term"]
        if term["op"] != "Goto":
            return code, term
        block = term["target"]


def local(i):
    return i["args"][0]["place"]["local"]


def releases(code):
    return [local(i) for i in code if i["op"] in ("Release", "ReleaseIfLive")]


def step_paths(b):
    block = one(k for k in b["blocks"] if k["term"].get("callee", {}).get("name") == "Step")
    entry, step = branch(b, block["block"])
    success, term = branch(b, step["ok"])
    failure, err = branch(b, step["err"])
    check(err["op"] == "Throw", "Step error must propagate")
    return entry, success, term, failure


def reservation(graph):
    entry, success, _, failure = step_paths(body(graph, "Compute"))
    reserve = one(i for i in entry if i["op"] == "Reserve")
    loan = reserve["loan"]
    transitions = [i for i in success if i.get("loan") == loan or i.get("callee", {}).get("builtin") == "Add"]
    check([i["op"] for i in transitions] == ["Activate", "Invoke", "EndLoan"]
          and local(transitions[1]) == local(reserve), "success requires Activate, Add, EndLoan")
    check([i["op"] for i in failure if i.get("loan") == loan or i["op"] == "Release"] == ["Cancel", "Release"]
          and not any(i["op"] == "Invoke" for i in failure)
          and releases(failure) == [local(reserve)], "failure must cancel and clean the receiver once")


def handoff(graph):
    caller = body(graph, "Run")
    entry, success, take, failure = step_paths(caller)
    pending = one(i for i in entry if i["role"] == "pending_move")
    slot = pending["out"]["local"]
    check(pending["args"][0]["mode"] == "move" and releases(failure) == [slot]
          and not any(i["op"] == "Invoke" for i in failure), "caller must clean pending move on Step.Err")
    check(take["callee"]["name"] == "Take" and local(take) == slot
          and take["args"][0]["mode"] == "move" and not releases(success), "wrong handoff at Take")
    callee = body(graph, "Take")
    param = one(x["local"] for x in callee["locals"] if x["storage"] == "input" and x["mode"] == "move")
    for edge, op in [("ok", "Return"), ("err", "Throw")]:
        continuation, term = branch(caller, take[edge])
        check(not releases(continuation) and term["op"] == op, "caller released after entry")
        block = one(k for k in callee["blocks"] if k["term"]["op"] == op)
        check(releases(branch(callee, block["block"])[0]) == [param], f"missing callee cleanup on {op}")


def slots(graph):
    callbacks = [x["abi"] for x in graph["callbacks"]]
    check(callbacks and all(a["env"] for a in callbacks), "missing callback environment")
    for abi in callbacks + [x["abi"] for x in graph["instances"] if x["abi"]["throws"]]:
        roles = [p["role"] for p in abi["params"]]
        hidden = ["out", "error"] + (["env"] if abi["env"] else [])
        check(abi["ret"] == "i32" and roles[:len(hidden)] == hidden, "incorrect throws ABI")
    calls = [(b, k["term"]) for b in graph["bodies"] for k in b["blocks"]
             if "indirect" in k["term"].get("callee", {})]
    check(calls, "missing indirect call")
    for b, t in calls:
        out, error = t["out"]["local"], t["error"]["local"]
        check(out != error and t["ok"] != t["err"], "aliased callback result")
        for edge, selected in (("ok", out), ("err", error)):
            code, _ = branch(b, t[edge])
            reads = {a["place"]["local"] for i in code for a in i["args"]}
            check(reads & {out, error} == {selected}, f"wrong slot read on {edge}")


def roots(graph):
    b = body(graph, "Main")
    traced = {x["type"]["id"] for x in graph["layouts"] if x["trace"]}
    owners = {x["local"] for x in b["locals"] if x["mode"] in ("own", "move") and x["type"]["id"] in traced}
    live, allocs = [], []
    for i in b["code"]:
        if i["op"] == "Root":
            check(local(i) in owners and local(i) not in live, "invalid or duplicate root")
            live.append(local(i))
        if i["op"] == "Allocate":
            slot = i["out"]["local"]
            check(slot in live and set(live) == owners, "unprotected nested allocation")
            allocs.append(slot)
        if i["op"] == "Unroot":
            check(live and live.pop() == local(i), "wrong pop order")
    check(not live and len(allocs) == 3, "unbalanced roots or incomplete nested test")


VERIFY = {2: reservation, 3: handoff, 4: slots, 5: roots}
