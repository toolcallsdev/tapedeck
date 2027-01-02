"""Smart Repeat ("Infinite Jukebox") beat-matched jump plan analysis.

Modeled on Aurral's `smartRepeatAnalysis.ts` and `infiniteJukebox.ts` (EternalJukebox algorithm):
- Decodes a local/cached audio file to 8 kHz mono float32 PCM via `ffmpeg` (bounded duration & timeout).
- Runs a pure-Python onset-envelope + autocorrelation tempo estimator + Ellis-style dynamic-programming beat tracker
  + 256-point FFT chroma/spectral feature extraction + EternalJukebox nearest-neighbor jump planner.
- Exposes `analyze_pcm(samples, sample_rate=8000)` for deterministic pure unit tests without ffmpeg or native deps.
"""
from __future__ import annotations

import array
import logging
import math
import os
import subprocess
from collections.abc import Sequence
from pathlib import Path

logger = logging.getLogger("tapedeck")

SAMPLE_RATE = 8000
MAX_ANALYSIS_SECONDS = 300
FFMPEG_TIMEOUT_S = 30.0
FRAME_SIZE = 256
HOP_FPS = 100  # 100 onset frames per second (hop = sample_rate // 100)
MIN_BPM = 60.0
MAX_BPM = 190.0

# Precompute Hann window and bit-reversal table for 256-point radix-2 FFT.
_N = FRAME_SIZE
_HANN = [0.5 * (1.0 - math.cos(2.0 * math.pi * i / (_N - 1))) for i in range(_N)]
_BIT_REV = [int(f"{i:08b}"[::-1], 2) for i in range(_N)]
_TWIDDLE: list[list[tuple[float, float]]] = []
_size = 2
while _size <= _N:
    half = _size // 2
    step = -2.0 * math.pi / _size
    _TWIDDLE.append([(math.cos(step * k), math.sin(step * k)) for k in range(half)])
    _size *= 2


def _fft_magnitudes(frame: Sequence[float]) -> list[float]:
    """256-point radix-2 iterative FFT magnitudes (bins 0..127) in pure Python."""
    n = _N
    re = [0.0] * n
    im = [0.0] * n
    flen = min(len(frame), n)
    for i in range(flen):
        re[_BIT_REV[i]] = float(frame[i]) * _HANN[i]
    stage_idx = 0
    size = 2
    while size <= n:
        half = size // 2
        tw = _TWIDDLE[stage_idx]
        for start in range(0, n, size):
            for k in range(half):
                wr, wi = tw[k]
                i1 = start + k
                i2 = i1 + half
                tr = wr * re[i2] - wi * im[i2]
                ti = wr * im[i2] + wi * re[i2]
                re[i2] = re[i1] - tr
                im[i2] = im[i1] - ti
                re[i1] += tr
                im[i1] += ti
        stage_idx += 1
        size *= 2
    half_n = n // 2
    return [math.hypot(re[k], im[k]) for k in range(half_n)]


def _onset_envelope(samples: Sequence[float], sample_rate: int) -> tuple[list[float], float]:
    """Compute half-wave rectified log-energy onset envelope at ~100 Hz."""
    hop = max(1, sample_rate // HOP_FPS)
    win = max(hop * 2, min(FRAME_SIZE, sample_rate // 25))
    fps = sample_rate / hop
    n_samples = len(samples)
    if n_samples < win + hop:
        return [], fps
    energies: list[float] = []
    for start in range(0, n_samples - win + 1, hop):
        s = 0.0
        for j in range(start, start + win):
            v = samples[j]
            s += v * v
        energies.append(math.log1p(1000.0 * (s / win)))
    if len(energies) < 16:
        return [], fps
    # Half-wave rectified first difference
    flux = [0.0]
    for i in range(1, len(energies)):
        d = energies[i] - energies[i - 1]
        flux.append(max(0.0, d))
    # Subtract local moving average (adaptive threshold)
    radius = 8
    env: list[float] = []
    prefix = [0.0] * (len(flux) + 1)
    for i, val in enumerate(flux):
        prefix[i + 1] = prefix[i] + val
    n_f = len(flux)
    for i in range(n_f):
        lo = max(0, i - radius)
        hi = min(n_f, i + radius + 1)
        avg = (prefix[hi] - prefix[lo]) / (hi - lo)
        v = flux[i] - 0.85 * avg
        env.append(max(0.0, v))
    peak = max(env) if env else 0.0
    if peak > 1e-9:
        inv = 1.0 / peak
        env = [v * inv for v in env]
    return env, fps


def _estimate_tempo(env: list[float], fps: float) -> tuple[float, int, float] | None:
    """Autocorrelation tempo estimation with gentle 120 BPM prior -> (bpm, period_frames, confidence)."""
    n = len(env)
    min_lag = max(4, round(60.0 * fps / MAX_BPM))
    max_lag = min(n // 2, round(60.0 * fps / MIN_BPM))
    if max_lag <= min_lag:
        return None
    # Zero-mean energy check
    mean = sum(env) / n
    centered = [v - mean for v in env]
    var = sum(v * v for v in centered)
    if var <= 1e-9:
        return None

    # Use up to 60 seconds of onset envelope for tempo estimation (bounded O(L * M))
    m = min(n, int(60 * fps))
    raw_ac: dict[int, float] = {}
    for lag in range(min_lag, max_lag + 1):
        limit = m - lag
        if limit <= 0:
            continue
        acc = 0.0
        for i in range(limit):
            acc += env[i] * env[i + lag]
        raw_ac[lag] = acc / limit

    if not raw_ac:
        return None
    ac_max = max(raw_ac.values())
    if ac_max <= 1e-9:
        return None

    best_lag = min_lag
    best_score = -1.0
    best_raw = 0.0
    for lag, val in raw_ac.items():
        norm_val = val / ac_max
        # Mild harmonic reinforcement from 2*lag when available
        harm = (raw_ac.get(lag * 2, 0.0) / ac_max) * 0.2
        bpm = 60.0 * fps / lag
        # Gentle log-Gaussian prior centered at 120 BPM (width = 1.0 octave)
        prior = math.exp(-0.5 * (math.log2(bpm / 120.0) / 1.0) ** 2)
        score = (norm_val + harm) * (0.7 + 0.3 * prior)
        if score > best_score:
            best_score = score
            best_lag = lag
            best_raw = val

    # Confidence: peak autocorrelation vs zero-lag mean square
    zero_lag = sum(v * v for v in env[:m]) / m
    confidence = min(1.0, best_raw / max(zero_lag, 1e-9))
    if confidence < 0.04:
        return None
    bpm = round(60.0 * fps / best_lag, 2)
    return bpm, best_lag, round(confidence, 4)


def _track_beats_dp(env: list[float], period: int, fps: float) -> list[float]:
    """Ellis-style dynamic-programming beat tracker locked to `period` frames."""
    n = len(env)
    if n < period * 2:
        return []
    lo_step = max(2, round(period * 0.8))
    hi_step = max(lo_step + 1, round(period * 1.2))
    tightness = 4.0
    log_penalties = [tightness * (math.log(dt / period) ** 2) for dt in range(lo_step, hi_step + 1)]

    score = list(env)
    prev = [-1] * n
    for t in range(lo_step, n):
        best_s = -1e18
        best_p = -1
        for idx, dt in enumerate(range(lo_step, hi_step + 1)):
            p = t - dt
            if p < 0:
                break
            cand = score[p] - log_penalties[idx]
            if cand > best_s:
                best_s = cand
                best_p = p
        if best_p >= 0 and best_s > 0.0:
            score[t] = env[t] + best_s
            prev[t] = best_p

    # Pick strongest beat in the last 1.5 periods
    tail_start = max(0, n - round(period * 1.5))
    cur = max(range(tail_start, n), key=lambda i: score[i])
    frames: list[int] = []
    while cur >= 0:
        frames.append(cur)
        cur = prev[cur]
    frames.reverse()
    return [round(f / fps, 3) for f in frames]


def _describe_beats(
    samples: Sequence[float],
    beat_times: list[float],
    sample_rate: int,
    confidence: float,
) -> tuple[list[dict], list[float]]:
    """Extract per-beat 12-bin chroma, 8-bin spectral timbre, and loudness + track-level mean feature vector."""
    n_samples = len(samples)
    # Precompute bin -> pitch class (0..11) and bin -> 8 spectral bands
    half_n = _N // 2
    bin_pitch = [-1] * half_n
    bin_band = [0] * half_n
    for k in range(1, half_n):
        freq = k * sample_rate / _N
        if 55.0 <= freq <= sample_rate * 0.48:
            midi = round(12.0 * math.log2(freq / 440.0) + 69.0)
            bin_pitch[k] = midi % 12
        # 8 log-spaced bands across [1..half_n-1]
        b = int(min(7, max(0, math.floor(8.0 * math.log2(max(1, k)) / math.log2(half_n)))))
        bin_band[k] = b

    segments: list[dict] = []
    sum_feats = [0.0] * 20  # 12 chroma + 8 spectral bands
    width = max(1, sample_rate // 20)  # 50 ms loudness slices

    for i in range(len(beat_times) - 1):
        t0 = beat_times[i]
        t1 = beat_times[i + 1]
        start = round(t0 * sample_rate)
        end = min(n_samples, round(t1 * sample_rate))
        if start >= n_samples or start + _N > n_samples or end <= start:
            break
        mags = _fft_magnitudes(samples[start:start + _N])

        chroma = [0.0] * 12
        bands = [0.0] * 8
        for k in range(1, half_n):
            mag = mags[k]
            pc = bin_pitch[k]
            if pc >= 0:
                chroma[pc] += mag
            bands[bin_band[k]] += mag * mag
        c_norm = math.sqrt(sum(c * c for c in chroma))
        if c_norm > 1e-9:
            chroma = [c / c_norm for c in chroma]
        timbre = [math.log1p(b) for b in bands]

        # Loudness start & max (in dB)
        loud_start = -100.0
        loud_max = -100.0
        pos = start
        first_chunk = True
        while pos + width <= end:
            e = 0.0
            for j in range(pos, pos + width):
                v = samples[j]
                e += v * v
            db = 10.0 * math.log10(e / width + 1e-10)
            if first_chunk:
                loud_start = db
                first_chunk = False
            loud_max = max(loud_max, db)
            pos += width
        if first_chunk:
            e = sum(samples[j] * samples[j] for j in range(start, end)) / max(1, end - start)
            loud_start = loud_max = 10.0 * math.log10(e + 1e-10)

        segments.append({
            "which": len(segments),
            "start": t0,
            "duration": t1 - t0,
            "confidence": confidence,
            "pitches": chroma,
            "timbre": timbre,
            "loudness_start": loud_start,
            "loudness_max": loud_max,
        })
        for idx, v in enumerate(chroma):
            sum_feats[idx] += v
        for idx, v in enumerate(timbre):
            sum_feats[12 + idx] += v

    count = max(1, len(segments))
    mean_feats = [round(v / count, 5) for v in sum_feats]
    return segments, mean_feats


def _euclid(a: list[float], b: list[float]) -> float:
    return math.sqrt(sum((y - x) * (y - x) for x, y in zip(a, b, strict=True)))


def _seg_distance(s1: dict, s2: dict) -> float:
    return (
        _euclid(s1["timbre"], s2["timbre"]) * 1.0
        + _euclid(s1["pitches"], s2["pitches"]) * 10.0
        + abs(s1["loudness_start"] - s2["loudness_start"]) * 1.0
        + abs(s1["loudness_max"] - s2["loudness_max"]) * 1.0
        + abs(s1["duration"] - s2["duration"]) * 100.0
        + abs(s1["confidence"] - s2["confidence"]) * 1.0
    )


def _jukebox_plan(segments: list[dict], bpm: float) -> dict | None:
    """Port of Aurral's EternalJukebox nearest-neighbor jump planner."""
    n = len(segments)
    if n < 8:
        return None
    max_branches = 4
    max_threshold = 80.0

    # Each beat maps to its segment and position in a 4-beat bar (0..3)
    beats = [
        {
            "which": i,
            "start": s["start"],
            "duration": s["duration"],
            "index_in_bar": i % 4,
            "seg": s,
            "all_neighbors": [],
            "neighbors": [],
            "reach": n - i,
        }
        for i, s in enumerate(segments)
    ]

    for b1 in beats:
        edges: list[tuple[float, int]] = []
        s1 = b1["seg"]
        pos1 = b1["index_in_bar"]
        w1 = b1["which"]
        for b2 in beats:
            if b2["which"] == w1 or b2["index_in_bar"] != pos1:
                continue
            d = _seg_distance(s1, b2["seg"])
            if d < max_threshold:
                edges.append((d, b2["which"]))
        edges.sort(key=lambda e: e[0])
        b1["all_neighbors"] = edges[:max_branches]

    # Dynamic threshold stepping from 10 to 80 until >= 1/6 of beats branch
    target_branch_count = n / 6.0
    threshold = 10.0
    while threshold < max_threshold:
        count = 0
        for b in beats:
            b["neighbors"] = [e for e in b["all_neighbors"] if e[0] <= threshold]
            if b["neighbors"]:
                count += 1
        if count >= target_branch_count:
            break
        threshold += 5.0
    else:
        for b in beats:
            b["neighbors"] = [e for e in b["all_neighbors"] if e[0] <= threshold]

    # Ensure a strong backward branch exists for seamless infinite looping
    longest_back = 0
    for i, b in enumerate(beats):
        for _, dest in b["neighbors"]:
            longest_back = max(longest_back, i - dest)
    lbb_pct = (longest_back * 100.0) / n
    back_limit = 65.0 if lbb_pct < 50.0 else 55.0
    back_cands: list[tuple[float, int, tuple[float, int]]] = []
    for i, b in enumerate(beats):
        for edge in b["all_neighbors"]:
            dist, dest = edge
            if i > dest and dist < back_limit:
                back_cands.append(((i - dest) * 100.0 / n, i, edge))
    if back_cands:
        back_cands.sort(key=lambda x: -x[0])
        _, bi, edge = back_cands[0]
        if edge[0] > threshold and edge not in beats[bi]["neighbors"]:
            beats[bi]["neighbors"].append(edge)

    # Calculate reachability
    for _ in range(1000):
        changed_any = 0
        for i, b in enumerate(beats):
            changed = False
            for _, dest in b["neighbors"]:
                if beats[dest]["reach"] > b["reach"]:
                    b["reach"] = beats[dest]["reach"]
                    changed = True
            if i + 1 < n and beats[i + 1]["reach"] > b["reach"]:
                b["reach"] = beats[i + 1]["reach"]
                changed = True
            if changed:
                changed_any += 1
                r_val = b["reach"]
                for j in range(i):
                    beats[j]["reach"] = max(beats[j]["reach"], r_val)
        if not changed_any:
            break

    # Find best last branch point
    last_branch_idx = 0
    longest_reach = 0.0
    for i in range(n - 1, -1, -1):
        b = beats[i]
        dist_to_end = n - i
        reach_pct = ((b["reach"] - dist_to_end) * 100.0) / n
        if reach_pct > longest_reach and b["neighbors"]:
            longest_reach = reach_pct
            last_branch_idx = i
            if reach_pct >= 50.0:
                break

    if last_branch_idx == 0:
        return None

    # Filter out branches that jump to or past last_branch_idx
    for i in range(last_branch_idx):
        beats[i]["neighbors"] = [e for e in beats[i]["neighbors"] if e[1] < last_branch_idx]

    jumps = [
        {
            "exit": round(b["start"], 3),
            "enter": round(beats[dest]["start"], 3),
            "distance": round(dist, 3),
            "score": round(max(0.0, 1.0 - dist / 100.0), 4),
        }
        for b in beats[:last_branch_idx + 1]
        for dist, dest in b["neighbors"]
    ]
    if not jumps:
        return None
    return {
        "bpm": round(bpm, 2),
        "beats": [round(b["start"], 3) for b in beats],
        "last_branch": round(beats[last_branch_idx]["start"], 3),
        "overlap": round(240.0 / max(bpm, 1.0), 3),
        "jumps": jumps,
    }


def analyze_pcm(samples: Sequence[float], sample_rate: int = SAMPLE_RATE) -> dict | None:
    """Pure, deterministic beat detection + EternalJukebox jump plan on mono float PCM samples in [-1, 1]."""
    if sample_rate <= 0 or len(samples) < sample_rate * 2:
        return None
    max_samples = sample_rate * MAX_ANALYSIS_SECONDS
    if len(samples) > max_samples:
        samples = samples[:max_samples]
    env, fps = _onset_envelope(samples, sample_rate)
    if not env:
        return None
    tempo = _estimate_tempo(env, fps)
    if tempo is None:
        return None
    bpm, period, confidence = tempo
    beat_times = _track_beats_dp(env, period, fps)
    if len(beat_times) < 9:
        return None
    segments, mean_feats = _describe_beats(samples, beat_times, sample_rate, confidence)
    plan = _jukebox_plan(segments, bpm)
    if plan is None:
        return None
    plan["features"] = mean_feats
    return plan


def decode_audio_pcm(
    file_path: Path,
    sample_rate: int = SAMPLE_RATE,
    max_seconds: int = MAX_ANALYSIS_SECONDS,
) -> tuple[array.array | None, str | None]:
    """Decode local audio file to mono f32le PCM using ffmpeg with bounded time and output size."""
    cmd = [
        "ffmpeg",
        "-nostdin",
        "-v",
        "error",
        "-i",
        str(file_path),
        "-map",
        "0:a:0",
        "-vn",
        "-sn",
        "-dn",
        "-t",
        str(max_seconds),
        "-ac",
        "1",
        "-ar",
        str(sample_rate),
        "-f",
        "f32le",
        "pipe:1",
    ]
    try:
        proc = subprocess.run(
            cmd,
            capture_output=True,
            timeout=FFMPEG_TIMEOUT_S,
            check=False,
        )
    except FileNotFoundError:
        return None, "ffmpeg is not available"
    except subprocess.TimeoutExpired:
        return None, "Audio analysis timed out"
    except OSError:
        return None, "Could not launch ffmpeg"
    if proc.returncode != 0 or not proc.stdout:
        return None, "Audio decoding failed"
    raw = proc.stdout
    usable = len(raw) - (len(raw) % 4)
    if usable <= 0:
        return None, "Audio decoding returned empty PCM"
    samples = array.array("f")
    samples.frombytes(raw[:usable])
    return samples, None


def plan_for_track(store, video_id: str, file_path: Path | None) -> dict:
    """Return cached or freshly computed Smart Repeat plan for a local track, or an available=False payload."""
    if file_path is None:
        return {"available": False, "video_id": video_id, "reason": "Track is not downloaded locally"}
    try:
        st = os.stat(file_path)
    except OSError:
        return {"available": False, "video_id": video_id, "reason": "Audio file is unavailable"}
    file_size = int(st.st_size)
    mtime_ms = int(st.st_mtime * 1000)

    cached = store.get_smart_repeat(video_id, file_size, mtime_ms)
    if cached is not None:
        return {"available": True, "video_id": video_id, **cached}

    samples, err = decode_audio_pcm(file_path)
    if err or samples is None:
        return {"available": False, "video_id": video_id, "reason": err or "Audio decoding failed"}

    result = analyze_pcm(samples, SAMPLE_RATE)
    if result is None:
        return {"available": False, "video_id": video_id, "reason": "Could not detect a steady beat"}

    features = result.pop("features", None)
    store.put_smart_repeat(video_id, file_size, mtime_ms, result["bpm"], features, result)
    return {"available": True, "video_id": video_id, **result}
