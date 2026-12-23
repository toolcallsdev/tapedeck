"""Score a wanted track (e.g. from Spotify) against YouTube Music candidates.

Rules, in order:
- Version tags must agree on both sides: Live, Remix, Acoustic, Instrumental, Vocals Only / No Music / Acapella,
  Duff/Daf, Drums, With Music, 8D, Sped Up... They are read from brackets and " - " segments of the title, plus
  strong markers in the album name ("Live at", "Unplugged", "Vocals Only"). A vocals-only nasheed is never swapped for
  a version with music, and a live take never for the studio one.
- Credit/packaging tags (feat., with, Remastered, Radio Edit, From "Movie", Deluxe Edition...) are ignored.
- Titles must be equal once spacing/punctuation is ignored. Long titles (12+ chars) may differ slightly in spelling,
  but never in their last word ("Part I" vs "Part II") or in their numbers.
- Text folding: Latin accents, Arabic harakat, Turkish dotless i, Arabic/Persian/Urdu letter variants (ی/ي, ک/ك, ة/ه),
  tatweel and ﷺ. Indic vowel signs and kana dakuten are kept (they change the word).
- Artist: the wanted lead artist must appear in the candidate's credits (or the credits must be identical). Near names
  ("Drake" vs "Drake Bell", tribute acts) are rejected. Durations within 10 s.
Known edge: Spotify joins credits with commas, so a band named "Earth, Wind & Fire" also matches a candidate "Earth".
"""
import functools
import re
import unicodedata
from difflib import SequenceMatcher

from .models import Track

CREDIT = (r"feat|ft|featuring|prod|produced by|remaster(?:ed)?|digitally remastered|bonus track|single version|"
          r"album version|radio edit|edit|mono|stereo|official(?: audio| video| music video)?|audio|lyrics?|video|"
          r'from\s+["\'“‘]|from\s+the\s+(?:original|motion picture|soundtrack|film|movie|series|show|musical|album|ep|ost)\b|'
          r"from\s+.*\b(?:movie|film|album|score|soundtrack)\b|"
          r"soundtrack(?: version)?|original motion picture|motion picture|deluxe(?: edition| version)?|"
          r"anniversary(?: edition)?|studio version|original version|visualizer|explicit")
VARIANT = (r"vocals? only|voice only|vocals?|acapella|a cappella|acappella|no music|without music|with music|"
           r"instrumental|karaoke|acoustic|unplugged|live|remix|mix|slowed|sped up|speed up|reverb|cover|demo|"
           r"orchestral|nightcore|drums? only|drums?|duff|daff?|percussion|with instruments?|8d|spatial|bass boosted|"
           r"piano|lo-?fi|dub|reprise|medley|intro|mashup")
ALBUM_VARIANT = re.compile(r"\b(?:live (?:at|in|from|on)|unplugged|vocals? only|acapella|a cappella|no music|"
                           r"instrumental|karaoke|sped up|slowed|nightcore)\b", re.IGNORECASE)
# Copies made by changing somebody else's recording, or singing over it. Real versions (live, acoustic, remix, vocals
# only) are not in here.
ALTERED = frozenset({"slowed", "sped up", "reverb", "nightcore", "8d", "bass boosted", "karaoke", "cover"})
TAG = re.compile(rf"\b(?:{CREDIT}|{VARIANT})\b", re.IGNORECASE)
VARIANT_RE = re.compile(rf"\b(?:{VARIANT})\b", re.IGNORECASE)
WHOLE_GROUP = re.compile(r"\s*(?:clean|clean version|explicit|hd|version)\s*", re.IGNORECASE)  # only as an entire bracket
BRACKETED = re.compile(r"[\(\[]([^\)\]]*)[\)\]]")
DASH = re.compile(r"\s+[-–—]\s+")
# Comma splits multi-artist strings ("A, B") without breaking single names like "Tyler, The Creator" or "Earth, Wind & Fire".
SPLIT_ARTISTS = re.compile(r"\s*(?:,(?!\s+the\b)(?!\s+[^,]+&\s*)|\bfeat\.?|\bft\.?)\s*", re.IGNORECASE)
# Full split used only for exact multi-artist set equality (e.g. "A & B" vs ["A", "B"] or "Drake, The Weeknd" vs ["The Weeknd", "Drake"]).
SPLIT_ALL_ARTISTS = re.compile(r"\s*(?:,|&|\band\b|\bfeat\.?|\bft\.?)\s*", re.IGNORECASE)
_WITH_CREDIT = re.compile(r"^\s*with\s+(.+?)\s*$", re.IGNORECASE)
_VIDEO_WORDS = re.compile(
    r"\s*[\(\[]\s*(official[^\)\]]*|(music |lyric |lyrics |hd |4k )?video|visuali[sz]er|lyrics?|audio|"
    r"official audio|explicit video|mv|m/v)\s*[\)\]]|\s+[-|–]\s+(official|lyrics?|visuali[sz]er)\b.*$", re.IGNORECASE)
# A title only a raw video upload has: "[Official Music Video]", "(Lyric Video)", "(Reaction)".
UPLOAD_TITLE = re.compile(
    r"\b(official\s+(music\s+)?video|lyric\s+video|music\s+video|visuali[sz]er|m/v|(?:video|song|mv)\s+reaction)\b"
    r"|[\(\[\|]\s*(?:reaction|interview)\b",
    re.IGNORECASE,
)

LETTERS = str.maketrans({"ı": "i", "ی": "ي", "ى": "ي", "ے": "ي", "ک": "ك", "ة": "ه", "ہ": "ه", "ۀ": "ه",
                         "ـ": "", "ﷺ": "", "&": " and "})
THRESHOLD = 0.8
ARTIST_GATE = 0.7
MAX_DRIFT = 10  # seconds
MAX_NAME = 1000  # characters of a name that are read: the patterns take time with the square of a text's length


def readable(name: str | None) -> str:
    """What the patterns read of a name: its start, with single spaces. Runs of them cost the cube of their length."""
    return " ".join((name or "").split())[:MAX_NAME]


def clean_title(title: str) -> str:
    """"goosebumps (Official Video)" → "goosebumps". Only whole video tags go; "(Audio Bullys Remix)" stays."""
    return _VIDEO_WORDS.sub("", readable(title)).strip() or (title or "")


def _ignorable(part: str) -> bool:
    return bool(TAG.search(part) or WHOLE_GROUP.fullmatch(part))


def _canon(v: str) -> str:
    v = v.lower()
    if v.startswith(("vocal", "voice", "acapella", "a cappella", "acappella", "no music", "without music")):
        return "vocals"
    if v.startswith("drum"):
        return "drums"
    if v.startswith("da") or v == "duff":
        return "duff"
    if v.startswith("live"):
        return "live"
    if v.startswith("with instrument"):
        return "music"
    return {"with music": "music", "speed up": "sped up", "lo-fi": "lofi"}.get(v, v)


def _split(s: str) -> tuple[str, list[str]]:
    """Title with ignorable brackets/segments removed, and the removed parts."""
    removed = []

    def bracket(m):
        if _ignorable(m.group(1)):
            removed.append(m.group(1))
            return " "
        return f" {m.group(1)} "

    segments = DASH.split(BRACKETED.sub(bracket, readable(s)))
    kept = [segments[0]]
    for seg in segments[1:]:
        (removed if _ignorable(seg) else kept).append(seg)
    return " ".join(kept), removed


def variants(title: str, album: str | None = None) -> set[str]:
    found = {_canon(v) for part in _split(title)[1] for v in VARIANT_RE.findall(part)}
    if album:  # albums only count strong markers; "(Music From The Motion Picture)" is not a version
        found |= {_canon(v) for v in ALBUM_VARIANT.findall(album)}
    return found


@functools.lru_cache(maxsize=16384)
def altered(title: str) -> frozenset[str]:
    """How a title says its recording was altered: {"slowed", "reverb"} for "Cry (Slowed + Reverb)"."""
    return ALTERED & variants(title)


def _fold(s: str) -> str:
    out, base = [], ""
    for c in unicodedata.normalize("NFKD", s.casefold().translate(LETTERS)):
        if unicodedata.category(c) == "Mn" and (base < "ɐ" or "ً" <= c <= "ٟ" or c == "ٰ"):
            continue  # Latin accent or Arabic harakat
        if not unicodedata.category(c).startswith("M"):
            base = c
        out.append(c)
    return "".join(out)


# Autoplay and the feed compare the same few hundred titles and names thousands of times per request; folding them
# again each time was ~80% of a warm autoplay (profiled 2026-11-28). The answer depends only on the string.
@functools.lru_cache(maxsize=16384)
def norm(s: str) -> str:
    s = _fold(_split(s)[0])
    s = "".join(c if c.isalnum() or unicodedata.category(c).startswith("M") else " " for c in s)
    s = re.sub(r"\b0+(?=\d)", "", s)  # "Track 01" == "Track 1"
    return " ".join(s.split())


def song_key(track: Track | dict) -> str:
    """Canonical track identity preserving version markers (Vocals Only, With Music, Live, Acoustic, Remix...)."""
    if isinstance(track, Track):
        title, artists, album = track.title, track.artists, track.album
    else:
        title = track.get("title") or ""
        artists = track.get("artists") or []
        album = track.get("album")
    lead = norm(artists[0]) if artists else ""
    base = norm(clean_title(title))
    vers = sorted(variants(title, album if isinstance(album, str) else None))
    return f"{base}|{lead}|{'+'.join(vers)}" if vers else f"{base}|{lead}"


def _key(name: str) -> str:
    name = re.sub(r"\s*-\s*topic$|vevo$", "", readable(name), flags=re.IGNORECASE)
    k = norm(name) or name.casefold()  # "!!!" stays "!!!"
    return k.removeprefix("the ")


def _names(artists: list[str]) -> list[str]:
    return [k for a in artists for k in (_key(x) for x in SPLIT_ARTISTS.split(readable(a))) if k]


def _all_names(artists: list[str]) -> list[str]:
    return [k for a in artists for k in (_key(x) for x in SPLIT_ALL_ARTISTS.split(readable(a))) if k]


def _strip_credited_with(title: str, credited: set[str]) -> str:
    """Strip '(with <Artist>)' brackets only when every named collaborator is in the track's credits."""
    if not credited or not title:
        return title

    def repl(m):
        wm = _WITH_CREDIT.match(m.group(1))
        if not wm:
            return m.group(0)
        parts = _all_names([wm.group(1)])
        return " " if parts and all(p in credited for p in parts) else m.group(0)

    return BRACKETED.sub(repl, readable(title))


def _artist(want: Track, cand: Track) -> float:
    w_intact = [_key(a) for a in want.artists if _key(a)]
    c_intact = [_key(a) for a in cand.artists if _key(a)]
    w, c = _names(want.artists), _names(cand.artists)
    if not w or not c:
        return 0.0
    if w_intact[0] in c_intact or "".join(w_intact).replace(" ", "") == "".join(c_intact).replace(" ", ""):
        return 1.0
    if w[0] in c or "".join(w).replace(" ", "") == "".join(c).replace(" ", ""):
        return 1.0
    w_all, c_all = set(_all_names(want.artists)), set(_all_names(cand.artists))
    if len(w_all) >= 2 and w_all == c_all:
        return 1.0
    return SequenceMatcher(None, " ".join(w), " ".join(c)).ratio() ** 2


def _title(want: str, cand: str, credited: set[str] | None = None) -> float:
    if credited:
        want = _strip_credited_with(want, credited)
        cand = _strip_credited_with(cand, credited)
    w, c = norm(want), norm(cand)
    if not w or not c or re.findall(r"\d+", w) != re.findall(r"\d+", c):
        return 0.0
    wc, cc = w.replace(" ", ""), c.replace(" ", "")
    if wc == cc:
        return 1.0
    if min(len(wc), len(cc)) < 12 or w.split()[-1] != c.split()[-1]:
        return 0.0  # short titles must be exact; long ones may only differ in spelling, not in their last word
    r = SequenceMatcher(None, wc, cc).ratio()
    return r if r >= 0.92 else 0.0


def score(want: Track, cand: Track) -> float:
    if variants(want.title, want.album) != variants(cand.title, cand.album):
        return 0.0
    credited = set(_all_names(want.artists)) | set(_all_names(cand.artists))
    title = _title(want.title, cand.title, credited)
    artist = _artist(want, cand)
    if not title or artist < ARTIST_GATE:
        return 0.0
    if want.duration and cand.duration:
        drift = abs(want.duration - cand.duration)
        if drift > MAX_DRIFT:
            return 0.0
        return 0.5 * title + 0.35 * artist + 0.15 * (1 - drift / MAX_DRIFT)
    return (0.5 * title + 0.35 * artist) / 0.85


def best(want: Track, candidates: list[Track], threshold: float = THRESHOLD) -> Track | None:
    scored = [(score(want, c), c) for c in candidates]
    scored = [x for x in scored if x[0] >= threshold]
    return max(scored, key=lambda x: x[0])[1] if scored else None
