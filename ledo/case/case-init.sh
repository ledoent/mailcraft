#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Lay out a case folder on an encrypted volume and put the case's own tools in it:
#   evidence/  original .pst files, read-only, with SHA256SUMS
#   export/    readpst's reading of each file (.eml per message), read-only
#   review/    review spreadsheets and cross-check tables
#   log/       custody log, tool versions, import reports
#   mailcraft/home/  the case MailCraft's own home: its settings and mailbox, nothing else
#   tools/     MailCraft Case.app (always this home, never the owner's), mailcraft-cli, the scripts
#
#   ledo/case/case-init.sh /Volumes/MEAS-Case
#
# Then add LuLu rules that block every connection of tools/MailCraft Case.app and
# tools/mailcraft-cli (printed at the end). See ledo/case/README.md.
set -euo pipefail

CASE="${1:?usage: case-init.sh <case-volume-or-folder> [--no-encryption-check]}"
CHECK_ENCRYPTION=1
[[ ${2:-} == --no-encryption-check ]] && CHECK_ENCRYPTION=0
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO="$(cd "$HERE/../.." && pwd)"
SRC_APP=/Applications/MailCraft.app
die() { echo "case-init.sh: $*" >&2; exit 1; }

[[ -d $CASE ]] || die "no such folder: $CASE"
CASE="$(cd "$CASE" && pwd)"

# The encrypted disk image that holds $CASE, if any. An image made with --encrypt is encrypted
# below APFS, so diskutil calls the volume inside it "Encrypted: No"; hdiutil knows better.
encrypted_image_of() {
  local dev
  dev="$(df "$1" | awk 'NR == 2 {print $1}')"
  hdiutil info -plist | python3 -I -c '
import plistlib, sys
dev = sys.argv[1]
for img in plistlib.loads(sys.stdin.buffer.read()).get("images", []):
    if img.get("image-encrypted") and dev in [e.get("dev-entry") for e in img.get("system-entities", [])]:
        print(img["image-path"])
        sys.exit(0)
sys.exit(1)' "$dev"
}

IMAGE=""
if [[ $CHECK_ENCRYPTION == 1 ]]; then
  if IMAGE="$(encrypted_image_of "$CASE")"; then
    echo "$CASE is inside the encrypted image $IMAGE"
  elif grep -q -E 'FileVault:[[:space:]]+Yes|Encrypted:[[:space:]]+Yes' < <(diskutil info "$CASE" 2>/dev/null); then
    echo "$CASE is on an encrypted volume"
  else
    die "$CASE is not on an encrypted volume or image (pass --no-encryption-check only for a dry run)"
  fi
fi
[[ -d $SRC_APP ]] || die "install the reviewed MailCraft build at $SRC_APP first (ledo/build.sh)"
codesign --verify --strict --deep "$SRC_APP" || die "$SRC_APP fails its signature check"
CLI_SRC="$(ls -d "$REPO"/target/macos-package/mailcraft-cli-*/mailcraft-cli 2>/dev/null | head -1)"
[[ -x $CLI_SRC ]] || die "no mailcraft-cli build under $REPO/target/macos-package (run ledo/build.sh)"
command -v readpst >/dev/null || die "readpst is missing: brew install libpst"
python3 -I -c 'import openpyxl' 2>/dev/null || die "python3 needs openpyxl"

umask 077
mkdir -p "$CASE"/{evidence,export,review,log,tools,mailcraft/home}

# Keep the case out of Time Machine, so deleting the image at case close leaves no copy behind.
if [[ -n $IMAGE ]]; then
  tmutil addexclusion "$IMAGE" && echo "Time Machine will not back up $IMAGE"
fi

# MailCraft Case.app: the reviewed build, under its own bundle id, whose launcher always sets
# HOME to the case's mailcraft/home, however it is started (Finder, Open With, a link in the
# spreadsheet). Its settings, mailbox and caches never touch the owner's, and the owner's never
# reach it.
APP="$CASE/tools/MailCraft Case.app"
if [[ -e $APP ]]; then
  echo "kept existing $APP"
else
  ditto "$SRC_APP" "$APP"
  cat > "$APP/Contents/MacOS/mailcraft-case" <<'EOF'
#!/bin/sh
# MailCraft Case launcher: the case's own home, never the owner's (ledo/case/case-init.sh).
here="$(cd "$(dirname "$0")" && pwd)"
case_root="$(cd "$here/../../../.." && pwd)"
umask 077
export HOME="$case_root/mailcraft/home"
mkdir -p "$HOME"
exec "$here/MailCraft" "$@"
EOF
  chmod 755 "$APP/Contents/MacOS/mailcraft-case"
  plist="$APP/Contents/Info.plist"
  plutil -replace CFBundleExecutable -string mailcraft-case "$plist"
  plutil -replace CFBundleIdentifier -string io.github.ledoent.mailcraft-case "$plist"
  plutil -replace CFBundleName -string "MailCraft Case" "$plist"
  plutil -replace CFBundleDisplayName -string "MailCraft Case" "$plist"
  codesign --force --deep --sign - "$APP"
  codesign --verify --strict --deep "$APP"
  /System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f "$APP" || true
  echo "made $APP"
fi

install -m 755 "$CLI_SRC" "$CASE/tools/mailcraft-cli"
install -m 755 "$HERE/intake.sh" "$CASE/tools/intake.sh"
install -m 644 "$HERE/index.py" "$HERE/crosscheck.py" "$HERE/README.md" "$CASE/tools/"

{
  echo "case tools, written $(date -u +%Y-%m-%dT%H:%M:%SZ) by $(id -un)@$(hostname -s)"
  echo "ledoent/mailcraft commit: $(git -C "$REPO" rev-parse HEAD 2>/dev/null || echo unknown)"
  echo "readpst: $(readpst -V 2>&1 | head -1)"
  echo "python: $(python3 -I -c 'import sys, openpyxl; print(sys.version.split()[0], "openpyxl", openpyxl.__version__)')"
  echo "macOS: $(sw_vers -productVersion)"
  ( cd "$CASE/tools" && shasum -a 256 "MailCraft Case.app/Contents/MacOS/MailCraft" mailcraft-cli intake.sh index.py crosscheck.py )
} > "$CASE/log/tools.txt"
cat "$CASE/log/tools.txt"

cat <<EOF

Case ready at $CASE.

Add two LuLu rules (LuLu › Rules… › +), both Action: Block, endpoint and port left blank:
  $APP
  $CASE/tools/mailcraft-cli

Stop Spotlight reading the evidence (its importers would parse every message and attachment):
  sudo mdutil -i off "$CASE"

Optional: make .eml files open in MailCraft Case (Finder › Get Info on any .eml › Open with ›
MailCraft Case › Change All…), so the spreadsheet's "open" links show messages there.

Next: $CASE/tools/intake.sh "$CASE" /path/to/export.pst
EOF
