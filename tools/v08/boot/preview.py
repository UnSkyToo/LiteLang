"""Prepare an M6 preview only from an independently pinned rehearsal chain."""
from pathlib import Path
import sys

sys.path.insert(0, str(Path(__file__).resolve().parent))
from compare import execute
from pack import (DEVELOPER, check_commands, check_docs, check_image, deterministic_zip, digest, knowledge,
                  prepare_image, read_json, require, unpack, verify_zip)


def preview(chain, output, spec, result, review):
    sources, index = prepare_image(chain, "C2", output, spec)
    archive = output / DEVELOPER
    deterministic_zip(archive, sources, checksums=True)
    verify_zip(archive, sources)
    dev = output / "离线 预演"
    extracted = unpack(archive, dev, sources)
    check_image(extracted, spec)
    check_docs(extracted)
    require(knowledge(dev, output / "unpacked", False, sources) == index, "preview knowledge index")
    result["commands"] = check_commands(dev, output / "project", extracted)
    result.update(scope="M6 rehearsal only", knowledge=index, developer=digest(archive),
                  installation=read_json(chain / "C2/record.json")["install"])


if __name__ == "__main__":
    execute(preview, pilot=True)
