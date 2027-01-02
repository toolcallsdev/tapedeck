"""Deterministic offline tests for `scripts/live-check` (shell syntax, HOME isolation, and exit codes 0 / 1 / 3)."""
import os
import stat
import subprocess
import sys
import types
from pathlib import Path

import pytest
import requests

from tapedeck import stream
from tapedeck.health import SchemaChanged
from tapedeck.ytm import YTM

REPO = Path(__file__).resolve().parent.parent
LIVE_CHECK = REPO / "scripts" / "live-check"


def _load_live_check_module() -> types.ModuleType:
    """Compile and execute the exact Python body embedded in `scripts/live-check`."""
    text = LIVE_CHECK.read_text(encoding="utf-8")
    marker = "<<'PYEOF'"
    start = text.index(marker)
    body_start = text.index("\n", start) + 1
    body_end = text.index("\nPYEOF\n", body_start)
    source = text[body_start:body_end]
    mod = types.ModuleType("tapedeck_live_check")
    mod.__file__ = str(LIVE_CHECK)
    sys.modules[mod.__name__] = mod
    exec(compile(source, str(LIVE_CHECK), "exec"), mod.__dict__)  # noqa: S102 - tests exact script body
    return mod


lc = _load_live_check_module()


def _make_ytm(home_answer, search_answer) -> YTM:
    class FakeApi:
        def get_home(self, limit=6):
            if isinstance(home_answer, Exception):
                raise home_answer
            return home_answer

        def search(self, query, filter=None, limit=10):
            if isinstance(search_answer, Exception):
                raise search_answer
            return search_answer

    y = YTM(gap=0.0)
    y.api = FakeApi()
    return y


GOOD_HOME = [{"title": "Quick picks", "contents": [{"videoId": "h0000000001", "title": "Prelude", "artists": [{"name": "Bach"}]}]}]
GOOD_SEARCH = [{"videoId": f"s000000000{i}", "title": f"Cello Suite {i}", "artists": [{"name": "Bach"}]} for i in range(6)]
GOOD_YTDLP_OUT = (
    "[youtube] [jsc:deno] Solving JS challenges using deno\n"
    "format_id 140\n"
    "url https://rr1---sn-example.googlevideo.com/videoplayback?itag=140\n"
)


def _proc(returncode: int, stdout: str = "", stderr: str = "") -> subprocess.CompletedProcess:
    return subprocess.CompletedProcess(["python"], returncode, stdout=stdout, stderr=stderr)


# ---- 1. Shell script hygiene (macOS bash syntax, executable bit, no GNU timeout) ---------------------------------
def test_live_check_shell_syntax_executable_and_macos_safe():
    assert LIVE_CHECK.exists()
    mode = LIVE_CHECK.stat().st_mode
    assert mode & stat.S_IXUSR, "scripts/live-check must be executable"
    res = subprocess.run(["bash", "-n", str(LIVE_CHECK)], check=False, capture_output=True, text=True)
    assert res.returncode == 0, res.stderr
    shell_header = LIVE_CHECK.read_text(encoding="utf-8").split("<<'PYEOF'", 1)[0]
    assert "timeout " not in shell_header, "macOS has no GNU timeout; use Python timeouts"


# ---- 2. Exit code 0: all four checks pass ------------------------------------------------------------------------
def test_live_check_exit_0_when_all_checks_succeed():
    lines: list[str] = []
    ytm_client = _make_ytm(GOOD_HOME, GOOD_SEARCH)
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: f"https://rr1---sn-example.googlevideo.com/videoplayback?id={vid}",
        fetch_bytes_fn=lambda url, timeout: (206, b"\x00\x00\x00\x18ftypM4A "),
        ytdlp_run_fn=lambda *a, **kw: _proc(0, GOOD_YTDLP_OUT),
        emit=lines.append,
    )
    assert rc == 0
    assert any("home: Good" in ln for ln in lines)
    assert any("search: Good" in ln for ln in lines)
    assert any("stream: Good" in ln for ln in lines)
    assert any("yt-dlp-challenge: Good" in ln for ln in lines)
    assert lines[-1] == "live check: Good"


def test_live_check_allows_tapedeck_jsc_progress_line():
    out = (
        "[youtube] [jsc:tapedeck-jsc] Solving JS challenges using tapedeck-jsc\n"
        "format_id 140\n"
        "url https://rr2---sn-example.googlevideo.com/videoplayback?itag=140\n"
    )
    res = lc.evaluate_ytdlp_output(0, out)
    assert res.verdict == lc.GOOD


# ---- 3. Exit code 1: schema changed / empty / broken / challenge warning -----------------------------------------
def test_live_check_exit_1_on_home_schema_changed():
    lines: list[str] = []
    ytm_client = _make_ytm({"renamedHome": []}, GOOD_SEARCH)
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: "https://rr1---sn-example.googlevideo.com/videoplayback",
        fetch_bytes_fn=lambda url, timeout: (206, b"audio-bytes"),
        ytdlp_run_fn=lambda *a, **kw: _proc(0, GOOD_YTDLP_OUT),
        emit=lines.append,
    )
    assert rc == 1
    assert any("home: Broken" in ln and "changed:" in ln for ln in lines)
    assert lines[-1] == "live check: Broken"


def test_live_check_exit_1_on_search_schema_changed():
    ytm_client = _make_ytm(GOOD_HOME, [{"musicRowViewModel": {"id": "renamed"}}])
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: "https://rr1---sn-example.googlevideo.com/videoplayback",
        fetch_bytes_fn=lambda url, timeout: (206, b"audio-bytes"),
        ytdlp_run_fn=lambda *a, **kw: _proc(0, GOOD_YTDLP_OUT),
        emit=lambda _: None,
    )
    assert rc == 1


@pytest.mark.parametrize("bad_output", [
    "WARNING: [youtube] Challenge solver failed\nformat_id 140\nurl https://rr1---sn-x.googlevideo.com/v\n",
    "WARNING: [youtube] Signature solving failed: some formats may be missing\nformat_id 140\nurl https://rr1---sn-x.googlevideo.com/v\n",
    "WARNING: No supported JavaScript runtime could be found\nformat_id 140\nurl https://rr1---sn-x.googlevideo.com/v\n",
    "format_id 251\nurl https://rr1---sn-x.googlevideo.com/v\n",
    "format_id 140\nurl https://not-google.invalid/audio\n",
])
def test_live_check_exit_1_on_ytdlp_challenge_warning_or_wrong_format(bad_output):
    ytm_client = _make_ytm(GOOD_HOME, GOOD_SEARCH)
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: "https://rr1---sn-example.googlevideo.com/videoplayback",
        fetch_bytes_fn=lambda url, timeout: (206, b"audio-bytes"),
        ytdlp_run_fn=lambda *a, **kw: _proc(0, bad_output),
        emit=lambda _: None,
    )
    assert rc == 1


def test_live_check_stream_tries_up_to_5_sample_tracks():
    tried: list[str] = []

    def resolve_fn(vid: str) -> str:
        tried.append(vid)
        if len(tried) < 5:
            raise stream.Gone("unavailable")
        return f"https://rr1---sn-example.googlevideo.com/videoplayback?id={vid}"

    res = lc.check_stream(
        [f"v{i:010d}" for i in range(8)],
        resolve_fn=resolve_fn,
        fetch_bytes_fn=lambda url, timeout: (206, b"m4a-data"),
    )
    assert res.verdict == lc.GOOD
    assert len(tried) == 5

    # Caps at 5 even when all 8 candidates fail.
    tried.clear()
    res_fail = lc.check_stream(
        [f"v{i:010d}" for i in range(8)],
        resolve_fn=lambda vid: (tried.append(vid), (_ for _ in ()).throw(stream.Gone("gone")))[1],
        fetch_bytes_fn=lambda url, timeout: (206, b"m4a-data"),
    )
    assert res_fail.verdict == lc.BROKEN
    assert len(tried) == 5


# ---- 4. Exit code 3: YouTube refused / bot-check / network unreachable / timeout ---------------------------------
def test_live_check_exit_3_on_bot_check():
    ytm_client = _make_ytm(GOOD_HOME, GOOD_SEARCH)
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: (_ for _ in ()).throw(stream.Blocked()),
        fetch_bytes_fn=lambda url, timeout: (206, b""),
        ytdlp_run_fn=lambda *a, **kw: _proc(1, "", "ERROR: [youtube] dQw4w9WgXcQ: Sign in to confirm you're not a bot"),
        emit=lambda _: None,
    )
    assert rc == 3


def test_live_check_exit_3_on_network_unreachable_and_timeout():
    ytm_client = _make_ytm(requests.ConnectionError("network is unreachable"), requests.ReadTimeout("timed out"))

    def timed_out(*a, **kw):
        raise subprocess.TimeoutExpired(cmd="python", timeout=10)

    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: (_ for _ in ()).throw(requests.ConnectionError("no route")),
        fetch_bytes_fn=lambda url, timeout: (429, b""),
        ytdlp_run_fn=timed_out,
        emit=lambda _: None,
    )
    assert rc == 3


def test_live_check_broken_beats_blocked_in_aggregation():
    # A schema change (1) MUST NOT be hidden by another step being blocked (3).
    ytm_client = _make_ytm({"renamedHome": []}, requests.ConnectionError("offline"))
    rc = lc.run_live_check(
        ytm=ytm_client,
        resolve_fn=lambda vid: (_ for _ in ()).throw(stream.Blocked()),
        fetch_bytes_fn=lambda url, timeout: (403, b""),
        ytdlp_run_fn=lambda *a, **kw: _proc(1, "", "ERROR: Unable to download webpage: timed out"),
        emit=lambda _: None,
    )
    assert rc == 1
    assert lc.classify_error(SchemaChanged("home", "renamed")) == lc.BROKEN


# ---- 5. Subprocess smoke check of bash wrapper (HOME isolation & exit-code propagation) --------------------------
@pytest.mark.parametrize("want_rc", [0, 1, 3])
def test_live_check_bash_wrapper_propagates_exit_codes_and_isolates_home(tmp_path, want_rc):
    probe_out = tmp_path / "home.txt"
    fake_py = tmp_path / "fake_python.sh"
    fake_py.write_text(
        "#!/usr/bin/env bash\n"
        f'printf "%s" "$HOME" > "{probe_out}"\n'
        f"exit {want_rc}\n",
        encoding="utf-8",
    )
    fake_py.chmod(0o755)
    env = {**os.environ, "TAPEDECK_PYTHON": str(fake_py)}
    proc = subprocess.run([str(LIVE_CHECK)], check=False, env=env, capture_output=True, text=True)
    assert proc.returncode == want_rc
    used_home = probe_out.read_text(encoding="utf-8")
    assert used_home and used_home != os.environ.get("HOME")
    assert not Path(used_home).exists(), "bash wrapper must clean up its isolated temporary HOME on exit"
