"""Listen anywhere: the server notices a phone that came in through Tailscale, and the login limit sees the real client."""
import pytest
import uvicorn
from starlette.testclient import TestClient

from tapedeck import server
from tapedeck.server import create_app

OWNER, AGENT = "owner-token-0123456789", "agent-token-0123456789"
IPHONE = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_0 like Mac OS X) AppleWebKit/605.1.15 Mobile/15E148"


def ts(addr):
    """What Tailscale Serve adds to a request it proxies for a tailnet user."""
    return {"X-Forwarded-For": addr, "Tailscale-User-Login": "jane@example.com"}


def h(tok):
    return {"Authorization": f"Bearer {tok}"}


@pytest.fixture
def make(deck_env, monkeypatch):
    server.forget_remote()
    server._login_fails.clear()
    server._account_fails.clear()
    server._unknown_fails.clear()
    # The Mac app writes this for every server it installs, so Tailscale Serve's forwarded address is used.
    monkeypatch.setenv("TAPEDECK_BEHIND_TAILSCALE_SERVE", "1")
    made = []

    def as_served(app):
        """`app` inside the layers uvicorn puts around it when `tapedeck serve` runs it: they see the headers first."""
        run = {}
        with monkeypatch.context() as m:
            m.setattr(server, "create_app", lambda: app)
            m.setattr(uvicorn, "run", lambda app, **kw: run.update(kw, app=app))
            server.serve(port=0)  # any free one: serve() may look whether it can have the port
        config = uvicorn.Config(**{**run, "log_config": None})
        config.load()
        return config.loaded_app

    def _make(host):
        c = TestClient(as_served(create_app({"owner": OWNER, "agent": AGENT}, prewarm=False)), client=(host, 50000))
        made.append(c.__enter__())
        return made[-1]
    yield _make
    for c in made:
        c.__exit__(None, None, None)
    server.forget_remote()


def test_a_phone_through_tailscale_serve_is_seen(make):
    proxy = make("127.0.0.1")  # tailscale serve proxies to 127.0.0.1
    assert proxy.get("/api/remote", headers=h(OWNER)).json() == {"last": None}
    proxy.get("/", headers={"Tailscale-User-Login": "jane@example.com", "User-Agent": IPHONE})  # not signed in yet
    assert proxy.get("/api/remote", headers=h(OWNER)).json() == {"last": None}
    proxy.get("/api/whoami", headers={**h(OWNER), **ts("100.64.0.7"), "User-Agent": IPHONE})
    last = proxy.get("/api/remote", headers=h(OWNER)).json()["last"]
    assert last["via"] == "tailnet" and last["device"] == "iPhone" and last["at"] > 0


def test_a_visit_from_the_iphone_app_is_an_iphones(make):
    proxy = make("127.0.0.1")
    proxy.get("/api/feed", headers={**h(OWNER), "Tailscale-User-Login": "jane@example.com",
                                    "User-Agent": "Tapedeck/1 CFNetwork/3860.700.1 Darwin/25.6.0"})
    assert proxy.get("/api/remote", headers=h(OWNER)).json()["last"]["device"] == "iPhone"


def test_funnel_visits_are_marked_internet(make):
    proxy = make("127.0.0.1")
    android = {"X-Forwarded-For": "203.0.113.9", "Tailscale-Funnel-Request": "?1", "User-Agent": "Mozilla/5.0 (Linux; Android 15) Mobile"}
    proxy.get("/", headers=android)  # an internet scanner on the public address
    proxy.get("/api/feed", headers=android)  # no token: 401
    assert proxy.get("/api/remote", headers=h(OWNER)).json() == {"last": None}
    proxy.get("/api/whoami", headers={**h(OWNER), **android})
    last = proxy.get("/api/remote", headers=h(OWNER)).json()["last"]
    assert last["via"] == "internet" and last["device"] == "Android phone"


def test_health_checks_and_spoofed_lan_headers_do_not_count(make):
    proxy, lan = make("127.0.0.1"), make("192.168.1.50")
    proxy.get("/api/health", headers={"Tailscale-User-Login": "me@example.com"})  # the Mac's own self-check
    lan.get("/api/whoami", headers={**h(OWNER), "Tailscale-User-Login": "me@example.com"})  # a LAN client can't fake a phone
    assert proxy.get("/api/remote", headers=h(OWNER)).json() == {"last": None}


def test_remote_is_owner_only(make):
    from tapedeck.store import Store
    c = make("127.0.0.1")
    assert c.get("/api/remote").status_code == 401
    assert c.get("/api/remote", headers=h(AGENT)).status_code == 403
    sara = Store().add_account("sara")  # a family member's account is "owner" scope too, but not the Mac's owner
    assert c.get("/api/remote", headers=h(sara)).status_code == 403


def test_login_failure_table_stays_bounded(make, monkeypatch):
    monkeypatch.setattr(server, "LOGIN_TABLE_MAX", 50)
    import time
    recent = time.time()  # all still inside the window: pruning quiet ones alone would keep every one
    server._login_fails.update({f"10.0.{i // 250}.{i % 250}": [recent] for i in range(200)})
    c = make("127.0.0.1")
    c.post("/api/login", json={"username": "x", "password": "y"}, headers=ts("100.64.0.1"))
    assert len(server._login_fails) <= 50
    assert "100.64.0.1" in server._login_fails, "the address just seen is kept; the least recent go"


def test_login_limit_keys_on_the_forwarded_client_behind_the_proxy(make):
    proxy = make("127.0.0.1")
    bad = {"username": "nobody", "password": "wrong"}
    for _ in range(server.LOGIN_MAX_FAILS):
        assert proxy.post("/api/login", json=bad, headers=ts("100.64.0.9")).status_code == 401
    assert proxy.post("/api/login", json=bad, headers=ts("100.64.0.9")).status_code == 429
    # Someone else behind the same proxy is not locked out by that one client.
    assert proxy.post("/api/login", json=bad, headers=ts("100.64.0.10")).status_code == 401
    # Without Tailscale's marker, a made-up header on loopback is ignored (keyed on 127.0.0.1, not 5.6.7.8).
    local = make("127.0.0.1")
    server._login_fails.clear()
    bad2 = {"username": "nobody2", "password": "wrong"}  # a fresh name: the per-name limit is tested on its own
    for _ in range(server.LOGIN_MAX_FAILS):
        local.post("/api/login", json=bad2, headers={"X-Forwarded-For": "1.2.3.4"})
    assert local.post("/api/login", json=bad2, headers={"X-Forwarded-For": "5.6.7.8"}).status_code == 429
    # A LAN client can't dodge its own limit with a made-up header.
    lan = make("192.168.1.50")
    bad3 = {"username": "nobody3", "password": "wrong"}
    for _ in range(server.LOGIN_MAX_FAILS):
        lan.post("/api/login", json=bad3, headers={"X-Forwarded-For": "1.2.3.4"})
    assert lan.post("/api/login", json=bad3, headers={"X-Forwarded-For": "5.6.7.8"}).status_code == 429


def test_forwarded_address_is_ignored_unless_the_server_is_behind_tailscale_serve(make, monkeypatch):
    """Any local process or same-host proxy can send Tailscale's headers; only a server set up behind Serve trusts them."""
    monkeypatch.delenv("TAPEDECK_BEHIND_TAILSCALE_SERVE")
    local = make("127.0.0.1")
    bad = {"username": "nobody", "password": "wrong"}
    for i in range(server.LOGIN_MAX_FAILS):  # a fresh made-up address on every attempt
        assert local.post("/api/login", json=bad, headers=ts(f"100.64.1.{i}")).status_code == 401
    assert local.post("/api/login", json=bad, headers=ts("100.64.2.1")).status_code == 429
    assert set(server._login_fails) == {"127.0.0.1"}, "counted on the real peer, not the spoofed addresses"
    monkeypatch.setenv("TAPEDECK_BEHIND_TAILSCALE_SERVE", "1")
    server._login_fails.clear()
    local.post("/api/login", json={"username": "other", "password": "wrong"}, headers=ts("100.64.3.3"))
    assert set(server._login_fails) == {"100.64.3.3"}


def test_per_account_limit_trips_whatever_the_address(make):
    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    bad = {"username": "Boss", "password": "wrong"}
    for i in range(server.ACCOUNT_MAX_FAILS):  # every guess from a different LAN device
        assert make(f"192.168.1.{100 + i}").post("/api/login", json=bad).status_code == 401
    fresh = make("192.168.1.200")
    r = fresh.post("/api/login", json={"username": "boss", "password": "secret123"})
    assert r.status_code == 429 and "this username" in r.json()["error"]  # even the right password waits
    assert fresh.post("/api/login", json={"username": "someone", "password": "x"}).status_code == 401  # others unaffected


def test_a_correct_login_after_the_window_works(make, monkeypatch):
    import time as _time

    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    c = make("192.168.1.60")
    for i in range(server.ACCOUNT_MAX_FAILS):
        make(f"192.168.1.{70 + i}").post("/api/login", json={"username": "boss", "password": "wrong"})
    assert c.post("/api/login", json={"username": "boss", "password": "secret123"}).status_code == 429
    later = _time.time() + server.ACCOUNT_WINDOW + 1
    monkeypatch.setattr(server.time, "time", lambda: later)
    assert c.post("/api/login", json={"username": "boss", "password": "secret123"}).status_code == 200


def test_funnel_visitors_cannot_claim_first_run_setup(make, monkeypatch):
    """Funnel delivers internet visitors from 127.0.0.1; they must not count as the home network."""
    monkeypatch.setenv("TAPEDECK_SETUP", "open")
    proxy = make("127.0.0.1")
    funnel = {"Tailscale-Funnel-Request": "?1"}
    assert proxy.get("/api/setup", headers=funnel).json() == {"needed": False}
    assert proxy.post("/api/setup", json={"username": "me", "password": "secret123"}, headers=funnel).status_code == 403
    assert proxy.get("/api/setup").json() == {"needed": True}, "the Mac itself still can"


def test_ipv6_clients_share_their_64_for_the_login_limit(make):
    proxy = make("127.0.0.1")
    bad = {"username": "nobody", "password": "wrong"}
    for i in range(server.LOGIN_MAX_FAILS):
        proxy.post("/api/login", json=bad, headers=ts(f"2001:db8:1:2::{i + 1:x}"))
    # A new address in the same /64 is still limited; another /64 is not.
    assert proxy.post("/api/login", json=bad, headers=ts("2001:db8:1:2::ffff")).status_code == 429
    assert proxy.post("/api/login", json=bad, headers=ts("2001:db8:1:3::1")).status_code == 401


def test_made_up_usernames_cannot_push_a_real_one_out_of_the_limit(make, monkeypatch):
    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    monkeypatch.setattr(server, "LOGIN_TABLE_MAX", 5)
    for i in range(server.ACCOUNT_MAX_FAILS):
        make(f"192.168.2.{i}").post("/api/login", json={"username": "boss", "password": "wrong"})
    for i in range(30):  # a flood of names that don't exist, each from its own address
        make(f"192.168.3.{i}").post("/api/login", json={"username": f"junk{i}", "password": "x"})
    assert set(server._account_fails) == {"boss"}
    r = make("192.168.4.1").post("/api/login", json={"username": "boss", "password": "secret123"})
    assert r.status_code == 429, "the real username is still limited"


def test_a_made_up_username_is_limited_the_same_way(make):
    """Otherwise the first 429 would tell a guesser which usernames exist."""
    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    replies = {}
    for name in ("boss", "nobody-here"):
        for i in range(server.ACCOUNT_MAX_FAILS):
            assert make(f"192.168.5.{i}").post("/api/login", json={"username": name, "password": "x"}).status_code == 401
        r = make("192.168.6.1").post("/api/login", json={"username": name, "password": "x"})
        replies[name] = (r.status_code, r.json())
    assert replies["boss"] == replies["nobody-here"] and replies["boss"][0] == 429


def test_funnel_visitors_are_counted_by_their_own_address(make):
    proxy = make("127.0.0.1")
    funnel = lambda addr: {"X-Forwarded-For": addr, "Tailscale-Funnel-Request": "?1"}
    bad = {"username": "nobody", "password": "wrong"}
    proxy.post("/api/login", json=bad, headers=funnel("203.0.113.9"))
    assert "203.0.113.9" in server._login_fails and "127.0.0.1" not in server._login_fails


def test_a_correct_login_gives_back_its_slot_in_both_limits(make, monkeypatch):
    from tapedeck.store import Store
    Store().set_login("owner", "boss", "secret123")
    monkeypatch.setenv("TAPEDECK_BEHIND_TAILSCALE_SERVE", "yes")  # any plain "on" value works
    c = make("192.168.7.1")
    assert c.post("/api/login", json={"username": "boss", "password": "secret123"}).status_code == 200
    assert server._login_fails.get("192.168.7.1") == [] and server._account_fails.get("boss") == []
