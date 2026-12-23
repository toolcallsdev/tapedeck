"""Guard tests that keep the desktop app's bundled server in sync with this repo.

Regression for the Windows/Linux/Mac playlist 405 bug: build-dmg.sh and build-runtime.sh
pinned an old TD_REV commit from before playlists, library import, and profile routes
existed, so POST /api/my/playlists fell through to StaticFiles and returned HTTP 405.
"""

import io
import json
import os
import pathlib
import re
import shutil
import subprocess
import sys
import tarfile
import zipfile

import pytest
from starlette.routing import Match, Route

from tapedeck import server

REPO = pathlib.Path(__file__).resolve().parents[1]
PKG = REPO / "player" / "packaging"


def _uncommented_lines(text: str) -> str:
    return "\n".join(line for line in text.splitlines() if not line.lstrip().startswith("#"))


def test_desktop_packaging_bundles_current_checkout():
    """Both desktop runtime scripts must bundle this checkout, never a hardcoded TD_REV archive."""
    for name in ("build-dmg.sh", "build-runtime.sh"):
        script = (PKG / name).read_text(encoding="utf-8")
        active = _uncommented_lines(script)
        assert "TD_REV" not in active, f"{name} still pins TD_REV instead of bundling $REPO"
        assert "TD_TGZ" not in active, f"{name} still downloads a hardcoded tapedeck tarball"
        assert not re.search(r"github\.com/(?:codeclawd|toolcallsdev)/tapedeck/archive/", active), (
            f"{name} still fetches tapedeck from a GitHub archive URL"
        )
        assert 'tar -C "$REPO"' in active, f"{name} must stage server sources from $REPO"
        for route in ("/api/my/playlists", "/api/my/playlists/import", "/api/my/import", "/api/profile"):
            assert route in active, f"{name} smoke check must verify {route}"


def test_desktop_workflow_triggers_on_server_changes():
    workflow = (REPO / ".github" / "workflows" / "desktop.yml").read_text(encoding="utf-8")
    for pattern in ('"src/**"', '"pyproject.toml"', '"uv.lock"'):
        assert pattern in workflow, f"desktop.yml must trigger on {pattern}"


def _client_calls(src: str) -> list[tuple[str, str]]:
    """Extract (HTTP method, concrete /api/... path) calls from player/core/src/client.rs."""
    code = "\n".join(line for line in src.splitlines() if not line.lstrip().startswith("//"))
    calls: list[tuple[str, str]] = []
    # Match self.http.<verb>(self.url(...)) first and blank them out so bare self.url(...) isn't double-counted as GET.
    http_verb = re.compile(r'self\.http\.(get|post|put|delete)\(\s*self\.url\(\s*(?:&format!\(\s*)?"(api/[^"]+)"')
    for m in http_verb.finditer(code):
        calls.append((m.group(1).upper(), "/" + m.group(2)))
    rest = http_verb.sub("", code)
    # self.get / self.get_polled / self.http_get_open / self.url("api/...") -> GET
    for m in re.finditer(
        r'(?:self\.(?:get|get_polled|http_get_open|url))\(\s*(?:&format!\(\s*)?"(api/[^"]+)"',
        rest,
    ):
        calls.append(("GET", "/" + m.group(1)))
    # self.delete("api/...") -> DELETE
    for m in re.finditer(r'self\.delete\(\s*(?:&format!\(\s*)?"(api/[^"]+)"', rest):
        calls.append(("DELETE", "/" + m.group(1)))
    # self.send_json / self.ask(reqwest::Method::VERB, "api/...", ...)
    for m in re.finditer(
        r'self\.(?:send_json|ask)\(\s*reqwest::Method::(GET|POST|PUT|DELETE)\s*,\s*(?:&format!\(\s*)?"(api/[^"]+)"',
        rest,
    ):
        calls.append((m.group(1), "/" + m.group(2)))
    return calls


def _sample_path(template: str) -> str:
    """Fill Rust format placeholders like {id}, {item} or {} with valid path segments; {n} is a number.

    A placeholder with no slash before it (sessions{one}) is an optional tail, tried empty."""
    def repl(m: re.Match) -> str:
        name = m.group(1)
        if template[m.start() - 1] != "/":
            return ""
        return "1" if name == "n" or name in ("id", "item") and ("/history/" in template or "/private/" in template or "/jobs/" in template or "/items/" in template) else "sample"

    return re.sub(r"\{(\w*)\}", repl, template)


def test_rust_client_routes_match_server():
    """Every API call in player/core/src/client.rs must match a real Route in server.py (never 405/StaticFiles)."""
    client_rs = (REPO / "player" / "core" / "src" / "client.rs").read_text(encoding="utf-8")
    calls = _client_calls(client_rs)
    assert len(calls) >= 35, f"expected >=35 client API calls, found {len(calls)}"

    app = server.create_app({"owner": "t", "agent": "a"}, prewarm=False)
    inner = app
    while hasattr(inner, "app"):
        inner = inner.app
    api_routes = [r for r in inner.routes if isinstance(r, Route)]

    missing: list[str] = []
    for method, template in sorted(set(calls)):
        path = _sample_path(template)
        scope = {"type": "http", "method": method, "path": path, "root_path": ""}
        matches = [r.matches(scope)[0] for r in api_routes]
        if Match.FULL not in matches:
            why = "405 wrong method" if Match.PARTIAL in matches else "404/405 no route"
            missing.append(f"{method} {template} (tested {path}: {why})")

    assert not missing, "Rust client calls routes missing from server.py:\n" + "\n".join(missing)


def test_staged_server_sources_export_cleanly(tmp_path):
    """Staging the repo's server files produces a clean tree that uv export accepts."""
    src = tmp_path / "tapedeck"
    src.mkdir()
    env = {**os.environ, "COPYFILE_DISABLE": "1"}
    p1 = subprocess.Popen(
        [
            "tar", "-C", str(REPO),
            "--exclude=__pycache__", "--exclude=*.pyc", "--exclude=*.pyo",
            "--exclude=.DS_Store", "--exclude=*.egg-info",
            "-cf", "-", "pyproject.toml", "uv.lock", "README.md", "LICENSE", "src",
        ],
        stdout=subprocess.PIPE,
        env=env,
    )
    p2 = subprocess.Popen(["tar", "-C", str(src), "-xf", "-"], stdin=p1.stdout, env=env)
    assert p1.stdout is not None
    p1.stdout.close()
    assert p2.wait() == 0
    assert p1.wait() == 0

    assert (src / "src" / "tapedeck" / "server.py").is_file()
    assert not list(src.rglob("__pycache__"))
    assert not list(src.rglob("*.pyc"))

    uv = shutil.which("uv")
    if uv is None:
        pytest.skip("uv not on PATH")
    req = tmp_path / "requirements.txt"
    r = subprocess.run(
        [
            uv, "export", "--frozen", "--no-dev", "--no-emit-project",
            "--no-emit-package", "ytmusicapi", "--format", "requirements.txt", "-o", str(req),
        ],
        cwd=src,
        capture_output=True,
        text=True,
        check=False,
    )
    assert r.returncode == 0, r.stderr
    text = req.read_text(encoding="utf-8")
    assert "yt-dlp==" in text
    assert "--hash=sha256:" in text


def test_release_manifest_supports_windows_and_linux(tmp_path):
    script_path = PKG / "release-manifest.sh"
    script = script_path.read_text(encoding="utf-8")
    assert "windows-x86_64" in script
    assert "linux-x86_64" in script
    assert '"platforms"' in script

    # Syntax-check under system /bin/bash (3.2 on macOS) when present, else PATH bash.
    bash = "/bin/bash" if pathlib.Path("/bin/bash").exists() else "bash"
    r = subprocess.run([bash, "-n", str(script_path)], capture_output=True, text=True, check=False)
    assert r.returncode == 0, r.stderr

    # Extract and actually run both inline Python snippets (using macOS /usr/bin/python3 3.9 when present!).
    snippets = re.findall(r"/usr/bin/python3 -I -c '\n(.*?)\n'", script, flags=re.DOTALL)
    assert len(snippets) == 2, f"expected 2 inline python snippets in release-manifest.sh, found {len(snippets)}"
    inspect_py, write_py = snippets
    py = "/usr/bin/python3" if pathlib.Path("/usr/bin/python3").exists() else sys.executable

    # Build a fake Windows zip and Linux tar.gz and run the real inspection snippet against both.
    win_zip = tmp_path / "Tapedeck-0.3.1-windows-x86_64.zip"
    with zipfile.ZipFile(win_zip, "w") as z:
        z.writestr("Tapedeck/tapedeck-player.exe", b"exe")
        z.writestr("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt")
        z.writestr("Tapedeck/resources/runtime-x86_64.json", json.dumps({
            "version": "0.3.1", "build": "20261211175500", "arch": "x86_64", "os": "windows",
        }))
    r = subprocess.run(
        [py, "-I", "-c", inspect_py, str(win_zip), "windows", "Tapedeck/tapedeck-player.exe", "0.3.1"],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip() == "20261211175500"

    lin_tgz = tmp_path / "Tapedeck-0.3.1-linux-x86_64.tar.gz"
    with tarfile.open(lin_tgz, "w:gz") as t:
        for name, data in [
            ("Tapedeck/tapedeck-player", b"bin"),
            ("Tapedeck/resources/runtime-x86_64.tar.gz", b"rt"),
            ("Tapedeck/resources/runtime-x86_64.json", json.dumps({
                "version": "0.3.1", "build": "20261211175512", "arch": "x86_64", "os": "linux",
            }).encode()),
        ]:
            info = tarfile.TarInfo(name)
            info.size = len(data)
            t.addfile(info, io.BytesIO(data))
    r = subprocess.run(
        [py, "-I", "-c", inspect_py, str(lin_tgz), "linux", "Tapedeck/tapedeck-player", "0.3.1"],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode == 0, r.stderr
    assert r.stdout.strip() == "20261211175512"

    # Run the manifest-writing snippet for DMG-only, multi-platform, and duplicate-platform rejection.
    sig = tmp_path / "a.minisig"
    sig.write_text("sig-body\n", encoding="utf-8")
    out_mac = tmp_path / "mac.json"
    r = subprocess.run(
        [py, "-I", "-c", write_py, "0.3.1", "20261211180000", "https://u/mac.dmg", "0" * 64, "100", "https://n", "", str(sig), str(out_mac)],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode == 0, r.stderr
    mac_data = json.loads(out_mac.read_text(encoding="utf-8"))
    assert "platforms" not in mac_data
    assert "notes" not in mac_data, "no notes file: older apps and the update window's link fallback expect none"

    # Release notes (TAPEDECK_RELEASE_NOTES) land in `notes` exactly, whatever characters they hold.
    notes_text = 'Tapedeck 0.5: "Install" asks once.\nA back\\slash, tabs\tand naïve café ünïcode.'
    notes_file = tmp_path / "notes.txt"
    notes_file.write_text("\n" + notes_text + "\n\n", encoding="utf-8")
    out_notes = tmp_path / "notes.json"
    r = subprocess.run(
        [py, "-I", "-c", write_py, "0.3.1", "20261211180000", "https://u/mac.dmg", "0" * 64, "100", "https://n",
         str(notes_file), str(sig), str(out_notes)],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode == 0, r.stderr
    assert json.loads(out_notes.read_text(encoding="utf-8"))["notes"] == notes_text

    out_multi = tmp_path / "multi.json"
    r = subprocess.run(
        [
            py, "-I", "-c", write_py, "0.3.1", "20261211180000", "https://u/mac.dmg", "0" * 64, "100", "https://n", "", str(sig), str(out_multi),
            "windows-x86_64", "0.3.1", "20261211175500", "https://u/w.zip", "1" * 64, "200", str(sig),
            "linux-x86_64", "0.3.1", "20261211175512", "https://u/l.tar.gz", "2" * 64, "300", str(sig),
        ],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode == 0, r.stderr
    multi = json.loads(out_multi.read_text(encoding="utf-8"))
    assert set(multi["platforms"]) == {"windows-x86_64", "linux-x86_64"}

    out_dup = tmp_path / "dup.json"
    r = subprocess.run(
        [
            py, "-I", "-c", write_py, "0.3.1", "20261211180000", "https://u/mac.dmg", "0" * 64, "100", "https://n", "", str(sig), str(out_dup),
            "windows-x86_64", "0.3.1", "1", "https://u/w1.zip", "1" * 64, "200", str(sig),
            "windows-x86_64", "0.3.1", "2", "https://u/w2.zip", "1" * 64, "200", str(sig),
        ],
        capture_output=True, text=True, check=False,
    )
    assert r.returncode != 0 and "duplicate package" in r.stderr
