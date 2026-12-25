#!/usr/bin/env bash
# Static analysis of SulamSplit and SulamSplitFactory with Slither.
#
# Usage, from anywhere: contracts/split/analyze.sh
#
# Slither 0.11.6 comes from the nixpkgs input pinned in flake.lock
# (`nix shell --inputs-from`), forge and solc 0.8.28 from the dev shell
# with the settings of foundry.toml. Forge runs offline: solc 0.8.28 must
# already be installed by one `forge build` (see README.md). Vendored
# forge-std and the tests are not analysed.
#
# The script prints Slither's report, then compares the findings with the
# triaged list below. It exits 0 when they are the same, 1 when Slither
# finds something new or a triaged finding is gone: triage it, then update
# the list.
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
root="$(cd "$here/../.." && pwd)"

if ! command -v slither >/dev/null || ! command -v forge >/dev/null; then
  exec nix develop "$root" -c nix shell --inputs-from "$root" nixpkgs#slither-analyzer -c "$here/$(basename "${BASH_SOURCE[0]}")"
fi

# Triaged findings, one per line: "<detector> <first source element>".
# The verdict of each is in the comment above it.
expected=$(sort <<'EOF'
# False positive: `part == 0` only skips a zero credit; no balance is
# compared for equality, and an attacker can't make a part zero or not.
incorrect-equality src/SulamSplit.sol#L175-L189
# False positive: `amount == 0` makes an empty distribution revert. Tokens
# sent in only raise `amount`; nothing can lock it at exactly 0.
incorrect-equality src/SulamSplit.sol#L166-L173
# False positive: `donation` is a local uint256; Solidity sets it to 0.
uninitialized-local src/SulamSplit.sol#L123
# Informational, intended: `_safeTransfer` uses a low-level call to accept
# tokens that return nothing (USDT on Ethereum). It checks success and the
# return data, and the token has code (checked in the constructor).
low-level-calls src/SulamSplit.sol#L206-L212
# Optimization, rejected on purpose: `immutable` would write the token and
# donation into the runtime code, so every split would have a different
# code hash (see the comment in SulamSplit.sol and README.md, "Code hash").
immutable-states src/SulamSplit.sol#L45
immutable-states src/SulamSplit.sol#L43
# False positive: the "literal" is `type(SulamSplit).creationCode`, the
# split's creation code the factory deploys, not a number written by hand.
too-many-digits src/SulamSplitFactory.sol#L80-L85
EOF
)
expected=$(grep -v '^#' <<<"$expected" | sort)

tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT

cd "$here"
export FOUNDRY_OFFLINE=true
# Slither exits non-zero when it finds anything; the comparison below decides.
slither . --filter-paths 'vendor|test' --json "$tmp/slither.json" >"$tmp/report.txt" 2>&1 || true
sed $'s/\x1b\\[[0-9;]*m//g' "$tmp/report.txt" | grep -v -e "^'forge" -e '^INFO:Detectors:$' | sed -e 's/^INFO:[A-Za-z]*://' -e "s|$here/||g"

if ! grep -q '"success": true' "$tmp/slither.json"; then
  echo "analyze.sh: Slither did not run (is solc 0.8.28 installed? run 'forge build' once)" >&2
  exit 2
fi

found=$(awk -F'"' '
  /"first_markdown_element":/ { loc = $4 }
  /"check":/ { print $4 " " loc }
' "$tmp/slither.json" | sort)

if [[ "$found" == "$expected" ]]; then
  echo "analyze.sh: $(wc -l <<<"$found") findings, all triaged."
else
  echo "analyze.sh: findings differ from the triaged list (< triaged, > found):" >&2
  diff <(echo "$expected") <(echo "$found") >&2 || true
  exit 1
fi
