//! The release record in Zikaron (docs/design/release.md, "How the
//! installer checks a release").
//!
//! Once per run, before any program is replaced, step 1 reads the ledger of
//! the "Sulam releases" root through the pinned `zikaron` command line
//! (`../zikaron` v0.2.4, `CLI-SCHEMA.md`):
//!
//! 1. `zikaron scan --basis <file> --endpoint <chain>=<url>` (twice): the
//!    root's anchors on chain, read from two nodes (`CLI-SCHEMA.md`
//!    section 5 `scan`, section 8 `--basis`, `--endpoint`). The basis is the
//!    chain, the registry from the first block read, the root's pinned keys as
//!    senders and a head both nodes have passed (`base/docs/zikaron-v2.md` 9.4).
//! 2. `zikaron audit --ledger <copy> --root <root> --fragment <reading>`:
//!    the copy against that reading must be `COMPLETE` (section 6). `GAPS`
//!    means the copy lacks an entry anchored on chain, such as a
//!    withdrawal: the copy is fetched again once, then the run stops
//!    (`zikaron-v2.md` 8.5, 8.6). The manual (`docs/manual/MANUAL-en.md`,
//!    "Command line") lets `audit --ledger` name a record kit.
//! 3. `zikaron kit-verify --kit <copy> --fragment <reading>`: each record's
//!    content and the entry that deleted it, if any (section 5 `kit-verify`,
//!    section 7 `deleted`); again with `--originals-to <dir>` to take out the
//!    small files the kit carries, among them this version's manifest.
//! 4. `zikaron show --ledger <copy> --entry <id>`: the note of a withdrawal
//!    (`MANUAL-en.md`, Appendix C, `note_md`).
//!
//! The manifest counts only if its record is one of the ledger entries the
//! audit lists as anchored (`anchored`): entries of the pinned root's
//! lineage, anchored on chain from one of its pinned keys. A copy of another
//! root's ledger has none. The report's `anchored` is a list of
//! `{entry_id, anchors}` rows (`base/docs/zikaron-v2.md` 8.6, "Report and label");
//! an answer in any other shape is not read as "none anchored" but as an
//! audit that could not be read. The reading ends [`HEAD_MARGIN`] blocks
//! before the nodes' head, so an anchor sent in the last minutes is not
//! counted yet: the answer then names the last block read.
//!
//! zikaron runs from the downloads folder with `ZIKARON_DATA` set to an
//! empty folder that is removed afterwards (`CLI-SCHEMA.md` section 9), so
//! it reads and writes nothing of this machine's.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;
use sulam_core::Network;

/// The "Sulam releases" root on Ethereum mainnet (docs/design/release.md,
/// "Who signs"), lower case. Every network but Sepolia checks against it:
/// a version it has not recorded stops step 1 unless the operator gives
/// `--no-record-check`.
pub const RELEASE_ROOT: &str = "0x56e432add0c5dd38816c095ce4ef9e07ae5680d7";

/// The keys of the release root whose anchors the installer reads: the
/// root key and every key it has handed over to since. zikaron's `scan`
/// reads only the senders its basis names (`zikaron-v2.md` 9.4), so a key
/// change needs a new installer release that adds the new key
/// (docs/design/release.md, "Who signs"). Today the root key alone.
pub const RELEASE_KEYS: &[&str] = &["0x56e432add0c5dd38816c095ce4ef9e07ae5680d7"];

/// The test root of the Sepolia rehearsal (docs/design/release.md, "What
/// stays on Sepolia"), used only with `--network sepolia`. It is public by
/// design: anyone may read its ledger. A Sepolia install checks against it
/// only when the operator gives `--record <kit>`; without one, it checks the
/// pins only, with a note (see [`read_with`]).
pub const SEPOLIA_TEST_ROOT: &str = "0xf02625a48fcc2ac6586a7c8e8442f9622d9093b7";

/// The keys of the Sepolia test root, as [`RELEASE_KEYS`]: today the root
/// key alone.
pub const SEPOLIA_TEST_KEYS: &[&str] = &["0xf02625a48fcc2ac6586a7c8e8442f9622d9093b7"];

/// Why a Sepolia install without `--record` reads no record.
pub const SEPOLIA_NO_KIT: &str = "no --record kit given for the Sepolia test root";

/// Where the record of every release lives: the wiki's copy of the release
/// ledger (docs/design/release.md, "Release workflow", step 7). It holds the
/// mainnet release root's ledger, so Sepolia never fetches it. The site is
/// not live yet.
pub const SITE: &str = "https://sulamproject.org";
pub const RECORD_PATH: &str = "/zikaron/sulam-releases.zkit";

/// A chain with Zikaron's registry (`../zikaron` v0.2.4 `README.en.md`,
/// "Networks"; nodes from `docs/manual/MANUAL-en.md`, Appendix A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Chain {
    pub id: u64,
    /// Lower case: the basis spells addresses so (`zikaron-v2.md` 9.4).
    pub registry: &'static str,
    /// The first block read. Never later than the first anchor of the root
    /// checked there: `audit` cannot tell that an older anchor was left out,
    /// and still answers `COMPLETE`.
    pub from_block: u64,
    /// Zikaron's built-in nodes, from two providers.
    pub nodes: [&'static str; 2],
}

pub const MAINNET: Chain = Chain {
    id: 1,
    registry: "0x36ea8a857a5fe813429d4d9947000c644a88809a",
    // The release root's first transaction (0x34dae110…b6ce), not the
    // registry's first block (26 087 229): free nodes refuse the longer
    // range. Another release root needs its own block here and in
    // release/verify-record.sh.
    from_block: 26_688_841,
    nodes: [
        "https://mainnet.gateway.tenderly.co",
        "https://rpc.mevblocker.io",
    ],
};

pub const SEPOLIA: Chain = Chain {
    id: 11_155_111,
    registry: "0xc29410b882c4c3b77e33659d2f06ac563e7b08a3",
    from_block: 11_715_660,
    nodes: [
        "https://sepolia.gateway.tenderly.co",
        "https://rpc.sepolia.ethpandaops.io",
    ],
};

/// Blocks kept back from the lower of the two nodes' heads, so the range
/// read is one both nodes hold and will not reorganise (`zikaron-v2.md`
/// 9.4 leaves the depth to the reader). 64 blocks: two epochs on Ethereum.
pub const HEAD_MARGIN: u64 = 64;

/// The largest manifest read.
const MANIFEST_MAX: u64 = 1024 * 1024;

/// Every zikaron verb and flag the check uses; a test holds them against
/// the real command line's `zikaron contract`.
#[cfg(test)]
pub const USED: &[(&str, &[&str])] = &[
    ("scan", &["basis", "endpoint", "fixture"]),
    ("audit", &["ledger", "root", "fragment"]),
    ("kit-verify", &["kit", "fragment", "originals-to"]),
    ("show", &["ledger", "entry"]),
];

/// What a network's install trusts: the root, its pinned keys, and the
/// chain the record is anchored on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Trust<'a> {
    pub root: &'a str,
    pub keys: &'a [&'a str],
    pub chain: Chain,
}

/// The root a network's install checks.
pub fn trust(network: Network) -> Trust<'static> {
    match network {
        Network::Sepolia => Trust {
            root: SEPOLIA_TEST_ROOT,
            keys: SEPOLIA_TEST_KEYS,
            chain: SEPOLIA,
        },
        _ => Trust {
            root: RELEASE_ROOT,
            keys: RELEASE_KEYS,
            chain: MAINNET,
        },
    }
}

/// `--no-record-check` and `--record <file>`, for one run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecordOpts {
    /// `--no-record-check`: off Sepolia, install with only the pins checked
    /// when the record cannot be read.
    pub skip: bool,
    /// `--record <file>`: a copy of the release ledger instead of the wiki's.
    pub file: Option<PathBuf>,
}

/// What one run asks of the record.
pub struct Query<'a> {
    pub network: Network,
    /// This installer's version: the manifest looked for is
    /// `sulam-release-<version>.toml`.
    pub version: &'a str,
    /// The downloads folder: zikaron and its work folder live there.
    pub downloads: &'a Path,
    pub record_file: Option<&'a Path>,
    /// `[release] rpc_urls`; empty: Zikaron's built-in nodes.
    pub rpc_urls: &'a [String],
}

/// A file the manifest names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHash {
    pub name: String,
    pub sha256: String,
}

/// This version's manifest, recorded, anchored and not withdrawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub files: Vec<FileHash>,
    /// A newer release recorded and not withdrawn, if any.
    pub newer: Option<String>,
}

impl Release {
    /// The SHA-256 the manifest gives the file named `name`.
    fn sha_of(&self, name: &str) -> Option<&str> {
        self.files
            .iter()
            .find(|f| f.name == name)
            .map(|f| f.sha256.as_str())
    }

    /// True if some file of the manifest has this SHA-256.
    pub fn has(&self, sha256: &str) -> bool {
        self.files.iter().any(|f| f.sha256 == sha256)
    }

    /// The manifest's hash for the pins file of this version.
    pub fn pins_sha256(&self) -> Option<&str> {
        self.sha_of(&format!("release-pins-{}.toml", self.version))
    }

    /// True if the manifest lists `sha256` for one of `program`'s files
    /// (`<program>-<version>-linux-<arch>`).
    pub fn lists(&self, program: &str, sha256: &str) -> bool {
        let prefix = format!("{program}-{}-", self.version);
        self.files
            .iter()
            .any(|f| f.name.starts_with(&prefix) && f.sha256 == sha256)
    }
}

/// What the record says about this version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lookup {
    Recorded(Release),
    /// The manifest was withdrawn by a retraction; its note, if any.
    Withdrawn(Option<String>),
    /// No record to check against; why.
    NotRecorded(String),
    /// The nodes did not give the chain the record is on; why. Treated as
    /// [`Lookup::NotRecorded`], but the operator can give other nodes.
    ChainUnread(String),
    /// The record was read and does not hold: stop.
    Refused(String),
}

/// A record of each release kept outside the download server.
pub trait ReleaseRecord {
    fn read(&self, q: &Query) -> Lookup;
}

/// The outside world the check needs: faked in tests.
pub trait RecordEnv {
    /// Runs the pinned zikaron with `args` and `ZIKARON_DATA` set to
    /// `data`. Answers its exit code and stdout.
    fn zikaron(&self, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String>;
    /// The latest block number a node gives.
    fn head(&self, url: &str) -> Result<u64, String>;
    /// Downloads `url` into `dest`.
    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String>;
}

/// The record in Zikaron, read through `env`.
pub struct ZikaronRecord<E> {
    pub env: E,
}

impl<E: RecordEnv> ReleaseRecord for ZikaronRecord<E> {
    fn read(&self, q: &Query) -> Lookup {
        read_with(&self.env, q, trust(q.network))
    }
}

/// A folder removed when dropped.
struct WorkDir(PathBuf);

impl Drop for WorkDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The check, for the root, keys and chain of `t`.
pub fn read_with(env: &dyn RecordEnv, q: &Query, t: Trust) -> Lookup {
    if t.root.is_empty() {
        return Lookup::NotRecorded(match q.network {
            Network::Sepolia => "Sulam's releases are not recorded in Zikaron yet".into(),
            _ => "no release record yet: this installer has no Sulam release root to check \
                  against"
                .into(),
        });
    }
    // The wiki's kit is the mainnet root's ledger: read against the test
    // root it would refuse every Sepolia install. Sepolia reads a kit only
    // from `--record`, and nothing of the network without one.
    if q.network == Network::Sepolia && q.record_file.is_none() {
        return Lookup::NotRecorded(SEPOLIA_NO_KIT.into());
    }
    let root = t.root.to_ascii_lowercase();
    // The senders scanned: the pinned keys, and the root key in any case,
    // in byte order without repeats (`zikaron-v2.md` 9.4).
    let mut senders: Vec<String> = t
        .keys
        .iter()
        .map(|k| k.to_ascii_lowercase())
        .chain([root.clone()])
        .collect();
    senders.sort();
    senders.dedup();
    match Reader::new(env, q, &root, &senders, t.chain).and_then(|r| r.read()) {
        Ok(l) | Err(l) => l,
    }
}

struct Reader<'a> {
    env: &'a dyn RecordEnv,
    q: &'a Query<'a>,
    root: &'a str,
    senders: &'a [String],
    chain: Chain,
    work: WorkDir,
    data: PathBuf,
}

fn not_recorded(why: impl Into<String>) -> Lookup {
    Lookup::NotRecorded(why.into())
}

fn chain_unread(why: impl Into<String>) -> Lookup {
    Lookup::ChainUnread(why.into())
}

impl<'a> Reader<'a> {
    fn new(
        env: &'a dyn RecordEnv,
        q: &'a Query<'a>,
        root: &'a str,
        senders: &'a [String],
        chain: Chain,
    ) -> Result<Reader<'a>, Lookup> {
        let path = q
            .downloads
            .join(format!("record-check-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        let work = WorkDir(path);
        let data = work.0.join("zikaron-data");
        crate::fsutil::ensure_dir(&work.0, 0o700)
            .and_then(|()| crate::fsutil::ensure_dir(&data, 0o700))
            .map_err(|e| not_recorded(format!("{}: {e}", work.0.display())))?;
        Ok(Reader {
            env,
            q,
            root,
            senders,
            chain,
            work,
            data,
        })
    }

    /// Runs zikaron; answers its exit code and stdout as JSON, if it is.
    fn run(&self, args: &[OsString]) -> Result<(i32, Option<Value>, Vec<u8>), Lookup> {
        let (code, out) = self
            .env
            .zikaron(args, &self.data)
            .map_err(|e| not_recorded(format!("zikaron could not be run: {e}")))?;
        Ok((code, serde_json::from_slice(&out).ok(), out))
    }

    fn nodes(&self) -> Vec<String> {
        if self.q.rpc_urls.is_empty() {
            self.chain.nodes.iter().map(|s| s.to_string()).collect()
        } else {
            self.q.rpc_urls.to_vec()
        }
    }

    fn copy(&self, n: u32) -> Result<PathBuf, Lookup> {
        if let Some(f) = self.q.record_file {
            return Ok(f.to_path_buf());
        }
        let dest = self.work.0.join(format!("copy-{n}.zkit"));
        let url = format!("{SITE}{RECORD_PATH}");
        self.env
            .fetch(&url, &dest)
            .map_err(|e| not_recorded(format!("the release ledger could not be fetched: {e}")))?;
        Ok(dest)
    }

    fn read(self) -> Result<Lookup, Lookup> {
        let (reading, to) = self.scan()?;
        let mut copy = self.copy(0)?;
        let anchored = match self.audit(&copy, &reading)? {
            Audit::Complete(a) => a,
            Audit::Gaps if self.q.record_file.is_none() => {
                // The copy may be older than the chain: fetch it once more.
                copy = self.copy(1)?;
                match self.audit(&copy, &reading)? {
                    Audit::Complete(a) => a,
                    Audit::Gaps => return Err(gaps()),
                }
            }
            Audit::Gaps => return Err(gaps()),
        };
        let records = self.records(&copy, &reading)?;
        let originals = self.originals(&copy, &reading)?;
        self.decide(&copy, &anchored, &records, &originals, to)
    }

    /// The chain's reading, written to a file for `audit` and `kit-verify`,
    /// and the last block it reads.
    fn scan(&self) -> Result<(PathBuf, u64), Lookup> {
        let nodes = self.nodes();
        let mut head = u64::MAX;
        for (i, url) in nodes.iter().enumerate() {
            // The URL may carry an access key: never repeated.
            let h = self.env.head(url).map_err(|e| {
                chain_unread(format!(
                    "node {} of {} did not give its latest block: {e}",
                    i + 1,
                    nodes.len()
                ))
            })?;
            head = head.min(h);
        }
        let to = head.saturating_sub(HEAD_MARGIN);
        if to < self.chain.from_block {
            return Err(chain_unread(format!(
                "the nodes' latest block {head} is before the first block to read"
            )));
        }
        let basis = self.work.0.join("basis.json");
        fs::write(&basis, basis_json(self.chain, self.senders, to))
            .map_err(|e| not_recorded(format!("{}: {e}", basis.display())))?;
        let mut args: Vec<OsString> = vec!["scan".into(), "--basis".into(), basis.into()];
        for url in &nodes {
            args.push("--endpoint".into());
            args.push(format!("{}={url}", self.chain.id).into());
        }
        let (code, json, out) = self.run(&args)?;
        let json = json.unwrap_or(Value::Null);
        if code != 0 || json["ok"] != Value::Bool(true) {
            return Err(chain_unread(format!(
                "the chain could not be read (zikaron scan: exit {code}{})",
                said(&json)
            )));
        }
        if json["singleSource"] != Value::Bool(false) {
            return Err(chain_unread(
                "only one node answered the chain reading; two are needed",
            ));
        }
        let path = self.work.0.join("reading.json");
        fs::write(&path, out).map_err(|e| not_recorded(format!("{}: {e}", path.display())))?;
        Ok((path, to))
    }

    fn audit(&self, copy: &Path, reading: &Path) -> Result<Audit, Lookup> {
        let args: Vec<OsString> = vec![
            "audit".into(),
            "--ledger".into(),
            copy.into(),
            "--root".into(),
            self.root.into(),
            "--fragment".into(),
            reading.into(),
        ];
        let (code, json, _) = self.run(&args)?;
        let json = json.unwrap_or(Value::Null);
        match json["label"].as_str() {
            Some("COMPLETE") => {}
            Some("GAPS") => return Ok(Audit::Gaps),
            Some("BROKEN_CHAIN") => {
                return Err(Lookup::Refused(
                    "the release ledger is broken (zikaron audit: BROKEN_CHAIN)".into(),
                ));
            }
            Some("UNPROVEN") => {
                return Err(chain_unread(
                    "a node could not prove an anchor (zikaron audit: UNPROVEN)",
                ));
            }
            _ => {
                return Err(not_recorded(format!(
                    "the release ledger could not be audited (zikaron audit: exit {code}{})",
                    said(&json)
                )));
            }
        }
        let same_root = json["root"]
            .as_str()
            .is_some_and(|r| r.eq_ignore_ascii_case(self.root));
        if !same_root || json["entries"].as_u64().unwrap_or(0) == 0 {
            return Err(Lookup::Refused(
                "the record copy holds no entry of the Sulam release root".into(),
            ));
        }
        let anchored = anchored_ids(&json).ok_or_else(|| {
            not_recorded("the release ledger's audit could not be read (zikaron audit: no list of anchored entries)")
        })?;
        Ok(Audit::Complete(anchored))
    }

    fn records(&self, copy: &Path, reading: &Path) -> Result<Vec<Record>, Lookup> {
        let args: Vec<OsString> = vec![
            "kit-verify".into(),
            "--kit".into(),
            copy.into(),
            "--fragment".into(),
            reading.into(),
        ];
        let (code, json, _) = self.run(&args)?;
        let json = json.unwrap_or(Value::Null);
        parse_records(&json).ok_or_else(|| {
            not_recorded(format!(
                "the release ledger's records could not be read (zikaron kit-verify: exit {code}{})",
                said(&json)
            ))
        })
    }

    /// The small files the kit carries, taken out into a new folder. A kit
    /// that carries none leaves it empty.
    fn originals(&self, copy: &Path, reading: &Path) -> Result<PathBuf, Lookup> {
        let dir = self.work.0.join("originals");
        crate::fsutil::ensure_dir(&dir, 0o700)
            .map_err(|e| not_recorded(format!("{}: {e}", dir.display())))?;
        let args: Vec<OsString> = vec![
            "kit-verify".into(),
            "--kit".into(),
            copy.into(),
            "--fragment".into(),
            reading.into(),
            "--originals-to".into(),
            dir.clone().into(),
        ];
        self.run(&args)?;
        Ok(dir)
    }

    fn decide(
        &self,
        copy: &Path,
        anchored: &[String],
        records: &[Record],
        originals: &Path,
        to: u64,
    ) -> Result<Lookup, Lookup> {
        let version = self.q.version;
        let name = manifest_name(version);
        let Some(bytes) = read_small(&originals.join(&name)) else {
            return Ok(not_recorded(format!(
                "the release ledger carries no manifest {name}"
            )));
        };
        let held = |content: &str| -> Vec<&Record> {
            records
                .iter()
                .filter(|r| r.content == content && anchored.contains(&r.entry_id))
                .collect()
        };
        let mine = held(&format!("0x{}", super::sha256(&bytes)));
        if mine.is_empty() {
            return Ok(not_recorded(format!(
                "{name} is not anchored on chain by the Sulam release root up to block {to}; \
                 an anchor is read only once {HEAD_MARGIN} blocks have passed it"
            )));
        }
        if let Some(gone) = mine.iter().find_map(|r| r.deleted.as_deref())
            && mine.iter().all(|r| r.deleted.is_some())
        {
            return Ok(Lookup::Withdrawn(self.note(copy, gone)));
        }
        let mut release = parse_manifest(&bytes, version).map_err(Lookup::Refused)?;
        // A newer release, recorded and not withdrawn.
        let mut newer: Option<String> = None;
        for entry in fs::read_dir(originals).into_iter().flatten().flatten() {
            let file = entry.file_name().to_string_lossy().into_owned();
            let Some(v) = file
                .strip_prefix("sulam-release-")
                .and_then(|r| r.strip_suffix(".toml"))
            else {
                continue;
            };
            if !is_newer(v, version) || newer.as_deref().is_some_and(|n| !is_newer(v, n)) {
                continue;
            }
            let Some(b) = read_small(&entry.path()) else {
                continue;
            };
            let live = held(&format!("0x{}", super::sha256(&b)));
            if live.iter().any(|r| r.deleted.is_none()) {
                newer = Some(v.to_string());
            }
        }
        release.newer = newer;
        Ok(Lookup::Recorded(release))
    }

    /// The note of the entry that withdrew the release.
    fn note(&self, copy: &Path, entry: &str) -> Option<String> {
        let args: Vec<OsString> = vec![
            "show".into(),
            "--ledger".into(),
            copy.into(),
            "--entry".into(),
            entry.into(),
        ];
        let (_, json, _) = self.run(&args).ok()?;
        let note = json?["value"]["body"]["note_md"].as_str()?.to_string();
        Some(plain(&note, 300))
    }
}

enum Audit {
    /// COMPLETE: the entry ids the audit lists as anchored, lower case.
    Complete(Vec<String>),
    Gaps,
}

/// The entry ids of an audit report's `anchored` rows, lower case; `None`
/// unless `anchored` is a list whose every row has a string `entry_id`
/// (`zikaron-v2.md` 8.6: an `ANCHORED` row is `{entry_id, anchors}`).
fn anchored_ids(report: &Value) -> Option<Vec<String>> {
    report["anchored"]
        .as_array()?
        .iter()
        .map(|r| r["entry_id"].as_str().map(str::to_ascii_lowercase))
        .collect()
}

fn gaps() -> Lookup {
    Lookup::Refused(
        "the release ledger copy lacks entries the chain shows anchored (zikaron audit: GAPS), \
         such as a later withdrawal"
            .into(),
    )
}

/// A record of the kit, as `kit-verify` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Record {
    entry_id: String,
    /// `0x` and the SHA-256 recorded.
    content: String,
    /// The entry that deleted it.
    deleted: Option<String>,
}

fn parse_records(json: &Value) -> Option<Vec<Record>> {
    json["records"]
        .as_array()?
        .iter()
        .map(|r| {
            Some(Record {
                entry_id: r["entryId"].as_str()?.to_ascii_lowercase(),
                content: r["content"].as_str()?.to_ascii_lowercase(),
                deleted: r["deleted"].as_str().map(str::to_ascii_lowercase),
            })
        })
        .collect()
}

/// `, <reason> <token>` of a refused zikaron answer, or nothing. Never its
/// `detail`, which may name a node's URL.
fn said(json: &Value) -> String {
    let mut s = String::new();
    for k in ["reason", "token"] {
        if let Some(v) = json[k].as_str() {
            s.push_str(if s.is_empty() { ", " } else { " " });
            s.push_str(&plain(v, 80));
        }
    }
    s
}

/// One line of at most `max` characters, without control characters: text
/// from a ledger or a node reaches the operator's terminal.
fn plain(text: &str, max: usize) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(max)
        .collect();
    if text.chars().count() > max {
        out.push('…');
    }
    out
}

fn read_small(path: &Path) -> Option<Vec<u8>> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MANIFEST_MAX {
        return None;
    }
    fs::read(path).ok()
}

pub fn manifest_name(version: &str) -> String {
    format!("sulam-release-{version}.toml")
}

/// The scan basis: one chain from the first block read to `to`, the
/// registry, and the root's pinned keys as senders, lower case in byte
/// order (`zikaron-v2.md` 9.4; members in byte order, as zikaron spells it).
pub fn basis_json(chain: Chain, senders: &[String], to: u64) -> String {
    let senders: Vec<String> = senders.iter().map(|k| format!("\"{k}\"")).collect();
    format!(
        "{{\"chains\":[{{\"chainId\":{},\"fromBlock\":{},\"registries\":[\"{}\"],\"senders\":[{}],\"toBlock\":{to}}}]}}",
        chain.id,
        chain.from_block,
        chain.registry,
        senders.join(",")
    )
}

/// The manifest's format, as release/manifest writes it.
pub const MANIFEST_FORMAT: &str = "sulam.release/1";

/// The manifest's version and the files it names: its `[[file]]` tables,
/// each with `name` and `sha256` (release/manifest, `sulam_release::manifest`;
/// docs/design/release.md, "What is recorded for each release").
pub fn parse_manifest(bytes: &[u8], version: &str) -> Result<Release, String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "the manifest is not UTF-8".to_string())?;
    let value: toml::Value =
        toml::from_str(text).map_err(|e| format!("the manifest does not parse: {e}"))?;
    let format = value.get("format").and_then(toml::Value::as_str);
    if format != Some(MANIFEST_FORMAT) {
        return Err(format!(
            "the manifest's format is {}, not {MANIFEST_FORMAT}",
            format.unwrap_or("not given")
        ));
    }
    let got = value.get("version").and_then(toml::Value::as_str);
    if got != Some(version) {
        return Err(format!(
            "the manifest of release {version} names version {}",
            got.unwrap_or("none")
        ));
    }
    let mut files = Vec::new();
    for f in value
        .get("file")
        .and_then(toml::Value::as_array)
        .ok_or("the manifest names no [[file]]")?
    {
        let name = f.get("name").and_then(toml::Value::as_str);
        let sha = f.get("sha256").and_then(toml::Value::as_str);
        let (Some(name), Some(sha)) = (name, sha) else {
            return Err("a [[file]] of the manifest lacks name or sha256".into());
        };
        let sha = sha.to_ascii_lowercase();
        if sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!(
                "the manifest's sha256 of {name} is not 64 hex digits"
            ));
        }
        files.push(FileHash {
            name: name.into(),
            sha256: sha,
        });
    }
    Ok(Release {
        version: version.into(),
        files,
        newer: None,
    })
}

/// True if version `a` is later than `b`: dotted numbers compared in turn;
/// a version that is not one is never newer.
pub fn is_newer(a: &str, b: &str) -> bool {
    let nums = |v: &str| -> Option<Vec<u64>> { v.split('.').map(|p| p.parse().ok()).collect() };
    match (nums(a), nums(b)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// The real world: the pinned zikaron, downloaded and checked into the
/// downloads folder, the nodes and the wiki over HTTPS.
pub struct Live<'a> {
    pub agent: &'a ureq::Agent,
    pub pins: &'a super::Pins,
    pub arch: super::Arch,
    pub downloads: &'a Path,
    bin: std::cell::OnceCell<Result<PathBuf, String>>,
}

impl<'a> Live<'a> {
    pub fn new(
        agent: &'a ureq::Agent,
        pins: &'a super::Pins,
        arch: super::Arch,
        downloads: &'a Path,
    ) -> Live<'a> {
        Live {
            agent,
            pins,
            arch,
            downloads,
            bin: std::cell::OnceCell::new(),
        }
    }

    /// The zikaron program, taken out of its pinned archive once its hashes
    /// matched, as `zikaron-<version>` in the downloads folder.
    fn bin(&self) -> Result<PathBuf, String> {
        self.bin
            .get_or_init(|| {
                let pin = self.pins.resolve_one("zikaron", self.arch)?;
                let want = pin
                    .archive
                    .as_ref()
                    .and_then(|a| a.sha256.clone())
                    .unwrap_or_else(|| pin.sha256.clone());
                let dest = self.downloads.join(format!("zikaron-{}", pin.version));
                if super::sha256_file(&dest).is_ok_and(|h| h == want) {
                    return Ok(dest);
                }
                let verified = super::download_verified(self.agent, &pin, self.downloads)?;
                let data =
                    fs::read(&verified).map_err(|e| format!("{}: {e}", verified.display()))?;
                let program = super::program_bytes(&pin, &data)?;
                super::check_elf(&program, pin.arch).map_err(|e| format!("zikaron: {e}"))?;
                crate::fsutil::write_atomic(&dest, &program, 0o700)
                    .map_err(|e| format!("{}: {e}", dest.display()))?;
                let _ = fs::remove_file(&verified);
                Ok(dest)
            })
            .clone()
    }
}

impl RecordEnv for Live<'_> {
    fn zikaron(&self, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String> {
        run_zikaron(&self.bin()?, args, data)
    }

    fn head(&self, url: &str) -> Result<u64, String> {
        node_head(self.agent, url)
    }

    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String> {
        let _ = fs::remove_file(dest);
        super::fetch::fetch(self.agent, url, dest)
    }
}

/// A node's latest block number (`eth_blockNumber`).
fn node_head(agent: &ureq::Agent, url: &str) -> Result<u64, String> {
    let body = br#"{"jsonrpc":"2.0","id":1,"method":"eth_blockNumber","params":[]}"#;
    let mut resp = agent
        .post(url)
        .header("content-type", "application/json")
        .send(&body[..])
        .map_err(|e| format!("no answer ({})", error_kind(&e)))?;
    let status = resp.status().as_u16();
    if status != 200 {
        return Err(format!("HTTP {status}"));
    }
    let text = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024)
        .read_to_string()
        .map_err(|_| "an unreadable answer".to_string())?;
    parse_block_number(&text)
}

/// The kind of a failed request, without the URL it names.
fn error_kind(e: &ureq::Error) -> &'static str {
    match e {
        ureq::Error::Timeout(_) => "timed out",
        ureq::Error::Io(_) | ureq::Error::ConnectionFailed | ureq::Error::HostNotFound => {
            "could not connect"
        }
        _ => "request failed",
    }
}

/// `eth_blockNumber`'s answer.
fn parse_block_number(text: &str) -> Result<u64, String> {
    let v: Value = serde_json::from_str(text).map_err(|_| "an answer that is not JSON")?;
    let hex = v["result"]
        .as_str()
        .and_then(|r| r.strip_prefix("0x"))
        .ok_or("no block number in the answer")?;
    u64::from_str_radix(hex, 16).map_err(|_| "a block number that does not read".into())
}

/// Runs `bin` with nothing of this machine's environment but proxy
/// settings, `ZIKARON_DATA` and `HOME` set to `data`.
pub fn run_zikaron(bin: &Path, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String> {
    let mut cmd = std::process::Command::new(bin);
    cmd.args(args)
        .env_clear()
        .env("ZIKARON_DATA", data)
        .env("HOME", data)
        .env("LC_ALL", "C")
        .current_dir(data)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    for k in [
        "https_proxy",
        "http_proxy",
        "all_proxy",
        "no_proxy",
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "ALL_PROXY",
        "NO_PROXY",
    ] {
        if let Some(v) = std::env::var_os(k) {
            cmd.env(k, v);
        }
    }
    let out = cmd
        .output()
        .map_err(|e| format!("{}: {e}", bin.display()))?;
    Ok((out.status.code().unwrap_or(-1), out.stdout))
}

#[cfg(test)]
mod tests;
