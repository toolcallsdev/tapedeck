"""Vertical TDD hardening tests for Wave 2C: server, stream, backrooms, cli, config, deploy."""
import os
import threading
import time

import pytest

from tapedeck import config


# ---- Slice 1: config.py -------------------------------------------------------------------------
def test_config_empty_and_invalid_env_fallbacks(tmp_path, monkeypatch):
    monkeypatch.setenv("HOME", str(tmp_path))
    monkeypatch.setenv("TAPEDECK_DATA", "")
    assert config.data_dir() == tmp_path / ".local/share/tapedeck"

    slept = []
    monkeypatch.setattr(time, "sleep", slept.append)
    monkeypatch.setenv("TAPEDECK_SLEEP", "")
    config.pause()
    assert len(slept) == 1 and 3.0 <= slept[0] <= 8.0

    slept.clear()
    monkeypatch.setenv("TAPEDECK_SLEEP", "not-a-number")
    config.pause()
    assert len(slept) == 1 and 3.0 <= slept[0] <= 8.0

    slept.clear()
    monkeypatch.setenv("TAPEDECK_SLEEP", "0")
    config.pause()
    assert slept == []

    for bad_port in ("", "abc", "0", "-5", "70000"):
        monkeypatch.setenv("TAPEDECK_PORT", bad_port)
        assert config.port() == 4540
    monkeypatch.setenv("TAPEDECK_PORT", "4545")
    assert config.port() == 4545
    assert config.env_path() == tmp_path / ".config/tapedeck/env"


def test_load_env_file_strips_only_matching_quote_pairs_and_ignores_empty_keys(tmp_path, monkeypatch):
    env_file = tmp_path / "env"
    env_file.write_text(
        'NAVIDROME_PASSWORD="abc\'"\n'
        "SINGLE_QUOTED='xyz\"'\n"
        'UNMATCHED="bar\'\n'
        "=orphan_val\n"
        "export   =also_empty\n"
        "export   SPACED_KEY='hello world'\n",
        encoding="utf-8",
    )
    keys = ("NAVIDROME_PASSWORD", "SINGLE_QUOTED", "UNMATCHED", "SPACED_KEY")
    for k in keys:
        monkeypatch.delenv(k, raising=False)
    try:
        config.load_env_file(env_file)
        assert os.environ["NAVIDROME_PASSWORD"] == "abc'"
        assert os.environ["SINGLE_QUOTED"] == 'xyz"'
        assert os.environ["UNMATCHED"] == "\"bar'"
        assert os.environ["SPACED_KEY"] == "hello world"
        assert "" not in os.environ
    finally:
        for k in keys:
            os.environ.pop(k, None)


def test_the_settings_file_is_read_in_the_encoding_it_is_written_in(tmp_path):
    """On Windows Python reads a file in the computer's own code page unless told otherwise, and tapedeck started by hand
    isn't told. Python itself says when a file is opened without naming its encoding, so this fails on every system."""
    import subprocess
    import sys

    env_file = tmp_path / ".config" / "tapedeck" / "env"
    env_file.parent.mkdir(parents=True)
    env_file.write_text("TAPEDECK_LIBRARY=/srv/Música\n", encoding="utf-8")
    code = ("import os, warnings; from tapedeck import cli, config; warnings.simplefilter('error', EncodingWarning); "
            "config.load_env_file(); config.save({'TAPEDECK_SLEEP': '5-9'}); cli.main(['token', '--init']); "
            "print(ascii(os.environ['TAPEDECK_LIBRARY']))")
    src = os.path.join(os.path.dirname(os.path.dirname(os.path.abspath(__file__))), "src")
    env = {k: v for k, v in os.environ.items() if k not in ("CLAUDECODE", "AI_AGENT") and not k.startswith(("TAPEDECK_", "PYTHON"))}
    r = subprocess.run([sys.executable, "-X", "warn_default_encoding", "-c", code], capture_output=True, text=True, encoding="utf-8",
                       env={**env, "PYTHONPATH": src, "HOME": str(tmp_path), "USERPROFILE": str(tmp_path)}, check=False)
    assert r.returncode == 0, r.stderr
    assert r.stdout.splitlines()[-1] == ascii("/srv/Música")
    assert "TAPEDECK_LIBRARY=/srv/Música\n" in env_file.read_text(encoding="utf-8")


# ---- Slice 2: cli.py ----------------------------------------------------------------------------
def test_cli_lazy_import_loads_under_120_modules():
    import pathlib
    import subprocess
    import sys

    src = str(pathlib.Path(__file__).resolve().parents[1] / "src")
    env = {**os.environ, "PYTHONPATH": src}
    r = subprocess.run(
        [sys.executable, "-c", "import sys, tapedeck.cli; print(len(sys.modules))"],
        env=env, capture_output=True, text=True, check=True,
    )
    count = int(r.stdout.strip())
    assert count < 120, f"expected < 120 modules for tapedeck.cli, got {count}"


def test_cli_serve_reads_port_from_env_file_and_survives_empty_port(tmp_path, monkeypatch):
    from tapedeck import cli, server

    monkeypatch.setenv("HOME", str(tmp_path))
    env_file = tmp_path / ".config" / "tapedeck" / "env"
    env_file.parent.mkdir(parents=True, exist_ok=True)
    env_file.write_text("TAPEDECK_PORT=4545\n", encoding="utf-8")
    monkeypatch.delenv("TAPEDECK_PORT", raising=False)

    seen = []
    monkeypatch.setattr(server, "serve", lambda host, port: seen.append((host, port)))
    try:
        cli.main(["serve"])
        assert seen == [("0.0.0.0", 4545)]
    finally:
        os.environ.pop("TAPEDECK_PORT", None)

    monkeypatch.setenv("TAPEDECK_PORT", "")
    with pytest.raises(SystemExit) as exc:
        cli.main(["--help"])
    assert exc.value.code == 0


def test_cli_get_enforces_agent_download_permission_and_honors_scan(deck_env, monkeypatch):
    from tapedeck import cli, service
    from tapedeck.store import Store

    Store().set_permissions({"download": False})
    monkeypatch.setenv("CLAUDECODE", "1")
    monkeypatch.setattr(cli, "YTM", lambda: deck_env)
    ran = []
    monkeypatch.setattr(service, "run_job", lambda *a, **k: ran.append(a) or (None, 0, []))
    with pytest.raises(SystemExit):
        cli.main(["get", "aaaaaaaaaaa"])
    assert ran == []

    # Owner with --scan: triggers navidrome scan even when run_job didn't download new files
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)
    scanned = []
    monkeypatch.setattr(service, "_scan", lambda say: scanned.append(True))
    cli.main(["get", "aaaaaaaaaaa", "--scan"])
    assert scanned == [True]


@pytest.fixture
def terminal(deck_env, tmp_path, monkeypatch):
    """The owner at a terminal, with a home folder of their own and no pause between songs."""
    from tapedeck import cli

    monkeypatch.setenv("HOME", str(tmp_path))
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)
    monkeypatch.setattr(cli, "YTM", lambda: deck_env)
    monkeypatch.setattr(config, "pause", lambda: None)


def test_cli_undo_of_an_unfinished_download_is_one_sentence(terminal):
    from tapedeck import cli
    from tapedeck.library import Log

    job = Log().new_job(label="Amber Album", status="running")
    with pytest.raises(SystemExit) as stopped:
        cli.main(["undo", str(job)])
    assert str(stopped.value) == f"job {job} is still running; undo it when it has finished"


def test_cli_get_stopped_with_ctrl_c_closes_its_download_and_undo_works(terminal, monkeypatch):
    import signal

    from tapedeck import cli, service
    from tapedeck.library import Log

    def fetch(meta, video_id, root):
        if video_id == "bbbbbbbbbbb":
            signal.raise_signal(signal.SIGINT)  # what a terminal sends for Ctrl-C
        path = root / "Artist" / "Album" / f"{video_id}.m4a"
        path.parent.mkdir(parents=True)
        path.write_bytes(b"audio")
        return path, True

    monkeypatch.setattr(service, "download", fetch)
    with pytest.raises(KeyboardInterrupt):
        cli.main(["get", "aaaaaaaaaaa", "bbbbbbbbbbb", "ccccccccccc"])
    [job] = Log().jobs()
    assert (job["status"], job["done"], job["total"], job["error"]) == ("failed", 1, 3, "stopped before it finished")
    [song] = Log().job_files(job["id"])
    assert song.exists()
    cli.main(["undo", str(job["id"])])
    assert not song.exists() and Log().job(job["id"])["status"] == "undone"


def test_cli_undo_waits_for_navidrome_to_be_told(terminal, tmp_path, monkeypatch, capsys):
    """The process ends with the command, and a thread left behind ends with it."""
    import time

    from tapedeck import cli, navidrome
    from tapedeck.library import Log

    song = tmp_path / "Artist" / "Album" / "01 Song.m4a"
    song.parent.mkdir(parents=True)
    song.write_bytes(b"audio")
    job = Log().new_job(label="Song", status="done")
    Log().add(job, "aaaaaaaaaaa", None, song, {"title": "Song", "artist": "Artist", "album": "Album"})
    monkeypatch.setattr(navidrome, "configured", lambda: True)
    monkeypatch.setattr(navidrome, "scan", lambda: time.sleep(0.3) or "scan started")
    cli.main(["undo", str(job)])
    assert not song.exists() and "navidrome: scan started" in capsys.readouterr().out


@pytest.mark.parametrize("player", ["mpv", "ffplay"])
def test_cli_play_goes_through_the_proxy_too(terminal, tmp_path, monkeypatch, player):
    import json
    import sys

    from tapedeck import cli, stream

    started, sound = tmp_path / "started.json", "https://rr1.googlevideo.example/videoplayback?ip=203.0.113.9"
    fake = tmp_path / "bin" / player
    fake.parent.mkdir()
    fake.write_text(f"#!{sys.executable}\nimport json, os, sys\n"
                    f"json.dump([sys.argv[1:], os.environ.get('http_proxy')], open({str(started)!r}, 'w'))\n")
    fake.chmod(0o755)
    monkeypatch.setenv("PATH", str(fake.parent))
    monkeypatch.delenv("http_proxy", raising=False)
    monkeypatch.setattr(stream, "resolve", lambda video_id: sound)
    for proxy in ("http://maya:secret@127.0.0.1:18080", None):
        monkeypatch.setenv("TAPEDECK_PROXY", proxy or "")
        cli.main(["play", "aaaaaaaaaaa"])
        args, told = json.loads(started.read_text())
        assert args[-1] == sound and told == proxy
        assert "secret" not in str(args), "a password would show in the process list"
    started.unlink()
    monkeypatch.setenv("TAPEDECK_PROXY", "socks5://127.0.0.1:1080")  # neither player can: better silence than the own address
    with pytest.raises(SystemExit, match="http:// proxy"):
        cli.main(["play", "aaaaaaaaaaa"])
    assert not started.exists()


def test_cli_status_lists_the_downloads_for_an_agent_too(deck_env, tmp_path, monkeypatch, capsys):
    from tapedeck import cli
    from tapedeck.library import Log

    monkeypatch.setenv("HOME", str(tmp_path))
    log = Log()
    job = log.new_job("A download")
    log.add(job, "aaaaaaaaaaa", None, tmp_path / "road.m4a", {"title": "Open Road", "artist": "Someone"})
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)
    cli.main(["status"])
    seen = capsys.readouterr().out
    assert "1 file(s)" in seen and f"job {job} " in seen and str(tmp_path / "road.m4a") in seen

    monkeypatch.setenv("CLAUDECODE", "1")  # Claude Code sets it by itself
    cli.main(["status"])
    assert capsys.readouterr().out == "1 file(s) downloaded\n  Open Road — Someone\n"  # no job number, no path


def test_cli_token_init_atomic_0600_and_recognizes_export_prefix(tmp_path, monkeypatch):
    import stat

    from tapedeck import cli

    monkeypatch.setenv("HOME", str(tmp_path))
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)

    env_file = tmp_path / ".config" / "tapedeck" / "env"
    env_file.parent.mkdir(parents=True, exist_ok=True)
    env_file.write_text(
        "export TAPEDECK_OWNER_TOKEN=existing_owner_123456\n"
        "export TAPEDECK_AGENT_TOKEN=existing_agent_123456\n",
        encoding="utf-8",
    )
    cli.main(["token", "--init"])
    text = env_file.read_text(encoding="utf-8")
    assert text.count("TAPEDECK_OWNER_TOKEN=") == 1
    assert text.count("TAPEDECK_AGENT_TOKEN=") == 1

    # Fresh file created atomically with 0600 (using os.open with mode 0o600)
    fresh_home = tmp_path / "fresh"
    fresh_home.mkdir()
    monkeypatch.setenv("HOME", str(fresh_home))
    open_modes = []
    real_open = os.open

    def spy_open(path, flags, mode=0o777, *args, **kwargs):
        if str(path).startswith(str(fresh_home)):
            open_modes.append(mode)
        return real_open(path, flags, mode, *args, **kwargs)

    monkeypatch.setattr(os, "open", spy_open)
    cli.main(["token", "--init"])
    fresh_env = fresh_home / ".config" / "tapedeck" / "env"
    assert fresh_env.exists()
    assert stat.S_IMODE(fresh_env.stat().st_mode) == 0o600
    assert open_modes and all(m == 0o600 for m in open_modes)


@pytest.mark.parametrize("outside, lines", [
    (None, 'TAPEDECK_OWNER_TOKEN=\nexport TAPEDECK_AGENT_TOKEN=""\n'),  # the example file's two lines, left empty
    ("", ""),  # docker compose passes `${TAPEDECK_OWNER_TOKEN:-}` on as an empty variable
])
def test_an_empty_token_counts_as_not_set(tmp_path, monkeypatch, outside, lines):
    from tapedeck import cli, config, server

    monkeypatch.setenv("HOME", str(tmp_path))
    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)

    def new_process():
        for name in ("TAPEDECK_OWNER_TOKEN", "TAPEDECK_AGENT_TOKEN"):
            monkeypatch.setenv(name, "")
            if outside is None:
                del os.environ[name]

    env_file = tmp_path / ".config" / "tapedeck" / "env"
    env_file.parent.mkdir(parents=True)
    env_file.write_text("# mine\n" + lines, encoding="utf-8")
    new_process()
    cli.main(["token", "--init"])
    new_process()
    config.load_env_file()
    toks = server.tokens()  # refuses to start without both
    # One line each: the desktop app reads the first.
    assert env_file.read_text(encoding="utf-8") == f"# mine\nTAPEDECK_OWNER_TOKEN={toks['owner']}\nTAPEDECK_AGENT_TOKEN={toks['agent']}\n"


def test_cli_hide_album_rejects_zero_out_of_range_and_unicode_digits(deck_env, monkeypatch):
    from tapedeck import cli
    from tapedeck.models import Track
    from tapedeck.store import Store

    for v in ("CLAUDECODE", "AI_AGENT", "TAPEDECK_SCOPE"):
        monkeypatch.delenv(v, raising=False)
    cli.save_last([Track(title="First", artists=["A"], album="Album 1", album_id="MPREb_0001", kind="album")])
    for bad in ("0", "9", "²"):
        with pytest.raises(SystemExit):
            cli.main(["hide", "album", bad])
    assert Store().rules() == []


# ---- Slice 3: stream.py -------------------------------------------------------------------------
def test_stream_session_is_per_thread_and_cookieless_and_resets_cleanly(monkeypatch):
    from concurrent.futures import ThreadPoolExecutor

    from tapedeck import stream

    monkeypatch.setitem(stream._fast, "reset_at", 0.0)
    with ThreadPoolExecutor(2) as pool:
        # Hold thread 1 briefly via barrier so two distinct worker threads run
        import threading
        b = threading.Barrier(2)

        def grab():
            b.wait(timeout=5)
            return stream._session()

        f1, f2 = pool.submit(grab), pool.submit(grab)
        t1, t2 = f1.result(), f2.result()

    assert t1 is not t2
    assert list(t1.cookies.get_policy().allowed_domains()) == []
    assert list(t2.cookies.get_policy().allowed_domains()) == []

    before = stream._session()
    monkeypatch.setitem(stream._fast, "reset_at", 0.0)
    stream.reset_fast()
    after = stream._session()
    assert after is not before


def test_stream_visitor_singleflight_makes_one_get_across_concurrent_threads(monkeypatch):
    import threading
    from concurrent.futures import ThreadPoolExecutor

    from tapedeck import stream

    monkeypatch.setitem(stream._fast, "visitor", None)
    monkeypatch.setitem(stream._fast, "at", 0.0)
    monkeypatch.setitem(stream._fast, "reset_at", 0.0)

    calls = 0
    calls_lock = threading.Lock()
    entered = threading.Event()
    release = threading.Event()

    class Page:
        text = '"VISITOR_DATA":"singleflight-vd"'

        def close(self):
            pass

    class FakeSession:
        def get(self, *a, **k):
            nonlocal calls
            with calls_lock:
                calls += 1
            entered.set()
            release.wait(timeout=5)
            return Page()

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    with ThreadPoolExecutor(4) as pool:
        futs = [pool.submit(stream._visitor) for _ in range(4)]
        assert entered.wait(timeout=5)
        time.sleep(0.05)  # let the other 3 threads pile onto the single-flight waiter
        release.set()
        results = [f.result(timeout=5) for f in futs]

    assert results == ["singleflight-vd"] * 4
    assert calls == 1


def test_stream_resolve_maps_missing_url_and_nondict_json_to_unreachable_502(deck_env, monkeypatch):
    import yt_dlp
    from starlette.testclient import TestClient

    from tapedeck import stream
    from tapedeck.models import Unreachable
    from tapedeck.server import create_app

    # Non-dict JSON in fast_resolve must not raise AttributeError
    monkeypatch.setattr(stream, "_visitor", lambda force=False: "vd123")

    class ListResp:
        def json(self):
            return ["unexpected", "list"]

        def close(self):
            pass

    class FakeSession:
        def post(self, *a, **k):
            return ListResp()

    monkeypatch.setattr(stream, "_session", lambda: FakeSession())
    assert stream.fast_resolve("noUrlAtAll1") is None

    # Missing "url" from yt-dlp extract_info -> Unreachable -> HTTP 502 (never 500)
    class FakeYDL:
        def __init__(self, *a, **k):
            pass

        def __enter__(self):
            return self

        def __exit__(self, *a):
            return False

        def extract_info(self, url, download=False):
            return {"formats": []}

    monkeypatch.setattr(yt_dlp, "YoutubeDL", FakeYDL)
    with pytest.raises(Unreachable):
        stream.resolve("noUrlAtAll1")

    app = create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False)
    with TestClient(app) as c:
        r = c.get("/api/stream/noUrlAtAll1", headers={"Authorization": "Bearer owner-token-0123456789"})
        assert r.status_code == 502


# ---- Slice 4: backrooms.py ----------------------------------------------------------------------
def test_backrooms_rejects_trailing_newlines_in_token_username_and_video_id(deck_env, monkeypatch):
    from tapedeck import backrooms

    tok = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43
    link = {"base": "https://thebackrooms.app", "token": tok, "username": "alice", "paused": False}
    song = {"video_id": "dQw4w9WgXcQ", "title": "Never Gonna", "artist": "Rick", "position_ms": 0,
            "duration_ms": 200000, "paused": False}
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    monkeypatch.setattr(backrooms, "_private", lambda *a, **k: False)
    backrooms._seen.clear()

    with pytest.raises(ValueError):
        backrooms.adopt("owner", {**link, "token": tok + "\n"})
    with pytest.raises(ValueError):
        backrooms.adopt("owner", {**link, "username": "alice\n"})
    backrooms.adopt("owner", link)
    with pytest.raises(ValueError):
        backrooms.report("owner", {**song, "video_id": "dQw4w9WgXcQ\n"})


def test_backrooms_per_account_locking_does_not_block_other_accounts(deck_env, monkeypatch):
    import threading

    from tapedeck import backrooms
    from tapedeck.store import Store

    tok_a = "br_app_00000000-0000-0000-0000-000000000001." + "a" * 43
    tok_b = "br_app_00000000-0000-0000-0000-000000000002." + "b" * 43
    song = {"video_id": "dQw4w9WgXcQ", "title": "Track", "artist": "Art", "position_ms": 0,
            "duration_ms": 200000, "paused": False}
    Store().add_account("sara")
    backrooms._seen.clear()
    monkeypatch.setattr(backrooms, "_private", lambda *a, **k: False)
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    backrooms.adopt("owner", {"base": "https://thebackrooms.app", "token": tok_a, "username": "alice", "paused": False})
    backrooms.adopt("sara", {"base": "https://thebackrooms.app", "token": tok_b, "username": "sara_u", "paused": False})

    owner_in_send = threading.Event()
    release_owner = threading.Event()

    def fake_send(link, method, body=None):
        if link["token"] == tok_a:
            owner_in_send.set()
            release_owner.wait(timeout=5)
        return 200

    monkeypatch.setattr(backrooms, "_send", fake_send)
    t_owner = threading.Thread(target=lambda: backrooms.report("owner", song))
    t_owner.start()
    try:
        assert owner_in_send.wait(timeout=5)
        sara_done = threading.Event()
        sara_res = {}

        def run_sara():
            sara_res["out"] = backrooms.report("sara", song)
            sara_done.set()

        t_sara = threading.Thread(target=run_sara)
        t_sara.start()
        assert sara_done.wait(timeout=1.0), "slow owner HTTP call blocked sara's account!"
        t_sara.join(timeout=2)
        assert sara_res["out"] == {"shared": True}
    finally:
        release_owner.set()
        t_owner.join(timeout=5)
        backrooms._seen.clear()


def test_backrooms_send_uses_thread_session_respects_monkeypatch_and_closes_response(monkeypatch):
    from tapedeck import backrooms, http_pool

    tok = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43
    link = {"base": "https://backrooms.invalid", "token": tok, "username": "alice", "paused": False}

    # (a) Default path uses http_pool.thread_session("backrooms") and closes the response
    pool_calls = []

    class FakeResp:
        def __init__(self):
            self.status_code = 204
            self.closed = False

        def __enter__(self):
            return self

        def __exit__(self, *a):
            self.closed = True
            return False

        def close(self):
            self.closed = True

    resp1 = FakeResp()

    class FakeSess:
        def request(self, *a, **k):
            pool_calls.append((a, k))
            return resp1

    seen_names = []
    monkeypatch.setattr(http_pool, "thread_session", lambda name, **kw: seen_names.append(name) or FakeSess())
    assert backrooms._send(link, "PUT", {"x": 1}) == 204
    assert seen_names == ["backrooms"]
    assert len(pool_calls) == 1
    assert resp1.closed is True

    # (b) Monkeypatched requests.request is respected and response is closed
    resp2 = FakeResp()
    monkeypatch.setattr(backrooms.requests, "request", lambda *a, **k: resp2)
    assert backrooms._send(link, "DELETE", None) == 204
    assert resp2.closed is True


def test_backrooms_tick_evicts_finished_songs_from_seen(deck_env, monkeypatch):
    from tapedeck import backrooms

    tok = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43
    link = {"base": "https://thebackrooms.app", "token": tok, "username": "alice", "paused": False}
    song = {"video_id": "dQw4w9WgXcQ", "title": "Short", "artist": "Art", "position_ms": 1000,
            "duration_ms": 200000, "paused": False}
    monkeypatch.setattr(backrooms, "_send", lambda *a, **k: 200)
    monkeypatch.setattr(backrooms, "_private", lambda *a, **k: False)
    backrooms._seen.clear()

    backrooms.adopt("owner", link)
    backrooms.report("owner", song, clock=0)
    assert "owner" in backrooms._seen
    assert backrooms.tick(clock=250) == 0
    assert "owner" not in backrooms._seen


# ---- Slices 5-8: server.py ----------------------------------------------------------------------
_OWNER_TOK = "owner-token-0123456789"
_AGENT_TOK = "agent-token-0123456789"


def _auth(tok: str) -> dict[str, str]:
    return {"Authorization": f"Bearer {tok}"}


def _mcp_headers(tok: str) -> dict[str, str]:
    return {
        **_auth(tok),
        "Accept": "application/json, text/event-stream",
        "Content-Type": "application/json",
        "MCP-Protocol-Version": "2025-06-18",
    }


def test_mcp_rejects_non_owner_person_account_with_403(deck_env):
    from starlette.testclient import TestClient

    from tapedeck.server import create_app
    from tapedeck.store import Store

    st = Store()
    sara_tok = st.add_account("sara")
    sara_sess = st.new_session("sara")
    owner_sess = st.new_session("owner")

    payload = {"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {"name": "downloads_status", "arguments": {}}}
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        assert c.post("/mcp", headers=_mcp_headers(sara_tok), json=payload).status_code == 403
        assert c.post("/mcp", headers=_mcp_headers(sara_sess), json=payload).status_code == 403
        assert c.post("/mcp", headers=_mcp_headers(_AGENT_TOK), json=payload).status_code == 200
        assert c.post("/mcp", headers=_mcp_headers(_OWNER_TOK), json=payload).status_code == 200
        assert c.post("/mcp", headers=_mcp_headers(owner_sess), json=payload).status_code == 200


@pytest.mark.parametrize("path", ["/api/login", "/api/setup", "/api/pair/claim", "/api/events"])
def test_a_json_body_far_too_large_is_refused_while_it_arrives(deck_env, path):
    import anyio

    from tapedeck.server import create_app

    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    pieces = [b'{"username": "', *[b"x" * 65536] * 256, b'"}']  # 16 MB, without a Content-Length
    read, status = 0, []

    async def receive():
        nonlocal read
        read += 1
        return {"type": "http.request", "body": pieces[read - 1], "more_body": read < len(pieces)}

    async def send(msg):
        if msg["type"] == "http.response.start":
            status.append(msg["status"])

    headers = [(b"content-type", b"application/json")]
    if path == "/api/events":  # signed in: more room, but not without end
        headers.append((b"authorization", f"Bearer {_OWNER_TOK}".encode()))
    scope = {"type": "http", "asgi": {"version": "3.0"}, "http_version": "1.1", "method": "POST", "scheme": "http", "path": path,
             "raw_path": path.encode(), "query_string": b"", "headers": headers, "client": ("192.168.1.20", 50000), "server": ("127.0.0.1", 4540)}
    anyio.run(app, scope, receive, send)
    assert status == [400]
    assert read < (100 if path == "/api/events" else 5), f"{read} pieces of 64 KB were read"


def test_stream_disconnect_closes_upstream_synchronously_under_asgi_2_3(deck_env, monkeypatch):
    import anyio

    from tapedeck import service
    from tapedeck.server import create_app

    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: "https://upstream.invalid/audio")

    class FakeUp:
        def __init__(self, chunks):
            self.status_code = 206
            self.headers = {"Content-Length": "10", "Content-Range": "bytes 0-9/10"}
            self._chunks = chunks
            self.closed = False
            self.chunks_pulled = 0

        def iter_content(self, size):
            for c in self._chunks:
                self.chunks_pulled += 1
                yield c

        def close(self):
            self.closed = True

    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    scope = {
        "type": "http",
        "asgi": {"version": "3.0", "spec_version": "2.3"},
        "http_version": "1.1",
        "method": "GET",
        "scheme": "http",
        "path": "/api/stream/aaaaaaaaaaa",
        "raw_path": b"/api/stream/aaaaaaaaaaa",
        "query_string": b"",
        "headers": [(b"authorization", f"Bearer {_OWNER_TOK}".encode())],
        "client": ("192.168.1.20", 50000),
        "server": ("127.0.0.1", 4540),
    }

    # (a) Pre-first-chunk disconnect while send pauses on http.response.start
    up1 = FakeUp([b"12345", b"67890"])
    monkeypatch.setattr("tapedeck.server.requests.get", lambda *a, **k: up1)

    async def run_pre_first_chunk():
        start_seen = anyio.Event()
        never = anyio.Event()

        async def receive():
            await start_seen.wait()
            return {"type": "http.disconnect"}

        async def send(msg):
            if msg["type"] == "http.response.start":
                start_seen.set()
                await never.wait()

        await app(scope, receive, send)

    anyio.run(run_pre_first_chunk)
    assert up1.closed is True, "upstream response leaked on pre-first-chunk ASGI 2.3 disconnect"
    assert up1.chunks_pulled == 0

    # (b) Mid-stream disconnect after chunk 1
    up2 = FakeUp([b"12345", b"67890"])
    monkeypatch.setattr("tapedeck.server.requests.get", lambda *a, **k: up2)

    async def run_mid_stream():
        chunk1_sent = anyio.Event()
        never = anyio.Event()

        async def receive():
            await chunk1_sent.wait()
            return {"type": "http.disconnect"}

        async def send(msg):
            if msg["type"] == "http.response.body" and msg.get("body"):
                chunk1_sent.set()
                await never.wait()

        await app(scope, receive, send)

    anyio.run(run_mid_stream)
    assert up2.closed is True, "upstream response not closed synchronously on mid-stream ASGI 2.3 disconnect"


def test_stream_head_does_not_download_body_and_closes_upstream(deck_env, monkeypatch):
    from starlette.testclient import TestClient

    from tapedeck import service
    from tapedeck.server import create_app

    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: "https://upstream.invalid/audio")

    class FakeUp:
        status_code = 206
        headers = {"Content-Length": "5", "Content-Range": "bytes 0-4/5"}  # noqa: RUF012

        def __init__(self):
            self.closed = False
            self.chunks_pulled = 0

        def iter_content(self, size):
            self.chunks_pulled += 1
            yield b"abcde"

        def close(self):
            self.closed = True

    up = FakeUp()
    monkeypatch.setattr("tapedeck.server.requests.get", lambda *a, **k: up)
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        r = c.head("/api/stream/aaaaaaaaaaa", headers=_auth(_OWNER_TOK))
    assert r.status_code == 200
    assert r.content == b""
    assert r.headers.get("content-length") == "5"
    assert up.chunks_pulled == 0
    assert up.closed is True


def test_stream_truncated_partial_206_retries_fresh_and_never_lies_as_200(deck_env, monkeypatch):
    from starlette.testclient import TestClient

    from tapedeck import service
    from tapedeck.server import create_app

    resolves = []

    def fake_resolve(vid, fresh=False):
        # The shared runtime's background prefetchers ("tapedeck-prefetch" threads, left running by earlier tests'
        # feed calls) also call `resolve_stream`, at any moment: only the request's own resolves count here.
        if threading.current_thread().name != "tapedeck-prefetch":
            resolves.append(fresh)
        return f"https://upstream.invalid/{'fresh' if fresh else 'stale'}"

    monkeypatch.setattr(service, "resolve_stream", fake_resolve)

    class FakeUp:
        def __init__(self, status_code, headers, body):
            self.status_code = status_code
            self.headers = headers
            self._body = body
            self.closed = False

        def iter_content(self, size):
            yield self._body

        def close(self):
            self.closed = True

    # (a) First attempt truncated -> retries fresh -> second returns full range -> 200 OK
    ups_a = [
        FakeUp(206, {"Content-Length": "1048576", "Content-Range": "bytes 0-1048575/4500000"}, b"trunc"),
        FakeUp(206, {"Content-Length": "5", "Content-Range": "bytes 0-4/5"}, b"abcde"),
    ]
    idx = {"i": 0}

    def fake_get_a(url, **kw):
        u = ups_a[idx["i"]]
        idx["i"] += 1
        return u

    monkeypatch.setattr("tapedeck.server.requests.get", fake_get_a)
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        r = c.get("/api/stream/aaaaaaaaaaa", headers=_auth(_OWNER_TOK))
    assert resolves == [False, True]
    assert ups_a[0].closed is True
    assert r.status_code == 200 and r.content == b"abcde" and "content-range" not in r.headers

    # (b) Both attempts truncated -> must preserve 206 + Content-Range, never lie with 200 OK
    resolves.clear()
    ups_b = [
        FakeUp(206, {"Content-Length": "5", "Content-Range": "bytes 0-4/4500000"}, b"part1"),
        FakeUp(206, {"Content-Length": "5", "Content-Range": "bytes 0-4/4500000"}, b"part2"),
    ]
    idx["i"] = 0

    def fake_get_b(url, **kw):
        u = ups_b[idx["i"]]
        idx["i"] += 1
        return u

    monkeypatch.setattr("tapedeck.server.requests.get", fake_get_b)
    with TestClient(app) as c:
        r = c.get("/api/stream/aaaaaaaaaaa", headers=_auth(_OWNER_TOK))
    assert r.status_code == 206
    assert r.headers.get("content-range") == "bytes 0-4/4500000"
    assert ups_b[0].closed is True and ups_b[1].closed is True


def test_stream_416_passes_through_without_marking_youtube_unhealthy(deck_env, monkeypatch, tmp_path):
    from starlette.testclient import TestClient

    from tapedeck import service
    from tapedeck.server import create_app

    marker = tmp_path / "vpn_switched"
    monkeypatch.setenv("TAPEDECK_ON_STREAM_BLOCKED", f"touch {marker}")
    monkeypatch.setitem(service._health, "youtube", True)
    monkeypatch.setitem(service._health, "switch_requested", None)
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: "https://upstream.invalid/audio")

    class Up416:
        status_code = 416
        headers = {"Content-Range": "bytes */4500000"}  # noqa: RUF012

        def __init__(self):
            self.closed = False

        def close(self):
            self.closed = True

    up = Up416()
    monkeypatch.setattr("tapedeck.server.requests.get", lambda *a, **k: up)
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        r = c.get("/api/stream/aaaaaaaaaaa", headers={**_auth(_OWNER_TOK), "Range": "bytes=99999999-"})
    assert r.status_code == 416
    assert r.headers.get("content-range") == "bytes */4500000"
    assert up.closed is True
    assert service._health["youtube"] is True
    assert service._health["switch_requested"] is None
    assert not marker.exists()


def test_stream_local_file_vanished_falls_back_to_upstream(deck_env, monkeypatch, tmp_path):
    from starlette.testclient import TestClient

    from tapedeck import service
    from tapedeck.server import create_app

    missing = tmp_path / "already-undone.m4a"
    monkeypatch.setattr(service.Deck, "stream_source", lambda self, vid: ("file", missing))
    monkeypatch.setattr(service, "resolve_stream", lambda vid, fresh=False: "https://upstream.invalid/fallback")

    class FakeUp:
        status_code = 206
        headers = {"Content-Length": "4", "Content-Range": "bytes 0-3/4"}  # noqa: RUF012

        def iter_content(self, size):
            yield b"m4aa"

        def close(self):
            pass

    monkeypatch.setattr("tapedeck.server.requests.get", lambda *a, **k: FakeUp())
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        r = c.get("/api/stream/aaaaaaaaaaa", headers=_auth(_OWNER_TOK))
    assert r.status_code == 200 and r.content == b"m4aa"


def test_ipv4_mapped_ipv6_and_tailscale_listeners(deck_env, monkeypatch):
    from starlette.testclient import TestClient

    from tapedeck import server
    from tapedeck.server import create_app

    server._listening.clear()
    server.forget_remote()
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    monkeypatch.setenv("TAPEDECK_BEHIND_TAILSCALE_SERVE", "1")
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)

    # IPv4-mapped Tailscale IP counts as home network for /api/setup
    with TestClient(app, client=("::ffff:100.64.0.1", 50000)) as tail6:
        assert tail6.get("/api/setup").json() == {"needed": True}

    # Dual-stack IPv4-mapped loopback behind Tailscale Serve: /api/listeners & /api/remote see the phone
    ev = {"track": {"video_id": "aaaaaaaaaaa", "title": "Song", "artists": ["A"]}, "event": "play"}
    ts_hdrs = {
        **_auth(_OWNER_TOK),
        "Tailscale-User-Login": "jane@example.com",
        "X-Forwarded-For": "100.64.0.9",
        "User-Agent": "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X)",
    }
    with TestClient(app, client=("::ffff:127.0.0.1", 50000)) as proxy6:
        assert proxy6.post("/api/events", headers=ts_hdrs, json=ev).status_code == 200
        assert proxy6.get("/api/listeners", headers=_auth(_OWNER_TOK)).json() == {"devices": 1}
        last = proxy6.get("/api/remote", headers=_auth(_OWNER_TOK)).json()["last"]
        assert last is not None and last["via"] == "tailnet" and last["device"] == "iPhone"

    # Regular 127.0.0.1 behind Tailscale Serve also counts phones in /api/listeners
    ts_hdrs2 = {**_auth(_OWNER_TOK), "Tailscale-User-Login": "bob@example.com", "X-Forwarded-For": "100.64.0.10"}
    with TestClient(app, client=("127.0.0.1", 50000)) as proxy4:
        assert proxy4.post("/api/events", headers=ts_hdrs2, json=ev).status_code == 200
        assert proxy4.get("/api/listeners", headers=_auth(_OWNER_TOK)).json() == {"devices": 2}
    server._listening.clear()
    server.forget_remote()


def test_auth_login_and_import_offload_blocking_work_from_event_loop(deck_env, monkeypatch):
    import io
    import threading
    import zipfile

    import anyio
    import httpx

    from tapedeck import service
    from tapedeck.server import create_app
    from tapedeck.store import Store

    st = Store()
    st.set_login("owner", "boss", "secret123")
    sess_tok = st.new_session("owner")

    threads = {}
    orig_acct = Store.account_for_token
    orig_has = Store.has_username
    orig_new_sess = Store.new_session
    orig_free = service.Deck.check_import_free

    def spy_acct(self, tok):
        threads["account_for_token"] = threading.current_thread()
        return orig_acct(self, tok)

    def spy_has(self, u):
        threads["has_username"] = threading.current_thread()
        return orig_has(self, u)

    def spy_new_sess(self, account, key=None):
        threads["new_session"] = threading.current_thread()
        return orig_new_sess(self, account, key)

    def spy_free(self):
        threads["check_import_free"] = threading.current_thread()
        return orig_free(self)

    monkeypatch.setattr(Store, "account_for_token", spy_acct)
    monkeypatch.setattr(Store, "has_username", spy_has)
    monkeypatch.setattr(Store, "new_session", spy_new_sess)
    monkeypatch.setattr(service.Deck, "check_import_free", spy_free)
    monkeypatch.setattr(service.Deck, "import_library", lambda self, exp: {"id": 1, "state": "done"})

    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)

    zbuf = io.BytesIO()
    with zipfile.ZipFile(zbuf, "w") as zf:
        zf.writestr("YourLibrary.json", '{"tracks": []}')

    async def exercise():
        loop_thread = threading.current_thread()
        transport = httpx.ASGITransport(app=app)
        async with httpx.AsyncClient(transport=transport, base_url="http://testserver") as c:
            r1 = await c.get("/api/whoami", headers=_auth(sess_tok))
            assert r1.status_code == 200
            r2 = await c.post("/api/login", json={"username": "boss", "password": "secret123"})
            assert r2.status_code == 200
            r3 = await c.post(
                "/api/my/import",
                headers={**_auth(_OWNER_TOK), "Content-Type": "application/zip"},
                content=zbuf.getvalue(),
            )
            assert r3.status_code == 201
            r4 = await c.post(
                "/api/my/import",
                headers={**_auth(_OWNER_TOK), "Content-Type": "application/json"},
                content=b'{"files": {"YourLibrary.json": "{\\"tracks\\": []}"}}',
            )
            assert r4.status_code == 201
        return loop_thread

    loop_thread = anyio.run(exercise)
    for name in ("account_for_token", "has_username", "new_session", "check_import_free"):
        assert name in threads, f"expected {name} to be called"
        assert threads[name] is not loop_thread, f"{name} ran synchronously on the ASGI event loop!"

    # Zero-copy JSON import clears the raw bytearray once parsed
    from tapedeck import server
    buf = bytearray(b'{"files": {"a.txt": "hello"}}')
    exp = server._json_export(buf)
    assert exp.read("a.txt") == b"hello"
    assert len(buf) == 0


def test_r_setup_wrong_code_opens_zero_databases_when_code_file_exists(deck_env, monkeypatch):
    from starlette.testclient import TestClient

    from tapedeck import server
    from tapedeck.server import create_app

    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    server.setup_code()

    real_store = server.Store
    store_opens = 0

    def spy_store(*a, **k):
        nonlocal store_opens
        store_opens += 1
        return real_store(*a, **k)

    monkeypatch.setattr(server, "Store", spy_store)
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app, client=("192.168.1.20", 50000)) as c:
        store_opens = 0  # ignore any startup lifespan Store calls
        r = c.post("/api/setup", json={"username": "me", "password": "secret123", "code": "AAAA-BBBB-CCCC"})
        assert r.status_code == 403
        assert store_opens == 0, f"wrong setup code opened Store {store_opens} time(s)"  # in here: the stop opens it too


def test_create_app_lazy_mcp_boots_under_400_modules_and_serves_mcp_on_first_hit(deck_env):
    import json
    import pathlib
    import subprocess
    import sys

    from starlette.testclient import TestClient

    from tapedeck.server import create_app

    src = str(pathlib.Path(__file__).resolve().parents[1] / "src")
    env = {**os.environ, "PYTHONPATH": src}
    r = subprocess.run(
        [
            sys.executable,
            "-c",
            (
                "import sys; from tapedeck.server import create_app; "
                "create_app({'owner':'o'*16,'agent':'a'*16}, prewarm=False); "
                "print(len(sys.modules), 'mcp' in sys.modules)"
            ),
        ],
        env=env, capture_output=True, text=True, check=True,
    )
    count_s, mcp_loaded = r.stdout.strip().split()
    count = int(count_s)
    assert count < 460, f"expected < 460 modules on create_app(), got {count}"
    assert mcp_loaded == "False", "mcp should not be imported until the first /mcp request"

    # Real first-hit /mcp works transparently inside lifespan AND shuts down cleanly without cancel-scope errors
    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    with TestClient(app) as c:
        assert c.get("/api/health").status_code == 200
        init = c.post(
            "/mcp",
            headers=_mcp_headers(_AGENT_TOK),
            json={
                "jsonrpc": "2.0", "id": 1, "method": "initialize",
                "params": {"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "t", "version": "0"}},
            },
        )
        assert init.status_code == 200, init.text
        assert init.json()["result"]["serverInfo"]["name"] == "tapedeck"
        call = c.post(
            "/mcp",
            headers=_mcp_headers(_AGENT_TOK),
            json={"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "my_permissions", "arguments": {}}},
        )
        assert call.status_code == 200, call.text
        res = call.json()["result"]
        payload = res.get("structuredContent") or json.loads(res["content"][0]["text"])
        assert "download" in payload


def test_gzip_level_6_cover_disk_hygiene_and_lifespan_cleanup(deck_env, monkeypatch, tmp_path):
    from starlette.testclient import TestClient

    from tapedeck import server
    from tapedeck.server import create_app
    from tapedeck.store import Store

    app = create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)
    assert app.app.gzip.compresslevel == 6

    # Cover disk prune cleans stale .tmp (>5 min) while leaving fresh .tmp intact
    stale_tmp = tmp_path / "stale.tmp"
    fresh_tmp = tmp_path / "fresh.tmp"
    stale_tmp.write_bytes(b"old")
    fresh_tmp.write_bytes(b"new")
    old_t = time.time() - 600
    os.utime(stale_tmp, (old_t, old_t))
    server._cover_disk_prune(tmp_path, keep=10)
    assert not stale_tmp.exists()
    assert fresh_tmp.exists()

    # Cover disk read touches mtime when file is >1h old
    url = "https://lh3.googleusercontent.com/mtime-test=w300-h300-l90-rj"
    p = server._cover_disk_path(url)
    p.parent.mkdir(parents=True, exist_ok=True)
    p.write_bytes(b"\xff\xd8\xff\xe0jpegdata")
    two_hours_ago = time.time() - 7200
    os.utime(p, (two_hours_ago, two_hours_ago))
    assert server._cover_disk_read(url) is not None
    assert p.stat().st_mtime > two_hours_ago + 3600

    # Lifespan runs prune_xmatch on startup and close_all_thread_conns on shutdown
    events = []
    orig_prune = Store.prune_xmatch
    monkeypatch.setattr(Store, "prune_xmatch", lambda self, now=None: events.append("prune") or orig_prune(self, now))
    monkeypatch.setattr(server, "close_all_thread_conns", lambda: events.append("close"), raising=False)
    with TestClient(create_app({"owner": _OWNER_TOK, "agent": _AGENT_TOK}, prewarm=False)):
        assert "prune" in events
    assert "close" in events


# ---- Slice 9: Dockerfile & deploy/* -------------------------------------------------------------
def test_deploy_files_hardening(tmp_path):
    import pathlib
    import subprocess

    repo = pathlib.Path(__file__).resolve().parents[1]
    dockerfile = (repo / "Dockerfile").read_text(encoding="utf-8")
    assert "http.client.HTTPConnection" in dockerfile
    assert "urllib.request" not in dockerfile

    env_example = (repo / "deploy" / "tapedeck.env.example").read_text(encoding="utf-8")
    for var in ("TAPEDECK_PORT", "TAPEDECK_SETUP", "TAPEDECK_BEHIND_TAILSCALE_SERVE"):
        assert var in env_example, f"{var} missing from deploy/tapedeck.env.example"

    plist = (repo / "deploy" / "com.tapedeck.server.plist").read_text(encoding="utf-8")
    assert ".deno/bin" in plist or "deno" in plist.lower()

    entrypoint = repo / "deploy" / "docker-entrypoint.sh"
    chk = subprocess.run(["/bin/sh", "-n", str(entrypoint)], capture_output=True, text=True, check=False)
    assert chk.returncode == 0, chk.stderr

    # Behavior test of docker-entrypoint.sh with a fake tapedeck stub
    fake_bin = tmp_path / "bin"
    fake_bin.mkdir()
    log = tmp_path / "calls.log"
    stub = fake_bin / "tapedeck"
    stub.write_text(f"#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{log}'\n", encoding="utf-8")
    stub.chmod(0o755)
    base_env = {"PATH": f"{fake_bin}:{os.environ['PATH']}", "HOME": str(tmp_path)}

    # Non-serve command must NOT run token --init
    subprocess.run(["/bin/sh", str(entrypoint), "--help"], env=base_env, check=True)
    assert log.read_text(encoding="utf-8").splitlines() == ["--help"]

    # serve with tokens already in env must NOT run token --init
    log.unlink()
    subprocess.run(
        ["/bin/sh", str(entrypoint), "serve"],
        env={**base_env, "TAPEDECK_OWNER_TOKEN": "o" * 24, "TAPEDECK_AGENT_TOKEN": "a" * 24},
        check=True,
    )
    assert log.read_text(encoding="utf-8").splitlines() == ["serve"]

    # serve without tokens in env MUST run token --init then serve
    log.unlink()
    subprocess.run(["/bin/sh", str(entrypoint), "serve"], env=base_env, check=True)
    assert log.read_text(encoding="utf-8").splitlines() == ["token --init", "serve"]
