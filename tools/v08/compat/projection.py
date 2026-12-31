"""Compare the legacy project by file. Only std declarations can move."""
from collections import Counter, defaultdict
from hashlib import sha256
from itertools import zip_longest

from evidence import B0, TARGETS, decode, encode, lines, require, same
from facts import events, location, summary


def declarations(row, std, table, owners):
    f, start, end = location(row)
    require(0 <= start <= end <= len(std[f]), "std declaration outside source")
    name = std[f][start:end].decode()
    same(row["name"], name, "std declaration spelling")
    key = (f, start, end)
    require(key not in table, "duplicate std declaration")
    if row["kind"] in ("field", "method", "variant"):
        if "scope" in row:
            scope = row["scope"]
            parent, = [n for (file, a, b), (kind, _, n) in table.items()
                       if file == f and kind in ("type", "enum", "interface")
                       and scope["start"] <= a < b <= scope["end"]]
            owners[key] = parent
        owner = owners[key]
    else:
        owner = ""
    table[key] = (row["kind"], owner, name)


def relocate(obj, table):
    if isinstance(obj, list):
        for item in obj:
            relocate(item, table)
    elif isinstance(obj, dict):
        if obj.get("file", "").startswith("std."):
            key = location(obj)
            require(key in table, f"unknown std reference {key}")
            kind, owner, name = table[key]
            same(kind, obj.get("kind", kind), "reference kind")
            del obj["start"], obj["end"]
            obj["symbol"] = [kind, owner, name]
        for value in obj.values():
            relocate(value, table)


def signatures(rows, std, counts, owners):
    table = {}
    by_name = Counter()
    public = Counter()
    for event, targets in rows:
        family = event["event"]
        counts[family] += 1
        file = event.get("file", event.get("module", ""))
        if file.startswith("std."):
            require(file in std, "undocumented standard module " + file)
            if family == "Declaration":
                declarations(event, std, table, owners)
                if event["public"]:
                    by_name[file, table[location(event)]] += 1
                    item = {k: v for k, v in event.items() if k not in ("start", "end", "scope")}
                    item["owner"] = table[location(event)][1]
                    public[encode([targets, item])] += 1
            elif "start" in event:
                require(0 <= event["start"] <= event["end"] <= len(std[file]), "invalid std span")
            continue
        if "std." in str(event.get("definition", "")) or b'"file":"std.' in encode(event):
            relocate(event, table)
        yield (file, family), encode([targets, event])
    yield None, (by_name, public)


def project(stream, std, counts, owners):
    out = defaultdict(sha256)
    for key, data in signatures(stream, std, counts, owners):
        if key is None:
            return {k: h.hexdigest() for k, h in out.items()}, data
        out[key].update(data)


def reference(raw):
    for row in lines(raw):
        if row["event"] != "Summary":
            yield row, tuple(row.pop("targets"))


def additive_writer(missing, public):
    """Require both sides of the new static contract. Do not ignore other changes."""
    extra = public.copy()
    for key in list(missing):
        ts, item = decode(key)
        if (item.get("file"), item.get("kind"), item.get("name"), item.get("implements")) != (
                "std.fs", "type", "FileWriter", []):
            continue
        added = encode([ts, dict(item, implements=["io.Writer"])])
        if not extra[added]:
            continue
        defs = [d for k in public for targets, d in [decode(k)] if set(ts) <= set(targets)]
        shape = dict(kind="method", name="Write", type="io.Progress", mode="mut",
                     parameters=[dict(type="ListView<byte>", mode="read")], throws="",
                     constraints=[], type_parameters=[])
        for f, owner in (("std.io", "Writer"), ("std.fs", "FileWriter")):
            require(any(d["file"] == f and d["owner"] == owner and
                        all(d.get(k) == v for k, v in shape.items()) for d in defs), "writer signature")
        del missing[key]
        return True
    return False


def compare(scope, read, original, std, oldstd, singles):
    selected = TARGETS if scope == "all" else [scope]
    hashes = {t: defaultdict(sha256) for t in selected}
    deferred, modules = set(), {}
    diffs, stats = [], {}
    owners, oldowners = {}, {}
    for tool, phase in (("resolver", "names"), ("checker", "check")):
        prefix = scope + "/" + tool
        total = summary(read(prefix + "/count"), phase, selected)
        counts, prior = Counter(), Counter()

        def check_rows():
            for row, targets in events(read(prefix + "/detail"), total, selected, hashes):
                family = row["event"]
                if family == "Module":
                    require(row["module"] not in modules, "duplicate module")
                    modules[row["module"]] = (targets, row["files"])
                if family == "Import":
                    require(row["state"] == "resolved" and
                            set(targets) <= set(modules[row["path"]][0]), "unresolved import")
                if family == "Use" and row["state"] == "deferred":
                    deferred.add((location(row), row["role"], targets))
                if family == "Binding":
                    key = (location(row), row["role"], targets)
                    require(row["status"] == "known" and key in deferred, f"unexpected binding {key}")
                    deferred.remove(key)
                if family == "Call":
                    require(row["valid"] is True, "invalid call")
                require(family != "Diagnostic", "unexpected diagnostic")
                yield row, targets

        new, (names, public) = project(check_rows(), std, counts, owners)
        expected, (oldnames, oldpublic) = project(reference(original(prefix + "/detail")), oldstd, prior, oldowners)
        missing = oldpublic - public
        writer = additive_writer(missing, public)
        if missing:
            diffs.append("missing or changed std signature " + next(iter(missing)).decode().strip())
        for name, n in oldnames.items():
            if names[name] != n:
                diffs.append(f"ambiguous or lost std declaration {name}")
        keys = sorted(set(expected) | set(new))
        changed = [k for k in keys if expected.get(k) != new.get(k)]
        if changed:
            first = changed[0]
            def select(rows, library, owner):
                for key, data in signatures(rows, library, Counter(), owner):
                    if key == first:
                        yield data
            legacy = select(reference(original(prefix + "/detail")), oldstd, oldowners)
            merged = {t: defaultdict(sha256) for t in selected}
            actual = select(events(read(prefix + "/detail"), total, selected, merged), std, owners)
            for i, (left, right) in enumerate(zip_longest(legacy, actual)):
                if left != right:
                    diffs.append(dict(file=first[0], event=first[1], ordinal=i,
                                      expected=decode(left) if left else None,
                                      actual=decode(right) if right else None, changed_groups=len(changed)))
                    break
        same(sum(len(files) for _, files in modules.values()), total["files"], "file count")
        if phase == "names":
            for name, event in (("modules", "Module"), ("declarations", "Declaration"),
                                ("scopes", "Scope"), ("uses", "Use")):
                same(counts[event], total[name], name)
            same(len(deferred), total["deferred"], "deferred")
            same(sorted(set(selected) & {"lite", "native"}), modules.get("backend", ([],))[0], "backend")
        else:
            same(dict({"Diagnostic": 0, "Capture": 0}, **counts), total["counts"], "count-only")
            require(not deferred, "unresolved binding")
        stats[tool] = dict(legacy=prior, actual=counts, writer_added=writer,
                           extra_std_public=sum((public-oldpublic).values()) - int(writer))
    for target, groups in hashes.items():
        current = {k: h.hexdigest() for k, h in groups.items()}
        if scope == "all":
            require(current == singles[target], "merged projection differs for " + target)
        else:
            singles[target] = current
    return stats, diffs
