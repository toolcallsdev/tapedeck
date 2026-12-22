#!/usr/bin/env bash
# Signs release packages and writes latest.json for the app's self-updater (desktop/src/update.rs). See RELEASING.md.
#
#   release-manifest.sh <Tapedeck-<version>-<build>.dmg> <Tapedeck-<version>-windows-x86_64.zip> <Tapedeck-<version>-linux-x86_64.tar.gz>
#                       <Tapedeck-Setup-<version>-windows-x86_64.exe>
#
# All four, or it stops: without a system's package in latest.json, its people stay on the old version with no word.
# publish-release.sh calls this. (TAPEDECK_PARTIAL_RELEASE=1 lets update-e2e.sh sign a disk image alone.)
#
# The Windows installer is checked (same version, a Windows program) and listed for upload, but not signed or put in
# latest.json: the updater installs the zip.
#
# The secret key is never in the repo. Give it one of two ways:
#   TAPEDECK_MINISIGN_KEY=<path to the minisign secret key file>
#   TAPEDECK_MINISIGN_KEYCHAIN=<Keychain item name>   (a generic password holding the key file, base64-encoded)
# Optional:
#   TAPEDECK_RELEASE_BASE_URL=<url>  base download URL for all assets (default https://github.com/toolcallsdev/tapedeck/releases/download/v<version>)
#   TAPEDECK_RELEASE_URL=<url>       override download URL for the DMG (default <base>/<dmg name>)
#   TAPEDECK_NOTES_URL=<url>         the release page (default .../releases/tag/v<version>)
#   TAPEDECK_RELEASE_NOTES=<file>    plain-text release notes for the app's update window (`notes` in latest.json;
#                                    without it the window links to the release page)
#   TAPEDECK_UPDATE_PUBKEY=<file>    the public key to check signatures with (default: tapedeck-update.pub here).
#                                    Only the update e2e test changes it.
# Writes, next to the DMG: <asset>.minisig for each signed file and latest.json. Upload the packages and latest.json
# to the release marked Latest.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
die() { echo "release-manifest: $*" >&2; exit 2; }

[ $# = 4 ] || { [ "${TAPEDECK_PARTIAL_RELEASE:-}" = 1 ] && [ $# -ge 1 ] && [ $# -lt 4 ]; } \
  || die "usage: release-manifest.sh <Tapedeck-<version>-<build>.dmg> <windows.zip> <linux.tar.gz> <windows setup.exe>: a release has every system"
DMG="$(cd "$(dirname "$1")" && pwd)/$(basename "$1")"
shift
[ -f "$DMG" ] || die "no file at $DMG"
NAME="$(basename "$DMG")"
[[ "$NAME" =~ ^Tapedeck-([0-9]+(\.[0-9]+)*)-([A-Za-z0-9.-]+)\.dmg$ ]] || die "$NAME is not named Tapedeck-<version>-<build>.dmg (build-dmg.sh names it)"
VERSION="${BASH_REMATCH[1]}"
BUILD="${BASH_REMATCH[3]}"
command -v minisign >/dev/null || die "minisign is not installed (brew install minisign)"
# Checked before anything asks for the key's passphrase.
NOTES_FILE="${TAPEDECK_RELEASE_NOTES:-}"
[ -z "$NOTES_FILE" ] || [ -f "$NOTES_FILE" ] || die "TAPEDECK_RELEASE_NOTES=$NOTES_FILE is not a file"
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
# The trusted comment is signed too; macOS requires "tapedeck <version> <build>".
sign -t "tapedeck $VERSION $BUILD" -x "$SIG" -m "$DMG"
# Proves the secret key matches the public key the app carries, before anything is uploaded.
minisign -V -q -P "$PUBKEY" -x "$SIG" -m "$DMG" || die "the signature does not verify with $PUB: wrong secret key?"

BASE_URL="${TAPEDECK_RELEASE_BASE_URL:-https://github.com/toolcallsdev/tapedeck/releases/download/v$VERSION}"
SHA256="$(shasum -a 256 "$DMG" | cut -d' ' -f1)"
URL="${TAPEDECK_RELEASE_URL:-$BASE_URL/$NAME}"
NOTES="${TAPEDECK_NOTES_URL:-https://github.com/toolcallsdev/tapedeck/releases/tag/v$VERSION}"
OUT="$(dirname "$DMG")/latest.json"

# Optional Windows zip and Linux tar.gz packages: verify contents, sign with platform-bound trusted comment, and record.
EXTRA_ENTRIES=()
UPLOADS=()
for extra in "$@"; do
  EPATH="$(cd "$(dirname "$extra")" && pwd)/$(basename "$extra")"
  [ -f "$EPATH" ] || die "no file at $EPATH"
  ENAME="$(basename "$EPATH")"
  UPLOADS+=("$ENAME")
  # The installer (packaging/windows/Tapedeck.iss): same version, and a Windows program (starts with "MZ").
  if [[ "$ENAME" =~ ^Tapedeck-Setup-([0-9]+(\.[0-9]+)*)-windows-x86_64\.exe$ ]]; then
    [ "${BASH_REMATCH[1]}" = "$VERSION" ] || die "$ENAME is version ${BASH_REMATCH[1]}, but the DMG is version $VERSION"
    [ "$(head -c 2 "$EPATH")" = MZ ] || die "$ENAME is not a Windows program"
    echo "checked $ENAME (version $VERSION, not signed: the updater uses the zip)"
    continue
  fi
  if [[ "$ENAME" =~ ^Tapedeck-([0-9]+(\.[0-9]+)*)-windows-x86_64\.zip$ ]]; then
    EPLAT="windows-x86_64"; EOS="windows"; EEXE="Tapedeck/tapedeck-player.exe"
  elif [[ "$ENAME" =~ ^Tapedeck-([0-9]+(\.[0-9]+)*)-linux-x86_64\.tar\.gz$ ]]; then
    EPLAT="linux-x86_64"; EOS="linux"; EEXE="Tapedeck/tapedeck-player"
  else
    die "$ENAME must be named Tapedeck-<version>-windows-x86_64.zip, Tapedeck-<version>-linux-x86_64.tar.gz or Tapedeck-Setup-<version>-windows-x86_64.exe"
  fi
  EVER="${BASH_REMATCH[1]}"
  [ "$EVER" = "$VERSION" ] || die "$ENAME is version $EVER, but the DMG is version $VERSION"
  ESIZE="$(stat -f %z "$EPATH")"
  [ "$ESIZE" -le 1073741824 ] || die "$ENAME is $ESIZE bytes; exceeds 1 GiB limit"
  EBUILD="$(/usr/bin/python3 -I -c '
import json, sys, tarfile, zipfile
path, eos, eexe, ever = sys.argv[1:]
meta_path = "Tapedeck/resources/runtime-x86_64.json"
rt_path = "Tapedeck/resources/runtime-x86_64.tar.gz"
if eos == "windows":
    with zipfile.ZipFile(path) as z:
        names = set(z.namelist())
        for need in (eexe, meta_path, rt_path):
            assert need in names, f"missing {need} in {path}"
        meta = json.loads(z.read(meta_path))
else:
    with tarfile.open(path, "r:gz") as t:
        names = {m.name.lstrip("./") for m in t.getmembers()}
        for need in (eexe, meta_path, rt_path):
            assert need in names, f"missing {need} in {path}"
        f = t.extractfile(next(m for m in t.getmembers() if m.name.lstrip("./") == meta_path))
        meta = json.loads(f.read())
assert meta.get("os") == eos and meta.get("arch") == "x86_64", f"wrong runtime meta: {meta}"
got_ver = meta.get("version")
assert got_ver == ever, f"runtime version {got_ver} != {ever}"
build = meta.get("build") or ""
assert build, "empty build in runtime-x86_64.json"
print(build)
' "$EPATH" "$EOS" "$EEXE" "$EVER")" || die "invalid package $ENAME"
  [ "$EBUILD" = "$BUILD" ] || die "$ENAME is build $EBUILD, but the DMG is build $BUILD: they were not built together"
  ESIG="$EPATH.minisig"
  sign -t "tapedeck $EVER $EBUILD $EPLAT" -x "$ESIG" -m "$EPATH"
  minisign -V -q -P "$PUBKEY" -x "$ESIG" -m "$EPATH" || die "the signature for $ENAME does not verify with $PUB"
  ESHA="$(shasum -a 256 "$EPATH" | cut -d' ' -f1)"
  EURL="$BASE_URL/$ENAME"
  EXTRA_ENTRIES+=("$EPLAT" "$EVER" "$EBUILD" "$EURL" "$ESHA" "$ESIZE" "$ESIG")
  echo "signed $ENAME ($EPLAT, version $EVER, build $EBUILD, $ESIZE bytes)"
done

/usr/bin/python3 -I -c '
import json, sys
version, build, url, sha256, size, notes, notes_file, sig_path, out, *rest = sys.argv[1:]
manifest = {"version": version, "build": build, "url": url, "sha256": sha256, "size": int(size),
            "notes_url": notes, "signature": open(sig_path).read()}
if notes_file:
    text = open(notes_file, encoding="utf-8").read().strip()
    if text:
        manifest["notes"] = text
if rest:
    platforms = {}
    for i in range(0, len(rest), 7):
        plat, ev, eb, eu, esha, esz, esig = rest[i:i+7]
        assert plat not in platforms, f"duplicate package for {plat}"
        platforms[plat] = {
            "version": ev, "build": eb, "url": eu, "sha256": esha,
            "size": int(esz), "signature": open(esig).read(),
        }
    manifest["platforms"] = platforms
with open(out, "w") as f:
    json.dump(manifest, f, indent=2)
    f.write("\n")
' "$VERSION" "$BUILD" "$URL" "$SHA256" "$SIZE" "$NOTES" "$NOTES_FILE" "$SIG" "$OUT" ${EXTRA_ENTRIES[@]+"${EXTRA_ENTRIES[@]}"}
# The app reads at most 64 KiB of latest.json (MAX_MANIFEST in update.rs): a longer file would break every update.
# Deleted before stopping, so an oversized file can't be uploaded by mistake.
if [ "$(stat -f %z "$OUT")" -gt 65536 ]; then
  rm -f "$OUT"
  die "latest.json came out over 64 KiB (the app reads at most that), so it was deleted; shorten the release notes"
fi
echo "signed $NAME (version $VERSION, build $BUILD, $SIZE bytes)"
echo "wrote $OUT"
echo "upload to release v$VERSION: $NAME ${UPLOADS[*]+${UPLOADS[*]} }and latest.json"
