#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Build the reviewed ledo MailCraft for macOS from a clean ledo/* branch, the way upstream's CI
# does (packaging/macos/package.sh), then refuse the result if the updater or the report relay
# made it into the binary. See LEDO.md.
#
#   ledo/build.sh                 # arm64
#   ARCH=universal ledo/build.sh  # arm64 + x86_64
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
ARCH="${ARCH:-aarch64}"

die() { echo "ledo/build.sh: $*" >&2; exit 1; }

branch="$(git branch --show-current)"
[[ $branch == ledo/* ]] || die "check out a ledo/* branch (on '$branch')"
[[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "working tree has uncommitted changes"

# Opt in per checkout. Never guess which team's key to use or fall back on a failed lookup.
identity="$(git config --local --default '' --get mailcraft.appSigningIdentity)" ||
  die "cannot read local signing configuration"
if [[ -n $identity ]]; then
  [[ $identity =~ ^[0-9A-F]{40}$ ]] || die "expected a 40-character uppercase certificate fingerprint"
  /usr/bin/security find-identity -v -p codesigning |
    grep -E "^[[:space:]]*[0-9]+\\) $identity \"Developer ID Application: " >/dev/null ||
    die "configured Developer ID Application identity unavailable"
fi

# Same compiler as upstream's release job.
toolchain="$(awk '/toolchain: [0-9]/ {print $2; exit}' .github/workflows/package.yml)"
[[ -n $toolchain ]] || die "could not read the toolchain from package.yml"
export RUSTUP_TOOLCHAIN="$toolchain"
grep -q "^$toolchain" < <(rustup toolchain list) ||
  rustup toolchain install "$toolchain" --profile minimal --target aarch64-apple-darwin --target x86_64-apple-darwin

# Nothing compiled in from the environment beyond what the tree says.
export MAILCRAFT_REPORT_URL=
unset MAILCRAFT_GOOGLE_CLIENT_ID MAILCRAFT_GOOGLE_CLIENT_SECRET MACOS_SIGN_IDENTITY APPLE_ID APPLE_PASSWORD APPLE_TEAM_ID
MAILCRAFT_BUILD_SHA="$(git rev-parse HEAD)"
export MAILCRAFT_BUILD_SHA

# Download first, then build with the network off: no build script can fetch anything.
cargo fetch --locked
export CARGO_NET_OFFLINE=true
bash packaging/macos/package.sh --arch "$ARCH" --no-run

app="target/macos-package/MailCraft.app"
bin="$app/Contents/MacOS/MailCraft"
[[ -x $bin ]] || die "no binary at $bin"

# The patches in LEDO.md must hold in the binary itself. (strings to a file, not a pipe into
# grep -q: under pipefail that pipe can fail and read as "not found".)
strings -a "$bin" > "$ROOT/target/ledo-strings.txt"
fail=0
for needle in "api.github.com" "mailcraft.work/api"; do
  if grep -q -F "$needle" "$ROOT/target/ledo-strings.txt"; then
    echo "FAIL: '$needle' is in the binary" >&2
    fail=1
  else
    echo "ok: '$needle' not in the binary"
  fi
done
[[ $fail == 0 ]] || die "refusing this build: the updater or report relay is compiled in"
codesign --verify --strict --deep "$app"

# Only the reviewed local app uses the key. The archive, DMG and CLI stay ad hoc.
if [[ -n $identity ]]; then
  /usr/bin/codesign --force --sign "$identity" --timestamp --options runtime \
    --entitlements packaging/macos/entitlements.plist "$app"
  /usr/bin/codesign --verify --strict --deep -R="certificate leaf = H\"$identity\"" "$app"
fi

version="$(awk -F'"' '/^version = / {print $2; exit}' Cargo.toml)"
upstream_tag="$(git describe --tags --abbrev=0 2>/dev/null || echo unknown)"
dmg="dist/release/mailcraft-$version-macos-$ARCH.dmg"
info="dist/release/LEDO-BUILD-$version-$ARCH.txt"
{
  echo "MailCraft $version (ledo rebuild)"
  echo "upstream tag:  $upstream_tag ($(git rev-parse "$upstream_tag^{commit}" 2>/dev/null || echo ?))"
  echo "ledo commit:   $MAILCRAFT_BUILD_SHA ($branch)"
  echo "toolchain:     $(rustc --version)"
  echo "local app signing: ${identity:-ad hoc}"
  echo "built:         $(date -u +%Y-%m-%dT%H:%M:%SZ) on $(sw_vers -productName) $(sw_vers -productVersion)"
  echo "sha256 binary: $(shasum -a 256 "$bin" | cut -d' ' -f1)"
  [[ -f $dmg ]] && echo "sha256 dmg:    $(shasum -a 256 "$dmg" | cut -d' ' -f1)"
} | tee "$info"
echo "==> $app"
