"""X03, external in-memory editor with isolated CLI mirrors and bounded frames."""
import json
import re

from trial import ROOT, definition, diag, equal, parse, require, save, sources
from maintenance import reject


def example(t):
    return parse(t.read(ROOT / "docs/experiments/development-session-v0.6.0.json"))


def frame(data):
    raw = json.dumps(data, ensure_ascii=False, separators=(",", ":")).encode()
    return f"Content-Length: {len(raw)}\r\n\r\n".encode() + raw


def check_depth(raw):
    quoted = escaped = False
    depth = 0
    for c in raw:
        if escaped:
            escaped = False
        elif quoted and c == 92:
            escaped = True
        elif c == 34:
            quoted = not quoted
        elif not quoted and c in b"[{":
            depth += 1
            require(depth <= 32, "nesting limit")
        elif not quoted and c in b"]}":
            depth -= 1


def read_frames(chunks):
    # Pull one result at a time. No read-ahead or unbounded pending queue.
    buf = bytearray()
    size = None
    for chunk in chunks:
        require(0 < len(chunk) <= 8192, "invalid read")
        for octet in chunk:
            buf.append(octet)
            if size is None:
                require(len(buf) <= 64, "header limit")
                if buf.endswith(b"\r\n\r\n"):
                    header = re.fullmatch(rb"Content-Length: ([1-9][0-9]*)\r\n\r\n", buf)
                    require(header is not None, "bad length")
                    size = int(header[1])
                    require(size <= 4096, "body limit")
                    buf.clear()
            elif len(buf) == size:
                check_depth(buf)
                obj = parse(bytes(buf))
                require(isinstance(obj, dict), "object required")
                size = None
                buf.clear()
                yield obj
    require(size is None and not buf, "early EOF")


def stream(data):
    return [data["source"], *data["changes"]]


def framing(t):
    items = stream(example(t))
    packet = b"".join(map(frame, items))
    (t.root / "input.bin").write_bytes(packet)
    equal(list(read_frames([packet])), items, "coalesced")
    for split in range(1, len(packet)):
        equal(list(read_frames([packet[:split], packet[split:]])), items, f"split {split}")
    first = frame(items[0])
    # A complete frame must be emitted even if EOF never arrives.
    def open_input():
        yield first
        raise AssertionError("read ahead despite slow consumer")

    parser = read_frames(open_input())
    equal(next(parser), items[0], "flush")
    parser.close()
    invalid = [first[:-1], b"Content-Length: 2\r\n\r\n", b"Content-Length: -1\r\n\r\n{}",
               b"Content-Length: 0\r\n\r\n", b"Content-Length: 4097\r\n\r\n",
               b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}",
               b"Content-Length: 2\r\n\r\n\xf0\x9f", b"x" * 65, b"x" * 8193]
    nested = {}
    for _ in range(32):
        nested = {"data": nested}
    invalid.append(frame(nested))
    for i, case in enumerate(invalid):
        (t.root / f"invalid-{i}.bin").write_bytes(case)
        reject(lambda: list(read_frames([case])))
    return dict(split_points=len(packet) - 1, rejected=len(invalid), protocol="bounded Content-Length prototype")


def offset(text, point, unit="utf16"):
    line, column = point
    lines = re.split(r"\r\n|\r|\n", text)
    require(0 <= line < len(lines) and column >= 0, "invalid coordinates")
    start = sum(len(s.encode()) for s in lines[:line]) + sum(
        len(eol) for eol in re.findall(r"\r\n|\r|\n", text)[:line])
    s = lines[line]
    if unit == "scalar":
        require(column <= len(s), "outside line")
        prefix = s[:column]
    else:
        encoding, width = {"utf16": ("utf-16-le", 2), "utf8": ("utf-8", 1)}[unit]
        data = s.encode(encoding)
        require(column * width <= len(data), "outside line")
        prefix = data[:column * width].decode(encoding)
    return start + len(prefix.encode())


def span(text, points, unit="utf16"):
    a, b = [offset(text, p, unit) for p in points]
    require(a <= b, "reversed range")
    return [a, b]


class Editor:
    def __init__(self, source):
        self.text = source["text"]
        self.version = source["version"]
        self.pending = {}

    def update(self, item):
        require(self.text is not None and item["version"] > self.version, "obsolete edit")
        a, b = span(self.text, item["range"])
        raw = self.text.encode()
        self.text = (raw[:a] + item["text"].encode() + raw[b:]).decode()
        self.version = item["version"]

    def request(self, token):
        require(self.text is not None, "closed session")
        require(token not in self.pending, "duplicate request")
        self.pending[token] = self.version

    def deliver(self, token):
        return self.text is not None and self.pending.pop(token, None) == self.version

    def close(self):
        self.pending.clear()
        self.text = None
        self.version = None


def lookup(t, cwd, broken):
    questions = [dict(id=name, kind="definition", offset=at) for name, at in (("call", 81), ("x", 25))]
    rows = []
    for q in questions:
        doc = t.cli(cwd, "definition", "main.lite", "--offset", str(q["offset"]), code=int(broken))
        equal(doc["coverage"]["complete"], not broken, "local coverage")
        rows.append(doc["result"])
    if broken:
        equal(rows[0]["resolution"], "missing", "missing definition")
        require(not rows[0].get("symbol"), "invented binding")
    else:
        definition(rows[0], "Bump", "main.lite", 4)
    definition(rows[1], "x", "main.lite", 13)
    if not t.args.legacy:
        save(cwd / "request.json", dict(version=2, entry="main.lite", questions=questions))
        batch = t.cli(cwd, "query", "--batch", "request.json", "--max-bytes", "16384", code=int(broken))
        equal(batch["coverage"]["complete"], not broken, "batch coverage")
        equal([r["id"] for r in batch["results"]], ["call", "x"], "order")
        equal([r["result"] for r in batch["results"]], rows, "batch vs separate")
        equal(batch["results"][1]["reliability"], "known", "local fact")
        if broken:
            require(batch["results"][0]["reliability"] != "known", "blocked call")
    return rows


def session(t):
    data = example(t)
    packet = b"".join(map(frame, stream(data)))
    source, *changes = read_frames(packet[i:i+1] for i in range(len(packet)))
    editor = Editor(source)
    original = editor.text
    disk = t.root / "disk"
    sources(disk, {"main.lite": original})
    for key in ("call", "definition"):
        site = data["coordinates"][key]
        for unit in ("utf8", "utf16", "scalar"):
            if unit + "_range" in site:
                equal(span(original, site[unit + "_range"], unit), site["utf8_bytes"], unit)
    line = original.split("\r\n")[2]
    prefix = line[:line.index("🚀")]
    reject(lambda: offset(original, (2, len(prefix) + 1)))
    reject(lambda: offset(original, (2, len(prefix.encode()) + 1), "utf8"))
    reject(lambda: editor.update(dict(changes[0], version=source["version"])))
    jumped = Editor(source)
    jumped.update(dict(changes[0], version=99))
    equal(jumped.version, 99, "monotonic version jump")
    reject(lambda: jumped.update(changes[0]))
    for eol in ("\r", "\n", "\r\n"):
        equal(offset("中" + eol + "🚀a", (1, 2)), 7 + len(eol), "line boundary")
    # The mirror is disposable. Only its bytes can reach the CLI, not the
    # user's saved file. No implicit command writes back to that saved file.
    cwd = t.root / "mirror"
    rename = ["rename", "main.lite", "--offset", "81", "--to", "Next"]
    observations = []
    for edit in [None, *changes]:
        if edit:
            editor.update(edit)
        version = editor.version
        expected = edit["expect"] if edit else {"diagnostics": []}
        broken = bool(expected["diagnostics"])
        sources(cwd, {"main.lite": editor.text})
        check = t.cli(cwd, "check", "main.lite", code=int(broken))
        equal([d["code"] for d in check["diagnostics"]], expected["diagnostics"], "diagnostics")
        if broken:
            diag(check, "E0103", "main.lite", *expected["at"])
        rows = lookup(t, cwd, broken)
        if version == source["version"]:
            preview = t.cli(cwd, *rename)["result"]
            equal(preview["applied"], False, "read-only")
            change, = preview["changeset"]["files"]
            equal([[e["start"], e["end"], e["replacement"]] for e in change["edits"]],
                  [[*span(original, e["range"]), e["text"]] for e in data["rename_preview"]["edits"]],
                  "rename edits")
            save(cwd / "changes.json", preview["changeset"])
            impact = t.cli(cwd, "impact", "main.lite", "--patch", "changes.json")["result"]
            equal(impact["behavior_verified"], False, "execution claim")
        if "same_content_as" in expected:
            equal(editor.text, original, "restored bytes")
        if "prior_patch_reason" in expected:
            stale = t.cli(cwd, "impact", "main.lite", "--patch", "changes.json", code=2)
            equal(stale["diagnostics"][0]["code"], "E9001", "request failure")
            equal(stale["diagnostics"][0]["reason"], expected["prior_patch_reason"], "stale reference")
            t.execute(cwd, t.build(cwd, "main.lite"), expected["program_exit"])
        editor.request("cancel")
        editor.pending.pop("cancel")
        equal(editor.deliver("cancel"), False, "published cancelled request")
        for i, event in enumerate(data["late_results"]):
            if version == event["analysis"]:
                editor.request(i)
            if version == event["delivery"]:
                accepted = editor.deliver(i)
                equal(accepted, event["may_publish"], "late response")
                observations.append(dict(event=event, accepted=accepted, current=rows))
        equal((disk / "main.lite").read_bytes(), original.encode(), "saved source")
        equal((cwd / "main.lite").read_bytes(), editor.text.encode(), "mirror")
    equal(len(observations), len(data["late_results"]), "missing response")
    editor.request("close")
    editor.close()
    equal(editor.deliver("close"), False, "closed session")
    reject(lambda: editor.request("closed"))
    require(not editor.pending and editor.text is None, "retained session")
    reopened = Editor({**source, "text": (disk / "main.lite").read_bytes().decode()})
    equal(reopened.deliver("close"), False, "cross-session response")
    equal(reopened.text, original, "reopened disk content")
    return dict(deliveries=observations, batch="not available on v0.6" if t.args.legacy else "checked")
