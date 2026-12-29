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


def test_youtube_music_links_are_recognised():
    got = run(fn("ytLink") + """
    console.log(JSON.stringify([
      "https://music.youtube.com/playlist?list=PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG",
      "  https://music.youtube.com/playlist?list=RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs  ",
      "https://www.youtube.com/playlist?list=OLAK5uy_abc-DEF_123",
      "https://youtu.be/playlist?list=PLabcdefghijkl",
      "https://music.youtube.com/browse/VLPLabcdefghijkl",
      "https://music.youtube.com/browse/MPREb_4GqZ7abcdef?si=x",
      "https://music.youtube.com/channel/UCabcdefghijklmnopqrstuv",
      "https://music.youtube.com/watch?v=abcdefghijk&list=RDAMVMabcdefghijk",
      "Https://youtu.be/abcdefghijk?si=x",
      "https://music.youtube.com/",
      "https://music.youtube.com/watch?v=abc",
      "https://music.youtube.com/browse/FEmusic_home",
      "https://www.youtube.com/playlist?list=WL",
      "https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M",
      "https://evil.example/playlist?list=PLabcdefghijkl",
      "https://evil.example/?https://music.youtube.com/playlist?list=PLabcdefghijkl",
      "https://music.youtube.com.evil.example/playlist?list=PLabcdefghijkl",
      "https://music.youtube.com/playlist?list=bad%20id",
      "javascript:alert(1)//youtube.com?list=PLabcdefghijkl",
      "daft punk",
    ].map(ytLink)));
    """)
    assert got[:9] == [["playlist", "PLx0sYbCqOb8TBPRdmBHs5Iftvv9TPboYG"], ["playlist", "RDCLAK5uy_kmPRjHDECIcuVwnKsx2Ng7fyNgFKWNJFs"],
                       ["playlist", "OLAK5uy_abc-DEF_123"], ["playlist", "PLabcdefghijkl"], ["playlist", "PLabcdefghijkl"],
                       ["album", "MPREb_4GqZ7abcdef"], ["artist", "UCabcdefghijklmnopqrstuv"], ["song", "abcdefghijk"], ["song", "abcdefghijk"]]
    assert got[9:] == [None] * 11


def test_youtube_links_without_https_are_recognised():
    got = run(fn("ytLink") + """
    console.log(JSON.stringify([
      "music.youtube.com/playlist?list=PLabcdefghijkl", "Listen: YouTube.com/playlist?list=PLabcdefghijkl", "youtu.be/abcdefghijk",
      "notyoutube.com/playlist?list=PLabcdefghijkl", "evil.example/youtube.com/playlist?list=PLabcdefghijkl", "youtube.com", "why youtube.com is down",
    ].map(ytLink)));
    """)
    assert got == [["playlist", "PLabcdefghijkl"], ["playlist", "PLabcdefghijkl"], ["song", "abcdefghijk"], None, None, None, None]


def test_a_pause_after_a_space_keeps_the_space_in_the_search_field():
    src = APP.read_text()
    typed = re.search(r'^field\.addEventListener\("input".*?^}\);$', src, re.MULTILINE | re.DOTALL).group(0)
    got = run("""
    const field = { value: "", blur() {}, addEventListener(name, listener) { this.typed = listener; } };
    globalThis.document = { activeElement: field };  // the caret stays in the field
    globalThis.location = { hash: "#/search" };
    const routeName = () => "search", qClear = {}, qKeys = {}, searchBar = { classList: { toggle() {} } }, rememberSearch = () => {};
    const S = { q: "" }, searched = [], runSearch = () => searched.push(S.q);
    let typing = null;
    """ + fn("showField") + "\n" + fn("searchFor") + "\n" + typed + """
    (async () => {
      for (const piece of ["the ", "dark ", "side"]) {
        for (const key of piece) { field.value += key; field.typed(); }
        await new Promise((r) => setTimeout(r, 300));
      }
      console.log(JSON.stringify([field.value, searched]));
    })();
    """)
    assert got == ["the dark side", ["the", "the dark", "the dark side"]]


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


def test_slash_goes_to_the_search_field_and_does_nothing_signed_out():
    got = run("""
    let TOKEN = "t", focused = 0;
    const HELD = [], focusSearch = () => { focused += 1; };
    """ + fn("slashToSearch") + """
    const out = [];
    out.push([slashToSearch(), focused]);
    HELD.push("the full-screen player");
    out.push([slashToSearch(), focused]);      // something lies over the page: nothing
    HELD.pop();
    TOKEN = "";
    out.push([slashToSearch(), focused]);      // signed out: nothing
    console.log(JSON.stringify(out));
    """)
    assert got == [[True, 1], [False, 1], [False, 1]]
