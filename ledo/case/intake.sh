#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Take .pst files exported from Purview into a case laid out by case-init.sh:
#   1. copy each into evidence/, hash before and after, make it read-only, log custody
#   2. readpst: one .eml per message under export/<name>/ (made read-only)
#   3. MailCraft: dry run, then import into the case MailCraft's mailbox; keep both reports
#   4. cross-check the two readers folder by folder
#   5. build review/<name>-review.xlsx
# The original download is never changed. Nothing here touches the network.
#
#   tools/intake.sh /Volumes/MEAS-Case ~/Downloads/export/*.pst
set -euo pipefail

CASE="${1:?usage: intake.sh <case> <file.pst>...}"
shift
[[ $# -gt 0 ]] || { echo "usage: intake.sh <case> <file.pst>..." >&2; exit 2; }
CASE="$(cd "$CASE" && pwd)"
HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
TOOLS="$CASE/tools"
CLI="$TOOLS/mailcraft-cli"
MC_HOME="$CASE/mailcraft/home"
MAILBOX="$MC_HOME/Library/Application Support/MailCraft/mailbox.mailcraft"
CUSTODY="$CASE/log/custody.log"
die() { echo "intake.sh: $*" >&2; exit 1; }

for d in evidence export review log tools mailcraft/home; do [[ -d $CASE/$d ]] || die "$CASE is not a case folder (run case-init.sh)"; done
[[ -x $CLI ]] || die "missing $CLI"
pgrep -f "$CASE/tools/MailCraft Case.app" >/dev/null && die "quit MailCraft Case first: it holds the case mailbox open"
INDEX="$HERE/index.py"; [[ -f $INDEX ]] || INDEX="$TOOLS/index.py"
CROSS="$HERE/crosscheck.py"; [[ -f $CROSS ]] || CROSS="$TOOLS/crosscheck.py"

umask 077
mkdir -p "$(dirname "$MAILBOX")"
log() { printf '%s\t%s\t%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$(id -un)@$(hostname -s)" "$*" >> "$CUSTODY"; }

for src in "$@"; do
  [[ -f $src ]] || die "no such file: $src"
  name="$(basename "$src")"
  stem="${name%.*}"
  dest="$CASE/evidence/$name"
  [[ -e $dest ]] && die "$dest already exists: not overwriting evidence"

  echo "==> $name"
  size="$(stat -f %z "$src")"
  sha_src="$(shasum -a 256 "$src" | cut -d' ' -f1)"
  cp -p "$src" "$dest"
  sha_dest="$(shasum -a 256 "$dest" | cut -d' ' -f1)"
  [[ $sha_src == "$sha_dest" ]] || die "copy of $name does not match the original ($sha_src vs $sha_dest)"
  chmod a-w "$dest"
  echo "$sha_dest  $name" >> "$CASE/evidence/SHA256SUMS"
  log "intake	$src	$dest	$size bytes	sha256 $sha_dest"
  echo "    sha256 $sha_dest ($size bytes), read-only copy in evidence/"

  out="$CASE/export/$stem"
  mkdir -p "$out"
  if readpst -e -D -8 -o "$out" "$dest" > "$CASE/log/$stem-readpst.log" 2>&1; then
    chmod -R a-w "$out"
    echo "    readpst: $(find "$out" -type f | wc -l | tr -d ' ') files in export/$stem/"
    log "readpst	$dest	$out	ok"
  else
    echo "    readpst FAILED (log/$stem-readpst.log)"
    log "readpst	$dest	$out	failed"
  fi

  if HOME="$MC_HOME" "$CLI" import-pst "$MAILBOX" "$dest" --dry-run > "$CASE/log/$stem-mailcraft-dryrun.json" 2> "$CASE/log/$stem-mailcraft-dryrun.err" &&
     HOME="$MC_HOME" "$CLI" import-pst "$MAILBOX" "$dest" > "$CASE/log/$stem-mailcraft-import.json" 2> "$CASE/log/$stem-mailcraft-import.err"; then
    echo "    MailCraft: imported into the case mailbox (report: log/$stem-mailcraft-import.json)"
    log "mailcraft-import	$dest	$MAILBOX	ok"
    if python3 -I "$CROSS" "$CASE/log/$stem-mailcraft-import.json" "$out" "$CASE/review/$stem-crosscheck.csv" > "$CASE/log/$stem-crosscheck.txt"; then
      echo "    cross-check: all folders agree"
    else
      echo "    cross-check: DIFFERENCES, read log/$stem-crosscheck.txt"
    fi
    log "crosscheck	$dest	$(tail -1 "$CASE/log/$stem-crosscheck.txt")"
  else
    echo "    MailCraft import FAILED (log/$stem-mailcraft-*.err)"
    log "mailcraft-import	$dest	$MAILBOX	failed"
  fi

  if [[ -n "$(find "$out" -type f -name '*.eml' -print -quit)" ]]; then
    python3 -I "$INDEX" "$out" "$CASE/review/$stem-review.xlsx" | sed 's/^/    index: /'
    log "index	$out	$CASE/review/$stem-review.xlsx"
  fi
done

echo
echo "Custody log: $CUSTODY"
echo "Open the case mailbox: open \"$CASE/tools/MailCraft Case.app\""
