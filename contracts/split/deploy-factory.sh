#!/usr/bin/env bash
# For the authors: whether SulamSplitFactory is on a chain, and if not, the
# command that deploys it (docs/design/split-factory.md, "Who deploys what").
#
# Usage, from anywhere, in `nix develop`: contracts/split/deploy-factory.sh <rpc-url>
#
# The factory is deployed through the deterministic CREATE2 deployer
# 0x4e59b44847b379578588920cA78FbF26c0B4956C with the salt 0, so its
# address follows from its creation code alone and is the same on every
# chain. The script:
#   1. computes that address from server/installer/assets/
#      sulam-split-factory.initcode.hex and checks it is the one in
#      sulam-split-factory.address;
#   2. reads the chain (eth_chainId, eth_getCode, eth_estimateGas): is the
#      deployer there, is the factory there, with the checked-in runtime code;
#   3. if the factory is not there, prints the `cast send` command that
#      deploys it, with `--interactive`, which asks for the key when it runs.
# It never sends a transaction and never takes a key. It prints no RPC URL,
# which may carry an access key: the command it prints reads it from
# $RPC_URL.
#
# Exit: 0 the factory is there with the right code, or the command is
# printed; 1 the factory's address holds other code, the deployer is
# missing, or the assets disagree; 2 usage.
set -euo pipefail

DEPLOYER=0x4e59b44847b379578588920cA78FbF26c0B4956C
SALT=0x0000000000000000000000000000000000000000000000000000000000000000

[ "$#" -eq 1 ] && [ -n "$1" ] || {
  echo "usage: $0 <rpc-url>" >&2
  exit 2
}
rpc=$1

here="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
assets="$(cd "$here/../.." && pwd)/server/installer/assets"

fail() {
  echo "deploy-factory.sh: $*" >&2
  exit 1
}
command -v cast >/dev/null || fail "cast is not on PATH (run it in \`nix develop\`)"

hex() { tr -d '[:space:]' <"$assets/$1" | tr '[:upper:]' '[:lower:]'; }
initcode=$(hex sulam-split-factory.initcode.hex)
runtime=$(hex sulam-split-factory.runtime.hex)
recorded=$(tr -d '[:space:]' <"$assets/sulam-split-factory.address")

# 1. The address, from the creation code.
init_hash=$(cast keccak "$initcode")
factory=$(cast create2 --deployer "$DEPLOYER" --salt "$SALT" --init-code-hash "$init_hash" | cut -f1 | cut -d' ' -f1)
[ "$factory" = "$recorded" ] ||
  fail "CREATE2 of sulam-split-factory.initcode.hex gives $factory, not $recorded (sulam-split-factory.address)"
runtime_hash=$(cast keccak "$runtime")

# 2. The chain. Errors never repeat the URL.
chain=$(cast chain-id --rpc-url "$rpc" 2>/dev/null) || fail "the RPC endpoint did not answer eth_chainId"
code_at() { cast code --rpc-url "$rpc" "$1" 2>/dev/null | tr '[:upper:]' '[:lower:]'; }
deployer_code=$(code_at "$DEPLOYER") || fail "the RPC endpoint did not answer eth_getCode"
factory_code=$(code_at "$factory") || fail "the RPC endpoint did not answer eth_getCode"

echo "chain id:      $chain"
echo "factory:       $factory"
echo "runtime hash:  $runtime_hash"
echo "initcode hash: $init_hash"

if [ "$factory_code" != 0x ] && [ -n "$factory_code" ]; then
  if [ "$factory_code" = "$runtime" ]; then
    echo "The factory is already deployed on chain $chain, with the checked-in runtime code. Nothing to do."
    exit 0
  fi
  fail "the factory's address on chain $chain holds other code (keccak $(cast keccak "$factory_code")), not the checked-in runtime code"
fi
if [ "$deployer_code" = 0x ] || [ -z "$deployer_code" ]; then
  fail "the deterministic deployer $DEPLOYER has no code on chain $chain: the factory can't be deployed at $factory there"
fi

data=$SALT${initcode#0x}
gas=$(cast estimate --rpc-url "$rpc" "$DEPLOYER" "$data" 2>/dev/null) || gas="unknown (eth_estimateGas failed)"

echo "The factory is not deployed on chain $chain. Estimated gas: $gas."
echo "To deploy it, set RPC_URL to the same endpoint and run (it asks for the key):"
echo
echo "  cast send --interactive --rpc-url \"\$RPC_URL\" $DEPLOYER $data"
echo
echo "Then run this script again: it checks the code at $factory."
echo "This script sent nothing."
