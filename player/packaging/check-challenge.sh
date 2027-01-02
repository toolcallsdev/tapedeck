#!/usr/bin/env bash
# Contract assertion 11: an unpacked runtime gets a format-140 URL from YouTube with only its own tools, and yt-dlp
# reports no JS challenge problem. Warnings stay ON (quiet and no_warnings are False), so a failed signature or
# n challenge cannot hide behind a format that needed no challenge.
# Usage: check-challenge.sh <unpacked runtime folder> <output file>. Needs network. Exit 0 only when:
#   python exits 0, prints "format_id 140" and a googlevideo URL, and no output line contains "challenge",
#   "Signature solving failed" or "No supported JavaScript runtime" in any letter case ("Challenge solver failed"
#   counts). The allowed lines are yt-dlp's progress lines "[youtube] [jsc:deno] Solving JS challenges using deno"
#   and "[youtube] [jsc:tapedeck-jsc] Solving JS challenges using tapedeck-jsc", matched whole and case-sensitively.
set -uo pipefail
RTD="$1"; OUTF="$2"
CERT="$RTD/lib/python3.13/site-packages/certifi/cacert.pem"
[ -f "$CERT" ] || { echo "FAIL: no $CERT" >&2; exit 1; }
env -i HOME="$HOME" PATH="$RTD/bin:/usr/bin:/bin" SSL_CERT_FILE="$CERT" "$RTD/bin/python3" -I -c '
import yt_dlp, tapedeck.config as c
info = yt_dlp.YoutubeDL(c.ytdl_opts(format="140", quiet=False, no_warnings=False)).extract_info("dQw4w9WgXcQ", download=False)
print("format_id", info["format_id"]); print("url", info["url"][:60])
' > "$OUTF" 2>&1
rc=$?
fail=0
[ "$rc" -eq 0 ] || { echo "FAIL: python exited $rc"; fail=1; }
grep -qx 'format_id 140' "$OUTF" || { echo "FAIL: no format_id 140 line"; fail=1; }
grep -qE '^url https://[^/ ]*googlevideo\.com/' "$OUTF" || { echo "FAIL: no googlevideo URL"; fail=1; }
bad="$(grep -niE 'challenge|Signature solving failed|No supported JavaScript runtime' "$OUTF" \
  | grep -vE '^[0-9]+:\[youtube\] (\[jsc:deno\] Solving JS challenges using deno|\[jsc:tapedeck-jsc\] Solving JS challenges using tapedeck-jsc)$')"
[ -z "$bad" ] || { echo "FAIL: challenge lines:"; echo "$bad"; fail=1; }
[ "$fail" -eq 0 ] && echo "check-challenge: format 140 URL, no challenge lines ($OUTF)"
exit "$fail"
