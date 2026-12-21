#!/usr/bin/env bash
# Step 4 of the release workflow (docs/design/release.md, "Release
# workflow"): builds a release again in a fresh clone and compares every
# file with the draft release's, byte for byte. Any difference, a missing
# file or an extra one, exits 1 and stops the release.
#
#   release/rebuild.sh v<version> [--draft-dir <dir>] [--repo <git url or path>]
#       [--github <owner/repo>] [--built <dir>] [--unavailable aarch64=<reason>]
#
# --draft-dir  the draft's files, already downloaded. Without it they are
#              downloaded with `gh release download v<version>` from
#              --github (default SakuraRainn/sulam); a draft needs `gh` signed
#              in to an account that can see it. Nothing is uploaded.
# --repo       where to clone from (default https://github.com/<github>.git).
# --built      files already built by release/build.sh elsewhere; then no
#              clone and no build.
# --unavailable passed on to release/build.sh, when the release has no
#              aarch64 files.
#
# The clone is made in a new temporary folder, at another path than any
# earlier build, and runs release/build.sh there in `nix develop`.
set -euo pipefail

usage() {
  echo "usage: $0 v<version> [--draft-dir <dir>] [--repo <url or path>] [--github <owner/repo>] [--built <dir>] [--unavailable aarch64=<reason>]" >&2
  exit 2
}

[ "$#" -ge 1 ] || usage
tag=$1
shift
[[ $tag =~ ^v([0-9]+\.[0-9]+\.[0-9]+)$ ]] || {
  echo "$tag is not v<MAJOR.MINOR.PATCH>" >&2
  exit 2
}
version=${BASH_REMATCH[1]}
draft='' repo='' github=SakuraRainn/sulam built=''
build_args=()
while [ "$#" -gt 0 ]; do
  [ "$#" -ge 2 ] || usage
  case $1 in
    --draft-dir) draft=$2 ;;
    --repo) repo=$2 ;;
    --github) github=$2 ;;
    --built) built=$2 ;;
    --unavailable) build_args+=(--unavailable "$2") ;;
    *) usage ;;
  esac
  shift 2
done

work=$(mktemp -d "${TMPDIR:-/tmp}/sulam-rebuild-$version-XXXXXX")
keep=0
cleanup() { [ "$keep" -eq 1 ] || rm -rf "$work"; }
trap cleanup EXIT

if [ -z "$draft" ]; then
  draft=$work/draft
  mkdir -p "$draft"
  echo "--- downloading the draft $tag from $github"
  gh release download "$tag" --repo "$github" --dir "$draft"
fi
[ -d "$draft" ] || {
  echo "$draft is not a folder" >&2
  exit 2
}

if [ -z "$built" ]; then
  repo=${repo:-https://github.com/$github.git}
  echo "--- cloning $tag into $work/sulam"
  git clone --quiet --branch "$tag" --depth 1 "$repo" "$work/sulam"
  built=$work/out
  (cd "$work/sulam" && nix develop -c release/build.sh "$version" "$built" "${build_args[@]}")
  # Keep the build when it differs, to look at.
  keep=1
fi
[ -d "$built" ] || {
  echo "$built is not a folder" >&2
  exit 2
}

# Every file of folder $1 but ledger kits: the draft may also hold the kit
# (step 7), which is not built.
names() {
  local f
  for f in "$1"/*; do
    f=${f##*/}
    case $f in
      *.zkit) ;;
      *) [ -f "$1/$f" ] && printf '%s\n' "$f" ;;
    esac
  done
}
differ=0
while read -r f; do
  if [ ! -f "$built/$f" ]; then
    echo "MISSING in the rebuild  $f"
    differ=1
  elif [ ! -f "$draft/$f" ]; then
    echo "MISSING in the draft    $f"
    differ=1
  elif cmp -s "$draft/$f" "$built/$f"; then
    echo "same     $(sha256sum "$built/$f" | cut -d' ' -f1)  $f"
  else
    echo "DIFFERS  $f"
    differ=1
  fi
done < <(sort -u <(names "$draft") <(names "$built"))

if [ "$differ" -ne 0 ]; then
  [ "$keep" -eq 1 ] && echo "The rebuild is kept in $built." >&2
  echo "The rebuild differs from the draft $tag: stop the release." >&2
  exit 1
fi
keep=0
echo "Every file of $tag is the same, byte for byte."
