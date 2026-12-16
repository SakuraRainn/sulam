#!/usr/bin/env bash
# Packs a Sepolia preview: the three static binaries, SHA256SUMS and BUILD-INFO.txt.
# Run it inside `nix develop`, after the build command below, from the top of the repository:
#   nix develop -c bash release/sepolia-preview-package.sh <tag> <commit> <out-dir>
# Used by .github/workflows/sepolia-preview.yml. It writes no time and no path of the build machine.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: $0 <sepolia-preview-YYYY-MM-DD tag> <commit sha> <out-dir>" >&2
  exit 2
fi
tag=$1
commit=$2
out=$3

target=x86_64-unknown-linux-musl
build_cmd="nix develop -c cargo build --release --locked --target $target -p sulam-installer -p sulam-control -p sulam-node"
bins=(sulam sulam-control sulam-node)

if ! [[ $tag =~ ^sepolia-preview-([0-9]{4}-[0-9]{2}-[0-9]{2})$ ]]; then
  echo "tag $tag is not sepolia-preview-YYYY-MM-DD" >&2
  exit 1
fi
date=${BASH_REMATCH[1]}
if ! [[ $commit =~ ^[0-9a-f]{40}$ ]]; then
  echo "commit $commit is not a full SHA-1" >&2
  exit 1
fi

mkdir -p "$out"
for b in "${bins[@]}"; do
  src=target/$target/release/$b
  # A static binary has no program interpreter: `file` says "statically linked" or "static-pie linked".
  desc=$(file -b "$src")
  case $desc in
    ELF\ 64-bit*x86-64*static*linked*) ;;
    *)
      echo "$b is not a static x86-64 ELF: $desc" >&2
      exit 1
      ;;
  esac
  if [[ $desc == *interpreter* || $desc == *dynamically* ]]; then
    echo "$b is dynamically linked: $desc" >&2
    exit 1
  fi
  install -m 0755 "$src" "$out/$b"
  echo "$b: $desc"
done

# Smoke test: the installer starts and prints its usage.
"$out/sulam" --help >/dev/null

(cd "$out" && sha256sum "${bins[@]}" > SHA256SUMS)

# The nixpkgs the dev shell was built from, as flake.lock pins it (node is in the dev shell).
# shellcheck disable=SC2016 # `${…}` below is JavaScript, not shell.
nixpkgs=$(node -e '
  const l = JSON.parse(require("fs").readFileSync("flake.lock", "utf8"));
  const n = l.nodes[l.nodes.root.inputs.nixpkgs].locked;
  console.log(`${n.owner}/${n.repo} ${n.rev}`);
')

cat > "$out/BUILD-INFO.txt" <<EOF
Sulam Sepolia preview. Not for mainnet. Not recorded in Zikaron.
tag: $tag
date: $date
commit: $commit
target: $target
rustc: $(rustc -V)
cargo: $(cargo -V)
nixpkgs (flake.lock): $nixpkgs
build command: $build_cmd
EOF

echo "--- SHA256SUMS"
cat "$out/SHA256SUMS"
echo "--- BUILD-INFO.txt"
cat "$out/BUILD-INFO.txt"
