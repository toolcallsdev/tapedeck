#!/usr/bin/env bash
# Builds the server runtime the Linux and Windows apps carry: resources/runtime-x86_64.tar.gz + runtime-x86_64.json.
#   build-runtime.sh linux     (on Linux x86_64)
#   build-runtime.sh windows   (on Windows x86_64, in Git Bash)
# The same runtime as build-dmg.sh's: python-build-standalone, tapedeck and ytmusicapi from sha256-checked GitHub
# archives, every dependency installed with --require-hashes. The pins (Python, TD_REV, YTM_*) are read from
# build-dmg.sh, so the three platforms never drift apart. Writes only under $ROOT; prints the resources folder last.
set -euo pipefail
OS="${1:?usage: build-runtime.sh linux|windows}"
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$REPO/player/packaging"
ROOT="${TAPEDECK_BUILD_ROOT:-$REPO/player/target/runtime-build}"
pin() { sed -n "s/^$1=\"\{0,1\}\([^\" ]*\)\"\{0,1\}.*/\1/p" "$PKG/build-dmg.sh" | head -1; }
PY_TAG="$(pin PY_TAG)"; PY_VER="$(pin PY_VER)"
YTM_REV="$(pin YTM_REV)"; YTM_VER="$(pin YTM_VER)"; YTM_TGZ_SHA256="$(pin YTM_TGZ_SHA256)"; YTM_WHL_SHA256="$(pin YTM_WHL_SHA256)"
TD_REV="$(pin TD_REV)"; TD_TGZ_SHA256="$(pin TD_TGZ_SHA256)"
for v in PY_TAG PY_VER YTM_REV YTM_VER YTM_TGZ_SHA256 YTM_WHL_SHA256 TD_REV TD_TGZ_SHA256; do
  [ -n "${!v}" ] || { echo "could not read $v from build-dmg.sh" >&2; exit 2; }
done
# sha256 of each python-build-standalone archive, from the release's SHA256SUMS (tag $PY_TAG, Python $PY_VER).
case "$OS" in
  linux)   TRIPLE=x86_64-unknown-linux-gnu; PY_SHA256=6b9a3ca15bd1a14613d89ad374d7bd2e020e7a5ac7df2ad0159fd10d8605a182
           PYREL=bin/python3; DENO=bin/deno ;;
  windows) TRIPLE=x86_64-pc-windows-msvc;   PY_SHA256=cf57a88854708ab4db73fbc025cad94bc690edf199302e64c6dcad5723417382
           PYREL=python.exe;  DENO=Scripts/deno.exe ;;
  *) echo "usage: build-runtime.sh linux|windows" >&2; exit 2 ;;
esac
[ "$PY_TAG/$PY_VER" = 20261201/3.13.18 ] || { echo "build-dmg.sh moved to Python $PY_VER+$PY_TAG: update PY_SHA256 here" >&2; exit 2; }
sha_ok() { echo "$1  $2" | sha256sum -c -; }
# Downloads land under a temporary name first, so a killed download never looks finished next time.
get() { [ -f "$1" ] || { curl -fsSL --retry 3 -o "$1.part" "$2" && mv "$1.part" "$1"; }; }

BUILD_ID="${TAPEDECK_BUILD_ID:-$(date -u +%Y%m%d%H%M%S)}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/player/Cargo.toml" | head -1)"
OUT="$ROOT/stage/$BUILD_ID"
RT="$OUT/runtime"
mkdir -p "$ROOT/dl" "$OUT/src" "$OUT/wheels" "$OUT/resources" "$RT"

# 1. Python (python-build-standalone, relocatable)
PY_FILE="cpython-${PY_VER}+${PY_TAG}-${TRIPLE}-install_only_stripped.tar.gz"
get "$ROOT/dl/$PY_FILE" "https://github.com/astral-sh/python-build-standalone/releases/download/${PY_TAG}/cpython-${PY_VER}%2B${PY_TAG}-${TRIPLE}-install_only_stripped.tar.gz"
sha_ok "$PY_SHA256" "$ROOT/dl/$PY_FILE"
tar -xzf "$ROOT/dl/$PY_FILE" -C "$RT" --strip-components 1
PY="$RT/$PYREL"

# 2. tapedeck + locked deps + yt-dlp's challenge solver, every file sha256-checked (see build-dmg.sh step 2).
export UV_REQUIRE_HASHES=1
TD_TGZ="tapedeck-$TD_REV.tar.gz"
get "$ROOT/dl/$TD_TGZ" "https://github.com/codeclawd/tapedeck/archive/$TD_REV.tar.gz"
sha_ok "$TD_TGZ_SHA256" "$ROOT/dl/$TD_TGZ"
tar -xzf "$ROOT/dl/$TD_TGZ" -C "$OUT/src"
SRC="$OUT/src/tapedeck-$TD_REV"
grep -q "ytmusicapi?rev=$YTM_REV" "$SRC/uv.lock" || { echo "uv.lock no longer pins ytmusicapi at $YTM_REV" >&2; exit 1; }
(cd "$SRC" && uv export --frozen --no-dev --no-emit-project --no-emit-package ytmusicapi --format requirements.txt -o "$OUT/requirements.txt")
if grep -nE ' @ |git\+' "$OUT/requirements.txt"; then echo "uv.lock has a direct reference this script does not hash-check" >&2; exit 1; fi
LOCK_YTDLP="$(sed -n 's/^yt-dlp==\([^ ]*\).*/\1/p' "$OUT/requirements.txt")"
PIN_YTDLP="$(sed -n 's/^yt-dlp==\([^ ]*\).*/\1/p' "$PKG/runtime-extras.txt")"
[ -n "$LOCK_YTDLP" ] && [ "$LOCK_YTDLP" = "$PIN_YTDLP" ] || { echo "yt-dlp $LOCK_YTDLP in uv.lock, $PIN_YTDLP in runtime-extras.txt" >&2; exit 1; }

YTM_TGZ="ytmusicapi-$YTM_REV.tar.gz"
get "$ROOT/dl/$YTM_TGZ" "https://github.com/sigma67/ytmusicapi/archive/$YTM_REV.tar.gz"
sha_ok "$YTM_TGZ_SHA256" "$ROOT/dl/$YTM_TGZ"
tar -xzf "$ROOT/dl/$YTM_TGZ" -C "$OUT/src"
(cd "$PKG" && SOURCE_DATE_EPOCH=1764720000 SETUPTOOLS_SCM_PRETEND_VERSION_FOR_YTMUSICAPI="$YTM_VER" \
  uv build --wheel --python "$PY" --require-hashes -b build-constraints.txt --out-dir "$OUT/wheels" "$OUT/src/ytmusicapi-$YTM_REV")
YTM_WHL="$OUT/wheels/ytmusicapi-$YTM_VER-py3-none-any.whl"
# sha256 of the RECORD inside the wheel whose whole-file hash is YTM_WHL_SHA256 (built on Linux, 2026-12-08).
YTM_RECORD_SHA256=91e989d095313adb3032c69ee3af98cca0e622ea42f4badeaa449307019ff2ca
if [ "$OS" = windows ]; then
  # Windows stores other file-mode bits in the zip, so the wheel file differs while its contents do not. RECORD
  # holds the sha256 of every file: the pinned RECORD, plus every file present and matching it, is the same wheel.
  "$PY" -I - "$YTM_WHL" "$YTM_RECORD_SHA256" <<'PYEOF'
import base64, csv, hashlib, io, sys, zipfile
z = zipfile.ZipFile(sys.argv[1])
rec_name = next(n for n in z.namelist() if n.endswith(".dist-info/RECORD"))
rec = z.read(rec_name)
assert hashlib.sha256(rec).hexdigest() == sys.argv[2], "the wheel's RECORD differs from the pinned one"
listed = {r[0]: r[1] for r in csv.reader(io.StringIO(rec.decode())) if r and r[0] != rec_name}
assert set(z.namelist()) == set(listed) | {rec_name}, "the wheel holds files RECORD does not list"
for name, h in listed.items():
    algo, digest = h.split("=", 1)
    got = base64.urlsafe_b64encode(hashlib.sha256(z.read(name)).digest()).rstrip(b"=").decode()
    assert algo == "sha256" and got == digest, f"{name} differs from RECORD"
print("ytmusicapi wheel: every file matches the pinned RECORD")
PYEOF
else
  sha_ok "$YTM_WHL_SHA256" "$YTM_WHL"
fi
uri() { "$PY" -I -c 'import pathlib, sys; print(pathlib.Path(sys.argv[1]).resolve().as_uri())' "$1"; }
printf 'ytmusicapi @ %s --hash=sha256:%s\n' "$(uri "$YTM_WHL")" "$YTM_WHL_SHA256" > "$OUT/local-wheels.txt"
(cd "$PKG" && uv build --wheel --python "$PY" --require-hashes -b build-constraints.txt --out-dir "$OUT/wheels" "$SRC")
TD_WHL="$(ls "$OUT/wheels"/tapedeck-*-py3-none-any.whl)"
printf 'tapedeck @ %s --hash=sha256:%s\n' "$(uri "$TD_WHL")" "$(sha256sum "$TD_WHL" | cut -d' ' -f1)" >> "$OUT/local-wheels.txt"

uv pip install --python "$PY" --python-platform "$TRIPLE" --break-system-packages --require-hashes \
  --no-deps --no-build --compile-bytecode -r "$OUT/requirements.txt" -r "$PKG/runtime-extras.txt" -r "$OUT/local-wheels.txt"
uv pip check --python "$PY" --python-platform "$TRIPLE"
"$PY" -I -c 'import platform, tapedeck.server, yt_dlp, yt_dlp_ejs, ytmusicapi, mutagen, certifi; print("imports ok", platform.system(), platform.machine())'
"$RT/$DENO" --version | head -1 | grep -q '^deno 2\.'
YTDLP_VER="$("$PY" -I -c 'import importlib.metadata as m; print(m.version("yt-dlp"))' | tr -d '\r')"

# 3. Pack. "arch" is part of the stamp the app compares (local.rs runtime_stamp); the app unpacks this archive
#    in-process (local.rs untar_gz).
printf '{"version":"%s","build":"%s","arch":"x86_64","os":"%s","python":"%s","yt_dlp":"%s"}\n' \
  "$VERSION" "$BUILD_ID" "$OS" "$PY_VER" "$YTDLP_VER" > "$RT/RUNTIME.json"
tar -C "$RT" -czf "$OUT/resources/runtime-x86_64.tar.gz" .
cp "$RT/RUNTIME.json" "$OUT/resources/runtime-x86_64.json"
echo "$OUT/resources"
