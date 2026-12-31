//! `sulam-release`: the release tool of release/build.sh
//! (docs/design/release.md, "Recording a release in Zikaron").
//!
//! ```text
//! sulam-release manifest --version <v> --commit <sha> --assets <dir> --repo <dir>
//!     --rustc <text> --cargo <text> --forge <text> [--unavailable <arch>=<reason>]...
//!     writes <dir>/sulam-release-<v>.toml (refuses to overwrite one that differs)
//! sulam-release check-pins --version <v> --assets <dir> --pins <release-pins.toml>
//!     exit 1 if sulam-control or sulam-node differ from the pins
//! sulam-release hex-to-bin <in.hex> <out.bin>
//! sulam-release pinned-unavailable --pins <release-pins.toml>
//!     prints `--unavailable <arch>=<reason>` for each architecture the pins
//!     mark unavailable, as build.sh takes it
//! sulam-release check-record --manifest <file> --defaults <file> --entry <0x id> --by <0x key> --block <n>
//!     prints a recorded release for apps/check/src/core/recorded.ts
//! ```

use std::path::PathBuf;
use std::process::ExitCode;

use sulam_release::{
    Anchor, Inputs, check_pins, check_record, hex_to_bin, manifest, manifest_file,
    pinned_unavailable,
};

const USAGE: &str = "usage:
  sulam-release manifest --version <v> --commit <sha> --assets <dir> --repo <dir> \\
      --rustc <text> --cargo <text> --forge <text> [--unavailable <arch>=<reason>]...
  sulam-release check-pins --version <v> --assets <dir> --pins <file>
  sulam-release hex-to-bin <in.hex> <out.bin>
  sulam-release pinned-unavailable --pins <file>
  sulam-release check-record --manifest <file> --defaults <file> --entry <0x id> --by <0x key> --block <n>";

/// `--flag value` pairs; each flag once, except `--unavailable`.
fn flags(args: &[String], known: &[&str]) -> Result<Vec<(String, String)>, String> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut it = args.iter();
    while let Some(f) = it.next() {
        let name = f
            .strip_prefix("--")
            .filter(|n| known.contains(n))
            .ok_or(format!("unknown argument {f}"))?;
        let v = it.next().ok_or(format!("{f} needs a value"))?;
        if name != "unavailable" && out.iter().any(|(k, _)| k == name) {
            return Err(format!("{f} given twice"));
        }
        out.push((name.to_string(), v.clone()));
    }
    Ok(out)
}

fn one(f: &[(String, String)], name: &str) -> Result<String, String> {
    f.iter()
        .find(|(k, _)| k == name)
        .map(|(_, v)| v.clone())
        .ok_or(format!("--{name} is needed"))
}

fn run(args: &[String]) -> Result<(), String> {
    match args.first().map(String::as_str) {
        Some("manifest") => {
            let f = flags(
                &args[1..],
                &[
                    "version",
                    "commit",
                    "assets",
                    "repo",
                    "rustc",
                    "cargo",
                    "forge",
                    "unavailable",
                ],
            )?;
            let mut unavailable = Vec::new();
            for (k, v) in &f {
                if k == "unavailable" {
                    let (a, why) = v
                        .split_once('=')
                        .ok_or("--unavailable takes <arch>=<reason>")?;
                    unavailable.push((a.to_string(), why.to_string()));
                }
            }
            let i = Inputs {
                version: one(&f, "version")?,
                commit: one(&f, "commit")?,
                assets: PathBuf::from(one(&f, "assets")?),
                repo: PathBuf::from(one(&f, "repo")?),
                rustc: one(&f, "rustc")?,
                cargo: one(&f, "cargo")?,
                forge: one(&f, "forge")?,
                unavailable,
            };
            let text = manifest(&i)?;
            let path = i.assets.join(manifest_file(&i.version));
            match std::fs::read_to_string(&path) {
                Ok(old) if old == text => {
                    println!("{} is already written", path.display());
                    return Ok(());
                }
                Ok(_) => {
                    return Err(format!(
                        "{} is there and differs; remove it to write it again",
                        path.display()
                    ));
                }
                Err(_) => {}
            }
            std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))?;
            println!("wrote {}", path.display());
            Ok(())
        }
        Some("check-pins") => {
            let f = flags(&args[1..], &["version", "assets", "pins"])?;
            let pins = one(&f, "pins")?;
            let text = std::fs::read_to_string(&pins).map_err(|e| format!("{pins}: {e}"))?;
            check_pins(
                &one(&f, "version")?,
                &PathBuf::from(one(&f, "assets")?),
                &text,
            )?;
            println!("sulam-control and sulam-node match {pins}");
            Ok(())
        }
        Some("pinned-unavailable") => {
            let f = flags(&args[1..], &["pins"])?;
            let pins = one(&f, "pins")?;
            let text = std::fs::read_to_string(&pins).map_err(|e| format!("{pins}: {e}"))?;
            for (arch, why) in pinned_unavailable(&text)? {
                println!("--unavailable");
                println!("{arch}={why}");
            }
            Ok(())
        }
        Some("check-record") => {
            let f = flags(
                &args[1..],
                &["manifest", "defaults", "entry", "by", "block"],
            )?;
            let file = |k: &str| {
                let p = one(&f, k)?;
                std::fs::read_to_string(&p).map_err(|e| format!("{p}: {e}"))
            };
            let at = Anchor {
                entry: &one(&f, "entry")?,
                by: &one(&f, "by")?,
                block: one(&f, "block")?
                    .parse()
                    .map_err(|_| "--block: a block number")?,
            };
            println!(
                "{}",
                check_record(&file("manifest")?, &file("defaults")?, &at)?
            );
            Ok(())
        }
        Some("hex-to-bin") if args.len() == 3 => {
            let text =
                std::fs::read_to_string(&args[1]).map_err(|e| format!("{}: {e}", args[1]))?;
            std::fs::write(&args[2], hex_to_bin(&text)?).map_err(|e| format!("{}: {e}", args[2]))
        }
        _ => Err(USAGE.into()),
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("sulam-release: {e}");
            ExitCode::FAILURE
        }
    }
}
