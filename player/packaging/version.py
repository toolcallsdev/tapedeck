#!/usr/bin/env python3
"""The one version of every Tapedeck build. `player/Cargo.toml` holds it; everything else must say the same.

    version.py show          print it
    version.py check         exit 1 and name each place that disagrees
    version.py set 1.2.3     write it everywhere (the first step of a release, see RELEASING.md)
    version.py files         the files it is written in
"""
import argparse
import re
import sys
from pathlib import Path

NUMBER = r"(\d+\.\d+\.\d+)"
SOURCE = "player/Cargo.toml"
# File -> the pattern whose group is the version; every match counts.
PLACES = {
    SOURCE: rf'^\[workspace\.package\](?:\n(?!\[).*)*?\nversion = "{NUMBER}"',
    "player/Cargo.lock": rf'^name = "tapedeck-(?:core|audio-native|ui|desktop|spike)"\nversion = "{NUMBER}"',
    "pyproject.toml": rf'^\[project\](?:\n(?!\[).*)*?\nversion = "{NUMBER}"',
    "uv.lock": rf'^name = "tapedeck"\nversion = "{NUMBER}"',
    "src/tapedeck/__init__.py": rf'^__version__ = "{NUMBER}"',
    "ios/project.yml": rf'^ +MARKETING_VERSION: "{NUMBER}"',
    "ios/Tapedeck.xcodeproj/project.pbxproj": rf"^\s+MARKETING_VERSION = {NUMBER};",
}


# Written by `set` but not checked: they name an image people can pull, so between releases it is the last one's.
ALSO_SET = dict.fromkeys(("README.md", "site/self-hosted-youtube-music.html"), rf"ghcr\.io/toolcallsdev/tapedeck:{NUMBER}")


def found(repo: Path, name: str) -> list[re.Match]:
    return list(re.finditer((PLACES | ALSO_SET)[name], (repo / name).read_text(encoding="utf-8"), re.MULTILINE))


def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--repo", type=Path, default=Path(__file__).resolve().parents[2])
    ap.add_argument("do", choices=["show", "check", "set", "files"])
    ap.add_argument("version", nargs="?")
    a = ap.parse_args()
    if a.do == "files":
        print("\n".join([*PLACES, *ALSO_SET]))
        return 0
    missing = [n for n in PLACES | ALSO_SET if not found(a.repo, n)]
    if missing:
        print(f"no version found in {', '.join(missing)}: fix its pattern in version.py", file=sys.stderr)
        return 1
    if a.do == "set":
        if not re.fullmatch(NUMBER, a.version or ""):
            ap.error("a version is three numbers, like 1.2.3")
        for name in PLACES | ALSO_SET:
            f = a.repo / name
            text = f.read_text(encoding="utf-8")
            for m in reversed(found(a.repo, name)):
                text = text[: m.start(1)] + a.version + text[m.end(1):]
            f.write_text(text, encoding="utf-8")
        return 0
    want = found(a.repo, SOURCE)[0][1]
    if a.do == "show":
        print(want)
        return 0
    wrong = [f"{n} says {m[1]}, {SOURCE} says {want}" for n in PLACES for m in found(a.repo, n) if m[1] != want]
    if wrong:
        print("\n".join([*wrong, "run player/packaging/version.py set <version>"]), file=sys.stderr)
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main())
