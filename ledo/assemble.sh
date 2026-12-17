#!/usr/bin/env bash
# SPDX-FileCopyrightText: MailCraft contributors
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Assemble a ledo branch from ledo/repos.yaml: the reviewed upstream tag, then each in-flight
# upstream change's own commits, then a LEDO-PICKS marker, then ledo's own commits replayed from
# the branch built last (those after its marker). Nothing is pushed or built. See LEDO.md.
#
#   ledo/assemble.sh [manifest]   # default ledo/repos.yaml
#   .git/ledo-assemble/assemble.sh --continue   # after resolving a conflict (git add first)
#   .git/ledo-assemble/assemble.sh --abort      # give up, back to the branch it started from
#
# While it runs, the tree is at an earlier commit that may not have this script: it keeps a copy
# of itself in .git/ledo-assemble/, which --continue and --abort are run from.
set -euo pipefail

ROOT="$(git rev-parse --show-toplevel)"
cd "$ROOT"
STATE="$(git rev-parse --git-path ledo-assemble)"

die() { echo "ledo/assemble.sh: $*" >&2; exit 1; }
say() { echo "ledo/assemble.sh: $*"; }
command -v yq >/dev/null || die "needs yq (brew install yq)"

picking() { [[ -e "$(git rev-parse --git-path CHERRY_PICK_HEAD)" ]]; }

# Subjects here start with "#<issue>:": with git's usual "#" for comments, a cherry-pick that
# stopped at a conflict would lose that line when it is committed.
pick() { git -c core.commentChar=';' cherry-pick "$@"; }

# One line of $STATE/todo: "pick <sha> <label>", "local <sha> <label>" or "marker".
apply() {
  local kind="$1" sha="${2:-}"
  case "$kind" in
    pick) pick -x --empty=drop "$sha" ;;
    local) pick --empty=drop "$sha" ;;
    marker) git commit --allow-empty --quiet --file "$STATE/marker.txt" ;;
    *) die "bad line in $STATE/todo: $kind" ;;
  esac
}

stopped() {
  echo >&2
  echo "ledo/assemble.sh: stopped at $1" >&2
  git diff --name-only --diff-filter=U | sed 's/^/  conflict: /' >&2
  echo "Resolve, git add the files, then run $STATE/assemble.sh --continue (or --abort)." >&2
  exit 1
}

run_todo() {
  while [[ -s "$STATE/todo" ]]; do
    local line kind sha label
    line="$(head -n 1 "$STATE/todo")"
    tail -n +2 "$STATE/todo" > "$STATE/todo.next" && mv "$STATE/todo.next" "$STATE/todo"
    read -r kind sha label <<<"$line"
    apply "$kind" "$sha" || stopped "${label:-$kind} (${sha:0:9})"
  done
  finish
}

finish() {
  local target work back
  target="$(cat "$STATE/target")"
  work="$(cat "$STATE/work")"
  if git rev-parse -q --verify "refs/heads/$target" >/dev/null; then
    back="$target-before-$(date +%Y%m%d-%H%M%S)"
    git branch -m "$target" "$back"
    say "the earlier $target is kept as $back"
  fi
  git branch -m "$work" "$target"
  echo
  git log --oneline "$(cat "$STATE/base")..$target"
  echo
  say "assembled $target (nothing pushed). Next: cargo xtask ci, ledo/build.sh"
  rm -rf "$STATE"
}

case "${1:-}" in
  --continue)
    [[ -d $STATE ]] || die "nothing to continue"
    if picking; then
      git -c core.editor=true -c core.commentChar=';' cherry-pick --continue || die "the cherry-pick still has conflicts"
    fi
    run_todo
    exit 0
    ;;
  --abort)
    [[ -d $STATE ]] || die "nothing to abort"
    if picking; then git cherry-pick --abort; fi
    back_to="$(cat "$STATE/from")"
    git switch --quiet "$back_to" 2>/dev/null || git switch --quiet --detach "$back_to"
    git branch -D "$(cat "$STATE/work")" >/dev/null
    rm -rf "$STATE"
    say "aborted"
    exit 0
    ;;
  -*) die "usage: ledo/assemble.sh [manifest] | --continue | --abort" ;;
esac

MANIFEST="${1:-ledo/repos.yaml}"
[[ -f $MANIFEST ]] || die "no manifest at $MANIFEST"
[[ ! -d $STATE ]] || die "an assembly is under way: --continue or --abort"
[[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "working tree has uncommitted changes"
! picking || die "a cherry-pick is in progress"

field() { yq -r "$1 // \"\"" "$MANIFEST"; }
base="$(field .base)"
target="$(field .target)"
upstream="$(field .upstream)"
upstream_repo="$(field .upstream_repo)"
local_from="$(field .local_from)"
[[ -n $base && -n $target && -n $upstream ]] || die "$MANIFEST needs base, target and upstream"
[[ $target == ledo/* ]] || die "target must be a ledo/* branch (ledo/build.sh builds only those)"
local_from="${local_from:-$target}"

git fetch --quiet upstream --tags
git fetch --quiet origin
git rev-parse -q --verify "refs/tags/$base" >/dev/null || die "base $base is not a tag: build only on a reviewed release"
base_sha="$(git rev-parse "$base^{commit}")"

mkdir -p "$STATE"
cp "${BASH_SOURCE[0]}" "$STATE/assemble.sh"
: > "$STATE/todo"
{
  echo "LEDO-PICKS: in-flight upstream changes end here (ledo/repos.yaml)"
  echo
  echo "base $base $base_sha"
} > "$STATE/marker.txt"

# In-flight changes: each one's own commits, from where it leaves the upstream branch.
# (`pr` goes last: read takes tabs in a row as one, so an empty field before another is lost.)
while IFS=$'\t' read -r ref adapted pr; do
  [[ -n $ref ]] || continue
  sha="$(git rev-parse -q --verify "$ref^{commit}")" || { rm -rf "$STATE"; die "no such ref: $ref"; }
  label="$ref${pr:+ (#$pr)}"
  if [[ -n $pr && -n $upstream_repo ]]; then
    if pr_info="$(gh pr view "$pr" --repo "$upstream_repo" --json state,headRefOid -q '.state+" "+.headRefOid' 2>/dev/null)"; then
      read -r pr_state pr_head <<<"$pr_info"
      [[ $pr_state == OPEN ]] || say "note: #$pr is $pr_state: drop it from $MANIFEST once $base has it"
      if [[ $adapted == true ]]; then
        say "note: $ref is #$pr adapted to $base (the PR's head is ${pr_head:0:9}: redo it when that changes)"
      elif [[ $pr_head != "$sha" ]]; then
        say "note: $ref is ${sha:0:9}, but #$pr's head is ${pr_head:0:9}"
      fi
    else
      say "note: could not ask GitHub about #$pr"
    fi
  fi
  from="$(git merge-base "$ref" "$upstream")"
  n=0
  # (git cherry: "-" is a commit the base already has, by its patch.)
  while read -r mark c; do
    if [[ $mark == + ]]; then
      echo "pick $c $label" >> "$STATE/todo"
      n=$((n + 1))
    fi
  done < <(git cherry "$base_sha" "$ref" "$from")
  say "$label: $n commit(s)"
  echo "pick $label ${sha:0:12} ($n)" >> "$STATE/marker.txt"
done < <(yq -r '.picks[] | [.ref, (.adapted // false), (.pr // "")] | @tsv' "$MANIFEST")

echo marker >> "$STATE/todo"
{
  echo
  echo "The commits after this one are ledo's own: ledo/assemble.sh replays them on the next build."
} >> "$STATE/marker.txt"

# ledo's own commits: named in the manifest, or those after the marker of the branch built last.
named="$(yq -r '(.local_commits // [])[]' "$MANIFEST")"
if [[ -n $named ]]; then
  while read -r c; do
    full="$(git rev-parse -q --verify "$c^{commit}")" || { rm -rf "$STATE"; die "no such commit: $c"; }
    echo "local $full $(git log -1 --format=%s "$full" | cut -c1-60)" >> "$STATE/todo"
  done <<<"$named"
else
  git rev-parse -q --verify "refs/heads/$local_from" >/dev/null || { rm -rf "$STATE"; die "no branch $local_from to take ledo's commits from"; }
  marker="$(git log -1 --format=%H --grep='^LEDO-PICKS:' "$local_from")"
  [[ -n $marker ]] || { rm -rf "$STATE"; die "$local_from has no LEDO-PICKS marker: name its commits once in local_commits"; }
  while read -r c; do
    echo "local $c $(git log -1 --format=%s "$c" | cut -c1-60)" >> "$STATE/todo"
  done < <(git rev-list --reverse --no-merges "$marker..$local_from")
fi
say "ledo's own: $(grep -c '^local ' "$STATE/todo" || true) commit(s)"

# Remember resolved conflicts, so the next tag replays them.
git config rerere.enabled true
git config rerere.autoUpdate true

work="ledo-assemble/$target"
! git rev-parse -q --verify "refs/heads/$work" >/dev/null || { rm -rf "$STATE"; die "branch $work exists: delete it first"; }
from_branch="$(git branch --show-current)"
echo "${from_branch:-$(git rev-parse HEAD)}" > "$STATE/from"
echo "$target" > "$STATE/target"
echo "$work" > "$STATE/work"
echo "$base_sha" > "$STATE/base"
git switch --quiet -c "$work" "$base_sha"
run_todo
