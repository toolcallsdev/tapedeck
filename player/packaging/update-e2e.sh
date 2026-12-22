#!/usr/bin/env bash
# End-to-end check of the self-updater (desktop/src/update.rs) with the real app binary, a real DMG, a real minisign
# signature and a local HTTP server. It never touches /Applications, the owner's server, Application Support or
# the Keychain: the "installed" app is a fake bundle in a fresh folder, HOME points into that folder, and the app
# runs in the dev harness's quiet mode with an in-memory session.
#
#   player/packaging/update-e2e.sh            run every case
#   SHOT=1 player/packaging/update-e2e.sh     also capture the banner to player/target/shots/update-banner.png
#
# Cases: good (swaps and relaunches), tampered (DMG changed after signing, manifest checksum updated to match),
# badsig (signed by a key the app doesn't carry), readonly (the app's folder can't be written).
# Everything lives under player/target/update-e2e/ (git-ignored). The work folder ends in .noindex so Spotlight
# never indexes, and LaunchServices never registers, the fake bundles (they carry Tapedeck's bundle id).
set -euo pipefail
REPO="$(cd "$(dirname "$0")/../.." && pwd)"
PKG="$REPO/player/packaging"
E2E="$REPO/player/target/update-e2e"
KEYS="$REPO/player/target/update-keys"
W="$E2E/work.noindex/run-$(date +%Y%m%d%H%M%S)"
WWW="$W/www"
PORT="${PORT:-48731}"
ID=com.tapedeck.player
mkdir -p "$W" "$WWW" "$KEYS" "$REPO/player/target/shots"
fail() { echo "FAIL: $*" >&2; exit 1; }

# Throwaway keys (never committed): the app is built with test.pub; other.key signs the bad-signature case.
for k in test other; do
  [ -f "$KEYS/$k.key" ] || minisign -G -E -W -p "$KEYS/$k.pub" -s "$KEYS/$k.key" >/dev/null
done
TEST_PUBKEY="$(sed -n 2p "$KEYS/test.pub")"

# The app, with the throwaway public key compiled in instead of tapedeck-update.pub.
(cd "$REPO/player" && TAPEDECK_TEST_UPDATE_PUBKEY="$TEST_PUBKEY" cargo build -q -p tapedeck-desktop)
BIN="$REPO/player/target/debug/tapedeck-player"

# fake_app <dir> <version> <build>: a Tapedeck.app whose executable only records that it launched.
fake_app() {
  local app="$1/Tapedeck.app"
  mkdir -p "$app/Contents/MacOS"
  cat > "$app/Contents/Info.plist" <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>$ID</string>
<key>CFBundleExecutable</key><string>tapedeck-player</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>$2</string>
<key>CFBundleVersion</key><string>$3</string>
</dict></plist>
EOF
  printf '#!/bin/sh\necho "Tapedeck %s (%s) launched" >> "${TAPEDECK_E2E_MARK:-/dev/null}"\n' "$2" "$3" > "$app/Contents/MacOS/tapedeck-player"
  chmod 755 "$app/Contents/MacOS/tapedeck-player"
  codesign --force --sign - --identifier "$ID" "$app" 2>/dev/null
  codesign --verify --deep --strict "$app"
}
info() { /usr/bin/plutil -extract "$2" raw -o - "$1/Contents/Info.plist"; }

# The release: version 0.0.2 build 2 (below any real Tapedeck, so nothing could ever prefer it).
fake_app "$W/release" 0.0.2 2
mkdir -p "$W/dist"
hdiutil create -quiet -volname Tapedeck -srcfolder "$W/release" -format UDZO -o "$W/dist/Tapedeck-0.0.2-2.dmg"

# publish <case> <key>: sign a copy of the DMG with release-manifest.sh and serve it from www/<case>/.
publish() {
  local dir="$WWW/$1"
  mkdir -p "$dir"
  cp "$W/dist/Tapedeck-0.0.2-2.dmg" "$dir/"
  TAPEDECK_PARTIAL_RELEASE=1 TAPEDECK_MINISIGN_KEY="$KEYS/$2.key" TAPEDECK_UPDATE_PUBKEY="$KEYS/$2.pub" \
    TAPEDECK_RELEASE_URL="http://127.0.0.1:$PORT/$1/Tapedeck-0.0.2-2.dmg" TAPEDECK_NOTES_URL="http://127.0.0.1:$PORT/$1/" \
    "$PKG/release-manifest.sh" "$dir/Tapedeck-0.0.2-2.dmg" > "$W/publish-$1.log"
}
publish good test
publish readonly test
publish badsig other
publish tampered test
# The attacker controls the download and latest.json: one byte of the DMG changes after signing, and the manifest's
# size and checksum are updated to match, so only the signature can catch it.
/usr/bin/python3 -I -c '
import hashlib, json, os, sys
dmg, manifest = sys.argv[1], sys.argv[2]
data = bytearray(open(dmg, "rb").read())
data[len(data) // 2] ^= 0xFF
open(dmg, "wb").write(data)
m = json.load(open(manifest))
m["sha256"] = hashlib.sha256(data).hexdigest()
m["size"] = len(data)
json.dump(m, open(manifest, "w"), indent=2)
' "$WWW/tampered/Tapedeck-0.0.2-2.dmg" "$WWW/tampered/latest.json"

# The Keychain route in release-manifest.sh hands minisign its key through a pipe (<(...)); prove minisign reads one.
minisign -S -s <(cat "$KEYS/test.key") -x "$W/pipe.minisig" -m "$W/dist/Tapedeck-0.0.2-2.dmg" >/dev/null
minisign -V -q -p "$KEYS/test.pub" -x "$W/pipe.minisig" -m "$W/dist/Tapedeck-0.0.2-2.dmg" || fail "minisign can't sign with a key from a pipe"
echo "  ok: minisign signs with a secret key read from a pipe"

# This run's own server: a token file proves an old server from an earlier run isn't the one answering.
TOKEN="run-$$-$RANDOM"
echo "$TOKEN" > "$WWW/token"
/usr/bin/python3 -I -m http.server "$PORT" --bind 127.0.0.1 --directory "$WWW" > "$W/http.log" 2>&1 &
SERVER=$!
trap 'kill $SERVER 2>/dev/null || true; chmod 755 "$W/installed-readonly" 2>/dev/null || true' EXIT
for _ in $(seq 1 50); do [ "$(curl -sf "http://127.0.0.1:$PORT/token")" = "$TOKEN" ] && break; sleep 0.1; done
kill -0 "$SERVER" 2>/dev/null && [ "$(curl -sf "http://127.0.0.1:$PORT/token")" = "$TOKEN" ] || fail "the test server didn't start on port $PORT"

# run_app <case> [extra env...]: the app against www/<case>/latest.json with installed-<case>/Tapedeck.app (0.0.1).
run_app() {
  local c="$1"; shift
  local log="$W/app-$c.log"
  env HOME="$W/home-$c" TAPEDECK_TOKEN=e2e TAPEDECK_URL=http://127.0.0.1:9 TAPEDECK_QUIET=1 \
    TAPEDECK_UPDATE_URL="http://127.0.0.1:$PORT/$c/latest.json" TAPEDECK_UPDATE_APP="$W/installed-$c/Tapedeck.app" \
    TAPEDECK_E2E_MARK="$W/launched-$c.txt" "$@" "$BIN" > "$log" 2>&1 &
  local pid=$!
  # 300 s: macOS holds a freshly built binary in dyld while it scans it on first launch (seen: over 90 s on a
  # loaded machine); later runs start at once.
  for _ in $(seq 1 3000); do kill -0 "$pid" 2>/dev/null || break; sleep 0.1; done
  if kill -0 "$pid" 2>/dev/null; then kill "$pid"; fail "$c: the app did not quit within 300 s (log: $log)"; fi
  wait "$pid" || true
  grep '^update:' "$log" | sed "s/^/  [$c] /" || true
}

check_unchanged() {
  local app="$W/installed-$1/Tapedeck.app"
  [ "$(info "$app" CFBundleShortVersionString) $(info "$app" CFBundleVersion)" = "0.0.1 1" ] || fail "$1: the installed app changed"
  [ ! -e "$app.new" ] && [ ! -e "$app.previous" ] || fail "$1: .new or .previous left behind"
  [ ! -s "$W/launched-$1.txt" ] || fail "$1: an app was launched"
  local leftovers
  leftovers="$(find "$W/home-$1/Library/Caches/Tapedeck/updates" -name '*.dmg' -o -name '*.part' -o -name 'mount-*' 2>/dev/null || true)"
  [ -z "$leftovers" ] || fail "$1: left in the cache: $leftovers"
}

echo "== good: a signed update installs and relaunches"
fake_app "$W/installed-good" 0.0.1 1
run_app good TAPEDECK_UPDATE_AUTO=1
APP="$W/installed-good/Tapedeck.app"
# Up to 300 s: the swapped-in executable is new to macOS, which holds its first launch while it checks it.
for _ in $(seq 1 3000); do [ -s "$W/launched-good.txt" ] && break; sleep 0.1; done
[ "$(info "$APP" CFBundleShortVersionString) $(info "$APP" CFBundleVersion)" = "0.0.2 2" ] || fail "good: the app was not replaced"
[ "$(info "$APP.previous" CFBundleShortVersionString)" = 0.0.1 ] || fail "good: the old app was not kept as .previous"
codesign --verify --deep --strict "$APP" || fail "good: the installed app's signature is broken"
grep -q "Tapedeck 0.0.2 (2) launched" "$W/launched-good.txt" || fail "good: the new app did not launch"
[ ! -e "$APP.new" ] || fail "good: Tapedeck.app.new left behind"
CACHE="$W/home-good/Library/Caches/Tapedeck/updates"
leftovers="$(find "$CACHE" -name '*.dmg' -o -name '*.part' -o -name 'mount-*' 2>/dev/null || true)"
[ -z "$leftovers" ] || fail "good: left in the cache: $leftovers"
! hdiutil info | grep -qF "$W" || fail "good: a disk image under $W is still attached"
echo "  PASS: $APP is 0.0.2 (2), Tapedeck.app.previous is 0.0.1, the new app launched, no download, copy or mount left"

echo "== tampered: a DMG changed after signing is refused"
fake_app "$W/installed-tampered" 0.0.1 1
run_app tampered TAPEDECK_UPDATE_AUTO=1
grep -q "update: install failed: the update's signature doesn't match" "$W/app-tampered.log" || fail "tampered: not refused by the signature"
check_unchanged tampered
echo "  PASS: refused, installed app unchanged"

echo "== badsig: a DMG signed with another key is refused"
fake_app "$W/installed-badsig" 0.0.1 1
run_app badsig TAPEDECK_UPDATE_AUTO=1
grep -q "update: install failed: the update is signed with a key Tapedeck doesn't trust" "$W/app-badsig.log" || fail "badsig: not refused"
check_unchanged badsig
echo "  PASS: refused, installed app unchanged"

echo "== readonly: an app in a folder it can't write offers the release page"
fake_app "$W/installed-readonly" 0.0.1 1
chmod 555 "$W/installed-readonly"
run_app readonly TAPEDECK_UPDATE_AUTO=1
chmod 755 "$W/installed-readonly"
grep -q "update: can't install here: Tapedeck can't replace itself in" "$W/app-readonly.log" || fail "readonly: no fallback"
check_unchanged readonly
echo "  PASS: no install attempted, installed app unchanged"

if [ "${SHOT:-0}" = 1 ]; then
  echo "== shot: the banner"
  fake_app "$W/installed-shot" 0.0.1 1
  mkdir -p "$WWW/shot" && cp "$WWW/good/"* "$WWW/shot/"
  run_app shot TAPEDECK_SHOT="$REPO/player/target/shots/update-banner.png" TAPEDECK_SHOT_AFTER="${SHOT_AFTER:-6}"
  grep -q "^captured" "$W/app-shot.log" || fail "shot: no capture (log: $W/app-shot.log)"
  check_unchanged shot
  echo "  saved player/target/shots/update-banner.png"
fi
echo "ALL PASS ($W)"
