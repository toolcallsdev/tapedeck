"""The HTTP side of the Backrooms seam, against answers recorded from its real routes (tests/backrooms_wire.json, written
by `RECORD_WIRE=… vitest run tests/tapedeck-social.test.ts` on the Backrooms branch feat/tapedeck-social)."""
import http.server
import json
import threading
from pathlib import Path

import pytest

from tapedeck.service import Conflict
from tapedeck.social.wire import (
    Gone,
    HttpWire,
    NoAnswer,
    NotLinked,
    Unsupported,
    song_in,
    song_out,
)
from tapedeck.store import Store

RECORDED = json.loads((Path(__file__).parent / "backrooms_wire.json").read_text())
TOKEN = "br_app_00000000-0000-0000-0000-000000000000." + "a" * 43


@pytest.fixture
def room(deck_env):
    """A tiny server that answers with `room.answer` and remembers what it was asked."""
    class Handler(http.server.BaseHTTPRequestHandler):
        def do(self):
            size = int(self.headers.get("content-length") or 0)
            body = json.loads(self.rfile.read(size)) if size else None
            server.asked.append((self.command, self.path, self.headers["authorization"], body))
            code, data = server.answer
            raw = data if isinstance(data, bytes) else json.dumps(data).encode()
            self.send_response(code)
            self.send_header("content-length", str(len(raw)))
            self.end_headers()
            self.wfile.write(raw)
        do_GET = do_POST = do_PUT = do_DELETE = do

        def log_message(self, *a):
            pass
    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    server.asked, server.answer = [], (200, {})
    threading.Thread(target=server.serve_forever, daemon=True).start()
    Store().set_backrooms({"base": f"http://127.0.0.1:{server.server_port}", "token": TOKEN, "username": "alice", "paused": False})
    yield server
    server.shutdown()
    server.server_close()


def asked(room):
    method, path, auth, body = room.asked[-1]
    assert auth == f"Bearer {TOKEN}" and TOKEN not in path
    return method, path, body


def test_every_call_asks_the_route_and_reads_its_real_answer(room):
    wire = HttpWire()
    cases = (
        ("friends", (), "friends", ("GET", "/api/integrations/friends", None), None),
        ("ticket", ("bob", "s1"), "ticket", ("POST", "/api/integrations/ticket", {"hostUsername": "bob", "sessionId": "s1"}), None),
        ("put_share", ("td-1", "Mix", [], ["bob"]), "putShare",
         ("PUT", "/api/integrations/shares", {"ref": "td-1", "title": "Mix", "songs": [], "friends": ["bob"]}), None),
        ("shares", (), "shares", ("GET", "/api/integrations/shares", None), "shares"),
        ("share", ("abc",), "share", ("GET", "/api/integrations/shares/abc", None), None),
        ("open_jam", ({"rev": 1},), "openJam", ("POST", "/api/integrations/jams", {"state": {"rev": 1}}), None),
        ("open_jam", ({"rev": 1}, "K7QMZ2XH4PNA"), "openJam", ("POST", "/api/integrations/jams", {"state": {"rev": 1}, "code": "K7QMZ2XH4PNA"}), None),
        ("sync_jam", ("abc", None, 4), "syncJam", ("PUT", "/api/integrations/jams/abc", {"state": None, "after": 4}), None),
        ("read_jam", ("abc", 3), "readJam", ("GET", "/api/integrations/jams/abc?rev=3", None), None),
    )
    for name, args, recorded, wanted, inside in cases:
        room.answer = (200, RECORDED[recorded])
        got = getattr(wire, name)(*args)
        assert got == (RECORDED[recorded][inside] if inside else RECORDED[recorded]), name
        assert asked(room) == wanted
    room.answer = (200, {"ok": True})
    wire.drop_share("td-1")
    assert asked(room) == ("DELETE", "/api/integrations/shares?ref=td-1", None)
    wire.send_jam("abc", {"type": "next", "item": None})
    assert asked(room) == ("POST", "/api/integrations/jams/abc", {"action": {"type": "next"}}), "an empty field is left out"
    wire.close_jam("abc")
    assert asked(room) == ("DELETE", "/api/integrations/jams/abc", None)


def test_what_each_refusal_means(room):
    wire = HttpWire()
    for code, data, wanted in ((404, {"error": "not_found"}, Unsupported), (405, b"", Unsupported), (410, {"error": "gone"}, Gone),
                               (403, {"error": "forbidden"}, PermissionError),
                               (409, {"error": "too_many_shares"}, Conflict), (429, {}, NoAnswer), (500, b"<html>", NoAnswer), (200, b"<html>", NoAnswer)):
        room.answer = (code, data)
        with pytest.raises(wanted):
            wire.friends()
    assert wire.username == "alice"
    room.answer = (401, {"error": "unauthorized"})
    with pytest.raises(NotLinked):
        wire.friends()
    assert wire.username is None, "a dead token is no link"
    with pytest.raises(NotLinked):
        wire.friends()


def test_a_code_never_reaches_another_address(room):
    for code in ("../activity", "x?rev=1", "a/b", ""):
        for ask in (lambda: HttpWire().share(code), lambda: HttpWire().read_jam(code, -1), lambda: HttpWire().send_jam(code, {})):  # noqa: B023
            with pytest.raises(Gone):
                ask()
    assert room.asked == []


def test_songs_fit_what_the_backrooms_takes():
    messy = {"video_id": "a" * 11, "title": f" Night{chr(0x202E)}\nTrain " + "x" * 400, "artists": ["Oscar", "", "\u0000"], "album": "\n", "duration": 212.7}
    out = song_out(messy)
    assert out["title"].startswith("NightTrain x") and len(out["title"]) == 180
    assert (out["artists"], out["album"], out["durationMs"]) == (["Oscar"], None, 212700)
    assert song_out({**messy, "title": "\n"})["title"] == "Unknown"
    assert song_in(RECORDED["share"]["songs"][0])["duration"] == 212


def test_a_late_refusal_never_wipes_a_newer_link(room):
    """The Mac pairs again while a question with the old token is on its way: the 401 is about the old one."""
    new = {**Store().backrooms(), "token": TOKEN[:-1] + "b"}
    room.answer = (401, {})
    real = Store.backrooms
    asked_with_old = [Store().backrooms()]
    Store().set_backrooms(new)
    Store.backrooms = lambda self: asked_with_old.pop() if asked_with_old else real(self)
    try:
        with pytest.raises(NotLinked):
            HttpWire().friends()
    finally:
        Store.backrooms = real
    assert Store().backrooms() == new
