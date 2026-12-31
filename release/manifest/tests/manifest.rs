//! The manifest and the pins check (docs/design/release.md, "Recording a
//! release in Zikaron"), on made-up files in a scratch folder.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use sulam_release::{
    ARCHES, Anchor, BUILD_COMMANDS, Inputs, PROGRAMS, assets, check_pins, check_record,
    factory_address, hex_to_bin, keccak_hex, manifest, pinned_unavailable, program_file,
    sha256_hex,
};
use toml::{Table, Value};

const V: &str = "0.1.0";
const COMMIT: &str = "0123456789abcdef0123456789abcdef01234567";

/// The top of the repository.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A new, empty scratch folder.
fn scratch(name: &str) -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let d = std::env::temp_dir().join(format!(
        "sulam-release-test-{}-{}-{name}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

/// The bytes of a checked-in hex file of server/installer/assets.
fn asset(name: &str) -> Vec<u8> {
    hex_to_bin(&fs::read_to_string(repo().join("server/installer/assets").join(name)).unwrap())
        .unwrap()
}

/// A release folder with made-up programs for `arches`, the checked-in
/// bytecode of the split and its factory, and the repository's pins,
/// defaults and changeable.
fn release(arches: &[&'static str]) -> PathBuf {
    let d = scratch("assets");
    for a in assets(V, arches) {
        let bytes: Vec<u8> = match a.kind {
            "split-runtime" => asset("sulam-split.runtime.hex"),
            "split-initcode" => asset("sulam-split.initcode.hex"),
            "split-factory-runtime" => asset("sulam-split-factory.runtime.hex"),
            "split-factory-initcode" => asset("sulam-split-factory.initcode.hex"),
            "release-pins" => fs::read(repo().join("server/installer/release-pins.toml")).unwrap(),
            "defaults" => fs::read(repo().join("release/defaults.toml")).unwrap(),
            "changeable" => fs::read(repo().join("release/changeable.toml")).unwrap(),
            _ => format!("program {} for {:?}", a.kind, a.arch).into_bytes(),
        };
        fs::write(d.join(&a.name), bytes).unwrap();
    }
    d
}

fn inputs(assets: &Path) -> Inputs {
    Inputs {
        version: V.into(),
        commit: COMMIT.into(),
        assets: assets.to_path_buf(),
        repo: repo(),
        rustc: "rustc 1.97.1 (8bab26f4f 2026-07-14)".into(),
        cargo: "cargo 1.97.1 (c980f4866 2026-06-30)".into(),
        forge: "forge Version: 1.8.6-dev".into(),
        unavailable: vec![],
    }
}

#[test]
fn same_inputs_same_bytes() {
    let a = release(&["x86_64", "aarch64"]);
    let one = manifest(&inputs(&a)).unwrap();
    let two = manifest(&inputs(&a)).unwrap();
    assert_eq!(one, two);
    // The same files in another folder: the manifest holds no path.
    let b = scratch("copy");
    for e in fs::read_dir(&a).unwrap() {
        let e = e.unwrap();
        fs::copy(e.path(), b.join(e.file_name())).unwrap();
    }
    assert_eq!(manifest(&inputs(&b)).unwrap(), one);
    assert!(!one.contains(a.to_str().unwrap()));
    assert!(!one.contains(repo().to_str().unwrap()));
}

#[test]
fn fields_in_order() {
    let a = release(&["x86_64", "aarch64"]);
    let text = manifest(&inputs(&a)).unwrap();
    let at = |s: &str| text.find(s).unwrap_or_else(|| panic!("{s} not in\n{text}"));
    let order = [
        "format = \"sulam.release/1\"",
        "version = \"0.1.0\"",
        "tag = \"v0.1.0\"",
        "commit = ",
        "[build]",
        "rustc = ",
        "cargo = ",
        "nixpkgs = ",
        "commands = ",
        "[build.split]",
        "solc = \"0.8.28\"",
        "[[file]]",
        "name = \"sulam-0.1.0-linux-x86_64\"",
        "name = \"sulam-0.1.0-linux-aarch64\"",
        "name = \"sulam-control-0.1.0-linux-x86_64\"",
        "name = \"sulam-node-0.1.0-linux-aarch64\"",
        "name = \"sulam-split-0.1.0.runtime.bin\"",
        "name = \"sulam-split-0.1.0.initcode.bin\"",
        "name = \"sulam-split-factory-0.1.0.runtime.bin\"",
        "name = \"sulam-split-factory-0.1.0.initcode.bin\"",
        "name = \"release-pins-0.1.0.toml\"",
        "name = \"defaults-0.1.0.toml\"",
        "name = \"changeable-0.1.0.toml\"",
        "[split]",
        "\ncode_hash = ",
        "\ninitcode_keccak = ",
        "\nfactory = ",
        "\nfactory_runtime_hash = ",
        "\nfactory_initcode_hash = ",
        "network = \"mainnet\"",
        "network = \"op-mainnet\"",
        "network = \"base\"",
        "network = \"sepolia\"",
        "[pins.eravon]",
        "[pins.hysteria]",
        "[pins.xray]",
    ];
    for w in order.windows(2) {
        assert!(at(w[0]) < at(w[1]), "{} before {}", w[0], w[1]);
    }
    // No time stamp of any kind: no date (YYYY-MM-DD) but in the tool
    // versions, which name their own release dates.
    let is_date = |w: &[u8]| {
        w.len() == 10
            && w.iter().enumerate().all(|(i, c)| match i {
                4 | 7 => *c == b'-',
                _ => c.is_ascii_digit(),
            })
    };
    for l in text.lines() {
        if l.starts_with("rustc = ") || l.starts_with("cargo = ") {
            continue;
        }
        assert!(!l.as_bytes().windows(10).any(is_date), "a date in {l}");
        assert!(!l.contains("timestamp") && !l.starts_with("date"), "{l}");
    }
}

#[test]
fn values() {
    let a = release(&["x86_64", "aarch64"]);
    let m: Table = toml::from_str(&manifest(&inputs(&a)).unwrap()).unwrap();
    assert_eq!(m["commit"].as_str(), Some(COMMIT));
    // Every file but the manifest, each with its size and SHA-256.
    let files = m["file"].as_array().unwrap();
    assert_eq!(files.len(), 3 * 2 + 7);
    for f in files {
        let name = f["name"].as_str().unwrap();
        let bytes = fs::read(a.join(name)).unwrap();
        assert_eq!(
            f["sha256"].as_str(),
            Some(sha256_hex(&bytes).as_str()),
            "{name}"
        );
        assert_eq!(f["size"].as_integer(), Some(bytes.len() as i64), "{name}");
    }
    // The split's code hash is the one contracts/split/README.md names and
    // apps/check accepts for Sepolia previews.
    assert_eq!(
        m["split"]["code_hash"].as_str(),
        Some("0xcd264560e0f828f81b48c1c589f31c5d1c5925ba132b3612b9a15d404caddaab")
    );
    let init = fs::read(a.join("sulam-split-0.1.0.initcode.bin")).unwrap();
    assert_eq!(
        m["split"]["initcode_keccak"].as_str(),
        Some(keccak_hex(&init).as_str())
    );
    // The factory: the address the installer carries, the hashes of its
    // code.
    let address =
        fs::read_to_string(repo().join("server/installer/assets/sulam-split-factory.address"))
            .unwrap();
    assert_eq!(m["split"]["factory"].as_str(), Some(address.trim_end()));
    let factory_init = fs::read(a.join("sulam-split-factory-0.1.0.initcode.bin")).unwrap();
    assert_eq!(
        m["split"]["factory_initcode_hash"].as_str(),
        Some(keccak_hex(&factory_init).as_str())
    );
    let factory_runtime = fs::read(a.join("sulam-split-factory-0.1.0.runtime.bin")).unwrap();
    assert_eq!(
        m["split"]["factory_runtime_hash"].as_str(),
        Some(keccak_hex(&factory_runtime).as_str())
    );
    // The values contracts/split/README.md names.
    assert_eq!(
        m["split"]["factory_runtime_hash"].as_str(),
        Some("0x7a16526ed281cc49aae777b8bfd57f4c432239d885fef7c6625e9d2c295a3c0a")
    );
    // The pins of Eravon, Xray and Hysteria, as release-pins.toml has them;
    // Sulam's own programs are files of the manifest instead.
    let pins: Table = toml::from_str(
        &fs::read_to_string(repo().join("server/installer/release-pins.toml")).unwrap(),
    )
    .unwrap();
    for p in ["eravon", "xray", "hysteria"] {
        assert_eq!(m["pins"][p], pins[p], "{p}");
    }
    assert!(m["pins"].get("sulam-control").is_none());
    // The build settings of sulam-split, from its foundry.toml.
    assert_eq!(m["build"]["split"]["via_ir"].as_bool(), Some(true));
    assert_eq!(m["build"]["split"]["cbor_metadata"].as_bool(), Some(false));
    assert_eq!(
        m["build"]["commands"].as_array().unwrap().len(),
        BUILD_COMMANDS.len()
    );
}

#[test]
fn chains_are_g4s() {
    let a = release(&["x86_64", "aarch64"]);
    let m: Table = toml::from_str(&manifest(&inputs(&a)).unwrap()).unwrap();
    let chains = m["chain"].as_array().unwrap();
    let nets: Vec<&str> = chains
        .iter()
        .map(|c| c["network"].as_str().unwrap())
        .collect();
    assert_eq!(nets, ["mainnet", "op-mainnet", "base", "sepolia"]);
    for c in chains {
        let net = sulam_core::Network::from_name(c["network"].as_str().unwrap()).unwrap();
        assert_eq!(c["chain_id"].as_integer(), Some(net.chain_id() as i64));
        // Exactly USDC and USDT, at the addresses the installer uses.
        let tokens: Vec<(&str, &str)> = c["tokens"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| {
                (
                    t["symbol"].as_str().unwrap(),
                    t["address"].as_str().unwrap(),
                )
            })
            .collect();
        let code: Vec<(&str, &str)> = sulam_core::Token::ALL
            .iter()
            .map(|t| (t.symbol(), t.address(net)))
            .collect();
        assert_eq!(tokens, code, "{net:?}");
        // The maintainers of docs/proposal/mechanisms.md#revenue-split-g2.
        let m: Vec<&str> = c["maintainers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["address"].as_str().unwrap())
            .collect();
        assert_eq!(m, ["0xDc3Fe44F0f25D13CACb1C4896CD0D321df3146Ee"]);
        let eravon = c["eravon"].as_array().unwrap();
        assert_eq!(
            eravon[0]["proxy_code_hash"].as_str(),
            Some("0x231091139f91a9d0914d6e477cb7b93aaac3dc3bbffd0cf452fe6f1fd0cf5519")
        );
        // Orders begun before Eravon 0.1.7 stay on the contract before.
        assert_eq!(
            eravon[1]["proxy_code_hash"].as_str(),
            Some("0x9fcd87aa6d3f7b07234d4eba0cd8277506802498b41c377764ef05b3afb5583f")
        );
    }
}

#[test]
fn a_changed_file_changes_the_manifest() {
    let a = release(&["x86_64", "aarch64"]);
    let one = manifest(&inputs(&a)).unwrap();
    fs::write(a.join(program_file("sulam-node", V, "x86_64")), b"other").unwrap();
    assert_ne!(manifest(&inputs(&a)).unwrap(), one);
}

#[test]
fn aarch64_unavailable() {
    let a = release(&["x86_64"]);
    let e = manifest(&inputs(&a)).unwrap_err();
    assert!(e.contains("--unavailable aarch64"), "{e}");
    let mut i = inputs(&a);
    i.unavailable = vec![("aarch64".into(), "the two builds differ".into())];
    let m: Table = toml::from_str(&manifest(&i).unwrap()).unwrap();
    assert_eq!(
        m["unavailable"]["aarch64"].as_str(),
        Some("the two builds differ")
    );
    assert_eq!(m["file"].as_array().unwrap().len(), 3 + 7);
    let targets = m["build"]["targets"].as_array().unwrap();
    assert_eq!(targets, &[Value::from("x86_64-unknown-linux-musl")]);
    let cmds = m["build"]["commands"].as_array().unwrap();
    assert!(!cmds.iter().any(|c| c.as_str().unwrap().contains("aarch64")));
    // Named unavailable while its files are there: refused.
    let b = release(&["x86_64", "aarch64"]);
    let mut i = inputs(&b);
    i.unavailable = vec![("aarch64".into(), "x".into())];
    assert!(manifest(&i).is_err());
}

#[test]
fn refusals() {
    // Some programs of an architecture but not all.
    let a = release(&["x86_64", "aarch64"]);
    fs::remove_file(a.join(program_file("sulam", V, "aarch64"))).unwrap();
    assert!(manifest(&inputs(&a)).unwrap_err().contains("aarch64"));
    // A file a release does not have.
    let b = release(&["x86_64", "aarch64"]);
    fs::write(b.join("notes.txt"), b"x").unwrap();
    assert!(manifest(&inputs(&b)).unwrap_err().contains("notes.txt"));
    // SHA256SUMS and BUILD-INFO.txt are allowed and not listed.
    let c = release(&["x86_64", "aarch64"]);
    let before = manifest(&inputs(&c)).unwrap();
    fs::write(c.join("SHA256SUMS"), b"x").unwrap();
    fs::write(c.join("BUILD-INFO.txt"), b"x").unwrap();
    assert_eq!(manifest(&inputs(&c)).unwrap(), before);
    // No factory creation code.
    let e = release(&["x86_64", "aarch64"]);
    fs::remove_file(e.join("sulam-split-factory-0.1.0.initcode.bin")).unwrap();
    assert!(
        manifest(&inputs(&e))
            .unwrap_err()
            .contains("sulam-split-factory-0.1.0.initcode.bin")
    );
    // A short commit, a bad version.
    let mut i = inputs(&c);
    i.commit = "0123456".into();
    assert!(manifest(&i).is_err());
    let mut i = inputs(&c);
    i.version = "v0.1.0".into();
    assert!(manifest(&i).is_err());
}

/// A release-pins.toml that pins this release's sulam-control and
/// sulam-node files in `dir`.
fn pins_for(dir: &Path, arches: &[&str]) -> String {
    let mut s = String::new();
    for p in ["sulam-control", "sulam-node"] {
        s.push_str(&format!("[{p}]\nversion = \"{V}\"\n"));
        for (arch, _) in ARCHES {
            if arches.contains(&arch) {
                let name = program_file(p, V, arch);
                let sha = sha256_hex(&fs::read(dir.join(&name)).unwrap());
                s.push_str(&format!(
                    "{arch} = {{ url = \"https://github.com/o/sulam/releases/download/v{V}/{name}\", sha256 = \"{sha}\" }}\n"
                ));
            } else {
                s.push_str(&format!(
                    "unavailable = {{ {arch} = \"not reproducible\" }}\n"
                ));
            }
        }
    }
    s
}

#[test]
fn pins_match() {
    let a = release(&["x86_64", "aarch64"]);
    check_pins(V, &a, &pins_for(&a, &["x86_64", "aarch64"])).unwrap();
    let b = release(&["x86_64"]);
    check_pins(V, &b, &pins_for(&b, &["x86_64"])).unwrap();
}

#[test]
fn pins_differ() {
    let a = release(&["x86_64", "aarch64"]);
    let pins = pins_for(&a, &["x86_64", "aarch64"]);
    // Another build of sulam-control.
    fs::write(
        a.join(program_file("sulam-control", V, "x86_64")),
        b"rebuilt",
    )
    .unwrap();
    let e = check_pins(V, &a, &pins).unwrap_err();
    assert!(e.contains("sulam-control.x86_64"), "{e}");
    // Another version.
    let b = release(&["x86_64", "aarch64"]);
    let pins = pins_for(&b, &["x86_64", "aarch64"]).replace("0.1.0\"", "0.0.9\"");
    assert!(check_pins(V, &b, &pins).unwrap_err().contains("version"));
    // The repository's placeholder pins.
    let placeholder =
        fs::read_to_string(repo().join("server/installer/release-pins.toml")).unwrap();
    assert!(check_pins(V, &b, &placeholder).is_err());
    // aarch64 built but pinned unavailable.
    let pins = pins_for(&b, &["x86_64"]);
    assert!(
        check_pins(V, &b, &pins)
            .unwrap_err()
            .contains("unavailable")
    );
}

#[test]
fn build_sh_runs_the_commands_the_manifest_names() {
    let sh = include_str!("../../build.sh");
    for c in BUILD_COMMANDS {
        // build.sh runs them with the target taken from a loop variable.
        let generic = ARCHES
            .iter()
            .fold(c.to_string(), |c, (_, t)| c.replace(t, "\"$target\""));
        assert!(sh.contains(c) || sh.contains(&generic), "{c}");
    }
    for p in PROGRAMS {
        assert!(sh.contains(p), "{p}");
    }
}

/// The factory's address is CREATE2 of its creation code by the
/// deterministic deployer with salt 0: the checked-in address, checksummed,
/// and another creation code gives another address.
#[test]
fn factory_address_is_create2_by_the_deployer() {
    let init = asset("sulam-split-factory.initcode.hex");
    let file =
        fs::read_to_string(repo().join("server/installer/assets/sulam-split-factory.address"))
            .unwrap();
    assert_eq!(format!("{}\n", factory_address(&init)), file);
    assert_eq!(
        factory_address(&init),
        "0x779d8e7A67897cF81494f46B3BCaf34683274088"
    );
    // contracts/split/test/SulamSplitFactory.t.sol deploys the same bytes
    // through the deployer's own code and finds the same address.
    let mut other = init.clone();
    other.push(0);
    assert_ne!(factory_address(&other), factory_address(&init));
}

#[test]
fn hex() {
    assert_eq!(hex_to_bin("0x00ff10\n").unwrap(), vec![0, 255, 16]);
    assert_eq!(hex_to_bin("00ff").unwrap(), vec![0, 255]);
    assert!(hex_to_bin("0x0").is_err());
    assert!(hex_to_bin("zz").is_err());
    assert!(hex_to_bin("").is_err());
}

#[test]
fn unavailable_from_the_pins() {
    let a = release(&["x86_64"]);
    let pins = pins_for(&a, &["x86_64"]);
    assert_eq!(
        pinned_unavailable(&pins).unwrap(),
        [("aarch64".to_string(), "not reproducible".to_string())]
    );
    let b = release(&["x86_64", "aarch64"]);
    assert!(
        pinned_unavailable(&pins_for(&b, &["x86_64", "aarch64"]))
            .unwrap()
            .is_empty()
    );
    // Only one of the two programs: refused.
    let one = pins.replacen("unavailable = { aarch64 = \"not reproducible\" }\n", "", 1);
    assert!(pinned_unavailable(&one).is_err());
    // The repository's placeholder pins: none unavailable.
    let placeholder =
        fs::read_to_string(repo().join("server/installer/release-pins.toml")).unwrap();
    assert!(pinned_unavailable(&placeholder).unwrap().is_empty());
}

/// What sulam-check bundles for a recorded release (apps/check/src/core/recorded.ts).
#[test]
fn a_recorded_release_for_sulam_check() {
    let d = release(&["x86_64", "aarch64"]);
    let text = manifest(&inputs(&d)).unwrap();
    let defaults = fs::read_to_string(repo().join("release/defaults.toml")).unwrap();
    let (entry, by) = (
        format!("0x{}", "Cd".repeat(32)),
        format!("0x{}", "aB".repeat(20)),
    );
    let at = |entry, by| Anchor {
        entry,
        by,
        block: 27_000_000,
    };
    let v: serde_json::Value =
        serde_json::from_str(&check_record(&text, &defaults, &at(&entry, &by)).unwrap()).unwrap();
    assert_eq!(v["version"], V);
    assert_eq!(v["entryId"], entry.to_lowercase());
    assert_eq!(v["anchoredBy"], by.to_lowercase());
    assert_eq!(v["manifestSha256"], sha256_hex(text.as_bytes()));
    assert_eq!(
        v["splitCodeHash"],
        keccak_hex(&asset("sulam-split.runtime.hex"))
    );
    assert_eq!(
        v["splitFactory"],
        factory_address(&asset("sulam-split-factory.initcode.hex"))
    );
    assert_eq!(v["minDonationBps"], 300);
    assert_eq!(v["confirmWindow"], 259_200);
    assert_eq!(v["lastRungBuyerBps"], 10_000);
    for c in ["base", "op-mainnet", "mainnet"] {
        let c = &v["chains"][c];
        assert_eq!(c["tokens"].as_array().unwrap().len(), 2);
        assert!(!c["maintainers"].as_array().unwrap().is_empty());
        assert!(!c["eravonProxyCodeHashes"].as_array().unwrap().is_empty());
    }

    // Other defaults than the manifest names, and a malformed id or key.
    let other = defaults.replace("min_bps = 300", "min_bps = 200");
    assert!(check_record(&text, &other, &at(&entry, &by)).is_err());
    assert!(check_record(&text, &defaults, &at("0x12", &by)).is_err());
    assert!(check_record(&text, &defaults, &at(&entry, "0x12")).is_err());
}
