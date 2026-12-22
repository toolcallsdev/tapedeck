#!/usr/bin/env python3
"""The files of one desktop release: every system's package, from one commit, or no release.

    release_set.py make <folder> --version 1.2.3 --commit <sha>    check the packages and write release.json
    release_set.py check <folder> --version 1.2.3 --commit <sha>   the same packages, still, from that commit
    release_set.py names <folder> --version 1.2.3                  the packages, one per line, the disk image first

release.yml makes the set on the build machines; publish-release.sh checks it again before anything is published.
"""
import argparse
import hashlib
import json
import re
import sys
import tarfile
import zipfile
from pathlib import Path

# What each system's people download. The updater reads the first three (latest.json); the installer is for new ones.
NAMES = {
    "macOS": r"Tapedeck-{v}-(?P<build>\d{{14}})\.dmg",
    "Windows": r"Tapedeck-{v}-windows-x86_64\.zip",
    "Linux": r"Tapedeck-{v}-linux-x86_64\.tar\.gz",
    "Windows installer": r"Tapedeck-Setup-{v}-windows-x86_64\.exe",
}
META = "Tapedeck/resources/runtime-x86_64.json"


class Wrong(Exception):
    pass


def packages(folder: Path, version: str) -> dict[str, Path]:
    found = {}
    for system, name in NAMES.items():
        files = [f for f in folder.iterdir() if re.fullmatch(name.format(v=re.escape(version)), f.name)]
        if len(files) != 1:
            raise Wrong(f"{system}: {len(files)} packages of version {version} in {folder}, not one")
        found[system] = files[0]
    return found


def build_of(f: Path, version: str) -> str:
    """The build number inside a Windows or Linux package."""
    if f.suffix == ".zip":
        with zipfile.ZipFile(f) as z:
            raw = z.read(META)
    else:
        with tarfile.open(f) as t:
            member = next((m for m in t if m.name.removeprefix("./") == META), None)
            raw = t.extractfile(member).read() if member else b"{}"
    meta = json.loads(raw)
    if meta.get("version") != version:
        raise Wrong(f"{f.name} carries version {meta.get('version')}, not {version}")
    return str(meta.get("build"))


def describe(folder: Path, version: str, commit: str) -> dict:
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise Wrong(f"{commit!r} is not a full commit id")
    files = packages(folder, version)
    build = re.fullmatch(NAMES["macOS"].format(v=re.escape(version)), files["macOS"].name)["build"]
    for system in ("Windows", "Linux"):
        other = build_of(files[system], version)
        if other != build:
            raise Wrong(f"{system} is build {other}, macOS is build {build}: they were not built together")
    sums = {f.name: hashlib.sha256(f.read_bytes()).hexdigest() for f in files.values()}
    return {"version": version, "build": build, "commit": commit, "sha256": sums}


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("do", choices=["make", "check", "names"])
    ap.add_argument("folder", type=Path)
    ap.add_argument("--version", required=True)
    ap.add_argument("--commit", default="")
    a = ap.parse_args()
    try:
        if a.do == "names":
            print("\n".join(str(f) for f in packages(a.folder, a.version).values()))
            return 0
        got = describe(a.folder, a.version, a.commit)
        record = a.folder / "release.json"
        if a.do == "make":
            record.write_text(json.dumps(got, indent=2) + "\n", encoding="utf-8")
        elif not record.is_file():
            raise Wrong("no release.json: this draft was not made by the release workflow")
        elif (was := json.loads(record.read_text(encoding="utf-8"))) != got:
            differ = [k for k in got if was.get(k) != got[k]]
            raise Wrong(f"release.json does not match the files or the commit ({', '.join(differ)})")
    except (Wrong, KeyError, OSError, ValueError) as e:
        print(f"not a release: {e}", file=sys.stderr)
        return 1
    print(f"{got['version']} build {got['build']} from {got['commit'][:12]}: {', '.join(NAMES)}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
