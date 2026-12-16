#!/bin/sh
# Runs rustc (`build.rustc-wrapper` in .cargo/config.toml) with the builder's own paths
# replaced by fixed ones, so the binaries hold no machine paths (docs/design/release.md).
# Panic messages carry source paths: the workspace becomes /sulam, CARGO_HOME (the crates
# from crates.io and git) becomes /cargo. A fixed list in `rustflags` cannot do this: it
# cannot name $HOME. Cargo's `trim-paths` would, but it is unstable in Rust 1.97.
# When two prefixes match, rustc takes the one given last, so CARGO_HOME wins even if it
# lies inside the workspace.
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
home=${CARGO_HOME:-$HOME/.cargo}
exec "$@" --remap-path-prefix="$root=/sulam" --remap-path-prefix="$home=/cargo"
