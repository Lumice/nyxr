#!/usr/bin/env python3
"""Collects the notices of the libraries inside nyxr, for a release.

Usage: licences.py TARGET > THIRD-PARTY.txt
The texts are the files that each library brings along, or tools/NAME.LICENSE,
copied from its repository by hand. A library without any uses that of another from
the same repository. If there is none either, this fails.
"""
import json, pathlib, re, subprocess, sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
NAMES = re.compile(r"(li[cs]en[cs]e|copying|copyright|notice|unlicense|authors)", re.I)


def inside(meta):
    """The packages that end up in the program: no tests, no build scripts."""
    nodes = {n["id"]: n for n in meta["resolve"]["nodes"]}
    todo, seen = [meta["resolve"]["root"]], set()
    while todo:
        for d in nodes[todo.pop()]["deps"]:
            if d["pkg"] not in seen and any(k["kind"] is None for k in d["dep_kinds"]):
                seen.add(d["pkg"])
                todo.append(d["pkg"])
    return sorted((p for p in meta["packages"] if p["id"] in seen), key=lambda p: (p["name"], p["version"]))


def texts(p):
    d = pathlib.Path(p["manifest_path"]).parent
    files = [f for f in sorted(d.iterdir()) if NAMES.match(f.name) and f.suffix not in (".rs", ".toml")]
    files = [g for f in files for g in ([f] if f.is_file() else sorted(x for x in f.rglob("*") if x.is_file()))]
    if p["license_file"] and (d / p["license_file"]).is_file() and d / p["license_file"] not in files:
        files.append(d / p["license_file"])
    return [t for f in files if (t := f.read_text("utf-8", "replace").strip())]


def main():
    meta = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", sys.argv[1]], cwd=ROOT))
    packages, users, missing = inside(meta), {}, []
    by_repo = {}
    for p in packages:
        own = ROOT / "tools" / f"{p['name']}.LICENSE"
        found = texts(p) or ([own.read_text("utf-8").strip()] if own.is_file() else [])
        by_repo.setdefault(p["repository"] or p["id"], []).extend(found)
    for p in packages:
        found = texts(p) or by_repo[p["repository"] or p["id"]]
        if not found:
            missing.append(f"{p['name']} {p['version']}")
        for t in dict.fromkeys(found):
            users.setdefault(t, []).append(p)
    if missing:
        sys.exit("No licence text for " + ", ".join(missing) + ". Put it into tools/NAME.LICENSE.")
    say = lambda p: f"{p['name']} {p['version']} ({p['license'] or 'see its text'}) {p['repository'] or ''}".rstrip()
    print("nyxr contains these libraries. Their notices follow.\n")
    print("\n".join(map(say, packages)))
    for t, ps in users.items():
        print("\n" + "=" * 80 + "\n" + ", ".join(f"{p['name']} {p['version']}" for p in ps) + "\n\n" + t)
    print(f"{len(packages)} libraries, {len(users)} texts", file=sys.stderr)


main()
