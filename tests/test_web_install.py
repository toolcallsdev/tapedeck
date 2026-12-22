"""The web UI can be added to a Home Screen: manifest, icons and touch icon load without a login."""
import json
import shutil
import struct
import subprocess

import pytest
from starlette.testclient import TestClient

from tapedeck import http_pool, server
from tapedeck.server import create_app


@pytest.fixture
def client(deck_env):
    app = create_app({"owner": "owner-token-0123456789", "agent": "agent-token-0123456789"}, prewarm=False)
    with TestClient(app) as c:
        yield c


def png_size(body: bytes) -> tuple[int, int]:
    assert body[:8] == b"\x89PNG\r\n\x1a\n"
    return struct.unpack(">II", body[16:24])


def test_manifest_is_public_and_installable(client):
    r = client.get("/manifest.webmanifest")
    assert r.status_code == 200
    assert r.headers["content-type"].startswith("application/manifest+json")
    m = r.json()
    assert m["display"] == "standalone"
    assert m["start_url"].startswith("/")
    assert m["name"] and m["short_name"]
    sizes = {i["sizes"] for i in m["icons"]}
    assert {"192x192", "512x512"} <= sizes
    assert any(i.get("purpose") == "maskable" for i in m["icons"])
    for icon in m["icons"]:
        got = client.get("/" + icon["src"])
        assert got.status_code == 200, icon["src"]
        assert got.headers["content-type"] == "image/png"
        w, h = png_size(got.content)
        assert f"{w}x{h}" == icon["sizes"], icon["src"]


def test_index_links_manifest_and_touch_icon(client):
    html = client.get("/").text
    assert '<link rel="manifest" href="manifest.webmanifest">' in html
    assert '<link rel="apple-touch-icon" href="apple-touch-icon.png">' in html
    assert '<meta name="apple-mobile-web-app-capable" content="yes">' in html
    touch = client.get("/apple-touch-icon.png")
    assert touch.status_code == 200
    assert png_size(touch.content) == (180, 180)


def test_phone_layout_assets_are_public(client):
    """The phone layout's fonts, licence and stylesheet load without a login, like the rest of the web UI."""
    css = client.get("/style.css")
    assert css.status_code == 200
    assert "@media (max-width: 760px)" in css.text
    for font in ("Geist-Regular.woff2", "Geist-Medium.woff2", "Geist-SemiBold.woff2", "Geist-Bold.woff2", "Geist-Black.woff2", "GeistMono-Regular.woff2",
                 "Archivo-ExpandedBlack.woff2", "phosphor.woff2", "phosphor-fill.woff2"):
        r = client.get("/" + font)
        assert r.status_code == 200, font
        assert r.content[:4] == b"wOF2", font
        assert font in css.text or font in client.get("/icons.css").text, font
    for name in ("/Geist-OFL.txt", "/Archivo-OFL.txt"):
        licence = client.get(name)
        assert licence.status_code == 200 and "SIL OPEN FONT LICENSE" in licence.text.upper()
    html = client.get("/").text
    assert 'id="dock"' in html
    assert '<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">' in html


def test_chromebook_pwa_install_button_wired(client):
    """Desktop/ChromeOS web UI exposes a hidden-by-default Install app button driven by beforeinstallprompt."""
    html = client.get("/").text
    assert 'id="install-app"' in html
    assert 'class="install" hidden' in html
    assert 'ph-download-simple" aria-hidden="true"' in html
    js = client.get("/app.js").text
    assert "beforeinstallprompt" in js
    assert "appinstalled" in js
    assert "#install-app" in js
    css = client.get("/style.css").text
    assert ".install" in css


# Runs the real install-button code from app.js in Node with a stand-in window, button and install event.
INSTALL_HARNESS = r"""
// app.js comes in on stdin: Linux limits one command-line argument to 128 KB.
const src = require("fs").readFileSync(0, "utf8");
const start = src.indexOf("// Chrome/ChromeOS PWA install button");
const end = src.indexOf("if (TOKEN) {", start);
if (start < 0 || end < 0) throw new Error("install block not found");
const block = src.slice(start, end);
async function run(phone) {
  const handlers = {};
  const btn = { hidden: true, listeners: {}, addEventListener(t, f) { this.listeners[t] = f; }, focus() { document.activeElement = btn; } };
  const view = { focus() { document.activeElement = view; } };
  const document = { activeElement: null };
  const window = { addEventListener(t, f) { handlers[t] = f; } };
  const $ = (q) => (q === "#install-app" ? btn : null);
  const PHONE = () => phone;
  new Function("window", "document", "$", "PHONE", "view", block)(window, document, $, PHONE, view);
  let prevented = false, prompted = false;
  const ev = { preventDefault() { prevented = true; }, prompt: async () => { prompted = true; }, userChoice: Promise.resolve({ outcome: "accepted" }) };
  handlers.beforeinstallprompt(ev);
  const shown = !btn.hidden;
  btn.focus();
  if (btn.listeners.click) await btn.listeners.click();
  return { prevented, shown, prompted, hiddenAfter: btn.hidden, focusOnView: document.activeElement === view };
}
(async () => { console.log(JSON.stringify({ desktop: await run(false), phone: await run(true) })); })();
"""


def test_install_button_behaviour_in_node(client):
    """Desktop: the install event is held, the button shows, a click prompts and hides it, focus moves to the page.
    Phone width: the event is left to Chrome's own banner and the button stays hidden."""
    node = shutil.which("node")
    if not node:
        pytest.skip("node not installed")
    js = client.get("/app.js").text
    assert subprocess.run([node, "--check", "-"], check=False, input=js, text=True, capture_output=True).returncode == 0
    out = subprocess.run([node, "-e", INSTALL_HARNESS], input=js, text=True, capture_output=True, check=True, timeout=30)
    got = json.loads(out.stdout)
    assert got["desktop"] == {"prevented": True, "shown": True, "prompted": True, "hiddenAfter": True, "focusOnView": True}
    assert got["phone"]["prevented"] is False and got["phone"]["shown"] is False and got["phone"]["prompted"] is False



def test_only_a_chromebook_asks_for_a_newer_version(client, monkeypatch):
    asked, latest = [], {"version": "99.0.0"}

    def release(session, url, **kw):
        asked.append(url)
        return type("R", (), {"raise_for_status": lambda self: None, "json": lambda self: latest})()

    def newer():
        monkeypatch.setattr(server, "_release", http_pool.TTLCache(1))
        r = client.get("/api/update", headers={"Authorization": "Bearer owner-token-0123456789"})
        assert r.status_code == 200
        return r.json()["version"]

    monkeypatch.setattr(http_pool, "fetch_limited", release)
    assert client.get("/api/update", headers={"Authorization": "Bearer agent-token-0123456789"}).status_code == 403
    monkeypatch.delenv("TAPEDECK_INSTALL", raising=False)
    assert newer() is None and asked == []
    monkeypatch.setenv("TAPEDECK_INSTALL", "chromebook")
    assert newer() == "99.0.0"
    for old in (server.__version__, "0.0.9", "soon", None):
        latest["version"] = old
        assert newer() is None, old
