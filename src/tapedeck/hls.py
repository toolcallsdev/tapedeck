"""A song as HLS: a short playlist, and the same AAC audio in pieces of about two seconds. Nothing is encoded again.

YouTube's m4a holds ten seconds of sound to a block, and Apple's player reads the head of every block in the file before
it plays the first one: 12 s of silence on a 0.49 Mbps line (AVPlayer behind a throttled proxy, measured 2026-12-28; the
same song as HLS: 1 s). The playlist tells the player where everything is, so it asks for the first two seconds and plays.
"""
import math
import os
import struct
import threading
from bisect import bisect_right
from collections import OrderedDict
from collections.abc import Callable
from concurrent.futures import Future
from dataclasses import dataclass
from functools import wraps
from itertools import pairwise

PIECE = 2.0             # seconds of sound in a piece
HEAD_BYTES = 16 * 1024  # YouTube's header and index: about 1 KB, and 12 bytes more for every ten seconds
MOOV_MAX = 32 * 1024 * 1024
FRAMES_MAX = 2_000_000  # twelve hours of sound
SECONDS_MAX = 24 * 3600
BLOCK_MAX = 8 * 1024 * 1024
BLOCKS_KEPT = 48        # of YouTube's blocks, about 160 KB each
SONGS_KEPT = 200


class Unsplittable(ValueError):
    """This file isn't laid out in a way that can be cut up; the player gets it whole."""


def _readable(fn: Callable) -> Callable:
    """A damaged file sends a reader past its end or to a table that isn't there: then it is Unsplittable."""
    @wraps(fn)
    def read(*args):
        try:
            return fn(*args)
        except (struct.error, IndexError, OverflowError) as e:
            raise Unsplittable(f"damaged: {e}") from e
    return read


def _u32(d: bytes, i: int) -> int:
    return struct.unpack_from(">I", d, i)[0]


def _boxes(d: bytes, i: int = 0, end: int | None = None):
    """(type, start, start of its content, end) of each box in d[i:end]; one that is cut off ends the list."""
    end = len(d) if end is None else end
    while i + 8 <= end:
        size, kind, body = _u32(d, i), d[i + 4:i + 8], i + 8
        if size == 1 and i + 16 <= end:
            size, body = struct.unpack_from(">Q", d, i + 8)[0], i + 16
        elif size == 0:
            size = end - i
        if size < body - i or i + size > end:
            return
        yield kind, i, body, i + size
        i += size


def _find(d: bytes, path: str, i: int = 0, end: int | None = None) -> tuple[int, int]:
    """Where the content of the first box at `path` ("trak/mdia") starts and ends."""
    first, _, rest = path.partition("/")
    for kind, _, body, stop in _boxes(d, i, end):
        if kind == first.encode():
            return _find(d, rest, body, stop) if rest else (body, stop)
    raise Unsplittable(f"no {first} box")


def _box(kind: bytes, *content: bytes) -> bytes:
    body = b"".join(content)
    return struct.pack(">I4s", 8 + len(body), kind) + body


def _full(kind: bytes, flags: int, *content: bytes, version: int = 0) -> bytes:
    return _box(kind, struct.pack(">I", version << 24 | flags), *content)


def _init(d: bytes) -> tuple[bytes, int]:
    """(the header every piece needs, ticks a second) from a file's `ftyp` and `moov`: how the sound is coded, without
    the songs' own tables, tags and cover."""
    mi, me = _find(d, "moov")
    ti, te = _find(d, "trak", mi, me)
    di, de = _find(d, "mdia", ti, te)
    hi, _ = _find(d, "mdhd", di, de)
    rate = _u32(d, hi + (20 if d[hi] else 12))
    if not rate:
        raise Unsplittable("no time scale")

    def raw(path: str, i: int, e: int) -> bytes:
        a, b = _find(d, path, i, e)
        return _box(path.rpartition("/")[2].encode(), d[a:b])

    track = struct.pack(">I", 1)
    tables = _box(b"stbl", raw("minf/stbl/stsd", di, de), _full(b"stts", 0, bytes(4)), _full(b"stsc", 0, bytes(4)),
                  _full(b"stsz", 0, bytes(8)), _full(b"stco", 0, bytes(4)))
    matrix = struct.pack(">9I", 0x10000, 0, 0, 0, 0x10000, 0, 0, 0, 0x40000000)
    moov = _box(
        b"moov",
        _full(b"mvhd", 0, struct.pack(">IIII", 0, 0, rate, 0), struct.pack(">IH", 0x10000, 0x100), bytes(10), matrix,
              bytes(24), struct.pack(">I", 2)),
        _box(b"trak",
             _full(b"tkhd", 3, struct.pack(">II", 0, 0), track, bytes(8), bytes(8), struct.pack(">HHHH", 0, 0, 0x100, 0),
                   matrix, bytes(8)),
             _box(b"mdia", _full(b"mdhd", 0, struct.pack(">IIIIHH", 0, 0, rate, 0, 0x55C4, 0)),
                  raw("hdlr", di, de),
                  _box(b"minf", _full(b"smhd", 0, bytes(4)),
                       _box(b"dinf", _full(b"dref", 0, struct.pack(">I", 1), _full(b"url ", 1))), tables))),
        _box(b"mvex", _full(b"trex", 0, track, struct.pack(">IIII", 1, 0, 0, 0))))
    return _box(b"ftyp", b"iso5", bytes(4), b"iso5iso6mp41"), moov, rate


def _piece(number: int, at: int, samples: list[tuple[int, int]], sound: bytes) -> bytes:
    """One piece of the song. `samples`: (bytes, ticks) of each AAC frame in `sound`; `at`: ticks before the first."""
    table = b"".join(struct.pack(">II", ticks, size) for size, ticks in samples)

    def head(offset: int) -> bytes:
        return _box(b"moof", _full(b"mfhd", 0, struct.pack(">I", number + 1)),
                    _box(b"traf", _full(b"tfhd", 0x020000, struct.pack(">I", 1)),
                         _full(b"tfdt", 0, struct.pack(">Q", at), version=1),
                         _full(b"trun", 0x301, struct.pack(">Ii", len(samples), offset), table)))

    return head(len(head(0)) + 8) + _box(b"mdat", sound)


def _shares(frames: int, seconds: float, opening: bool) -> list[int]:
    """`frames` in equal parts of about PIECE seconds: the first frame of each, and the end. The song's `opening` starts
    with two of half the length, because a player has to have all of the first one before it plays."""
    parts = max(1, min(frames, round(seconds / PIECE)))
    shares = [i * frames // parts for i in range(parts + 1)]
    return [0, shares[1] // 2, *shares[1:]] if opening and shares[1] > 1 else shares


@dataclass
class Song:
    """How one song is cut up. `lengths`: the seconds of each piece; `piece(n)`: its bytes."""
    init: bytes
    lengths: list[float]
    piece: Callable[[int], bytes]

    def playlist(self, folder: str, query: str) -> str:
        """`folder`: where the pieces are, from the playlist's own address; `query`: what each address ends with."""
        lines = ["#EXTM3U", "#EXT-X-VERSION:7", f"#EXT-X-TARGETDURATION:{math.ceil(max(self.lengths))}",
                 "#EXT-X-PLAYLIST-TYPE:VOD", "#EXT-X-INDEPENDENT-SEGMENTS", f'#EXT-X-MAP:URI="{folder}/init.mp4{query}"']
        for n, seconds in enumerate(self.lengths):
            lines += [f"#EXTINF:{seconds:.5f},", f"{folder}/{n}.m4s{query}"]
        return "\n".join([*lines, "#EXT-X-ENDLIST", ""])


def _block_samples(block: bytes) -> tuple[list[tuple[int, int]], int, int]:
    """(samples, first tick, where the sound starts) of a block (`moof` and `mdat`)."""
    mi, me = _find(block, "moof")
    ti, te = _find(block, "traf", mi, me)
    hi, _ = _find(block, "tfhd", ti, te)
    flags, i, usual, usual_size = _u32(block, hi) & 0xFFFFFF, hi + 8, 0, 0
    i += 8 * bool(flags & 1) + 4 * bool(flags & 2)
    if flags & 8:
        usual, i = _u32(block, i), i + 4
    if flags & 0x10:
        usual_size = _u32(block, i)
    bi, _ = _find(block, "tfdt", ti, te)
    at = struct.unpack_from(">Q" if block[bi] else ">I", block, bi + 4)[0]
    samples = []
    for kind, _, i, _ in _boxes(block, ti, te):
        if kind != b"trun":
            continue
        flags, count, i = _u32(block, i) & 0xFFFFFF, _u32(block, i + 4), i + 8
        i += 4 * bool(flags & 1) + 4 * bool(flags & 4)
        step = 4 * sum(bool(flags & bit) for bit in (0x100, 0x200, 0x400, 0x800))
        if len(samples) + count > FRAMES_MAX or i + step * count > len(block):
            raise Unsplittable("a block's table is cut off")
        for _ in range(count):
            ticks = _u32(block, i) if flags & 0x100 else usual
            size = _u32(block, i + 4 * bool(flags & 0x100)) if flags & 0x200 else usual_size
            samples.append((size, ticks))
            i += step
    return samples, at, _find(block, "mdat")[0]


@_readable
def from_youtube(read: Callable[[int, int], bytes]) -> Song:
    """`read(start, end)`: those bytes of YouTube's file (`end` is not in it). Now its header, its index and its first
    block are read, which the first pieces come from; another block is when a piece of it is asked for."""
    head = read(0, HEAD_BYTES)
    ftyp, moov, rate = _init(head)
    si, stop = _find(head, "sidx")
    wide = head[si] > 0
    if _u32(head, si + 8) != rate:
        raise Unsplittable("the index counts in other ticks")
    first = struct.unpack_from(">Q", head, si + 20)[0] if wide else _u32(head, si + 16)
    i = si + (28 if wide else 20)
    count, i, offset = struct.unpack_from(">H", head, i + 2)[0], i + 4, stop + first
    index = [struct.unpack_from(">II", head, i + 12 * k) for k in range(count)]
    if not index or not all(0 < size <= BLOCK_MAX and ticks for size, ticks in index):
        raise Unsplittable("the index doesn't point at blocks of sound")
    first_block = read(offset, offset + index[0][0])
    first_samples, _, first_sound = _block_samples(first_block)
    if not first_samples or not all(ticks for _, ticks in first_samples):
        raise Unsplittable("no sound in the first block")
    if first_sound + sum(size for size, _ in first_samples) > len(first_block):
        raise Unsplittable("the first block's sound is cut off")
    frame = first_samples[0][1]  # ticks: 1024, 2048 in HE-AAC
    # YouTube Music AAC tracks carry an `elst` priming offset (typically 1600 ticks) that `sidx[0]` subtracts from
    # its presentation duration while block 0's `trun` still holds every frame. Use the parsed first block directly.
    first_begins = [0]
    for _, ticks in first_samples:
        first_begins.append(first_begins[-1] + ticks)
    total = first_begins[-1] + sum(ticks for _, ticks in index[1:])
    if not frame or len(first_samples) > FRAMES_MAX or total / frame > FRAMES_MAX or total / rate > SECONDS_MAX:
        raise Unsplittable("no song has that much sound, or that little")
    blocks, lengths, starts = [], [], []
    for k, (size, ticks) in enumerate(index):
        if k == 0:
            shares = _shares(len(first_samples), first_begins[-1] / rate, opening=True)
            part_lengths = [(first_begins[b] - first_begins[a]) / rate for a, b in pairwise(shares)]
        else:
            shares = _shares(-(-ticks // frame), ticks / rate, opening=False)
            part_lengths = [(min(b * frame, ticks) - a * frame) / rate for a, b in pairwise(shares)]
        starts.append(len(lengths))
        blocks.append((offset, size, shares))
        lengths += part_lengths
        offset += size

    @_readable
    def piece(n: int) -> bytes:
        k = bisect_right(starts, n) - 1
        offset, size, shares = blocks[k]
        block = read(offset, offset + size)
        samples, at, sound = _block_samples(block)
        if len(samples) != shares[-1]:
            raise Unsplittable("a block doesn't hold what the index says")
        if sound + sum(size for size, _ in samples) > len(block):
            raise Unsplittable("a block's sound is cut off")
        a, b = shares[n - starts[k]], shares[n - starts[k] + 1]
        sound += sum(size for size, _ in samples[:a])
        at += sum(ticks for _, ticks in samples[:a])
        part = samples[a:b]
        return _piece(n, at, part, block[sound:sound + sum(size for size, _ in part)])

    return Song(ftyp + moov, lengths, piece)


def _file_samples(d: bytes) -> list[tuple[int, int, int]]:
    """(offset in the file, bytes, ticks) of each AAC frame, from the tables of an ordinary m4a's `moov`."""
    mi, me = _find(d, "moov")
    i, e = _find(d, "trak/mdia/minf/stbl", mi, me)

    def table(name: str) -> int:
        return _find(d, name, i, e)[0]

    s = table("stsz")
    same, count = _u32(d, s + 4), _u32(d, s + 8)
    if count > FRAMES_MAX:
        raise Unsplittable("more frames than a song has")
    sizes = [same] * count if same else list(struct.unpack_from(f">{count}I", d, s + 12))
    s = table("stts")
    ticks: list[int] = []
    for k in range(_u32(d, s + 4)):
        n, each = struct.unpack_from(">II", d, s + 8 + 8 * k)
        ticks += [each] * min(n, count - len(ticks))
    try:
        s, form = table("stco"), "I"
    except Unsplittable:
        s, form = table("co64"), "Q"
    chunks = struct.unpack_from(f">{_u32(d, s + 4)}{form}", d, s + 8)
    s = table("stsc")
    runs = [struct.unpack_from(">II", d, s + 8 + 12 * k) for k in range(_u32(d, s + 4))]
    if any(a >= b for (a, _), (b, _) in pairwise([(0, 0), *runs])):
        raise Unsplittable("its table of chunks isn't in order")
    out: list[tuple[int, int, int]] = []
    for k, (first, per) in enumerate(runs):
        last = runs[k + 1][0] - 1 if k + 1 < len(runs) else len(chunks)
        for offset in chunks[first - 1:last]:
            for _ in range(min(per, count - len(out), len(ticks) - len(out))):
                size = sizes[len(out)]
                out.append((offset, size, ticks[len(out)]))
                offset += size
    return out


def _heads(f) -> tuple[bytes, list[tuple[int, bytes]]]:
    """A file's `moov`, and each `moof` with where it is."""
    f.seek(0, 2)
    end, i, head, blocks, room = f.tell(), 0, b"", [], MOOV_MAX
    while i + 8 <= end:
        f.seek(i)
        lead = f.read(16)
        size, kind = _u32(lead, 0), lead[4:8]
        size = struct.unpack_from(">Q", lead, 8)[0] if size == 1 else size or end - i
        if size < 8 or i + size > end:
            break
        if kind in (b"moov", b"moof"):
            room -= size
            if room < 0:
                raise Unsplittable("headers too large to read")
            f.seek(i)
            box = f.read(size)
            if kind == b"moov":
                head = box
            else:
                blocks.append((i, box))
        i += size
    return head, blocks


@_readable
def from_file(path) -> Song:
    """A downloaded song."""
    with open(path, "rb") as f:
        head, blocks = _heads(f)
    ftyp, moov, rate = _init(head)
    if blocks:  # saved as YouTube sent it
        samples = []
        for at, box in blocks:
            found, _, _ = _block_samples(box + _box(b"mdat"))
            if len(samples) + len(found) > FRAMES_MAX:
                raise Unsplittable("more frames than a song has")
            offset = at + len(box) + 8
            for size, ticks in found:
                samples.append((offset, size, ticks))
                offset += size
    else:
        samples = _file_samples(head)
    if not samples or not all(ticks for _, _, ticks in samples):
        raise Unsplittable("no sound in it")
    room = os.path.getsize(path)
    if max(offset + size for offset, size, _ in samples) > room or sum(size for _, size, _ in samples) > room:
        raise Unsplittable("its tables point past its end")
    begins = [0]
    for _, _, ticks in samples:
        begins.append(begins[-1] + ticks)
    if begins[-1] / rate > SECONDS_MAX:
        raise Unsplittable("no song is that long")
    shares = _shares(len(samples), begins[-1] / rate, opening=True)

    @_readable
    def piece(n: int) -> bytes:
        a, b = shares[n], shares[n + 1]
        sound = bytearray()
        with open(path, "rb") as f:
            for offset, size, _ in samples[a:b]:
                f.seek(offset)
                sound += f.read(size)
        return _piece(n, begins[a], [(size, ticks) for _, size, ticks in samples[a:b]], bytes(sound))

    return Song(ftyp + moov, [(begins[b] - begins[a]) / rate for a, b in pairwise(shares)], piece)


class Shelf:
    """What was read lately, up to `most` things. Those who want the same thing at once share one read, also when it fails."""

    def __init__(self, most: int):
        self._most, self._lock = most, threading.Lock()
        self._kept: OrderedDict = OrderedDict()
        self._reading: dict[tuple, Future] = {}

    def get(self, key, read: Callable):
        with self._lock:
            if key in self._kept:
                self._kept.move_to_end(key)
                return self._kept[key]
            reading = self._reading.get(key)
            if mine := reading is None:
                reading = self._reading[key] = Future()
        if not mine:
            return reading.result()
        try:
            got = read()
        except BaseException as e:
            with self._lock:
                del self._reading[key]
            reading.set_exception(e)
            raise
        with self._lock:
            del self._reading[key]
            self._kept[key] = got
            while len(self._kept) > self._most:
                self._kept.popitem(last=False)
        reading.set_result(got)
        return got

    def drop(self, *start) -> None:
        """Forgets everything whose key starts with these."""
        with self._lock:
            for key in [k for k in self._kept if k[:len(start)] == start]:
                del self._kept[key]
