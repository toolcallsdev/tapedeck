#!/usr/bin/env bash
# Publishes a release the `release` workflow drafted: every system at once, or nothing. See RELEASING.md.
#
#   TAPEDECK_MINISIGN_KEYCHAIN=tapedeck-minisign player/packaging/publish-release.sh 1.2.3
#
# The workflow built all packages from one commit into a draft nobody can see. This checks that the set is whole and
# still what was built, signs it here (the key never leaves this Mac), uploads the signed manifest and the unversioned
# copies the website links, and only then publishes. Until that last step nothing is public, so any failure leaves the
# release unpublished.
set -euo pipefail
HERE="$(cd "$(dirname "$0")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
SLUG="toolcallsdev/tapedeck"
die() { echo "publish-release: $*" >&2; exit 1; }
VERSION="${1:-}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || die "usage: publish-release.sh <version>"
TAG="v$VERSION"
NOTES="$HERE/release-notes/$VERSION.md"
[ -f "$NOTES" ] || die "no release notes at $NOTES"
MANIFEST="${TAPEDECK_RELEASE_MANIFEST:-$HERE/release-manifest.sh}"   # tests stand in for the signing

COMMIT="$(gh release view "$TAG" --repo "$SLUG" --json targetCommitish,isDraft --jq 'select(.isDraft) | .targetCommitish')" \
  || die "no release $TAG: run the release workflow first"
[ -n "$COMMIT" ] || die "$TAG is already published"
OUT="${TAPEDECK_RELEASE_DIR:-$REPO/player/target/release-$VERSION-$(date +%Y%m%d%H%M%S)}"
mkdir -p "$OUT"
gh release download "$TAG" --repo "$SLUG" --dir "$OUT"
python3 "$HERE/release_set.py" check "$OUT" --version "$VERSION" --commit "$COMMIT" || die "$TAG stays a draft"

FILES=()
while IFS= read -r f; do FILES+=("$f"); done < <(python3 "$HERE/release_set.py" names "$OUT" --version "$VERSION")
TAPEDECK_RELEASE_NOTES="$NOTES" "$MANIFEST" "${FILES[@]}" || die "signing failed; $TAG stays a draft"
[ -s "$OUT/latest.json" ] || die "no latest.json; $TAG stays a draft"

# The names site/_redirects links.
cp "${FILES[0]}" "$OUT/Tapedeck.dmg"
cp "${FILES[1]}" "$OUT/Tapedeck-windows-x86_64.zip"
cp "${FILES[2]}" "$OUT/Tapedeck-linux-x86_64.tar.gz"
cp "${FILES[3]}" "$OUT/Tapedeck-Setup-windows-x86_64.exe"
gh release upload "$TAG" --repo "$SLUG" --clobber "$OUT/latest.json" "$OUT/Tapedeck.dmg" "$OUT/Tapedeck-windows-x86_64.zip" \
  "$OUT/Tapedeck-linux-x86_64.tar.gz" "$OUT/Tapedeck-Setup-windows-x86_64.exe"
gh release edit "$TAG" --repo "$SLUG" --draft=false --latest
echo "published $TAG for macOS, Windows and Linux. Its tag starts the Docker image."
