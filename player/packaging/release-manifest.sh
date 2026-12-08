#!/usr/bin/env bash
# Signs a built DMG and writes latest.json for the app's self-updater (desktop/src/update.rs). See RELEASING.md.
#
#   release-manifest.sh <Tapedeck-<version>-<build>.dmg>
#
# The secret key is never in the repo. Give it one of two ways:
#   TAPEDECK_MINISIGN_KEY=<path to the minisign secret key file>
#   TAPEDECK_MINISIGN_KEYCHAIN=<Keychain item name>   (a generic password holding the key file, base64-encoded)
# Optional:
#   TAPEDECK_RELEASE_URL=<url>     where the DMG will be downloaded from
#                                  (default https://github.com/toolcallsdev/tapedeck/releases/download/v<version>/<dmg name>)
#   TAPEDECK_NOTES_URL=<url>       the release page (default .../releases/tag/v<version>)
#   TAPEDECK_UPDATE_PUBKEY=<file>  the public key to check the signature with (default: tapedeck-update.pub here).
#                                  Only the update e2e test changes it.
# Writes, next to the DMG: <dmg>.minisig and latest.json. Upload both DMG and latest.json to the release.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
die() { echo "release-manifest: $*" >&2; exit 2; }

[ $# -eq 1 ] || die "usage: release-manifest.sh <Tapedeck-<version>-<build>.dmg>"
DMG="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
[ -f "$DMG" ] || die "no file at $DMG"
NAME="$(basename "$DMG")"
[[ "$NAME" =~ ^Tapedeck-([0-9]+(\.[0-9]+)*)-([A-Za-z0-9.-]+)\.dmg$ ]] || die "$NAME is not named Tapedeck-<version>-<build>.dmg (build-dmg.sh names it)"
VERSION="${BASH_REMATCH[1]}"
BUILD="${BASH_REMATCH[3]}"
command -v minisign >/dev/null || die "minisign is not installed (brew install minisign)"
SIZE="$(stat -f %z "$DMG")"
[ "$SIZE" -le 1073741824 ] || die "$NAME is $SIZE bytes; the app refuses updates over 1 GiB (MAX_DMG in update.rs)"

# The app installs only a Tapedeck.app whose Info.plist matches the signed version and build exactly: check it here,
# before anything is signed, so a mislabelled DMG never reaches anyone.
MNT="$(mktemp -d "${TMPDIR:-/tmp}/tapedeck-release.XXXXXX")"
trap 'hdiutil detach "$MNT" >/dev/null 2>&1 || true; rmdir "$MNT" 2>/dev/null || true' EXIT
hdiutil attach -quiet -nobrowse -readonly -noautoopen -mountpoint "$MNT" "$DMG" || die "can't open $NAME"
PLIST="$MNT/Tapedeck.app/Contents/Info.plist"
[ -f "$PLIST" ] || die "$NAME has no Tapedeck.app at its top level"
inside() { /usr/bin/plutil -extract "$1" raw -o - "$PLIST"; }
[ "$(inside CFBundleIdentifier)" = com.tapedeck.player ] || die "the app in $NAME is $(inside CFBundleIdentifier), not com.tapedeck.player"
[ "$(inside CFBundleShortVersionString) $(inside CFBundleVersion)" = "$VERSION $BUILD" ] \
  || die "the app in $NAME is $(inside CFBundleShortVersionString) ($(inside CFBundleVersion)), but the name says $VERSION ($BUILD)"
codesign --verify --deep --strict "$MNT/Tapedeck.app" || die "the app in $NAME fails codesign --verify"
# A volume just opened can be briefly busy (exit 16): retry, then force.
detached=0
for _ in 1 2 3 4 5; do hdiutil detach -quiet "$MNT" 2>/dev/null && { detached=1; break; }; sleep 1; done
[ "$detached" = 1 ] || hdiutil detach -force "$MNT" || die "can't close $MNT (hdiutil detach)"
rmdir "$MNT"
trap - EXIT

PUB="${TAPEDECK_UPDATE_PUBKEY:-$HERE/tapedeck-update.pub}"
grep -q PLACEHOLDER "$PUB" && die "$PUB is still the placeholder: do the one-time key setup in RELEASING.md first"
PUBKEY="$(sed -n 2p "$PUB")"
[ -n "$PUBKEY" ] || die "$PUB has no key on its second line"

# The secret key, as a path minisign can open. A Keychain key goes through a pipe, never a file on disk.
if [ -n "${TAPEDECK_MINISIGN_KEY:-}" ]; then
  [ -f "$TAPEDECK_MINISIGN_KEY" ] || die "TAPEDECK_MINISIGN_KEY=$TAPEDECK_MINISIGN_KEY is not a file"
  sign() { minisign -S -s "$TAPEDECK_MINISIGN_KEY" "$@"; }
elif [ -n "${TAPEDECK_MINISIGN_KEYCHAIN:-}" ]; then
  security find-generic-password -s "$TAPEDECK_MINISIGN_KEYCHAIN" >/dev/null 2>&1 \
    || die "no Keychain item named $TAPEDECK_MINISIGN_KEYCHAIN (see RELEASING.md)"
  sign() { minisign -S -s <(security find-generic-password -s "$TAPEDECK_MINISIGN_KEYCHAIN" -w | base64 -D) "$@"; }
else
  die "set TAPEDECK_MINISIGN_KEY (path to the secret key) or TAPEDECK_MINISIGN_KEYCHAIN (Keychain item name)"
fi

SIG="$DMG.minisig"
# The trusted comment is signed too; the app requires exactly "tapedeck <version> <build>".
sign -t "tapedeck $VERSION $BUILD" -x "$SIG" -m "$DMG"
# Proves the secret key matches the public key the app carries, before anything is uploaded.
minisign -V -q -P "$PUBKEY" -x "$SIG" -m "$DMG" || die "the signature does not verify with $PUB: wrong secret key?"

SHA256="$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
URL="${TAPEDECK_RELEASE_URL:-https://github.com/toolcallsdev/tapedeck/releases/download/v$VERSION/$NAME}"
NOTES="${TAPEDECK_NOTES_URL:-https://github.com/toolcallsdev/tapedeck/releases/tag/v$VERSION}"
OUT="$(dirname "$DMG")/latest.json"
/usr/bin/python3 -I -c '
import json, sys
version, build, url, sha256, size, notes, sig_path, out = sys.argv[1:]
manifest = {"version": version, "build": build, "url": url, "sha256": sha256, "size": int(size),
            "notes_url": notes, "signature": open(sig_path).read()}
with open(out, "w") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
' "$VERSION" "$BUILD" "$URL" "$SHA256" "$SIZE" "$NOTES" "$SIG" "$OUT"
echo "signed $NAME (version $VERSION, build $BUILD, $SIZE bytes)"
echo "wrote $OUT"
echo "upload to release v$VERSION: $NAME and latest.json"
