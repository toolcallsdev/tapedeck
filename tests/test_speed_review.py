"""Review fixes for the speed pass (PR #12)."""
from starlette.testclient import TestClient

from tapedeck import server
from tapedeck.server import create_app


def _yt(name, base=Exception):
    cls = type(name, (base,), {})
    cls.__module__ = "yt_dlp.utils"
    return cls


def test_ytdlp_error_subclasses_still_count_as_upstream_errors():
    download = _yt("DownloadError")
    geo = _yt("GeoRestrictedError", _yt("ExtractorError"))
    assert server._is_ytdlp_error(download())
    assert server._is_ytdlp_error(geo()), "a subclass must still answer 502, not 500"
    assert not server._is_ytdlp_error(ValueError())
    mine = type("DownloadError", (Exception,), {})  # same name, not yt-dlp's
    assert not server._is_ytdlp_error(mine())


def test_app_js_and_css_revalidate_so_an_update_reaches_everyone(deck_env):
    with TestClient(create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"},
                               prewarm=False)) as c:
        for path in ("/app.js", "/style.css"):
            r = c.get(path)
            assert r.status_code == 200
            assert r.headers["cache-control"] == "no-cache", path


def test_cover_disk_cache_keeps_only_the_newest(tmp_path):
    import os
    for i in range(10):
        f = tmp_path / f"c{i}"
        f.write_bytes(b"x")
        os.utime(f, (1000 + i, 1000 + i))
    assert server._cover_disk_prune(tmp_path, keep=4) == 6
    assert sorted(f.name for f in tmp_path.iterdir()) == ["c6", "c7", "c8", "c9"]


def test_the_fixed_decoy_hash_is_a_real_hash_that_matches_nothing_else():
    from tapedeck import store
    assert store.verify_password("timing-equaliser", store._dummy_hash())
    assert not store.verify_password("anything-else", store._dummy_hash())
