"""Virtual UTF-8 tree. Only the launch manifest names real source files."""

from collections import defaultdict
from pathlib import Path
import stat

from audit import Rejected, digest, fields, identity, name, natural, path, require


def logical(value):
    parts = path(value).lower().split("/")
    require(all(part not in (".git", ".lite") and len(part) <= 255 for part in parts)
            and len(value) <= 1024, "path")
    return value


def layout(keys):
    files, dirs = set(), {}
    for key in keys:
        parts = logical(key).split("/")
        for i in range(1, len(parts)):
            folder = "/".join(parts[:i])
            low = folder.lower()
            require(low not in files and dirs.setdefault(low, folder) == folder, "alias")
        low = key.lower()
        require(low not in dirs and low not in files, "alias")
        files.add(low)


def plain(file, *, directory=False):
    """Reject links, junctions and hard-linked files. Requires a trusted single writer."""
    file = Path(file)
    require(file.is_absolute() and ".." not in file.parts, "location")
    for item in [*reversed(file.parents), file]:
        info = item.lstat()
        require(not (getattr(info, "st_file_attributes", 0) & stat.FILE_ATTRIBUTE_REPARSE_POINT),
                "reparse")
        if directory or item != file:
            require(stat.S_ISDIR(info.st_mode), "directory")
        else:
            require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, "file")
    require(file.resolve(strict=True) == file, "alias")
    return file


def utf8(data):
    try:
        return data.decode("utf-8")
    except UnicodeDecodeError:
        raise Rejected("utf8") from None


def boundary(data, pos):
    require(natural(pos) <= len(data) and
            (pos == len(data) or data[pos] & 0xc0 != 0x80), "offset")


def inspect(request, files, fetch):
    op = request["tool"]
    if op == "list":
        fields(request, "tool path")
        prefix = "" if request["path"] == "" else logical(request["path"]) + "/"
        entries = set()
        for file in files:
            if file.startswith(prefix):
                child, slash, _ = file[len(prefix):].partition("/")
                entries.add(child + slash)
        require(entries or not prefix, "unavailable")
        return dict(entries=sorted(entries))
    if op == "search":
        fields(request, "tool text")
        needle = name(request["text"]).encode()
        hits = []
        for file, key in sorted(files.items()):
            data = fetch(key)
            pos = data.find(needle)
            while pos >= 0:
                require(len(hits) < 10000, "narrow-search")
                hits.append(dict(path=file, start=pos, end=pos + len(needle)))
                pos = data.find(needle, pos + 1)
        return dict(hits=hits)
    fields(request, "tool path offset limit")
    file = logical(request["path"])
    require(file in files, "unavailable")
    data = fetch(files[file])
    pos, size = natural(request["offset"]), natural(request["limit"])
    boundary(data, pos)
    require(0 < size <= 1048576, "limit")
    end = min(pos + size, len(data))
    while end < len(data) and data[end] & 0xc0 == 0x80:
        end -= 1
    require(end > pos or pos == len(data), "short-limit")
    return dict(path=file, sha256=files[file], size=len(data), start=pos, end=end,
                text=utf8(data[pos:end]))


def revise(request, files, allowed, fetch, save):
    fields(request, "tool changes")
    changes = request["changes"]
    require(type(changes) is list and 0 < len(changes) <= 4096, "changes")
    groups = defaultdict(list)
    for change in changes:
        fields(change, "path sha256 start end text")
        file = logical(change["path"])
        require(file in allowed, "unauthorized")
        require(change["sha256"] == files.get(file), "stale")
        require(type(change["text"]) is str, "replacement")
        groups[file].append((natural(change["start"]), natural(change["end"]),
                             change["text"].encode()))
    updated = files.copy()
    for file, edits in groups.items():
        data = fetch(files[file]) if file in files else b""
        pos, previous = 0, -1
        pieces = []
        for left, right, text in sorted(edits):
            boundary(data, left)
            boundary(data, right)
            require(previous < left and pos <= left <= right, "overlap")
            pieces.extend((data[pos:left], text))
            previous, pos = left, right
        result = b"".join([*pieces, data[pos:]])
        require(file not in files or digest(result) != files[file], "unchanged")
        updated[file] = save(result)
    return updated, dict(before=identity(files), after=identity(updated), files=sorted(groups))
