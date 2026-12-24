"""Every build carries one version: the desktop apps and their installers, the server and its Docker image, the web
player and the iPhone app. The server released as 0.2.2 said it was 0.2.1, because each place had its own number."""
import subprocess
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
TOOL = REPO / "player" / "packaging" / "version.py"


def tool(*args: str, repo: Path = REPO):
    return subprocess.run([sys.executable, str(TOOL), "--repo", str(repo), *args], capture_output=True, text=True, check=False)


def copy_of_the_version_files(into: Path) -> Path:
    for name in tool("files").stdout.split():
        to = into / name
        to.parent.mkdir(parents=True, exist_ok=True)
        to.write_bytes((REPO / name).read_bytes())
    return into


def test_every_build_has_the_same_version():
    r = tool("check")
    assert r.returncode == 0, r.stderr


def test_the_server_says_the_version_it_is_released_as():
    from tapedeck import __version__

    assert __version__ == tool("show").stdout.strip()


def test_one_command_changes_them_all_and_one_left_behind_is_caught(tmp_path):
    repo = copy_of_the_version_files(tmp_path)
    assert tool("set", "9.8.7", repo=repo).returncode == 0
    assert tool("show", repo=repo).stdout.strip() == "9.8.7"
    assert tool("check", repo=repo).returncode == 0
    for name in tool("files").stdout.split():
        f = repo / name
        text = f.read_text(encoding="utf-8")
        assert "9.8.7" in text, name
        if name in ("README.md", "site/self-hosted-youtube-music.html"):
            continue  # they name the last released image until the next release
        f.write_text(text.replace("9.8.7", "9.8.6", 1), encoding="utf-8")
        r = tool("check", repo=repo)
        assert r.returncode == 1 and "9.8.6" in r.stderr, f"{name} fell behind and nothing said so"
        f.write_text(text, encoding="utf-8")
    for bad in ("9.8", "v9.8.7", "9.8.7-beta"):
        assert tool("set", bad, repo=repo).returncode != 0, bad


def test_nothing_else_reads_its_version_from_somewhere_else():
    # Both package scripts, the installer and the Info.plist take it from player/Cargo.toml.
    pkg = REPO / "player" / "packaging"
    for script in ("build-dmg.sh", "build-runtime.sh"):
        assert '"$REPO/player/Cargo.toml" | head -1)"' in (pkg / script).read_text(encoding="utf-8"), script
    assert "@VERSION@" in (pkg / "Info.plist.in").read_text(encoding="utf-8")
    assert "#error Pass /DAppVersion" in (pkg / "windows" / "Tapedeck.iss").read_text(encoding="utf-8")
