{
  description = "Sulam";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixos-unstable";
    # The Rust version of `rust-toolchain.toml`, for the dev shell.
    rust-overlay = {
      url = "github:oxalica/rust-overlay";
      inputs.nixpkgs.follows = "nixpkgs";
    };
  };

  outputs = { self, nixpkgs, rust-overlay }:
    let
      lib = nixpkgs.lib;
      systems = [ "x86_64-linux" "aarch64-linux" ];
      pkgsFor = system: import nixpkgs {
        inherit system;
        overlays = [ rust-overlay.overlays.default ];
      };
      forAll = f: lib.genAttrs systems (system: f system (pkgsFor system));
      rustVersion = (lib.importTOML ./rust-toolchain.toml).toolchain.channel;
      # Static targets of the server binaries (docs/design/installer.md#setup-flow: "The binaries are static (musl)").
      muslTargets = [ "x86_64-unknown-linux-musl" "aarch64-unknown-linux-musl" ];
      # The Rust toolchain of the dev shell: the pinned version, with Clippy, rustfmt and the musl targets.
      rustDevFor = pkgs: pkgs.rust-bin.stable.${rustVersion}.minimal.override {
        extensions = [ "clippy" "rustfmt" ];
        targets = muslTargets;
      };
    in {
      # `nix develop`: Rust (pinned), Node.js and pnpm for the web parts, Foundry for the split contract.
      # The Rust of the dev shell comes before a rustup of the system in `PATH`.
      devShells = forAll (system: pkgs: {
        default = pkgs.mkShell {
          nativeBuildInputs = [
            (rustDevFor pkgs)
            pkgs.nodejs_24
            pkgs.pnpm
            pkgs.foundry
          ];
          # Link the musl targets with rust-lld and Rust's own self-contained musl, not the
          # glibc C compiler of the shell: `cargo build --release --target <arch>-unknown-linux-musl`.
          CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = "rust-lld";
          CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER = "rust-lld";
          # C code in dependencies (aws-lc-sys) is compiled against musl, not the shell's glibc.
          CC_x86_64_unknown_linux_musl = "${pkgs.pkgsCross.musl64.stdenv.cc}/bin/x86_64-unknown-linux-musl-cc";
          CC_aarch64_unknown_linux_musl = "${pkgs.pkgsCross.aarch64-multiplatform-musl.stdenv.cc}/bin/aarch64-unknown-linux-musl-cc";
        };
      });
    };
}
