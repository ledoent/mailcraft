#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Before taking a new upstream release: print what changed between two upstream tags in the
# places that decide what the app can do to us, and scan the new tag's dependencies. It reads
# and scans only; it builds nothing and runs no code from the new tag. See LEDO.md.
#
#   ledo/review-upgrade.sh v0.16.0 v0.17.0 | tee review-v0.17.0.txt
set -euo pipefail

OLD="${1:?usage: ledo/review-upgrade.sh <old-tag> <new-tag>}"
NEW="${2:?usage: ledo/review-upgrade.sh <old-tag> <new-tag>}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
git fetch upstream --tags --quiet

section() { printf '\n== %s\n' "$*"; }

# Paths where a change alters what the app sends, runs, trusts or replaces.
SENSITIVE=(
  .cargo Cargo.toml deny.toml osv-scanner.toml packaging .github/workflows
  ':(glob)**/build.rs'
  crates/net/src/update.rs crates/net/src/update_download.rs crates/net/src/report.rs
  crates/net/src/dns.rs crates/net/src/discover.rs crates/net/src/tls.rs crates/net/src/pinned.rs
  apps/mailcraft/src/main.rs apps/mailcraft/src/self_update.rs apps/mailcraft/src/updater.rs
  apps/mailcraft/src/update_flow.rs apps/mailcraft/src/install.rs apps/mailcraft/src/control_server.rs
  apps/mailcraft/src/sender_images.rs apps/mailcraft/src/secrets.rs
)

section "release $NEW"
sha="$(git rev-parse "$NEW^{commit}")"
git log -1 --format='commit %H%nauthor %an <%ae>  %ad' "$sha"
git tag -v "$NEW" >/dev/null 2>&1 && echo "tag signature: good" || echo "tag signature: none or unverifiable"
gh api "repos/UCSLabs/mailcraft/commits/$sha" -q '.commit.verification | "commit signature on GitHub: verified=\(.verified) (\(.reason))"' 2>/dev/null ||
  echo "commit signature on GitHub: (could not ask)"
echo "$(git rev-list --count "$OLD..$NEW") commits; $(git diff --shortstat "$OLD" "$NEW")"

section "sensitive paths changed (read each diff: git diff $OLD $NEW -- <path>)"
git diff --stat=120 "$OLD" "$NEW" -- "${SENSITIVE[@]}" || true

lockpkgs() {
  git show "$1:Cargo.lock" |
    awk '/^name = /{n=$3} /^version = /{v=$3} /^source = /{s=$3} /^$/{if(n)print n, v, s; n=v=s=""} END{if(n)print n, v, s}' |
    tr -d '"' | sed 's#registry+https://github.com/rust-lang/crates.io-index#crates.io#' | sort
}
section "dependencies: added (>) and removed (<)"
diff <(lockpkgs "$OLD") <(lockpkgs "$NEW") | grep '^[<>]' || echo "(none)"
section "dependencies not from crates.io in $NEW"
lockpkgs "$NEW" | awk '$3 != "" && $3 != "crates.io"' || true
git diff "$OLD" "$NEW" -- Cargo.toml | grep -E '^[+-].*(\[patch|git *=)' || echo "(no [patch]/git changes in Cargo.toml)"

hosts() {
  git grep -h -o -E 'https?://[A-Za-z0-9.-]+\.[A-Za-z]{2,}' "$1" -- '*.rs' ':!*test*' ':!fuzz' ':!*/examples/*' |
    sed -E 's#^https?://##' | grep -v -E '(^|\.)example(\.(com|org|net))?$' | sort -u
}
section "network hosts named in production code: new in $NEW"
comm -13 <(hosts "$OLD") <(hosts "$NEW") || true

section "added lines that spawn processes, read the environment or say unsafe (non-test)"
git diff "$OLD" "$NEW" -- '*.rs' ':!*test*' ':!fuzz' |
  grep -E '^\+' | grep -v -E '^\+\s*//' |
  grep -E 'Command::new|process::Command|\bunsafe\b|env::var|option_env!|env!\(|current_exe' || echo "(none)"

section "new call sites of what LEDO.md patches out"
git diff "$OLD" "$NEW" -- '*.rs' ':!*test*' |
  grep -E '^\+' | grep -E 'update::latest|update_download::|report::(send|relay)|of_this_copy|FINISH_UPDATE|self_update::' || echo "(none)"

section "scanners on $NEW (no upstream ignores)"
tmp="$(mktemp -d)"
trap 'git worktree remove --force "$tmp/tree" >/dev/null 2>&1 || true; rm -rf "$tmp"' EXIT
git worktree add --quiet --detach "$tmp/tree" "$NEW"
(cd "$tmp/tree" && cargo audit --file Cargo.lock 2>&1 | grep -E '^(Crate|Version|Title|ID|warning|error):|vulnerabilit' || true)
osv-scanner scan source --lockfile "$tmp/tree/Cargo.lock" --config /dev/null --format table 2>/dev/null | grep -E '^\|' || true
(cd "$tmp/tree" && RUSTUP_TOOLCHAIN="$(awk '/toolchain: [0-9]/ {print $2; exit}' .github/workflows/package.yml)" \
  cargo deny --log-level error check sources bans licenses 2>&1 | tail -5) || true

section "next"
cat <<EOF
If the above is acceptable, in ledo/repos.yaml set base: $NEW, target: ledo/$NEW and
local_from: ledo/$OLD, and drop the picks $NEW already has. Then:
  ledo/assemble.sh
  cargo xtask ci && ledo/build.sh
  git push origin ledo/$NEW
EOF
