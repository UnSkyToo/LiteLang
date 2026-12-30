# Appended only to the private current-project names v1 validator.
def verify_backend(rows, declarations, reached, targets):
    consumers = {"lite", "native"}.intersection(targets)
    if set(reached.get("backend", [])) != consumers:
        raise ValueError("unexpected backend dependency outside the two build entries")
    edges = set()
    for row in rows:
        definition = row.get("definition")
        if row.get("role") != "call" or not definition or "file" not in definition:
            continue
        site = (definition["file"], definition["start"], definition["end"])
        declaration = declarations[site]
        for target in row["targets"]:
            edges.add((target, row["module"], declaration["module"], declaration["name"]))

    for target in sorted(consumers):
        if target not in reached.get("semantics.resolve", []):
            raise ValueError(f"{target} did not include name resolution")
        entry = "Run" if target == "native" else "BuildProject"
        calls = [
            ("cmd." + target, "driver", entry),
            ("semantics.source", "syntax.parse", "Parse"),
            ("syntax.parse", "syntax.scanner", "Next"),
        ]
        if target == "native":
            calls.append(("driver", "backend", "Generate"))
        else:
            calls.append(("driver", "semantics.check", "Analyze"))
            calls.extend(("driver", "backend", name) for name in ("RequireCheckedTarget", "Lower", "Emit"))
        for caller, module, name in calls:
            if (target, caller, module, name) not in edges:
                raise ValueError(f"{target}: missing call {caller} -> {module}.{name}")
