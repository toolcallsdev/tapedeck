"""The web UI can be added to a Home Screen: manifest, icons and touch icon load without a login."""
import struct

import pytest
from starlette.testclient import TestClient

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
    for font in ("Geist-Regular.woff2", "Geist-Medium.woff2", "Geist-SemiBold.woff2", "GeistMono-Regular.woff2", "phosphor-fill.woff2"):
        r = client.get("/" + font)
        assert r.status_code == 200, font
        assert r.content[:4] == b"wOF2", font
        assert font in css.text or font in client.get("/icons.css").text, font
    licence = client.get("/Geist-OFL.txt")
    assert licence.status_code == 200 and "SIL Open Font License" in licence.text
    html = client.get("/").text
    assert 'id="dock"' in html
    assert '<meta name="apple-mobile-web-app-status-bar-style" content="black-translucent">' in html


def test_chromebook_pwa_install_button_wired(client):
    """Desktop/ChromeOS web UI exposes a hidden-by-default Install app button driven by beforeinstallprompt."""
    html = client.get("/").text
    assert 'id="install-app"' in html
    assert 'class="side-install" hidden' in html
    assert 'ph-download-simple" aria-hidden="true"' in html
    js = client.get("/app.js").text
    assert "beforeinstallprompt" in js
    assert "appinstalled" in js
    assert "#install-app" in js
    assert "(min-width: 761px)" in js
    css = client.get("/style.css").text
    assert ".side-install" in css

