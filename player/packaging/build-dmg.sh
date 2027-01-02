#!/usr/bin/env bash
# Builds Tapedeck-<version>-<build>.dmg. Every download, cache and build file stays under $ROOT (main disk is nearly full).
# TAPEDECK_BREAK_RUNTIME=1 builds a runtime without tapedeck itself (test-only, for the rollback check).
# Contract assertion 2: the build runs with HOME="$ROOT/home" (toolchain paths set explicitly), inside the macOS
# sandbox profile build-sandbox.sb, which denies every file write outside $ROOT and $CARGO_HOME. A tool that writes
# to the main disk anyway gets "Operation not permitted" and the build stops, with no DMG in $ROOT/dist.
# Universal (owner decision 2026-12-03): one tapedeck-player with arm64 and x86_64 slices (lipo), and one runtime per
# CPU, Resources/runtime-<arch>.tar.xz + runtime-<arch>.json; the app unpacks the one for its own CPU.
# The x86_64 runtime is installed and checked with its own python under Rosetta, so the build host is Apple silicon.
# One-time setup, outside the sandbox (it writes to RUSTUP_HOME, which the sandbox only reads):
#   rustup target add x86_64-apple-darwin
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
# Self-update (desktop/src/update.rs, RELEASING.md): the app compiles in tapedeck-update.pub. With the placeholder
# key the app can never update itself, and TAPEDECK_TEST_UPDATE_PUBKEY would compile in update-e2e.sh's test key.
[ -z "${TAPEDECK_TEST_UPDATE_PUBKEY:-}" ] || { echo "unset TAPEDECK_TEST_UPDATE_PUBKEY: it is for update-e2e.sh only" >&2; exit 2; }
if grep -q PLACEHOLDER "$REPO/player/packaging/tapedeck-update.pub" && [ "${TAPEDECK_ALLOW_NO_UPDATE_KEY:-}" != 1 ]; then
  echo "player/packaging/tapedeck-update.pub is the placeholder: do the one-time key setup in RELEASING.md," >&2
  echo "or set TAPEDECK_ALLOW_NO_UPDATE_KEY=1 to build an app that can't update itself" >&2
  exit 2
fi
# Build root: everything the build downloads or writes lives here (default: under the git-ignored player/target).
ROOT="${TAPEDECK_BUILD_ROOT:-$REPO/player/target/dmg-build}"
ARCHES="arm64 x86_64"
PY_TAG=20261201
PY_VER=3.13.18
# sha256 of each python-build-standalone archive, from the release's SHA256SUMS.
PY_SHA256_arm64="268742d897c489ab565f7d6d00079ddf27cf5960abae4901dfb9abe51a774474"
PY_SHA256_x86_64="da5273ffab2c8ea9dcade58c3f9fbf9df8cc43c7838b7d1e65b0a00b8c2e4e06"
for a in $ARCHES; do
  v="PY_SHA256_$a"; [[ "${!v}" =~ ^[0-9a-f]{64}$ ]] || { echo "set $v from the release SHA256SUMS" >&2; exit 2; }
done
triple() { case "$1" in arm64) echo aarch64-apple-darwin ;; x86_64) echo x86_64-apple-darwin ;; esac; }
# Wheels, the app and every Mach-O check target macOS 13 (Info.plist LSMinimumSystemVersion); uv reads this too.
export MACOSX_DEPLOYMENT_TARGET=13.0
BREAK="${TAPEDECK_BREAK_RUNTIME:-0}"

# rustup finds its toolchains through RUSTUP_HOME (default ~/.rustup), so it is fixed before HOME moves.
export RUSTUP_HOME="${RUSTUP_HOME:-$(rustup show home)}"
REAL_HOME="${TAPEDECK_REAL_HOME:-$HOME}"; export TAPEDECK_REAL_HOME="$REAL_HOME"
export HOME="$ROOT/home"
export TMPDIR="$ROOT/tmp" UV_CACHE_DIR="$ROOT/uv-cache" UV_PYTHON_INSTALL_DIR="$ROOT/uv-python" XDG_CACHE_HOME="$ROOT/cache"
export CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}" CARGO_TARGET_DIR="$ROOT/target"
# Apple's tool shims (/usr/bin/otool, lipo, cc, ...) run through xcrun, which writes a lookup cache in the user's
# temp folder; inside the sandbox that write is denied, and each denial prints "Operation not permitted". So the
# toolchain and SDK are found once through xcode-select (read-only) and the real binaries are called by path.
DEV="$(xcode-select -p)"
TC="$DEV/usr/bin"; [ -d "$DEV/Toolchains/XcodeDefault.xctoolchain/usr/bin" ] && TC="$DEV/Toolchains/XcodeDefault.xctoolchain/usr/bin"
SDKROOT=""
for s in "$DEV/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk" "$DEV/SDKs/MacOSX.sdk"; do [ -d "$s" ] && { SDKROOT="$s"; break; }; done
[ -n "$SDKROOT" ] && [ -x "$TC/clang" ] && [ -x "$TC/otool" ] && [ -x "$TC/lipo" ] \
  || { echo "no Xcode or Command Line Tools toolchain and macOS SDK under $DEV" >&2; exit 2; }
export DEVELOPER_DIR="$DEV" SDKROOT CC="$TC/clang" CXX="$TC/clang++" AR="$TC/ar"
export CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER="$TC/clang" CARGO_TARGET_X86_64_APPLE_DARWIN_LINKER="$TC/clang"
OTOOL="$TC/otool"; LIPO="$TC/lipo"
# Every build re-runs itself inside the sandbox. Inside, it proves the sandbox is in force by trying to create a
# file outside $ROOT (in this user's temp folder); if that succeeds, it refuses to build. A caller that sets
# TAPEDECK_SANDBOX_TRIED=1 to skip the re-run therefore gets a refusal, not an unsandboxed build.
if [ "${TAPEDECK_SANDBOX_TRIED:-}" != 1 ]; then
  TAPEDECK_SANDBOX_TRIED=1 exec /usr/bin/sandbox-exec -f "$REPO/player/packaging/build-sandbox.sb" \
    -D ROOT="$ROOT" -D CARGO_HOME="$CARGO_HOME" "$BASH" "$0" "$@"
fi
# Only a "not permitted" denial of a new, unique file counts as proof; any other failure (a planted file, a missing
# folder, a shadowed getconf) refuses the build too.
probe="$(/usr/bin/getconf DARWIN_USER_TEMP_DIR)tapedeck-sandbox-probe.$$.$RANDOM$RANDOM"
if [ -e "$probe" ]; then echo "sandbox probe path already exists; refusing to build" >&2; exit 2; fi
if probe_err="$( { : > "$probe"; } 2>&1 )"; then
  mv "$probe" "$REAL_HOME/.Trash/" 2>/dev/null || true
  echo "the build sandbox is not in force (a write outside \$ROOT succeeded); refusing to build" >&2; exit 2
fi
case "$probe_err" in
  *"Operation not permitted"*) ;;
  *) echo "sandbox probe failed for another reason ($probe_err); refusing to build" >&2; exit 2 ;;
esac
echo "inside build-sandbox.sb: file writes outside $ROOT and $CARGO_HOME are denied (HOME=$HOME)"
BUILD_ID="${TAPEDECK_BUILD_ID:-$(date +%Y%m%d%H%M%S)}"
VERSION="$(sed -n 's/^version = "\(.*\)"/\1/p' "$REPO/player/Cargo.toml" | head -1)"
OUT="$ROOT/stage/$BUILD_ID"          # a fresh folder per build: nothing is ever deleted
mkdir -p "$HOME" "$TMPDIR" "$UV_CACHE_DIR" "$XDG_CACHE_HOME" "$ROOT/dl" "$ROOT/dist" "$OUT/dmg"

# 1. Python (python-build-standalone, relocatable), one per CPU in $OUT/runtime-<arch>
for a in $ARCHES; do
  PY_FILE="cpython-${PY_VER}+${PY_TAG}-$(triple "$a")-install_only_stripped.tar.gz"
  PY_URL="https://github.com/astral-sh/python-build-standalone/releases/download/${PY_TAG}/cpython-${PY_VER}%2B${PY_TAG}-$(triple "$a")-install_only_stripped.tar.gz"
  [ -f "$ROOT/dl/$PY_FILE" ] || aria2c -x16 -s16 --enable-rpc=false -d "$ROOT/dl" -o "$PY_FILE" "$PY_URL"
  v="PY_SHA256_$a"; echo "${!v}  $ROOT/dl/$PY_FILE" | shasum -a 256 -c -
  mkdir -p "$OUT/runtime-$a"
  tar -xzf "$ROOT/dl/$PY_FILE" -C "$OUT/runtime-$a" --strip-components 1
done
# The two wheels the script builds itself are pure Python; this Mac's own runtime builds them once for both.
PY="$OUT/runtime-arm64/bin/python3"

# 2. tapedeck + locked deps + yt-dlp's challenge solver (yt-dlp-ejs) + native JavaScriptCore helper. Every file is sha256-checked:
#    UV_REQUIRE_HASHES=1 makes uv refuse any requirement without a hash, every install and build below also passes
#    --require-hashes, and the guard at the top of step 2 stops the build if one of them does not.
#    ytmusicapi is a git pin in uv.lock (uv cannot hash-check git): its GitHub archive for YTM_REV is sha256-checked,
#    built with hash-pinned setuptools/setuptools-scm, and the wheel itself is sha256-checked (the build is reproducible).
#    The server (tapedeck) and its uv.lock come from this checkout ($REPO), staged into $OUT/src/tapedeck so the build
#    never writes to $REPO or packs caches/build output. uv.lock must lock a yt-dlp that solves YouTube's challenges.
if grep -nE '^[^#]*uv (pip install|pip sync|build) ' "$0" | grep -v -e '--require-hashes'; then
  echo "every uv install and build in this script must pass --require-hashes" >&2; exit 2
fi
export UV_REQUIRE_HASHES=1
PKG="$REPO/player/packaging"
YTM_REV=86fcd17ee3ff0d19bc807558d4e1a637df395143
YTM_VER="1.12.4.dev9+g86fcd17ee"   # setuptools-scm's version for YTM_REV (the wheel hash below depends on it)
YTM_TGZ="ytmusicapi-$YTM_REV.tar.gz"
YTM_TGZ_SHA256="deab33964b3f97159e90512bba4bf673e9b930e6dc40d8431c30ec9981e224bf"
YTM_WHL_SHA256="aa826d171a55b9e58730148120f348992080ffdf66585f332d74392ec634f7e3"
SRC="$OUT/src/tapedeck"
mkdir -p "$SRC" "$OUT/wheels"
# Stage server inputs without caches/build output; $REPO stays read-only inside the sandbox.
COPYFILE_DISABLE=1 tar -C "$REPO" --exclude='__pycache__' --exclude='*.pyc' --exclude='*.pyo' \
  --exclude='.DS_Store' --exclude='*.egg-info' \
  -cf - pyproject.toml uv.lock README.md LICENSE src | tar -C "$SRC" -xf -
grep -q "ytmusicapi?rev=$YTM_REV" "$SRC/uv.lock" || { echo "uv.lock no longer pins ytmusicapi at $YTM_REV: update YTM_* here" >&2; exit 1; }
(cd "$SRC" && uv export --frozen --no-dev --no-emit-project --no-emit-package ytmusicapi --format requirements.txt -o "$OUT/requirements.txt")
if grep -nE ' @ |git\+' "$OUT/requirements.txt"; then echo "uv.lock has a direct reference this script does not hash-check" >&2; exit 1; fi
LOCK_YTDLP="$(sed -n 's/^yt-dlp==\([^ ]*\).*/\1/p' "$OUT/requirements.txt")"
PIN_YTDLP="$(sed -n 's/^yt-dlp==\([^ ]*\).*/\1/p' "$PKG/runtime-extras.txt")"
[ -n "$LOCK_YTDLP" ] && [ "$LOCK_YTDLP" = "$PIN_YTDLP" ] || { echo "yt-dlp $LOCK_YTDLP in uv.lock, $PIN_YTDLP in runtime-extras.txt: regenerate runtime-extras.txt" >&2; exit 1; }

[ -f "$ROOT/dl/$YTM_TGZ" ] || aria2c -x16 -s16 --enable-rpc=false -d "$ROOT/dl" -o "$YTM_TGZ" "https://github.com/sigma67/ytmusicapi/archive/$YTM_REV.tar.gz"
echo "$YTM_TGZ_SHA256  $ROOT/dl/$YTM_TGZ" | shasum -a 256 -c -
tar -xzf "$ROOT/dl/$YTM_TGZ" -C "$OUT/src"
# uv splits -b paths on spaces and ROOT has one, so each build runs in $PKG with a relative constraints path.
(cd "$PKG" && SOURCE_DATE_EPOCH=1764720000 SETUPTOOLS_SCM_PRETEND_VERSION_FOR_YTMUSICAPI="$YTM_VER" \
  uv build --wheel --python "$PY" --require-hashes -b build-constraints.txt --out-dir "$OUT/wheels" "$OUT/src/ytmusicapi-$YTM_REV")
YTM_WHL="$OUT/wheels/ytmusicapi-$YTM_VER-py3-none-any.whl"
echo "$YTM_WHL_SHA256  $YTM_WHL" | shasum -a 256 -c -
uri() { "$PY" -I -c 'import pathlib, sys; print(pathlib.Path(sys.argv[1]).as_uri())' "$1"; }
printf 'ytmusicapi @ %s --hash=sha256:%s\n' "$(uri "$YTM_WHL")" "$YTM_WHL_SHA256" > "$OUT/local-wheels.txt"
if [ "$BREAK" != 1 ]; then
  (cd "$PKG" && uv build --wheel --python "$PY" --require-hashes -b build-constraints.txt --out-dir "$OUT/wheels" "$SRC")
  TD_WHL="$(ls "$OUT/wheels"/tapedeck-*-py3-none-any.whl)"
  printf 'tapedeck @ %s --hash=sha256:%s\n' "$(uri "$TD_WHL")" "$(shasum -a 256 "$TD_WHL" | cut -d' ' -f1)" >> "$OUT/local-wheels.txt"
fi
# macOS solves YouTube JS challenges via the native JavaScriptCore helper ($RT/bin/tapedeck-jsc) instead of bundling
# the ~100 MB Deno wheel; Linux and Windows still install runtime-extras.txt verbatim (including deno).
awk '/^deno==/ {skip=1; next} skip && /^[ \t]/ {next} {skip=0; print}' "$PKG/runtime-extras.txt" > "$OUT/runtime-extras-mac.txt"
grep -q '^yt-dlp-ejs==' "$OUT/runtime-extras-mac.txt" || { echo "runtime-extras-mac.txt missing yt-dlp-ejs" >&2; exit 1; }
! grep -q '^deno==' "$OUT/runtime-extras-mac.txt" || { echo "deno must be excluded from Mac runtime" >&2; exit 1; }

# x86_64: uv.lock's cryptography has no Intel macOS wheel, so its entry is swapped for the hash-pinned 48.0.1 in
# runtime-x86_64-overrides.txt (owner decision 2026-12-03; the reasons and advisories are in that file).
LOCK_CRYPTO="$(sed -n 's/^cryptography==\([^ ]*\).*/\1/p' "$OUT/requirements.txt")"
awk '/^cryptography==/ {skip=1; next} skip && /^[ \t]/ {next} {skip=0; print}' "$OUT/requirements.txt" > "$OUT/requirements-x86_64.txt"
cat "$PKG/runtime-x86_64-overrides.txt" >> "$OUT/requirements-x86_64.txt"
for a in $ARCHES; do
  RT="$OUT/runtime-$a"
  REQ="$OUT/requirements.txt"; [ "$a" != x86_64 ] || REQ="$OUT/requirements-x86_64.txt"
  run() { if [ "$a" = x86_64 ]; then arch -x86_64 "$@"; else "$@"; fi; }   # x86_64 runs under Rosetta here
  # --no-deps: the three files list every package (uv pip check proves it); tapedeck's own metadata still names the
  # git URL. --python-platform picks the wheels for this runtime's CPU and macOS 13 (MACOSX_DEPLOYMENT_TARGET).
  uv pip install --python "$RT/bin/python3" --python-platform "$(triple "$a")" --break-system-packages --require-hashes \
    --no-deps --no-build --compile-bytecode -r "$REQ" -r "$OUT/runtime-extras-mac.txt" -r "$OUT/local-wheels.txt"
  uv pip check --python "$RT/bin/python3" --python-platform "$(triple "$a")"
  [ ! -e "$RT/bin/deno" ] || { echo "runtime-$a must not bundle deno" >&2; exit 1; }

  # Native macOS JavaScriptCore challenge runner for this CPU, targeting macOS 13.
  "$TC/clang" -fobjc-arc -O2 -Wall -Wextra -arch "$a" -mmacosx-version-min=13.0 \
    -isysroot "$SDKROOT" -framework Foundation -framework JavaScriptCore \
    "$PKG/jsc/tapedeck_jsc.m" -o "$RT/bin/tapedeck-jsc"

  # Prune unused Tcl/Tk, GUI/idle/turtle, stdlib tests, pydoc data, ensurepip and C headers before the smoke import
  # and Mach-O signing.
  rm -rf \
    "$RT"/lib/libtcl* "$RT"/lib/libtk* \
    "$RT"/lib/tcl* "$RT"/lib/tk* \
    "$RT"/lib/itcl* "$RT"/lib/tdbc* "$RT"/lib/thread* \
    "$RT"/lib/python3.13/lib-dynload/_tkinter* \
    "$RT"/lib/python3.13/tkinter "$RT"/lib/python3.13/idlelib \
    "$RT"/lib/python3.13/turtle* "$RT"/lib/python3.13/ensurepip \
    "$RT"/lib/python3.13/pydoc_data "$RT"/lib/python3.13/test \
    "$RT"/include/python3.13

  YTDLP_VER="$(run "$RT/bin/python3" -I -c 'import importlib.metadata as m; print(m.version("yt-dlp"))')"
  CRYPTO_VER="$(run "$RT/bin/python3" -I -c 'import importlib.metadata as m; print(m.version("cryptography"))')"
  echo "runtime-$a: cryptography $CRYPTO_VER (uv.lock: $LOCK_CRYPTO)"
  [ "$a" = x86_64 ] || [ "$CRYPTO_VER" = "$LOCK_CRYPTO" ] || { echo "runtime-$a must use the locked cryptography" >&2; exit 1; }
  if [ "$BREAK" != 1 ]; then
    run "$RT/bin/python3" -I -c '
import platform, tapedeck.jsc_mac, tapedeck.server, yt_dlp, yt_dlp_ejs, ytmusicapi, mutagen, certifi
assert tapedeck.jsc_mac.find_jsc_binary(), "tapedeck-jsc not found in bundled runtime"
inner = tapedeck.server.create_app({"owner": "smoke", "agent": "smoke-a"}, prewarm=False)
while hasattr(inner, "app"):
    inner = inner.app
routes = {getattr(r, "path", None) for r in inner.routes}
missing = sorted({"/api/my/playlists", "/api/my/playlists/import", "/api/my/import", "/api/profile"} - routes)
assert not missing, f"bundled server missing routes: {missing}"
print("imports ok", platform.machine())'
  fi
  run "$RT/bin/tapedeck-jsc" --version | head -1 | grep -q '^tapedeck-jsc 1\.'
  [ "$(printf 'console.log(JSON.stringify({ok: 2 + 2}))\n' | run "$RT/bin/tapedeck-jsc")" = '{"ok":4}' ] \
    || { echo "runtime-$a: tapedeck-jsc JS smoke eval failed" >&2; exit 1; }

  # 3. Every Mach-O has a slice for this CPU that needs at most macOS 13, and carries a valid signature (Apple silicon
  # never runs unsigned code). A universal file adds one "<path> (for architecture …)" line per slice; only the
  # file's own line counts. (LC_ALL=C: `file` prints raw bytes of what it guesses at, which are not UTF-8.)
  find "$RT" -type f -print0 | xargs -0 file --no-pad | LC_ALL=C awk -F': ' '/Mach-O/ && !/ \(for architecture [^)]*\):/ {print $1}' > "$OUT/macho-$a.txt"
  while IFS= read -r f; do
    minos="$("$OTOOL" -arch "$a" -l "$f" | awk '/LC_BUILD_VERSION|LC_VERSION_MIN_MACOSX/ {c=1} c && $1 ~ /^(minos|version)$/ {print $2; exit}')"
    [ -n "$minos" ] && [ "$(printf '%s\n13.0\n' "$minos" | sort -V | tail -1)" = 13.0 ] || { echo "$f: no $a slice for macOS 13 (minos '$minos')" >&2; exit 1; }
  done < "$OUT/macho-$a.txt"
  while IFS= read -r f; do codesign --verify "$f" 2>/dev/null || codesign --force --sign - "$f"; done < "$OUT/macho-$a.txt"
  while IFS= read -r f; do codesign --verify "$f" || { echo "bad signature: $f" >&2; exit 1; }; done < "$OUT/macho-$a.txt"

  # 4. Pack the runtime; "arch" is part of the stamp the app compares (local.rs runtime_stamp)
  printf '{"version":"%s","build":"%s","arch":"%s","python":"%s","yt_dlp":"%s"}\n' "$VERSION" "$BUILD_ID" "$a" "$PY_VER" "$YTDLP_VER" > "$RT/RUNTIME.json"
  tar -C "$RT" --no-mac-metadata --no-xattrs --no-acls -cJf "$OUT/runtime-$a.tar.xz" .
  if tar -tJf "$OUT/runtime-$a.tar.xz" | grep -q '/\._'; then echo "AppleDouble files leaked into the archive" >&2; exit 1; fi
done

# 5. App bundle: one universal tapedeck-player (rustup target add x86_64-apple-darwin, see the top)
for a in $ARCHES; do (cd "$REPO/player" && cargo build --release -p tapedeck-desktop --target "$(triple "$a")"); done
APP="$OUT/dmg/Tapedeck.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
"$LIPO" -create -output "$APP/Contents/MacOS/tapedeck-player" \
  "$CARGO_TARGET_DIR/aarch64-apple-darwin/release/tapedeck-player" "$CARGO_TARGET_DIR/x86_64-apple-darwin/release/tapedeck-player"
[ "$("$LIPO" -archs "$APP/Contents/MacOS/tapedeck-player")" = "x86_64 arm64" ] || { echo "tapedeck-player is not x86_64 + arm64" >&2; exit 1; }
sed -e "s/@VERSION@/$VERSION/" -e "s/@BUILD@/$BUILD_ID/" "$REPO/player/packaging/Info.plist.in" > "$APP/Contents/Info.plist"
plutil -lint "$APP/Contents/Info.plist"
for a in $ARCHES; do
  cp "$OUT/runtime-$a.tar.xz" "$APP/Contents/Resources/runtime-$a.tar.xz"
  cp "$OUT/runtime-$a/RUNTIME.json" "$APP/Contents/Resources/runtime-$a.json"
done
if [ -f "$REPO/player/packaging/AppIcon.icns" ]; then cp "$REPO/player/packaging/AppIcon.icns" "$APP/Contents/Resources/"; fi
codesign --force --sign - --identifier com.tapedeck.player "$APP"
codesign --verify --deep --strict --verbose=2 "$APP"

# 6. DMG with the drag-to-Applications layout
ln -s /Applications "$OUT/dmg/Applications"
DMG="$ROOT/dist/Tapedeck-$VERSION-$BUILD_ID.dmg"
hdiutil create -volname Tapedeck -srcfolder "$OUT/dmg" -format ULFO -o "$DMG"
echo "built $DMG ($(stat -f %z "$DMG") bytes)"
