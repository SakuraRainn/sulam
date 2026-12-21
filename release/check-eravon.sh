#!/usr/bin/env bash
# Compares the Eravon facts in release/chains.toml with Eravon's own sources
# at the pinned tag, read with `git show` from a checkout of Eravon (default
# ../eravon). It changes nothing there.
#
#   release/check-eravon.sh [<eravon checkout>] [<tag>]
#
# Checked: the current table of base/eravon-standard/CODEHASH.md (its first
# `logic`, `proxyCodeHash` and `logicInitcodeHash`) is the first `eravon` row
# of every chain; every other address and hash in chains.toml's `eravon` and
# `tokens` is in crates/eravon-literals/src/constants.rs or CODEHASH.md.
set -euo pipefail

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
eravon=${1:-$root/../eravon}
tag=${2:-v0.1.5}
chains=$root/release/chains.toml

codehash=$(git -C "$eravon" show "$tag:base/eravon-standard/CODEHASH.md")
constants=$(git -C "$eravon" show "$tag:crates/eravon-literals/src/constants.rs")

first() { # the first value of key $1 in CODEHASH.md's tables
  printf '%s\n' "$codehash" | sed -n "s/^| 1 | \`$1\` | \`\(0x[0-9a-fA-F]*\)\` |\$/\1/p" | head -n 1
}
logic=$(first logic)
proxy=$(first proxyCodeHash)
init=$(first logicInitcodeHash)
[ -n "$logic" ] && [ -n "$proxy" ] && [ -n "$init" ] || {
  echo "CODEHASH.md: the current table was not found" >&2
  exit 1
}

bad=0
row="{ logic = \"$logic\", proxy_code_hash = \"$proxy\", logic_initcode_hash = \"$init\" }"
chains_n=$(grep -c '^\[\[chain\]\]' "$chains")
rows_n=$(grep -c -F "  $row," "$chains")
if [ "$rows_n" -ne "$chains_n" ]; then
  echo "the current Eravon row ($logic) is on $rows_n of $chains_n chains" >&2
  bad=1
fi
first_rows=$(awk '/^eravon = \[/{getline; print}' "$chains" | grep -c -F "  $row," || true)
if [ "$first_rows" -ne "$chains_n" ]; then
  echo "the current Eravon row is not the first row of every chain" >&2
  bad=1
fi

# Every other hex value in the eravon and tokens rows is in Eravon's sources.
both=$(printf '%s\n%s\n' "$codehash" "$constants" | tr 'A-F' 'a-f')
while read -r v; do
  if ! grep -q -F "$(printf '%s' "$v" | tr 'A-F' 'a-f')" <<<"$both"; then
    echo "not in Eravon $tag: $v" >&2
    bad=1
  fi
done < <(grep -E '^  \{ (logic|symbol) = ' "$chains" | grep -o -E '0x[0-9a-fA-F]{40}([0-9a-fA-F]{24})?' | sort -u)

if [ "$bad" -ne 0 ]; then
  exit 1
fi
echo "release/chains.toml matches Eravon $tag"
