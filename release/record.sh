#!/usr/bin/env bash
# Step 5 of the release workflow (docs/design/release.md, "Release
# workflow"): lists which files of a release the "Sulam releases" ledger
# already records, then prints the zikaron commands that record the others
# and anchor them. It only reads: it never records, anchors or exports, and
# takes no key. Recording a file twice makes two entries, so look first.
#
#   release/record.sh --home <desktop data folder> --dir <release files> [--kit <ledger kit: path or https address>]
#
# --home is the Zikaron desktop's data folder; the desktop must be running
# and open on the release identity. The command line works through it and
# holds no key (Zikaron v0.2.4 CLI-SCHEMA.md, section 11).
# --kit is the last exported kit of the release ledger
# (sulam-releases.zkit, or its address on the wiki). Without one, nothing
# can be listed as recorded: the first release has none.
#
# Each file is looked up with
#   zikaron kit-verify --home <home> --kit <kit> --file <file>
# which fingerprints the file as the desktop does and answers `fileFound`
# and `fileEntryId` (CLI-SCHEMA.md section 5 `kit-verify`, section 7;
# MANUAL-en.md, "kit-verify --file").
#
# The files recorded are every file of the release folder but SHA256SUMS,
# BUILD-INFO.txt and kits (docs/design/release.md, "What is recorded for
# each release").
set -euo pipefail

usage() {
  echo "usage: $0 --home <desktop data folder> --dir <release files> [--kit <kit path or https address>]" >&2
  exit 2
}

home='' dir='' kit=''
while [ "$#" -gt 0 ]; do
  [ "$#" -ge 2 ] || usage
  case $1 in
    --home) home=$2 ;;
    --dir) dir=$2 ;;
    --kit) kit=$2 ;;
    *) usage ;;
  esac
  shift 2
done
[ -n "$home" ] && [ -n "$dir" ] || usage
[ -d "$dir" ] || {
  echo "$dir is not a folder" >&2
  exit 2
}
command -v zikaron >/dev/null || {
  echo "zikaron is not on PATH" >&2
  exit 2
}

# The release files in folder $1, one a line, in byte order: every file but
# SHA256SUMS, BUILD-INFO.txt and ledger kits.
release_files() {
  local f
  for f in "$1"/*; do
    f=${f##*/}
    case $f in
      SHA256SUMS | BUILD-INFO.txt | *.zkit) ;;
      *) [ -f "$1/$f" ] && printf '%s\n' "$f" ;;
    esac
  done | LC_ALL=C sort
}
mapfile -t files < <(release_files "$dir")
[ "${#files[@]}" -gt 0 ] || {
  echo "$dir holds no release files" >&2
  exit 2
}

# `node` reads zikaron's JSON answer (it is in `nix develop`).
field() { # field <json> <key>
  node -e 'const a = JSON.parse(process.argv[1]); const v = a[process.argv[2]]; console.log(v === undefined ? "" : String(v));' "$1" "$2"
}

todo=()
for f in "${files[@]}"; do
  path=$(cd "$dir" && pwd)/$f
  sha=$(sha256sum "$path" | cut -d' ' -f1)
  if [ -z "$kit" ]; then
    echo "not recorded (no kit given)  $sha  $f"
    todo+=("$path")
    continue
  fi
  set +e
  answer=$(zikaron kit-verify --home "$home" --kit "$kit" --file "$path")
  code=$?
  set -e
  # 0, 1 and 3 are answers (CLI-SCHEMA.md section 2); 2 and 4 are not.
  if [ "$code" -eq 2 ] || [ "$code" -eq 4 ] || [ -z "$answer" ]; then
    echo "zikaron kit-verify could not answer for $f (exit $code)" >&2
    exit 1
  fi
  if [ "$(field "$answer" fileFound)" = true ]; then
    echo "recorded $(field "$answer" fileEntryId)  $sha  $f"
  else
    echo "not recorded  $sha  $f"
    todo+=("$path")
  fi
done

if [ "${#todo[@]}" -eq 0 ]; then
  echo "Every file is recorded. Nothing to do."
  exit 0
fi

version=$(printf '%s\n' "${files[@]}" | sed -n 's/^sulam-release-\(.*\)\.toml$/\1/p' | head -n 1)
echo
echo "To record the ${#todo[@]} files not recorded: in the Zikaron desktop, record each one as a"
echo "file, then \"Put all on chain\" (the card shows the gas; that is your yes). Or, through"
echo "the running desktop (zikaron v0.2.4 CLI-SCHEMA.md sections 5 and 11):"
echo
printf '  zikaron history --home %q' "$home"
for p in "${todo[@]}"; do
  printf ' \\\n    --file %q' "$p"
done
printf ' \\\n    --note %q\n' "Sulam ${version:-release}"
printf '  zikaron anchor --home %q\n' "$home"
echo
echo "This script ran neither."
