#!/bin/bash
# Tells Bing and the other engines that share IndexNow (https://www.indexnow.org) which pages of the website are new or
# changed. Run it by hand after the website is deployed; Google does not take part. It sends the addresses in
# site/sitemap.xml and nothing else.
#
#   deploy/indexnow.sh --dry-run   print what would be sent, and send nothing
#   deploy/indexnow.sh             send every page of the sitemap
#   deploy/indexnow.sh /import-playlists …   send only these
#
# The key is the name and the content of site/<key>.txt. It is public: it only shows that whoever sends can also write
# to the website.
set -euo pipefail
SITE="$(cd "$(dirname "$0")/../site" && pwd)"
HOST="gettapedeck.pages.dev"
die() { echo "indexnow: $*" >&2; exit 1; }

DRY=""
if [ "${1:-}" = "--dry-run" ]; then DRY=1; shift; fi
KEYS=()
while IFS= read -r f; do KEYS+=("$f"); done < <(find "$SITE" -maxdepth 1 -name '*.txt' ! -name robots.txt)
[ "${#KEYS[@]}" -eq 1 ] || die "expected one key file in $SITE, found ${#KEYS[@]}"
KEY="$(basename "${KEYS[0]}" .txt)"
[ "$(cat "${KEYS[0]}")" = "$KEY" ] || die "${KEYS[0]} must hold its own name"

URLS=()
while IFS= read -r u; do URLS+=("$u"); done < <(sed -n 's#.*<loc>\(.*\)</loc>.*#\1#p' "$SITE/sitemap.xml")
[ "${#URLS[@]}" -gt 0 ] || die "no addresses in $SITE/sitemap.xml"
if [ "$#" -gt 0 ]; then
  ONLY=()
  for path in "$@"; do
    [[ " ${URLS[*]} " == *" https://$HOST$path "* ]] || die "$path is not in the sitemap"
    ONLY+=("https://$HOST$path")
  done
  URLS=("${ONLY[@]}")
fi
BODY="$(printf '%s\n' "$HOST" "$KEY" "${URLS[@]}" | python3 -c 'import json, sys
host, key, *urls = sys.stdin.read().split()
print(json.dumps({"host": host, "key": key, "urlList": urls}, indent=2))')"
echo "$BODY"
[ -z "$DRY" ] || { echo "dry run: nothing was sent"; exit 0; }

# An engine that finds the key or a page missing refuses the lot, so look first.
[ "$(curl -fsS "https://$HOST/$KEY.txt")" = "$KEY" ] || die "https://$HOST/$KEY.txt is not there yet: deploy the website first"
for u in "${URLS[@]}"; do
  code="$(curl -sS -o /dev/null -w '%{http_code}' "$u")"
  [ "$code" = 200 ] || die "$u answers $code: deploy the website first"
done
code="$(curl -sS -o /dev/null -w '%{http_code}' -H 'Content-Type: application/json; charset=utf-8' --data "$BODY" https://api.indexnow.org/indexnow)"
case "$code" in
  200|202) echo "sent ${#URLS[@]} addresses (answer $code)" ;;
  *) die "IndexNow answered $code" ;;
esac
