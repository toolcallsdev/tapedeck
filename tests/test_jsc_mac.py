"""Tests for the macOS native JavaScriptCore helper, yt-dlp JSC provider, and packaging changes."""

from __future__ import annotations

import pathlib
import re
import shutil
import subprocess
import sys

import pytest
import yt_dlp
from yt_dlp.extractor.youtube.jsc._builtin.bun import BunJCP
from yt_dlp.extractor.youtube.jsc._builtin.deno import DenoJCP
from yt_dlp.extractor.youtube.jsc._builtin.node import NodeJCP
from yt_dlp.extractor.youtube.jsc._builtin.quickjs import QuickJSJCP
from yt_dlp.extractor.youtube.jsc._director import (
    JsChallengeRequestDirector,
    initialize_jsc_director,
)
from yt_dlp.extractor.youtube.jsc._registry import _jsc_preferences, _jsc_providers
from yt_dlp.extractor.youtube.jsc.provider import (
    JsChallengeProvider,
    JsChallengeProviderError,
    JsChallengeProviderResponse,
    JsChallengeRequest,
    JsChallengeResponse,
    JsChallengeType,
    NChallengeInput,
    NChallengeOutput,
    SigChallengeInput,
)

from tapedeck import config, jsc_mac

REPO = pathlib.Path(__file__).resolve().parents[1]
PKG = REPO / "player" / "packaging"
JSC_SRC = PKG / "jsc" / "tapedeck_jsc.m"
CLANG = "/usr/bin/clang"

# Minimal synthetic player matching yt_dlp_ejs core.min.js's AST pattern (case 2:
# var _yt_player = {}; (function(g) { <dropped preamble>; ... })(_yt_player);
# containing a function that calls u.set("alr", "yes") and returns a URL-like object).
SYNTHETIC_PLAYER = """
var _yt_player = {};
(function(g) {
  var window = this;
  function FakeUrl(raw, k, v) {
    this._m = { s: v || "", n: "" };
  }
  FakeUrl.prototype.set = function(k, v) { this._m[k] = v; };
  FakeUrl.prototype.get = function(k) { return this._m[k]; };
  FakeUrl.prototype.clone = function() { return this; };
  FakeUrl.prototype.transform = function() {
    var s = this._m.s;
    if (s) this._m.s = s.split("").reverse().join("");
    var n = this._m.n;
    if (n) this._m.n = n.split("").reverse().join("") + "_ok";
  };
  function buildUrl(raw, k, v) {
    var u = new FakeUrl(raw, k, v);
    u.set("alr", "yes");
    return u;
  }
  g._build = buildUrl;
})(_yt_player);
"""


def _compile_jsc(out_path: pathlib.Path, arch: str | None = None) -> pathlib.Path:
    cmd = [
        CLANG,
        "-fobjc-arc",
        "-O2",
        "-Wall",
        "-Wextra",
        "-Werror",
        "-mmacosx-version-min=13.0",
    ]
    if arch:
        cmd.extend(["-arch", arch])
    cmd.extend([
        "-framework", "Foundation",
        "-framework", "JavaScriptCore",
        str(JSC_SRC),
        "-o", str(out_path),
    ])
    r = subprocess.run(cmd, capture_output=True, text=True, check=False)
    assert r.returncode == 0, f"clang failed ({' '.join(cmd)}):\n{r.stderr}"
    return out_path


@pytest.fixture(scope="module")
def compiled_jsc(tmp_path_factory: pytest.TempPathFactory) -> pathlib.Path:
    if sys.platform != "darwin" or not pathlib.Path(CLANG).exists():
        pytest.skip("macOS clang required")
    return _compile_jsc(tmp_path_factory.mktemp("jsc") / "tapedeck-jsc")


def _make_executable(path: pathlib.Path, body: str = "#!/bin/sh\nexit 0\n") -> pathlib.Path:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body, encoding="utf-8")
    path.chmod(0o755)
    return path


# --- Native tapedeck_jsc.m tests (macOS) ---


@pytest.mark.skipif(sys.platform != "darwin" or not pathlib.Path(CLANG).exists(), reason="macOS clang required")
def test_tapedeck_jsc_compiles_for_arm64_and_x86_64(tmp_path: pathlib.Path):
    allowed_prefixes = (
        "/System/Library/Frameworks/Foundation.framework/",
        "/System/Library/Frameworks/JavaScriptCore.framework/",
        "/System/Library/Frameworks/CoreFoundation.framework/",
        "/usr/lib/libobjc.",
        "/usr/lib/libSystem.",
    )
    for arch in ("arm64", "x86_64"):
        binary = _compile_jsc(tmp_path / f"tapedeck-jsc-{arch}", arch=arch)
        assert binary.stat().st_size < 256 * 1024, f"{arch} binary unexpectedly large: {binary.stat().st_size}"

        deps = subprocess.run(["/usr/bin/otool", "-L", str(binary)], capture_output=True, text=True, check=True)
        for line in deps.stdout.splitlines()[1:]:
            lib = line.strip().split(" ", 1)[0]
            assert lib.startswith(allowed_prefixes), f"unexpected linked library on {arch}: {lib}"

        load = subprocess.run(["/usr/bin/otool", "-arch", arch, "-l", str(binary)], capture_output=True, text=True, check=True)
        m = re.search(r"minos\s+([0-9.]+)", load.stdout)
        assert m, f"minos missing on {arch}"
        assert tuple(int(p) for p in m.group(1).split(".")) <= (13, 0)

        ver = subprocess.run([str(binary), "--version"], capture_output=True, text=True, check=False)
        assert ver.returncode == 0, ver.stderr
        assert ver.stdout == "tapedeck-jsc 1.0.0\n"
        assert ver.stderr == ""


def test_tapedeck_jsc_stdin_script_console_and_utf8(compiled_jsc: pathlib.Path, tmp_path: pathlib.Path):
    # Stdin + console.log/info/warn/error + structuredClone + UTF-8
    js = (
        'console.log("hello", 42, null, undefined);\n'
        'console.info(JSON.stringify(structuredClone({txt: "caf\\u00e9 \\ud83c\\udfb5", u: structuredClone(undefined) === undefined})));\n'
        'console.warn("w1", "w2");\n'
        'console.error("e1");\n'
    )
    r = subprocess.run([str(compiled_jsc)], input=js, capture_output=True, text=True, encoding="utf-8", check=False)
    assert r.returncode == 0, r.stderr
    assert r.stdout.splitlines() == [
        "hello 42 null undefined",
        '{"txt":"café 🎵","u":true}',
    ]
    assert r.stderr.splitlines() == ["w1 w2", "e1"]

    # Explicit "-" stdin marker
    r_dash = subprocess.run([str(compiled_jsc), "-"], input="console.log(1 + 2);\n", capture_output=True, text=True, check=False)
    assert r_dash.returncode == 0 and r_dash.stdout == "3\n" and r_dash.stderr == ""

    # --script <path>
    script = tmp_path / "run.js"
    script.write_text('console.log(JSON.stringify({fromScript: true}));\n', encoding="utf-8")
    r_script = subprocess.run([str(compiled_jsc), "--script", str(script)], capture_output=True, text=True, check=False)
    assert r_script.returncode == 0 and r_script.stdout == '{"fromScript":true}\n' and r_script.stderr == ""

    # Empty input succeeds cleanly
    r_empty = subprocess.run([str(compiled_jsc)], input="", capture_output=True, text=True, check=False)
    assert r_empty.returncode == 0 and r_empty.stdout == "" and r_empty.stderr == ""

    # Large (>3 MB) stdin script works cleanly (matching real YouTube player.js payloads)
    pad = "a" * (3 * 1024 * 1024)
    big_js = f'var s = "{pad}"; console.log(s.length);\n'
    r_big = subprocess.run([str(compiled_jsc)], input=big_js, capture_output=True, text=True, check=False)
    assert r_big.returncode == 0 and r_big.stdout == f"{len(pad)}\n" and r_big.stderr == ""


def test_tapedeck_jsc_error_handling(compiled_jsc: pathlib.Path, tmp_path: pathlib.Path):
    # Uncaught ReferenceError
    r_ref = subprocess.run([str(compiled_jsc)], input="missing_symbol();\n", capture_output=True, text=True, check=False)
    assert r_ref.returncode != 0
    assert "ReferenceError" in r_ref.stderr

    # Syntax error
    r_syn = subprocess.run([str(compiled_jsc)], input="function ( {\n", capture_output=True, text=True, check=False)
    assert r_syn.returncode != 0
    assert "SyntaxError" in r_syn.stderr

    # Thrown non-Error string (used by yt_dlp_ejs core.min.js)
    r_str = subprocess.run([str(compiled_jsc)], input='throw "unexpected structure";\n', capture_output=True, text=True, check=False)
    assert r_str.returncode != 0
    assert "unexpected structure" in r_str.stderr

    # Invalid UTF-8 bytes on stdin
    r_utf8 = subprocess.run([str(compiled_jsc)], input=b"\xff\xfe\xfd", capture_output=True, check=False)
    assert r_utf8.returncode != 0
    assert b"UTF-8" in r_utf8.stderr

    # Missing script path
    r_missing = subprocess.run([str(compiled_jsc), "--script", str(tmp_path / "nope.js")], capture_output=True, text=True, check=False)
    assert r_missing.returncode != 0 and r_missing.stderr.strip()

    # Invalid UTF-8 script path fails instead of falling back to stdin
    r_bad_path = subprocess.run(
        [str(compiled_jsc), "--script", b"\xff\xfe"],
        input=b"console.log('should-not-run');\n",
        capture_output=True,
        check=False,
    )
    assert r_bad_path.returncode != 0
    assert b"UTF-8" in r_bad_path.stderr
    assert r_bad_path.stdout == b""

    # Bad CLI usage
    r_usage = subprocess.run([str(compiled_jsc), "--unknown"], capture_output=True, text=True, check=False)
    assert r_usage.returncode == 2 and "usage:" in r_usage.stderr


def test_mac_jsc_provider_end_to_end_with_yt_dlp_ejs(compiled_jsc: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("TAPEDECK_JSC", str(compiled_jsc))

    messages: list[tuple[str, str]] = []

    class CaptureLogger:
        def debug(self, msg: str) -> None:
            messages.append(("debug", msg))

        def warning(self, msg: str) -> None:
            messages.append(("warning", msg))

        def error(self, msg: str) -> None:
            messages.append(("error", msg))

    opts = config.ytdl_opts(
        quiet=False,
        no_warnings=False,
        js_runtimes={"deno": {"path": "/nonexistent/deno"}},
        logger=CaptureLogger(),
    )
    with yt_dlp.YoutubeDL(opts) as ydl:
        ie = ydl.get_info_extractor("Youtube")
        ie._load_player = lambda video_id, player_url, fatal=True: SYNTHETIC_PLAYER
        director = initialize_jsc_director(ie)

        avail = [p.PROVIDER_NAME for p in director.providers.values() if p.is_available()]
        assert avail == ["tapedeck-jsc"]

        player_url = "https://www.youtube.com/s/player/test/base.js"
        solved = director.bulk_solve([
            JsChallengeRequest(JsChallengeType.SIG, SigChallengeInput(player_url, ["abcdef", "12345"])),
            JsChallengeRequest(JsChallengeType.N, NChallengeInput(player_url, ["xyz123"])),
        ])

    assert len(solved) == 2
    by_type = {req.type: resp.output.results for req, resp in solved}
    assert by_type[JsChallengeType.SIG] == {"abcdef": "fedcba", "12345": "54321"}
    assert by_type[JsChallengeType.N] == {"xyz123": "321zyx_ok"}
    assert any(
        msg == "[youtube] [jsc:tapedeck-jsc] Solving JS challenges using tapedeck-jsc"
        for _, msg in messages
    ), messages
    assert not any(level in ("warning", "error") for level, _ in messages), messages


# --- Discovery, priority, registration, error, and fallback tests ---


def test_find_jsc_binary_unavailable_outside_macos(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    exe = _make_executable(tmp_path / "tapedeck-jsc")
    monkeypatch.setenv("TAPEDECK_JSC", str(exe))
    for plat in ("linux", "win32"):
        monkeypatch.setattr(jsc_mac.sys, "platform", plat)
        assert jsc_mac.find_jsc_binary() is None


def test_find_jsc_binary_precedence_and_validation(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setattr(jsc_mac.sys, "platform", "darwin")
    env_bin = _make_executable(tmp_path / "env" / "tapedeck-jsc")
    venv_dir = tmp_path / "venv" / "bin"
    fake_py = _make_executable(venv_dir / "python")
    venv_bin = _make_executable(venv_dir / "tapedeck-jsc")
    path_bin = _make_executable(tmp_path / "path" / "tapedeck-jsc")

    monkeypatch.setattr(config.sys, "executable", str(fake_py))
    monkeypatch.setattr(jsc_mac.shutil, "which", lambda n: str(path_bin) if n == "tapedeck-jsc" else None)

    # 1. TAPEDECK_JSC wins over venv and PATH
    monkeypatch.setenv("TAPEDECK_JSC", str(env_bin))
    assert jsc_mac.find_jsc_binary() == str(env_bin)

    # 2. Invalid/non-executable TAPEDECK_JSC returns None (does not silently fall through)
    monkeypatch.setenv("TAPEDECK_JSC", str(tmp_path / "missing"))
    assert jsc_mac.find_jsc_binary() is None
    non_exec = tmp_path / "not-exec"
    non_exec.write_text("#!/bin/sh\n", encoding="utf-8")
    non_exec.chmod(0o644)
    monkeypatch.setenv("TAPEDECK_JSC", str(non_exec))
    assert jsc_mac.find_jsc_binary() is None

    # 3. Blank TAPEDECK_JSC falls through to venv
    monkeypatch.setenv("TAPEDECK_JSC", "   ")
    assert jsc_mac.find_jsc_binary() == str(venv_bin)

    # 4. Without venv binary, falls through to PATH
    venv_bin.unlink()
    assert jsc_mac.find_jsc_binary() == str(path_bin)

    # 5. Without PATH binary either, returns None
    monkeypatch.setattr(jsc_mac.shutil, "which", lambda n: None)
    assert jsc_mac.find_jsc_binary() is None


def test_ytdl_opts_registers_mac_jsc_lazily_on_darwin_only(monkeypatch: pytest.MonkeyPatch):
    calls: list[str] = []
    monkeypatch.setattr(jsc_mac, "register", lambda: calls.append("reg") or True)

    monkeypatch.setattr(config.sys, "platform", "linux")
    opts_linux = config.ytdl_opts()
    assert calls == []
    assert "js_runtimes" in opts_linux

    monkeypatch.setattr(config.sys, "platform", "darwin")
    opts_mac = config.ytdl_opts()
    assert calls == ["reg"]
    assert "js_runtimes" in opts_mac


def test_register_is_idempotent_and_recovers_if_cleared():
    jsc_mac.register()
    assert jsc_mac.MacJscJCP.PROVIDER_KEY in _jsc_providers.value
    pref_count = len(_jsc_preferences.value)
    jsc_mac.register()
    assert len(_jsc_preferences.value) == pref_count

    # Clearing and re-registering restores provider and preference cleanly
    _jsc_providers.value.pop(jsc_mac.MacJscJCP.PROVIDER_KEY)
    if jsc_mac._PREF_ENTRY is not None:
        _jsc_preferences.value.discard(jsc_mac._PREF_ENTRY)
    jsc_mac.register()
    assert jsc_mac.MacJscJCP.PROVIDER_KEY in _jsc_providers.value
    assert jsc_mac._PREF_ENTRY in _jsc_preferences.value


def test_mac_jsc_priority_between_deno_and_node(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    exe = _make_executable(tmp_path / "tapedeck-jsc")
    monkeypatch.setattr(jsc_mac.sys, "platform", "darwin")
    monkeypatch.setenv("TAPEDECK_JSC", str(exe))
    jsc_mac.register()

    opts = {
        "quiet": True,
        "no_warnings": True,
        "cachedir": False,
        "js_runtimes": {"deno": {"path": "/nonexistent/deno"}},
    }
    with yt_dlp.YoutubeDL(opts) as ydl:
        ie = ydl.get_info_extractor("Youtube")
        director = initialize_jsc_director(ie)
        reqs: list[JsChallengeRequest] = []
        scores = {
            type(p): sum(pref(p, reqs) for pref in director.preferences)
            for p in director.providers.values()
        }
        assert scores[DenoJCP] == 1000
        assert scores[jsc_mac.MacJscJCP] == 950
        assert scores[NodeJCP] == 900
        assert scores[QuickJSJCP] == 850
        assert scores[BunJCP] == 800

        # Ordering when Deno, MacJsc, and Node are all available: Deno -> MacJsc -> Node
        mac_prov = director.providers[jsc_mac.MacJscJCP.PROVIDER_KEY]
        monkeypatch.setattr(director.providers[DenoJCP.PROVIDER_KEY], "is_available", lambda: True)
        monkeypatch.setattr(director.providers[NodeJCP.PROVIDER_KEY], "is_available", lambda: True)
        ordered = [type(p) for p in director._get_providers(reqs)]
        assert ordered[:3] == [DenoJCP, jsc_mac.MacJscJCP, NodeJCP]

        # When unavailable (e.g. non-macOS), MacJscJCP drops out cleanly while Deno/Node remain
        monkeypatch.setattr(jsc_mac.sys, "platform", "linux")
        assert not mac_prov.is_available()
        assert jsc_mac.mac_jsc_preference(mac_prov, reqs) == 0
        ordered_linux = [type(p) for p in director._get_providers(reqs)]
        assert jsc_mac.MacJscJCP not in ordered_linux
        assert ordered_linux[:2] == [DenoJCP, NodeJCP]


def test_mac_jsc_errors_and_director_fallback(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setattr(jsc_mac.sys, "platform", "darwin")
    jsc_mac.register()

    with yt_dlp.YoutubeDL({"quiet": True, "no_warnings": True, "cachedir": False}) as ydl:
        ie = ydl.get_info_extractor("Youtube")
        director = initialize_jsc_director(ie)
        mac_prov = director.providers[jsc_mac.MacJscJCP.PROVIDER_KEY]

        # Nonzero exit with stderr -> JsChallengeProviderError
        bad_exit = _make_executable(tmp_path / "fail-exit", "#!/bin/sh\necho 'ReferenceError: boom' >&2\nexit 1\n")
        monkeypatch.setenv("TAPEDECK_JSC", str(bad_exit))
        with pytest.raises(JsChallengeProviderError, match="ReferenceError: boom"):
            mac_prov._run_js_runtime("x")

        # Exit 0 but non-empty stderr -> JsChallengeProviderError
        bad_stderr = _make_executable(tmp_path / "fail-stderr", "#!/bin/sh\necho 'warn' >&2\necho '{}'\nexit 0\n")
        monkeypatch.setenv("TAPEDECK_JSC", str(bad_stderr))
        with pytest.raises(JsChallengeProviderError, match="warn"):
            mac_prov._run_js_runtime("x")

        # Exit 0 with empty stdout -> JsChallengeProviderError
        empty_out = _make_executable(tmp_path / "fail-empty", "#!/bin/sh\nexit 0\n")
        monkeypatch.setenv("TAPEDECK_JSC", str(empty_out))
        with pytest.raises(JsChallengeProviderError, match="empty output"):
            mac_prov._run_js_runtime("x")

        # Timeout -> JsChallengeProviderError
        slow = _make_executable(tmp_path / "slow", "#!/bin/sh\nsleep 5\n")
        monkeypatch.setenv("TAPEDECK_JSC", str(slow))
        monkeypatch.setattr(jsc_mac, "_EXEC_TIMEOUT_SECS", 0.2)
        with pytest.raises(JsChallengeProviderError, match="timed out"):
            mac_prov._run_js_runtime("x")

        # Director falls back from failing MacJscJCP (950) to lower-priority fallback provider (900)
        monkeypatch.setenv("TAPEDECK_JSC", str(bad_exit))
        monkeypatch.setattr(jsc_mac, "_EXEC_TIMEOUT_SECS", 30)
        ie._load_player = lambda video_id, player_url, fatal=True: SYNTHETIC_PLAYER

        class FallbackJCP(JsChallengeProvider):
            PROVIDER_NAME = "fallback"
            _SUPPORTED_TYPES = (JsChallengeType.N,)

            def is_available(self) -> bool:
                return True

            def _real_bulk_solve(self, requests):
                for req in requests:
                    yield JsChallengeProviderResponse(
                        req,
                        JsChallengeResponse(
                            JsChallengeType.N,
                            NChallengeOutput({c: f"{c}_fallback" for c in req.input.challenges}),
                        ),
                    )

        fallback_director = JsChallengeRequestDirector(director.logger)
        fallback_director.register_provider(mac_prov)
        fallback_director.register_provider(FallbackJCP(ie, director.logger, {}))
        fallback_director.register_preference(lambda p, r: 950 if isinstance(p, jsc_mac.MacJscJCP) else 900)

        req = JsChallengeRequest(JsChallengeType.N, NChallengeInput("https://example.invalid/p.js", ["abc"]))
        solved = fallback_director.bulk_solve([req])
        assert len(solved) == 1
        assert solved[0][1].output.results == {"abc": "abc_fallback"}


# --- check-challenge.sh & packaging scripts tests ---


def test_check_challenge_allowlist_regex(tmp_path: pathlib.Path):
    script = (PKG / "check-challenge.sh").read_text(encoding="utf-8")
    m = re.search(r"grep -vE '([^']+)'", script)
    assert m, "could not find grep -vE allowlist pattern in check-challenge.sh"
    allow_pat = m.group(1)

    def run_filter(lines: list[str]) -> str:
        outf = tmp_path / "out.txt"
        outf.write_text("\n".join(lines) + "\n", encoding="utf-8")
        cmd = (
            "grep -niE 'challenge|Signature solving failed|No supported JavaScript runtime' \"$1\" "
            f"| grep -vE '{allow_pat}'"
        )
        r = subprocess.run(["/bin/bash", "-c", cmd, "_", str(outf)], capture_output=True, text=True, check=False)
        return r.stdout.strip()

    # Both allowed progress lines pass cleanly
    assert run_filter([
        "[youtube] Extracting URL: dQw4w9WgXcQ",
        "[youtube] [jsc:deno] Solving JS challenges using deno",
        "format_id 140",
    ]) == ""
    assert run_filter([
        "[youtube] Extracting URL: dQw4w9WgXcQ",
        "[youtube] [jsc:tapedeck-jsc] Solving JS challenges using tapedeck-jsc",
        "format_id 140",
    ]) == ""

    # Mismatched provider/runtime pair, case mismatch, and real failures are all caught
    rejected = [
        "[youtube] [jsc:deno] Solving JS challenges using tapedeck-jsc",
        "[youtube] [jsc:tapedeck-jsc] Solving JS challenges using deno",
        "[youtube] [jsc:tapedeck-jsc] solving JS challenges using tapedeck-jsc",
        "WARNING: [youtube] Challenge solver failed",
        "WARNING: [youtube] Signature solving failed: some formats may be missing",
        "WARNING: [youtube] No supported JavaScript runtime could be found.",
    ]
    for line in rejected:
        assert run_filter([line]), f"line should have been rejected: {line!r}"


def test_packaging_scripts_syntax_deno_filter_and_cargo_strip():
    bash = "/bin/bash" if pathlib.Path("/bin/bash").exists() else shutil.which("bash")
    assert bash
    for name in ("build-dmg.sh", "build-runtime.sh", "check-challenge.sh"):
        r = subprocess.run([bash, "-n", str(PKG / name)], capture_output=True, text=True, check=False)
        assert r.returncode == 0, f"{name}: {r.stderr}"

    dmg = (PKG / "build-dmg.sh").read_text(encoding="utf-8")
    # Universal Mac DMG stays intact
    assert 'ARCHES="arm64 x86_64"' in dmg
    # Every uv install/build still enforces --require-hashes
    for line in dmg.splitlines():
        if not line.lstrip().startswith("#") and re.search(r"uv (pip install|pip sync|build) ", line):
            assert "--require-hashes" in line, line
    # Mac extras filter drops only deno== while keeping yt-dlp and yt-dlp-ejs with hashes
    filtered = subprocess.run(
        ["awk", "/^deno==/ {skip=1; next} skip && /^[ \\t]/ {next} {skip=0; print}", str(PKG / "runtime-extras.txt")],
        capture_output=True,
        text=True,
        check=True,
    ).stdout
    assert not re.search(r"^deno==", filtered, flags=re.MULTILINE)
    assert re.search(r"^yt-dlp==", filtered, flags=re.MULTILINE)
    assert re.search(r"^yt-dlp-ejs==", filtered, flags=re.MULTILINE)
    assert "--hash=sha256:" in filtered
    # Pruning happens before smoke import and Mach-O signing
    assert dmg.index("lib/python3.13/test") < dmg.index("tapedeck.server.create_app") < dmg.index("macho-$a.txt")

    rt = (PKG / "build-runtime.sh").read_text(encoding="utf-8")
    assert rt.index("Lib/test") < rt.index("tapedeck.server.create_app")
    assert rt.index("lib/python3.13/test") < rt.index("tapedeck.server.create_app")

    cargo = (REPO / "player" / "Cargo.toml").read_text(encoding="utf-8")
    assert re.search(r"(?s)\[profile\.release\].*?^strip\s*=\s*\"symbols\"", cargo, flags=re.MULTILINE)
