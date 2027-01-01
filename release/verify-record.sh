#!/usr/bin/env bash
# Step 6 of the release workflow (docs/design/release.md, "Release
# workflow"): checks the exported ledger kit of the "Sulam releases" root
# against the chain, and every file of a release against the kit. It must
# end with COMPLETE before the release is published. It only reads and
# takes no key.
#
#   release/verify-record.sh --kit <sulam-releases.zkit> --root <0x release root> --dir <release files>
#       (--endpoint <url> --endpoint <url> | --fixture <recording>...) [--network mainnet|sepolia]
#       [--keys <0x key>[,<0x key>...]] [--to-block <n>] [--home <desktop data folder>]
#
# It runs the same zikaron checks as the installer
# (server/installer/src/download/record.rs, `Reader::scan`, `audit`,
# `records`), with zikaron v0.2.4's command line (CLI-SCHEMA.md):
#   1. zikaron scan --basis <basis.json> --endpoint <chain>=<url>...
#      a reading of the chain (section 5 `scan`; section 8 `--basis`,
#      `--endpoint`). The basis is record.rs `basis_json`: one chain, the
#      registry from its start block to `to`, and as senders the root and
#      its keys (`--keys`, the installer's RELEASE_KEYS), lower case, in byte
#      order without repeats. `to` is the lower of the two endpoints' latest
#      blocks less 64 (record.rs HEAD_MARGIN), or `--to-block`. The answer
#      must be `ok` and not `singleSource`.
#      With --fixture (an offline check) zikaron takes no --basis: the
#      recording carries its own, which must name the same chain, registry,
#      start block and senders (and `--to-block`, if given).
#   2. zikaron audit --ledger <kit> --root <root> --fragment <reading>
#      must be labelled COMPLETE, for this root, with entries (section 6);
#      a kit that hides an anchored entry answers GAPS. Its `anchored` is a
#      list of {entry_id, anchors} rows (base/docs/zikaron-v2.md 8.6); an
#      answer in another shape is refused, not read as "none anchored".
#   3. zikaron kit-verify --kit <kit> --fragment <reading>
#      each record's `content` and `deleted` (section 5). It exits 3
#      (E_RECORDS) when the kit left originals out, as the programs are:
#      that is an answer, and each file is hashed here.
# Then each file's SHA-256 must be the content of a record the audit lists
# as anchored, and not deleted (`zikaron history --file` records the file's
# SHA-256; docs/design/release.md, "What Zikaron gives"). The reading ends
# 64 blocks before the nodes' head, so an anchor sent in the last minutes is
# not counted yet: the answer then names the last block read.
# With --home, each file is also looked up through the running desktop
# (`kit-verify --home --kit --file`: `fileFound`, `fileEntryId`).
#
# Two endpoints are asked, as the installer does; they learn this machine's
# address and the root it reads. Error messages never repeat an endpoint's
# URL, which may carry an access key.
set -euo pipefail

usage() {
  echo "usage: $0 --kit <kit> --root <0x root> --dir <release files> (--endpoint <url> --endpoint <url> | --fixture <file>...) [--network mainnet|sepolia] [--keys <0x key>[,...]] [--to-block <n>] [--home <desktop data folder>]" >&2
  exit 2
}

kit='' root='' dir='' home='' network=mainnet keys='' to_block=''
endpoints=() fixtures=()
while [ "$#" -gt 0 ]; do
  [ "$#" -ge 2 ] || usage
  case $1 in
    --kit) kit=$2 ;;
    --root) root=$2 ;;
    --dir) dir=$2 ;;
    --home) home=$2 ;;
    --network) network=$2 ;;
    --keys) keys=$2 ;;
    --to-block) to_block=$2 ;;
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
# The chain, registry and first block read: record.rs MAINNET and SEPOLIA.
# On mainnet it is the release root's first transaction; never a later block.
case $network in
  mainnet) chain=1 registry=0x36ea8a857a5fe813429d4d9947000c644a88809a from_block=26688841 ;;
  sepolia) chain=11155111 registry=0xc29410b882c4c3b77e33659d2f06ac563e7b08a3 from_block=11715660 ;;
  *) usage ;;
esac
head_margin=64
# The senders: the root and its keys, lower case, byte order, no repeats.
senders=("${root,,}")
if [ -n "$keys" ]; then
  IFS=, read -r -a given <<<"$keys"
  for k in "${given[@]}"; do
    [[ $k =~ ^0x[0-9a-fA-F]{40}$ ]] || {
      echo "--keys: each key 0x and 40 hex digits, comma separated" >&2
      exit 2
    }
    senders+=("${k,,}")
  done
fi
mapfile -t senders < <(printf '%s\n' "${senders[@]}" | LC_ALL=C sort -u)
if [ -n "$to_block" ] && ! [[ $to_block =~ ^[0-9]{1,15}$ ]]; then
  echo "--to-block: a block number" >&2
  exit 2
fi
if [ "${#fixtures[@]}" -gt 0 ] && [ "${#endpoints[@]}" -gt 0 ]; then
  echo "give --endpoint or --fixture, not both" >&2
  exit 2
fi
if [ "${#fixtures[@]}" -eq 0 ] && [ "${#endpoints[@]}" -lt 2 ]; then
  echo "give two --endpoint (or --fixture recordings for an offline check)" >&2
  exit 2
fi
command -v zikaron >/dev/null || {
  echo "zikaron is not on PATH" >&2
  exit 2
}
command -v node >/dev/null || {
  echo "node is not on PATH (it is in nix develop)" >&2
  exit 2
}

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# record.rs basis_json, byte for byte.
basis_json() {
  local s='' k
  for k in "${senders[@]}"; do s+="${s:+,}\"$k\""; done
  printf '{"chains":[{"chainId":%s,"fromBlock":%s,"registries":["%s"],"senders":[%s],"toBlock":%s}]}' \
    "$chain" "$from_block" "$registry" "$s" "$1"
}

# 1. The reading.
if [ "${#fixtures[@]}" -eq 0 ]; then
  if [ -z "$to_block" ]; then
    # The lower of the endpoints' latest blocks, less the margin.
    head=''
    for i in "${!endpoints[@]}"; do
      h=$(node -e '
        fetch(process.argv[1], {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "eth_blockNumber", params: [] }),
          signal: AbortSignal.timeout(30000),
        })
          .then((r) => (r.ok ? r.json() : Promise.reject(new Error("HTTP " + r.status))))
          .then((j) => {
            if (typeof j.result !== "string" || !/^0x[0-9a-fA-F]{1,15}$/.test(j.result)) throw new Error("no block number in the answer");
            console.log(parseInt(j.result.slice(2), 16));
          })
          .catch((e) => { console.error(String(e.message || e).replace(/https?:\/\/\S+/g, "<url>")); process.exit(1); });
      ' "${endpoints[$i]}") || {
        echo "endpoint $((i + 1)) of ${#endpoints[@]} did not give its latest block" >&2
        exit 1
      }
      if [ -z "$head" ] || [ "$h" -lt "$head" ]; then head=$h; fi
    done
    to_block=$((head - head_margin))
    if [ "$to_block" -lt "$from_block" ]; then
      echo "the endpoints' latest block $head is before the registry's start block" >&2
      exit 1
    fi
  fi
  basis_json "$to_block" >"$work/basis.json"
  scan=(zikaron scan --basis "$work/basis.json")
  for e in "${endpoints[@]}"; do scan+=(--endpoint "$chain=$e"); done
else
  scan=(zikaron scan)
  for f in "${fixtures[@]}"; do scan+=(--fixture "$f"); done
fi
set +e
"${scan[@]}" >"$work/reading.json"
code=$?
set -e
# As record.rs: exit 0, `ok`, and two sources (not `singleSource`). In an
# offline check, the recording's basis must be this one.
want=''
[ "${#fixtures[@]}" -gt 0 ] && want=$(basis_json "${to_block:-0}")
why=$(node -e '
  const fs = require("fs");
  let j;
  try { j = JSON.parse(fs.readFileSync(process.argv[1], "utf8")); } catch { console.log("an answer that is not JSON"); process.exit(0); }
  if (j.ok !== true) { console.log(["not ok", j.reason, j.token].filter(Boolean).join(" ")); process.exit(0); }
  if (j.singleSource !== false) { console.log("only one source answered the chain reading; two are needed"); process.exit(0); }
  if (process.argv[2]) {
    const want = JSON.parse(process.argv[2]).chains[0];
    const got = (((j.fragment || {}).basis || {}).chains || [])[0] || {};
    const same = (a, b) => JSON.stringify(a) === JSON.stringify(b);
    const ok = got.chainId === want.chainId && got.fromBlock === want.fromBlock &&
      same((got.registries || []).map((r) => String(r).toLowerCase()), want.registries) &&
      same((got.senders || []).map((r) => String(r).toLowerCase()).sort(), want.senders) &&
      (process.argv[3] === "" || got.toBlock === want.toBlock);
    if (!ok || (((j.fragment || {}).basis || {}).chains || []).length !== 1) { console.log("the recording reads another basis than this root on this chain"); process.exit(0); }
  }
  console.log("");
' "$work/reading.json" "$want" "$to_block")
if [ "$code" -ne 0 ] || [ -n "$why" ]; then
  echo "zikaron scan: exit $code${why:+, $why}; the chain could not be read" >&2
  exit 1
fi

# 2. The audit: COMPLETE for this root, or the copy is not the whole ledger.
set +e
zikaron audit --ledger "$kit" --root "$root" --fragment "$work/reading.json" >"$work/audit.json"
code=$?
set -e
label=$(node -e '
  let j = {};
  try { j = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")); } catch {}
  const label = typeof j.label === "string" ? j.label : "no label";
  if (label !== "COMPLETE") { console.log(label); process.exit(0); }
  if (String(j.root || "").toLowerCase() !== process.argv[2].toLowerCase() || !(j.entries > 0)) {
    console.log("no entry of root " + process.argv[2]); process.exit(0);
  }
  if (!Array.isArray(j.anchored) || !j.anchored.every((r) => r && typeof r.entry_id === "string")) {
    console.log("no list of anchored entries"); process.exit(0);
  }
  console.log("COMPLETE");
' "$work/audit.json" "$root")
if [ "$code" -ne 0 ] || [ "$label" != COMPLETE ]; then
  echo "zikaron audit: exit $code, not COMPLETE ($label)" >&2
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

# The last block read: --to-block, the nodes' head less the margin, or the
# recording's own basis.
last=${to_block:-$(node -e '
  try { const j = JSON.parse(require("fs").readFileSync(process.argv[1], "utf8")); console.log(j.fragment.basis.chains[0].toBlock ?? "unknown"); } catch { console.log("unknown"); }
' "$work/reading.json")}

bad=0 unanchored=0
for f in "${files[@]}"; do
  path=$(cd "$dir" && pwd)/$f
  sha=$(sha256sum "$path" | cut -d' ' -f1)
  # The record whose content is this SHA-256, among the entries the audit
  # lists as anchored (record.rs `decide`): live unless every one is deleted.
  state=$(node -e '
    const fs = require("fs");
    const a = JSON.parse(fs.readFileSync(process.argv[1], "utf8"));
    const au = JSON.parse(fs.readFileSync(process.argv[2], "utf8"));
    const want = process.argv[3];
    const lc = (c) => String(c || "").toLowerCase();
    const anchored = new Set((au.anchored || []).map((r) => lc(r.entry_id)));
    const rs = (a.records || []).filter((r) => lc(r.content).replace(/^0x/, "") === want);
    if (rs.length === 0) { console.log("not recorded"); process.exit(0); }
    const held = rs.filter((r) => anchored.has(lc(r.entryId)));
    if (held.length === 0) { console.log("not anchored"); process.exit(0); }
    const live = held.find((r) => !r.deleted);
    if (live) { console.log("recorded " + live.entryId); process.exit(0); }
    console.log("withdrawn by " + held[0].deleted);
  ' "$work/records.json" "$work/audit.json" "$sha")
  if [ -n "$home" ] && [[ $state == recorded* ]]; then
    set +e
    answer=$(zikaron kit-verify --home "$home" --kit "$kit" --file "$path")
    set -e
    found=$(node -e 'try { console.log(String(JSON.parse(process.argv[1]).fileFound)); } catch { console.log("unread"); }' "$answer")
    [ "$found" = true ] || state="not found by the desktop ($found)"
  fi
  echo "$state  $sha  $f"
  [[ $state == recorded* ]] || bad=1
  [ "$state" != "not anchored" ] || unanchored=1
done

if [ "$unanchored" -ne 0 ]; then
  echo "The chain was read up to block $last; an anchor is read only once $head_margin blocks have passed it. If the record was just anchored, run again in a few minutes." >&2
fi
if [ "$bad" -ne 0 ]; then
  echo "Not every file is recorded, anchored and not withdrawn." >&2
  exit 1
fi
echo "COMPLETE: every file is recorded and anchored by $root."
