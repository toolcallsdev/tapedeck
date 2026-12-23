"""The web Bring your library page's upload code, run in Node with a stub fetch (no browser needed)."""
import json
import re
import shutil
import subprocess
from pathlib import Path

import pytest

APP = Path(__file__).resolve().parent.parent / "src" / "tapedeck" / "web" / "app.js"
pytestmark = pytest.mark.skipif(not shutil.which("node"), reason="needs node")


def _run(script: str) -> dict:
    """Evaluate the upload helpers of app.js (from the Bring your library section to importProgress) with `script`."""
    src = APP.read_text()
    start = src.index("// ---------- Bring your library")
    end = src.index("function importProgress")
    prelude = """
      let TOKEN = "t"; const sent = []; const reads = [];
      const signOut = () => {};
      globalThis.fetch = async (url, opts) => { sent.push(opts); return { status: 201, ok: true, json: async () => ({ id: 1 }) }; };
      const file = (path, bytes) => ({ name: path.split("/").pop(), webkitRelativePath: path, size: bytes.length,
        text: async () => { reads.push(path); return new TextDecoder().decode(bytes); },
        arrayBuffer: async () => { reads.push(path); return bytes.buffer; } });
      const big = (path, size) => ({ name: path.split("/").pop(), webkitRelativePath: path, size,
        text: async () => { reads.push(path); return ""; }, arrayBuffer: async () => { reads.push(path); return new ArrayBuffer(0); } });
    """
    code = prelude + src[start:end] + f"\n(async () => {{ const out = await (async () => {{ {script} }})(); " \
                                       "console.log(JSON.stringify({ out, sent: sent.map((o) => o.body && typeof o.body === 'string' ? JSON.parse(o.body) : null), reads })); })()" \
                                       ".catch((e) => console.log(JSON.stringify({ error: e.message, reads })));"
    r = subprocess.run(["node", "-e", code], capture_output=True, text=True, timeout=30, check=False)
    assert r.returncode == 0, r.stderr
    return json.loads(r.stdout.strip().splitlines()[-1])


def test_a_utf16_text_export_is_sent_byte_exact():
    got = _run("""
      const bytes = new Uint8Array([0xff, 0xfe, 0x4e, 0x00, 0x61, 0x00]);  // "Na" in UTF-16LE with its mark
      return (await sendExport([file("Road trip.txt", bytes), file("x/Playlist1.json", new TextEncoder().encode("{}"))])).skipped;
    """)
    body = got["sent"][0]
    assert body["raw"] == {"Road trip.txt": "//5OAGEA"}, "base64 of the exact bytes"
    assert body["files"] == {"x/Playlist1.json": "{}"}


def test_too_large_files_are_reported_and_a_huge_folder_is_refused_before_reading():
    got = _run("""
      return (await sendExport([big("a/YourLibrary.json", 60 * 1024 * 1024), file("a/Playlist1.json", new TextEncoder().encode("{}"))])).skipped;
    """)
    assert got["out"] == ["a/YourLibrary.json"]
    got = _run("""
      const many = Array.from({ length: 5 }, (_, i) => big(`a/Playlist${i}.json`, 40 * 1024 * 1024));
      return await sendExport(many);
    """)
    assert "too large" in got["error"] and got["reads"] == [], "refused from sizes alone, nothing read"


@pytest.mark.parametrize("path", ["Library.xml", "Takeout/takeout-001.zip"])
def test_when_all_there_is_is_too_large_it_says_so_and_what_to_send(path):
    got = _run(f'return await sendExport([big("{path}", 60 * 1024 * 1024), big("Takeout/cover.jpg", 1000)]);')
    assert "too large" in got["error"] and path in got["error"] and "zip" in got["error"] and got["reads"] == [], got["error"]
    got = _run('return await sendExport([big("Takeout/cover.jpg", 60 * 1024 * 1024)]);')
    assert "No library files" in got["error"]


def test_the_file_picker_offers_text_exports():
    picker = re.search(r'accept: "([^"]+)"', APP.read_text()[APP.read_text().index("async function importView"):])
    assert picker and ".txt" in picker.group(1).split(",")


def test_a_zip_over_the_server_limit_is_refused_before_uploading():
    got = _run('return await sendExport([big("takeout.zip", 5 * 1024 ** 3)]);')
    assert "larger than 4 GB" in got["error"] and got["reads"] == []


def test_the_skipped_note_lives_outside_the_progress_area():
    src = APP.read_text()
    view = src[src.index("async function importView"):src.index("const vImport")]
    assert "status, note, guide" in view, "progress polls replace `status`; the note must not be inside it"
    assert "let importSending" in src[:src.index("async function importView")], "one upload at a time across visits"


def test_the_chosen_folders_own_name_hides_nothing():
    got = _run("""
      const files = [file("my comments export/Spotify Account Data/Playlist1.json", new TextEncoder().encode("{}")),
                     file("my comments export/Spotify Account Data/comments.json", new TextEncoder().encode("{}"))];
      return Object.keys((await sendExport(files), sent[0] ? JSON.parse(sent[0].body).files : {}));
    """)
    assert got["out"] == ["my comments export/Spotify Account Data/Playlist1.json"], got
