#!/usr/bin/env bash
# Builds a Sulam release (docs/design/release.md, "Release workflow", steps 1
# and 3): sulam, sulam-control and sulam-node for x86_64 and aarch64 (static
# musl), the runtime and creation code of sulam-split and of its factory,
# the release's pins,
# defaults and changeable settings, the manifest, SHA256SUMS and
# BUILD-INFO.txt. Then it prints the SHA-256 of every file.
#
#   nix develop -c release/build.sh <version> <out-dir> [--unavailable aarch64=<reason>]
#
# Run it from a fresh clone of the release commit, in `nix develop`. It
# refuses a tree with changes or untracked files, a RUSTC_WRAPPER (which
# would replace .cargo/remap-paths.sh and bring the machine's paths back;
# "Builds without machine paths"), and a workspace version other than
# <version>. It builds into target/release-build, which it empties first, so
# nothing of an earlier build is reused. It writes no time and no path of
# the build machine.
#
# aarch64 is built too. `--unavailable aarch64=<reason>` leaves it out and
# says why in the manifest; release-pins.toml must then mark it
# `unavailable` as well. A failed aarch64 build is an error, never skipped.
#
# It holds no key and sends nothing. Running it again needs an empty
# <out-dir>.
set -euo pipefail

usage() {
  echo "usage: $0 <version> <out-dir> [--unavailable aarch64=<reason>]" >&2
  exit 2
}

[ "$#" -ge 2 ] || usage
version=$1
out=$2
shift 2
unavailable=()
while [ "$#" -gt 0 ]; do
  case $1 in
    --unavailable)
      [ "$#" -ge 2 ] || usage
      [[ $2 == aarch64=?* ]] || {
        echo "--unavailable takes aarch64=<reason>" >&2
        exit 2
      }
      unavailable+=(--unavailable "$2")
      shift 2
      ;;
    *) usage ;;
  esac
done

fail() {
  echo "release/build.sh: $*" >&2
  exit 1
}

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "version $version is not MAJOR.MINOR.PATCH"

root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"

# --- Refusals, before anything is built.
for v in RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER RUSTC_WORKSPACE_WRAPPER CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER \
  RUSTFLAGS CARGO_ENCODED_RUSTFLAGS CARGO_BUILD_RUSTFLAGS CARGO_TARGET_DIR CARGO_BUILD_TARGET_DIR; do
  if [ -n "${!v:-}" ]; then
    fail "$v is set; a release build takes none (docs/design/release.md, \"Builds without machine paths\")"
  fi
done
[ -n "${IN_NIX_SHELL:-}" ] || fail "run it inside \`nix develop\`"
git rev-parse --git-dir >/dev/null 2>&1 || fail "not a git checkout"
if [ -n "$(git status --porcelain --untracked-files=all)" ]; then
  git status --short >&2
  fail "the tree has changes or untracked files; build from a fresh clone"
fi
ws_version=$(sed -n '/^\[workspace.package\]/,/^\[/{s/^version = "\(.*\)"$/\1/p}' Cargo.toml)
[ "$ws_version" = "$version" ] || fail "the workspace version in Cargo.toml is $ws_version, not $version"
if [ -e "$out" ] && [ -n "$(ls -A "$out")" ]; then
  fail "$out is not empty; remove it to build again"
fi
commit=$(git rev-parse HEAD)
arches=(x86_64)
[ "${#unavailable[@]}" -eq 0 ] && arches+=(aarch64)

# --- Build. Every command here is also in the manifest (release/manifest, BUILD_COMMANDS).
export CARGO_TARGET_DIR=$root/target/release-build
rm -rf "$CARGO_TARGET_DIR"
for arch in "${arches[@]}"; do
  target=$arch-unknown-linux-musl
  echo "--- building for $target"
  cargo build --release --locked --target "$target" -p sulam-installer -p sulam-control -p sulam-node
done

echo "--- building sulam-split and its factory"
forge build --root contracts/split
split=$CARGO_TARGET_DIR/split
mkdir -p "$split"
forge inspect --root contracts/split SulamSplit deployedBytecode >"$split/sulam-split.runtime.hex"
forge inspect --root contracts/split SulamSplit bytecode >"$split/sulam-split.initcode.hex"
forge inspect --root contracts/split SulamSplitFactory deployedBytecode >"$split/sulam-split-factory.runtime.hex"
forge inspect --root contracts/split SulamSplitFactory bytecode >"$split/sulam-split-factory.initcode.hex"
# The installer carries the checked-in bytecode: it must be what forge builds.
for name in sulam-split sulam-split-factory; do
  for part in runtime initcode; do
    if [ "$(tr -d '[:space:]' <"$split/$name.$part.hex")" != "$(tr -d '[:space:]' <"server/installer/assets/$name.$part.hex")" ]; then
      fail "$name's $part code differs from server/installer/assets/$name.$part.hex"
    fi
  done
done

# The release tool, for the build machine.
cargo build --release --locked -p sulam-release
tool=$CARGO_TARGET_DIR/release/sulam-release

# --- The files, by their release names.
mkdir -p "$out"
for arch in "${arches[@]}"; do
  target=$arch-unknown-linux-musl
  case $arch in
    x86_64) elf='ELF 64-bit*x86-64*' ;;
    aarch64) elf='ELF 64-bit*ARM aarch64*' ;;
  esac
  for b in sulam sulam-control sulam-node; do
    src=$CARGO_TARGET_DIR/$target/release/$b
    desc=$(file -b "$src")
    # shellcheck disable=SC2053 # $elf is a pattern.
    if [[ $desc != $elf || $desc != *static*linked* || $desc == *interpreter* || $desc == *dynamically* ]]; then
      fail "$b ($arch) is not a static $arch ELF: $desc"
    fi
    install -m 0755 "$src" "$out/$b-$version-linux-$arch"
  done
done
# Smoke test: the x86_64 installer starts.
if [ "$(uname -m)" = x86_64 ]; then
  "$out/sulam-$version-linux-x86_64" --help >/dev/null
fi
for name in sulam-split sulam-split-factory; do
  for part in runtime initcode; do
    "$tool" hex-to-bin "$split/$name.$part.hex" "$out/$name-$version.$part.bin"
  done
done
install -m 0644 server/installer/release-pins.toml "$out/release-pins-$version.toml"
install -m 0644 release/defaults.toml "$out/defaults-$version.toml"
install -m 0644 release/changeable.toml "$out/changeable-$version.toml"

rustc_v=$(rustc -V)
cargo_v=$(cargo -V)
forge_v=$(forge --version | head -n 1)
"$tool" manifest --version "$version" --commit "$commit" --assets "$out" --repo "$root" \
  --rustc "$rustc_v" --cargo "$cargo_v" --forge "$forge_v" "${unavailable[@]}"
# The factory's address in the manifest (CREATE2 of its creation code by the
# deterministic deployer, salt 0) is the one the installer carries.
factory=$(sed -n 's/^factory = "\(0x[0-9a-fA-F]*\)"$/\1/p' "$out/sulam-release-$version.toml")
[ "$factory" = "$(tr -d '[:space:]' <server/installer/assets/sulam-split-factory.address)" ] ||
  fail "the factory's address $factory differs from server/installer/assets/sulam-split-factory.address"

# The nixpkgs the dev shell was built from, as flake.lock pins it.
# shellcheck disable=SC2016 # `${…}` below is JavaScript, not shell.
nixpkgs=$(node -e '
  const l = JSON.parse(require("fs").readFileSync("flake.lock", "utf8"));
  const n = l.nodes[l.nodes.root.inputs.nixpkgs].locked;
  console.log(`${n.owner}/${n.repo} ${n.rev}`);
')

{
  echo "Sulam $version. Recorded in Zikaron once published (docs/design/release.md)."
  echo "tag: v$version"
  echo "commit: $commit"
  echo "targets: ${arches[*]/%/-unknown-linux-musl}"
  for u in "${unavailable[@]}"; do
    [ "$u" = --unavailable ] || echo "unavailable: $u"
  done
  echo "rustc: $rustc_v"
  echo "cargo: $cargo_v"
  echo "forge: $forge_v"
  echo "nixpkgs (flake.lock): $nixpkgs"
  echo "build: nix develop -c release/build.sh $version <out-dir>"
} >"$out/BUILD-INFO.txt"

sums=()
for f in "$out"/*; do
  f=${f##*/}
  [ "$f" = BUILD-INFO.txt ] || sums+=("$f")
done
mapfile -t sums < <(printf '%s\n' "${sums[@]}" | LC_ALL=C sort)
(cd "$out" && sha256sum "${sums[@]}") >"$CARGO_TARGET_DIR/SHA256SUMS"
mv "$CARGO_TARGET_DIR/SHA256SUMS" "$out/SHA256SUMS"

echo "--- SHA256SUMS"
cat "$out/SHA256SUMS"
