#!/usr/bin/env bash
# Step 6 of the release workflow (docs/design/release.md, "Release
# workflow"): checks the exported ledger kit of the "Sulam releases" root
# against the chain, and every file of a release against the kit. It must
# end with COMPLETE before the release is published. It only reads and
# takes no key.
#
#   release/verify-record.sh --kit <sulam-releases.zkit> --root <0x release root> --dir <release files>
#       (--endpoint <url> --endpoint <url> | --fixture <recording>...) [--network mainnet|sepolia]
#       [--home <desktop data folder>]
#
# The same three reads as the installer's check ("How the installer checks
# a release"), with zikaron v0.2.4's command line (CLI-SCHEMA.md):
#   1. zikaron scan --ledger <kit> --endpoint <chain>=<url>...   (or --fixture)
#      a reading of the chain (section 5 `scan`; MANUAL-en.md: `--ledger` of
#      audit takes a record kit);
#   2. zikaron audit --ledger <kit> --root <root> --fragment <reading>
#      must answer COMPLETE, exit 0 (sections 2 and 5): a kit that hides an
#      anchored entry answers GAPS;
#   3. zikaron kit-verify --kit <kit> --fragment <reading>
#      each record's `content`, `anchored` and `deleted` (section 5).
# Then each file's SHA-256 must be the content of a record that is anchored
# and not deleted (`zikaron history --file` records the file's SHA-256;
# docs/design/release.md, "What Zikaron gives").
# With --home, each file is also looked up through the running desktop
# (`kit-verify --home --kit --file`: `fileFound`, `fileEntryId`).
#
# Two endpoints are asked, as the installer does; they learn this machine's
# address and the root it reads. Once the installer's own check lands
# (server/installer, agent A2), this script calls it instead of steps 1-3.
# The exact flags are confirmed in the Sepolia rehearsal.
set -euo pipefail

usage() {
  echo "usage: $0 --kit <kit> --root <0x root> --dir <release files> (--endpoint <url> --endpoint <url> | --fixture <file>...) [--network mainnet|sepolia] [--home <desktop data folder>]" >&2
  exit 2
}

kit='' root='' dir='' home='' network=mainnet
endpoints=() fixtures=()
while [ "$#" -gt 0 ]; do
  [ "$#" -ge 2 ] || usage
  case $1 in
    --kit) kit=$2 ;;
    --root) root=$2 ;;
    --dir) dir=$2 ;;
    --home) home=$2 ;;
    --network) network=$2 ;;
    --endpoint) endpoints+=("$2") ;;
    --fixture) fixtures+=("$2") ;;
    *) usage ;;
  esac
  shift 2
done
[ -n "$kit" ] && [ -n "$root" ] && [ -n "$dir" ] || usage
[[ $root =~ ^0x[0-9a-fA-F]{40}$ ]] || {
  echo "--root: 0x and 40 hex digits" >&2
  exit 2
}
case $network in
  mainnet) chain=1 ;;
  sepolia) chain=11155111 ;;
  *) usage ;;
esac
if [ "${#fixtures[@]}" -eq 0 ] && [ "${#endpoints[@]}" -lt 2 ]; then
  echo "give two --endpoint (or --fixture recordings for an offline check)" >&2
  exit 2
fi
command -v zikaron >/dev/null || {
  echo "zikaron is not on PATH" >&2
  exit 2
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# 1. The reading.
scan=(zikaron scan --ledger "$kit")
for e in "${endpoints[@]}"; do scan+=(--endpoint "$chain=$e"); done
for f in "${fixtures[@]}"; do scan+=(--fixture "$f"); done
set +e
"${scan[@]}" >"$work/reading.json"
code=$?
set -e
if [ "$code" -ne 0 ]; then
  echo "zikaron scan: exit $code; the chain could not be read" >&2
  exit 1
fi

# 2. The audit: COMPLETE, or the copy is not the whole ledger.
set +e
zikaron audit --ledger "$kit" --root "$root" --fragment "$work/reading.json" >"$work/audit.json"
code=$?
set -e
if [ "$code" -ne 0 ]; then
  echo "zikaron audit: exit $code, not COMPLETE ($(head -c 300 "$work/audit.json"))" >&2
  exit 1
fi
echo "audit: COMPLETE"

# 3. The records.
set +e
zikaron kit-verify --kit "$kit" --fragment "$work/reading.json" >"$work/records.json"
code=$?
set -e
if [ "$code" -eq 2 ] || [ "$code" -eq 4 ] || [ ! -s "$work/records.json" ]; then
  echo "zikaron kit-verify: exit $code" >&2
  exit 1
fi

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

bad=0
for f in "${files[@]}"; do
  path=$(cd "$dir" && pwd)/$f
  sha=$(sha256sum "$path" | cut -d' ' -f1)
  # The record whose content is this SHA-256: anchored, not deleted.
  state=$(node -e '
    const a = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8"));
    const want = process.argv[2];
    const norm = (c) => String(c || "").toLowerCase().replace(/^0x/, "");
    const rs = (a.records || []).filter((r) => norm(r.content) === want);
    if (rs.length === 0) { console.log("not recorded"); process.exit(0); }
    const live = rs.find((r) => r.anchored === "anchored" && !r.deleted);
    if (live) { console.log("recorded " + live.entryId); process.exit(0); }
    const del = rs.find((r) => r.deleted);
    console.log(del ? "withdrawn by " + del.deleted : "not anchored");
  ' "$work/records.json" "$sha")
  if [ -n "$home" ] && [[ $state == recorded* ]]; then
    set +e
    answer=$(zikaron kit-verify --home "$home" --kit "$kit" --file "$path")
    set -e
    found=$(node -e 'try { console.log(String(JSON.parse(process.argv[1]).fileFound)); } catch { console.log("unread"); }' "$answer")
    [ "$found" = true ] || state="not found by the desktop ($found)"
  fi
  echo "$state  $sha  $f"
  [[ $state == recorded* ]] || bad=1
done

if [ "$bad" -ne 0 ]; then
  echo "Not every file is recorded, anchored and not withdrawn." >&2
  exit 1
fi
echo "COMPLETE: every file is recorded and anchored by $root."
