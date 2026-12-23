"""A feature one system has and another lacks must be written down, or this fails.

Media keys and headphone buttons worked on the Mac only: on Windows and Linux the module was a stub that compiled,
passed every test and did nothing. player/packaging/platforms.toml lists every piece of code that only some systems
compile, or that does nothing on some of them, with the reason. New code of that kind without an entry fails here, and
so does an entry whose code is gone. The build workflow's steps that skip a system are listed the same way."""
import re
import tomllib
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
LEDGER = REPO / "player" / "packaging" / "platforms.toml"
OSES = ("macos", "windows", "linux")
# A body that does nothing: empty, or a plain "no" for an answer.
NOTHING = re.compile(
    r"""\s*(?:(?:eprintln|println)!\([^;]*\);\s*|let\s_\s=\s[^;()]*;\s*)*
        (?: | \(\) | None | false | true | Vec::new\(\) | String::new\(\) | Default::default\(\) | Ok\(\(\)\)
        | (?:[\w:]+::)?(?:Empty|empty\(\)|none\(\)) | Self | Err\([^;{}]*\) )\s*""", re.VERBOSE)


def true_on(expr: str, os: str) -> bool:
    """A cfg expression's value on `os`, in a normal (not test) build."""
    expr = expr.strip()
    if m := re.fullmatch(r"(all|any|not)\s*\((.*)\)", expr, re.DOTALL):
        parts, depth, part = [], 0, ""
        for ch in m[2] + ",":
            if ch == "," and depth == 0:
                parts.append(part)
                part = ""
                continue
            depth += (ch == "(") - (ch == ")")
            part += ch
        values = [true_on(p, os) for p in parts if p.strip()]
        return not values[0] if m[1] == "not" else (all if m[1] == "all" else any)(values)
    if m := re.fullmatch(r'target_os\s*=\s*"(\w+)"', expr):
        return m[1] == os
    return {"unix": os != "windows", "windows": os == "windows", "test": False}.get(expr, True)


def body_at(src: str, start: int) -> str | None:
    """What is between the braces of the item starting at `start`; None for one that ends in `;`."""
    m = re.compile(r"[{;]").search(src, start)
    if not m or m[0] == ";":
        return None
    depth = 0
    for i in range(m.start(), len(src)):
        depth += (src[i] == "{") - (src[i] == "}")
        if depth == 0:
            return src[m.start() + 1: i]
    return None


def without_comments(src: str) -> str:
    return re.sub(r"^\s*//.*$", "", src, flags=re.MULTILINE)


def does_nothing(body: str | None) -> bool:
    """Every function in the body is a stub (or the body itself is one)."""
    if body is None:
        return False
    inner = [body_at(body, m.start()) for m in re.finditer(r"\bfn \w+", body)]
    return all(NOTHING.fullmatch(b or "") for b in inner) if inner else bool(NOTHING.fullmatch(body))


def by_system(src: str, folder: Path | None = None) -> dict[str, dict[str, bool]]:
    """name -> {system: does something} for each top-level item behind a cfg that names a system. A module in a file of
    its own (`mod sys;`, with or without #[path]) is read from `folder`."""
    src = without_comments(src)
    has: dict[str, dict[str, bool]] = {}
    for m in re.finditer(r"^#\[cfg\((.*)\)\]\n((?:#\[.*\]\n)*)", src, re.MULTILINE):
        on = [o for o in OSES if true_on(m[1], o)]
        item = re.compile(
            r"(?:pub(?:\([^)]*\))? )?(?:unsafe |async |const (?=fn))*(fn|mod|struct|impl|const|static)(?:<[^>]*>)? (.+)").match(src, m.end())
        if not on or not re.search(r"target_os|unix|windows", m[1]) or not item:
            continue
        # `impl Trait for Type` and `impl Type` both count for the type.
        name = re.match(r"\w+", item[2].split(" for ")[-1])[0] if item[1] == "impl" else re.match(r"\w+", item[2])[0]
        if item[1] in ("const", "static"):
            real = not NOTHING.fullmatch(item[2].split(" = ", 1)[-1].removesuffix(";"))
        else:
            body = body_at(src, item.start())
            if item[1] == "mod" and body is None and folder:
                path = re.search(r'#\[path = "(.*)"\]', m[2])
                file = folder / (path[1] if path else f"{name}.rs")
                body = without_comments(re.split(r"^#\[cfg\((?:all\()?test", file.read_text(encoding="utf-8"), flags=re.MULTILINE)[0])
            real = not does_nothing(body)
        for o in on:
            seen = has.setdefault(name, {})
            seen[o] = seen.get(o, True) and real
    return has


def one_sided(src: str, folder: Path | None = None) -> dict[str, dict[str, str]]:
    """name -> {system: "missing" or "does nothing"} for each item that not every system really has."""
    out = {}
    for name, seen in by_system(src, folder).items():
        lacks = {o: "does nothing" if o in seen else "missing" for o in OSES if not seen.get(o)}
        if lacks:
            out[name] = lacks
    return out


def switches(src: str) -> int:
    """Places inside code that pick a system: an indented #[cfg(...)] or a cfg!(...), tests left out."""
    src = without_comments(src)
    src = re.sub(r"^#\[cfg\((?:all\()?test.*\Z", "", src, count=1, flags=re.MULTILINE | re.DOTALL)
    return len(re.findall(r"(?:^[ ]+#\[cfg\(|cfg!\()[^\n]*?(?:target_os|unix|windows)", src, re.MULTILINE))


def rust_files() -> list[Path]:
    return sorted(p for p in (REPO / "player").glob("*/src/**/*.rs") if "spike" not in p.parts)


def ledger() -> dict:
    return tomllib.loads(LEDGER.read_text(encoding="utf-8"))


def test_the_old_media_key_stub_would_have_failed():
    stub = '''
#[cfg(target_os = "macos")]
mod sys {
    pub fn stream() -> Receiver<Remote> { listen() }
}

#[cfg(not(target_os = "macos"))]
mod sys {
    use super::{Now, Remote};
    pub struct System;
    impl System {
        pub fn new() -> Self {
            Self
        }
        pub fn set_art(&mut self, _: &[u8]) -> bool {
            false
        }
        pub fn publish(&mut self, _: &Now<'_>, _: bool) {}
    }
    pub fn stream() -> iced::futures::stream::Empty<Remote> {
        iced::futures::stream::empty()
    }
}
'''
    assert one_sided(stub) == {"sys": {"windows": "does nothing", "linux": "does nothing"}}
    # The same with nothing at all for Linux, and one that is whole.
    assert one_sided('#[cfg(windows)]\nfn go() {\n    really();\n}\n#[cfg(target_os = "macos")]\nfn go() {\n    really();\n}\n') == {"go": {"linux": "missing"}}
    assert one_sided("#[cfg(windows)]\nfn go() {\n    really();\n}\n#[cfg(unix)]\nfn go() {\n    really();\n}\n") == {}


def test_a_stub_in_a_file_of_its_own_is_found_too(tmp_path):
    top = '''
#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod sys;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod sys;
#[cfg(target_os = "windows")]
#[path = "windows.rs"]
mod sys;
'''
    whole = "pub fn start() -> Box<dyn Controls> {\n    Box::new(connect())\n}\n"
    for system in OSES:
        (tmp_path / f"{system}.rs").write_text(whole)
    assert one_sided(top, tmp_path) == {}
    (tmp_path / "linux.rs").write_text('pub fn start() {\n    // TODO\n    eprintln!("not on Linux yet");\n}\npub fn stop() {\n    let _ = 1;\n}\n')
    assert one_sided(top, tmp_path) == {"sys": {"linux": "does nothing"}}


def test_what_every_system_has_stays_whole():
    everywhere = ledger()["everywhere"]
    assert {e["name"] for e in everywhere} >= {"Media keys, headphone buttons and the media panel", "Headphones going away pause the song"}
    for e in everywhere:
        file, name = e["code"].split("::")
        f = REPO / "player" / file
        assert by_system(f.read_text(encoding="utf-8"), f.parent).get(name) == dict.fromkeys(OSES, True), e["name"]


def test_new_switches_inside_code_are_looked_at():
    most = ledger()["switches"]
    now = {f.relative_to(REPO / "player").as_posix(): switches(f.read_text(encoding="utf-8")) for f in rust_files()}
    more = {f: f"{n}, platforms.toml says {most.get(f, 0)}" for f, n in now.items() if n > most.get(f, 0)}
    assert not more, f"new code picks a system: does every system get the feature? Then raise the number in platforms.toml: {more}"


def test_every_one_sided_piece_of_code_says_why():
    listed = {}
    for feature in ledger()["feature"]:
        assert feature["name"] and len(feature["why"]) > 20, feature
        assert set(feature["not_on"]) <= set(OSES), feature
        for place in feature["code"]:
            assert place not in listed, f"{place} is listed twice"
            listed[place] = set(feature["not_on"])
    found = {}
    for f in rust_files():
        for name, lacks in one_sided(f.read_text(encoding="utf-8"), f.parent).items():
            found[f"{f.relative_to(REPO / 'player').as_posix()}::{name}"] = lacks
    new = {p: lacks for p, lacks in found.items() if listed.get(p) != set(lacks)}
    assert not new, f"these systems lack something and player/packaging/platforms.toml does not say why (or says otherwise): {new}"
    gone = sorted(set(listed) - set(found))
    assert not gone, f"remove these from platforms.toml, every system has them now: {gone}"


def test_every_build_step_runs_on_every_system_or_says_why():
    text = (REPO / ".github" / "workflows" / "desktop.yml").read_text(encoding="utf-8")
    assert re.findall(r"target: (\w+) \}", text) == ["mac", "linux", "windows"], "the build runs on all three systems"
    assert "\n  pull_request:" in text and "\n  push:" in text, "every branch and every pull request is built"
    skips = {}
    for step in re.split(r"\n      - ", text)[1:]:
        cond = re.search(r"^\s*if: (.*matrix\.target.*)$", step, re.MULTILINE)
        if cond:
            label = re.search(r"name: (.*)", step) if step.startswith("name:") or "\n        name:" in step else None
            skips[(label or re.search(r"uses: ([^@]*)", step))[1]] = cond[1]
    listed = {s["step"]: s for s in ledger()["workflow"]}
    assert set(skips) == set(listed), "steps that skip a system, and the ones platforms.toml explains"
    assert all(len(s["why"]) > 20 for s in listed.values())


def test_the_screens_every_system_draws_do_not_call_the_computer_a_mac():
    # "This Mac's current speaker" on Windows. onboard.rs has the right word for each system: THIS.
    said = {}
    for f in sorted((REPO / "player" / "ui" / "src").rglob("*.rs")):
        shown = without_comments(f.read_text(encoding="utf-8")).split("#[cfg(test)]\nmod ")[0]
        if texts := re.findall(r".*\b(?:this|the|your) Mac\b(?! app).*", shown, re.IGNORECASE):
            said[f.relative_to(REPO).as_posix()] = texts
    assert not said
