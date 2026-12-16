**Sepolia testnet only. Do not use these files on mainnet.**

This is a Sepolia preview, built from tag `@TAG@`. It is for testing Sulam on the Sepolia test network.

- It is not a pinned release.
- It is not recorded in Zikaron.
- The installer accepts these files only with `--network sepolia --binaries <dir>`. It refuses them on mainnet.

## Files

- `sulam`: the installer.
- `sulam-control`: the control server.
- `sulam-node`: the node.
- `SHA256SUMS`: the SHA-256 hash of each binary.
- `BUILD-INFO.txt`: the commit, the Rust and Nix versions and the build command.

The binaries are static (musl) for Linux on x86_64.

## Verify

Put the three binaries and `SHA256SUMS` in one directory, then run:

```
sha256sum -c SHA256SUMS
```

Each line must end in `OK`. If one does not, do not use the files.

## Use

On the test server, as root, in an empty directory:

```
# download the three binaries and SHA256SUMS of this release into this directory
sha256sum -c SHA256SUMS
chmod +x sulam sulam-control sulam-node
./sulam install --role all --network sepolia --config sulam.toml --binaries .
```

The install guide: https://sakurarainn.github.io/sulam/install/
