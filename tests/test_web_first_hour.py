"""Web app first-hour helpers, run in node: YouTube Music playlist links, the saved volume, and the "/" key.
Each function is taken from app.js as written (no build step) and called with small stand-ins for the page."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

APP = Path(__file__).parents[1] / "src/tapedeck/web/app.js"
NODE = shutil.which("node")
pytestmark = pytest.mark.skipif(not NODE, reason="node is not installed")


def fn(name: str) -> str:
    """The source of top-level `function name(...) {...}` in app.js (it ends at the first line that is just `}`)."""
    src = APP.read_text()
    m = re.search(rf"^function {name}\(.*?^}}$", src, re.MULTILINE | re.DOTALL)
    assert m, f"app.js has no function {name}"
    return m.group(0)


def run(js: str):
    out = subprocess.run([NODE, "-e", js], capture_output=True, text=True, timeout=20, check=False)
    assert out.returncode == 0, out.stderr
    return json.loads(out.stdout)


def test_youtube_music_playlist_links_are_recognised():
    got = run(fn("ytPlaylistId") + """
    console.log(JSON.stringify([
      "https://music.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
      "  https://music.youtube.com/playlist?list=RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs  ",
      "https://www.youtube.com/playlist?list=OLAK5uy_abc-DEF_123",
      "https://youtu.be/playlist?list=PLabcdefghijkl",
      "https://music.youtube.com/watch?v=abcdefghijk&list=RDAMVMabcdefghijk",
      "https://www.youtube.com/playlist?list=WL",
      "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
      "https://evil.example/playlist?list=PLabc",
      "https://music.youtube.com.evil.example/playlist?list=PLabc",
      "https://music.youtube.com/playlist?list=bad%20id",
      "javascript:alert(1)//youtube.com?list=PLabc",
      "daft punk",
    ].map(ytPlaylistId)));
    """)
    assert got == ["PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG", "RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs",
                   "OLAK5uy_abc-DEF_123", "PLabcdefghijkl", None, None, None, None, None, None, None, None]


def test_search_opens_a_pasted_youtube_music_playlist():
    src = APP.read_text()
    desktop = src[src.index("function vSearch()"):src.index("async function vLibrary()")]
    phone = src[src.index("async function pResults("):]
    for body in (desktop, phone):
        assert "ytPlaylistId(q)" in body and "#/playlist/${list}" in body


def test_saved_volume_shows_on_both_sliders_even_at_full():
    got = run(fn("initVolume") + """
    const cases = ["1", "0.3", null, "abc", "2"].map((saved) => {
      const el = { volume: 1 }, a = { value: 90 }, b = { value: 90 };
      initVolume(saved, el, [a, b]);
      return [el.volume, a.value, b.value];
    });
    console.log(JSON.stringify(cases));
    """)
    assert got == [[1, 100, 100], [0.3, 30, 30], [0.5, 50, 50], [0.5, 50, 50], [0.5, 50, 50]]


def test_slash_focuses_search_when_it_is_open_and_does_nothing_signed_out():
    got = run("""
    let TOKEN = "t", focused = 0;
    const location = { hash: "#/search" };
    const field = { focus: () => { focused += 1; } };
    const view = { querySelector: () => field };
    const PHONE = () => false, $ = () => field;
    """ + fn("slashToSearch") + """
    const out = [];
    out.push([slashToSearch(), location.hash, focused]);      // on Search: focus, stay
    location.hash = "#/discover";
    out.push([slashToSearch(), location.hash, focused]);      // elsewhere: go to Search
    TOKEN = ""; location.hash = "#/discover";
    out.push([slashToSearch(), location.hash, focused]);      // signed out: nothing
    console.log(JSON.stringify(out));
    """)
    assert got == [[True, "#/search", 1], [True, "#/search", 1], [False, "#/discover", 1]]
