"""A release has every system's package from one commit, or it is not published."""
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import zipfile
from pathlib import Path

import pytest

PKG = Path(__file__).resolve().parents[1] / "player" / "packaging"
VERSION, BUILD, COMMIT = "0.5.2", "20261221120000", "a" * 40  # a version with release notes in the repo
MAC, WIN = f"Tapedeck-{VERSION}-{BUILD}.dmg", f"Tapedeck-{VERSION}-windows-x86_64.zip"
LINUX, SETUP = f"Tapedeck-{VERSION}-linux-x86_64.tar.gz", f"Tapedeck-Setup-{VERSION}-windows-x86_64.exe"
META = "Tapedeck/resources/runtime-x86_64.json"


def built(folder: Path, linux_build: str = BUILD) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    (folder / MAC).write_bytes(b"dmg")
    (folder / SETUP).write_bytes(b"MZ")
    with zipfile.ZipFile(folder / WIN, "w") as z:
        z.writestr(META, json.dumps({"version": VERSION, "build": BUILD}))
    meta = json.dumps({"version": VERSION, "build": linux_build}).encode()
    with tarfile.open(folder / LINUX, "w:gz") as t:
        info = tarfile.TarInfo(META)
        info.size = len(meta)
        t.addfile(info, io.BytesIO(meta))
    return folder


def release_set(do: str, folder: Path, commit: str = COMMIT):
    cmd = [sys.executable, str(PKG / "release_set.py"), do, str(folder), "--version", VERSION, "--commit", commit]
    return subprocess.run(cmd, capture_output=True, text=True, check=False)


def test_a_whole_set_is_a_release(tmp_path):
    d = built(tmp_path / "set")
    assert release_set("make", d).returncode == 0
    r = release_set("check", d)
    assert r.returncode == 0, r.stderr
    assert release_set("check", d, "b" * 40).returncode == 1, "from another commit"


@pytest.mark.parametrize("missing", [MAC, WIN, LINUX, SETUP])
def test_a_missing_system_is_not_a_release(tmp_path, missing):
    d = built(tmp_path / "set")
    (d / missing).unlink()
    r = release_set("make", d)
    assert r.returncode == 1 and not (d / "release.json").exists(), r.stdout


def test_packages_from_two_builds_are_not_a_release(tmp_path):
    r = release_set("make", built(tmp_path / "set", linux_build="20261220000000"))
    assert r.returncode == 1 and "not built together" in r.stderr


@pytest.fixture
def github(tmp_path):
    """A stand-in for `gh` that serves one draft from a folder and writes down what it was asked."""
    draft, log, bin_ = built(tmp_path / "draft"), tmp_path / "gh.log", tmp_path / "bin"
    release_set("make", draft)
    bin_.mkdir()
    gh = bin_ / "gh"
    gh.write_text(f"""#!/bin/sh
echo "$@" >> "{log}"
case "$2" in
  view) echo {COMMIT} ;;
  download) while [ "$1" != --dir ]; do shift; done; cp "{draft}"/* "$2/" ;;
esac
""")
    sign = bin_ / "sign"
    sign.write_text('#!/bin/sh\n[ $# = 4 ] && echo "{}" > "$(dirname "$1")/latest.json"\n')
    for f in (gh, sign):
        f.chmod(0o755)

    def publish():
        env = {**os.environ, "PATH": f"{bin_}:{os.environ['PATH']}", "TAPEDECK_RELEASE_MANIFEST": str(sign),
               "TAPEDECK_RELEASE_DIR": str(tmp_path / "out")}
        r = subprocess.run(["bash", str(PKG / "publish-release.sh"), VERSION], capture_output=True, text=True, env=env, check=False)
        return r, log.read_text().splitlines()
    return draft, publish


needs_bash = pytest.mark.skipif(not shutil.which("bash"), reason="needs bash")


@needs_bash
def test_publishing_uploads_everything_first_and_then_goes_public(github):
    _, publish = github
    r, asked = publish()
    assert r.returncode == 0, r.stderr
    assert asked[-1].startswith("release edit") and "--draft=false" in asked[-1]
    for name in ("latest.json", "Tapedeck.dmg", "Tapedeck-windows-x86_64.zip", "Tapedeck-linux-x86_64.tar.gz", "Tapedeck-Setup-windows-x86_64.exe"):
        assert name in asked[-2], name


@needs_bash
@pytest.mark.parametrize("name", [MAC, WIN, LINUX, SETUP, "release.json"])
def test_nothing_goes_public_when_a_file_is_missing_or_changed(github, name):
    draft, publish = github
    if name == MAC:
        (draft / name).write_bytes(b"another dmg")
    else:
        (draft / name).unlink()
    r, asked = publish()
    assert r.returncode != 0
    assert not [a for a in asked if a.startswith(("release edit", "release upload"))], asked


@needs_bash
def test_the_signer_refuses_less_than_every_system(tmp_path):
    d = built(tmp_path / "set")
    r = subprocess.run(["bash", str(PKG / "release-manifest.sh"), str(d / MAC)], capture_output=True, text=True, check=False)
    assert r.returncode != 0 and "a release has every system" in r.stderr
