use super::*;
use crate::fsutil::TestDir;
use std::cell::RefCell;

const VER: &str = "1.2.0";
const ROOT: &str = "0x00000000000000000000000000000000000000aa";

fn hex(b: &[u8]) -> String {
    format!("0x{}", crate::download::sha256(b))
}

fn manifest(version: &str, files: &[(&str, &str)]) -> String {
    let mut s = format!("version = \"{version}\"\ntag = \"v{version}\"\n");
    for (name, sha) in files {
        s.push_str(&format!(
            "\n[[file]]\nname = \"{name}\"\nsize = 1\nsha256 = \"{sha}\"\n"
        ));
    }
    s
}

/// One record of the fake ledger.
#[derive(Clone)]
struct Rec {
    id: String,
    /// The file kit-verify takes out for it, if the kit carries it.
    file: Option<(String, Vec<u8>)>,
    content: String,
    anchored: bool,
    deleted: Option<String>,
}

fn rec(n: u8, name: &str, bytes: &[u8]) -> Rec {
    Rec {
        id: format!("0x{}", format!("{n:02x}").repeat(32)),
        file: Some((name.into(), bytes.to_vec())),
        content: hex(bytes),
        anchored: true,
        deleted: None,
    }
}

/// The nodes, the wiki and a scripted zikaron.
struct Fake {
    heads: Vec<Result<u64, String>>,
    scan: (i32, String),
    /// One label per audit, in turn; the last repeats.
    labels: RefCell<Vec<&'static str>>,
    root: String,
    entries: u64,
    recs: Vec<Rec>,
    notes: Vec<(String, String)>,
    calls: RefCell<Vec<Vec<String>>>,
    fetches: RefCell<Vec<String>>,
    /// The basis file's text, read when scan ran.
    basis: RefCell<Option<String>>,
    /// Whether ZIKARON_DATA was an empty folder at each run.
    data_empty: RefCell<Vec<bool>>,
    data_dir: RefCell<Option<PathBuf>>,
    asked: RefCell<usize>,
}

impl Fake {
    fn new(recs: Vec<Rec>) -> Fake {
        Fake {
            heads: vec![Ok(30_000_000), Ok(30_000_010)],
            scan: (
                0,
                r#"{"ok":true,"singleSource":false,"fragment":{"anchors":[]}}"#.into(),
            ),
            labels: RefCell::new(vec!["COMPLETE"]),
            root: ROOT.into(),
            entries: 5,
            recs,
            notes: vec![],
            calls: RefCell::new(vec![]),
            fetches: RefCell::new(vec![]),
            basis: RefCell::new(None),
            data_empty: RefCell::new(vec![]),
            data_dir: RefCell::new(None),
            asked: RefCell::new(0),
        }
    }

    fn verbs(&self) -> Vec<String> {
        self.calls.borrow().iter().map(|c| c[0].clone()).collect()
    }

    fn records_json(&self) -> String {
        let rows: Vec<String> = self
            .recs
            .iter()
            .map(|r| {
                let del = r
                    .deleted
                    .as_ref()
                    .map_or(String::new(), |d| format!(",\"deleted\":\"{d}\""));
                format!(
                    "{{\"anchored\":\"anchored\",\"content\":\"{}\",\"entryId\":\"{}\",\"original\":\"match\"{del}}}",
                    r.content, r.id
                )
            })
            .collect();
        format!(
            "{{\"entries\":9,\"ok\":false,\"reason\":\"E_RECORDS\",\"records\":[{}]}}",
            rows.join(",")
        )
    }
}

fn flag<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter()
        .position(|a| a == name)
        .map(|i| args[i + 1].as_str())
}

impl RecordEnv for Fake {
    fn zikaron(&self, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String> {
        let args: Vec<String> = args
            .iter()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        self.data_empty
            .borrow_mut()
            .push(fs::read_dir(data).unwrap().next().is_none());
        *self.data_dir.borrow_mut() = Some(data.to_path_buf());
        self.calls.borrow_mut().push(args.clone());
        let out = match args[0].as_str() {
            "scan" => {
                let b = fs::read_to_string(flag(&args, "--basis").unwrap()).unwrap();
                *self.basis.borrow_mut() = Some(b);
                self.scan.clone()
            }
            "audit" => {
                assert!(Path::new(flag(&args, "--fragment").unwrap()).is_file());
                let label = {
                    let mut l = self.labels.borrow_mut();
                    if l.len() > 1 { l.remove(0) } else { l[0] }
                };
                let anchored: Vec<String> = self
                    .recs
                    .iter()
                    .filter(|r| r.anchored)
                    .map(|r| format!("{{\"anchors\":[],\"entry_id\":\"{}\"}}", r.id))
                    .collect();
                let code = match label {
                    "COMPLETE" => 0,
                    "GAPS" | "UNPROVEN" => 3,
                    _ => 1,
                };
                (
                    code,
                    format!(
                        "{{\"anchored\":[{}],\"entries\":{},\"label\":\"{label}\",\"root\":\"{}\"}}",
                        anchored.join(","),
                        self.entries,
                        self.root
                    ),
                )
            }
            "kit-verify" => {
                if let Some(dir) = flag(&args, "--originals-to") {
                    for r in &self.recs {
                        if let Some((name, bytes)) = &r.file {
                            fs::write(Path::new(dir).join(name), bytes).unwrap();
                        }
                    }
                }
                (3, self.records_json())
            }
            "show" => {
                let id = flag(&args, "--entry").unwrap();
                match self.notes.iter().find(|(e, _)| e == id) {
                    Some((_, n)) => (
                        0,
                        serde_json::json!({"ok": true, "value": {"body": {"note_md": n}}})
                            .to_string(),
                    ),
                    None => (1, r#"{"ok":false,"reason":"E_ENTRY_ABSENT"}"#.into()),
                }
            }
            other => panic!("unexpected verb {other}"),
        };
        Ok((out.0, out.1.into_bytes()))
    }

    fn head(&self, _: &str) -> Result<u64, String> {
        let mut n = self.asked.borrow_mut();
        *n += 1;
        self.heads[(*n - 1).min(self.heads.len() - 1)].clone()
    }

    fn fetch(&self, url: &str, dest: &Path) -> Result<(), String> {
        self.fetches.borrow_mut().push(url.into());
        fs::write(dest, b"kit").map_err(|e| e.to_string())
    }
}

struct World {
    t: TestDir,
    downloads: PathBuf,
}

fn world(tag: &str) -> World {
    let t = TestDir::new(tag);
    let downloads = t.0.join("downloads");
    fs::create_dir_all(&downloads).unwrap();
    World { t, downloads }
}

fn query<'a>(
    w: &'a World,
    network: Network,
    file: Option<&'a Path>,
    rpc: &'a [String],
) -> Query<'a> {
    Query {
        network,
        version: VER,
        downloads: &w.downloads,
        record_file: file,
        rpc_urls: rpc,
    }
}

/// A ledger holding release 1.2.0: the manifest names the pins file and
/// sulam-node for x86_64.
fn release_recs() -> (Vec<Rec>, String) {
    let pins = "a".repeat(64);
    let m = manifest(
        VER,
        &[
            (&format!("release-pins-{VER}.toml"), &pins),
            (&format!("sulam-node-{VER}-linux-x86_64"), &"b".repeat(64)),
        ],
    );
    (
        vec![
            rec(1, &format!("release-pins-{VER}.toml"), b"pins"),
            rec(2, &manifest_name(VER), m.as_bytes()),
        ],
        pins,
    )
}

fn read(fake: &Fake, q: &Query) -> Lookup {
    read_with(fake, q, ROOT, MAINNET)
}

#[test]
fn with_no_root_pinned_nothing_is_read() {
    struct Panics;
    impl RecordEnv for Panics {
        fn zikaron(&self, _: &[OsString], _: &Path) -> Result<(i32, Vec<u8>), String> {
            panic!("ran")
        }
        fn head(&self, _: &str) -> Result<u64, String> {
            panic!("asked")
        }
        fn fetch(&self, _: &str, _: &Path) -> Result<(), String> {
            panic!("fetched")
        }
    }
    let w = world("rec-noroot");
    let z = ZikaronRecord { env: Panics };
    assert_eq!(
        z.read(&query(&w, Network::Sepolia, None, &[])),
        Lookup::NotRecorded("Sulam's releases are not recorded in Zikaron yet".into())
    );
    for n in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
        let Lookup::NotRecorded(why) = z.read(&query(&w, n, None, &[])) else {
            panic!("{n:?}")
        };
        assert!(why.starts_with("no release record yet"), "{why}");
    }
    // Nothing was written.
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn the_roots_and_chains_are_the_designs() {
    assert_eq!(trust(Network::Sepolia), (SEPOLIA_TEST_ROOT, SEPOLIA));
    for n in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
        assert_eq!(trust(n), (RELEASE_ROOT, MAINNET));
    }
    assert_eq!(
        (MAINNET.id, MAINNET.registry, MAINNET.from_block),
        (1, "0x36ea8a857a5fe813429d4d9947000c644a88809a", 26_087_229)
    );
    assert_eq!(
        (SEPOLIA.id, SEPOLIA.registry, SEPOLIA.from_block),
        (
            11_155_111,
            "0xc29410b882c4c3b77e33659d2f06ac563e7b08a3",
            11_715_660
        )
    );
    // No release identity exists yet: both roots are empty, so no network
    // but Sepolia installs without --no-record-check.
    assert!(RELEASE_ROOT.is_empty() && SEPOLIA_TEST_ROOT.is_empty());
    assert_eq!(
        format!("{SITE}{RECORD_PATH}"),
        "https://sulamproject.org/zikaron/sulam-releases.zkit"
    );
}

#[test]
fn a_recorded_release_is_read_from_the_wiki_and_two_nodes() {
    let w = world("rec-ok");
    let (recs, _) = release_recs();
    let fake = Fake::new(recs);
    let Lookup::Recorded(r) = read(&fake, &query(&w, Network::Base, None, &[])) else {
        panic!("{:?}", fake.calls)
    };
    assert_eq!(r.version, VER);
    assert_eq!(r.pins_sha256(), Some("a".repeat(64).as_str()));
    assert!(r.lists("sulam-node", &"b".repeat(64)));
    assert!(!r.lists("sulam-control", &"b".repeat(64)));
    assert!(!r.lists("sulam-node", &"c".repeat(64)));
    assert_eq!(r.newer, None);
    assert_eq!(fake.verbs(), ["scan", "audit", "kit-verify", "kit-verify"]);
    // The basis: mainnet's registry from its start block, the root, and the
    // lower head less the margin.
    assert_eq!(
        fake.basis.borrow().as_deref(),
        Some(
            format!(
                "{{\"chains\":[{{\"chainId\":1,\"fromBlock\":26087229,\"registries\":[\"0x36ea8a857a5fe813429d4d9947000c644a88809a\"],\"senders\":[\"{ROOT}\"],\"toBlock\":{}}}]}}",
                30_000_000 - HEAD_MARGIN
            )
            .as_str()
        )
    );
    let calls = fake.calls.borrow();
    let endpoints: Vec<&str> = calls[0]
        .iter()
        .enumerate()
        .filter(|(i, _)| *i > 0 && calls[0][i - 1] == "--endpoint")
        .map(|(_, a)| a.as_str())
        .collect();
    assert_eq!(
        endpoints,
        [
            "1=https://mainnet.gateway.tenderly.co",
            "1=https://rpc.mevblocker.io"
        ]
    );
    assert_eq!(flag(&calls[1], "--root"), Some(ROOT));
    assert!(
        flag(&calls[1], "--ledger")
            .unwrap()
            .ends_with("copy-0.zkit")
    );
    assert!(flag(&calls[2], "--originals-to").is_none());
    assert!(flag(&calls[3], "--originals-to").is_some());
    assert_eq!(
        *fake.fetches.borrow(),
        ["https://sulamproject.org/zikaron/sulam-releases.zkit"]
    );
    // ZIKARON_DATA: an empty folder at the start, removed afterwards with
    // everything else the check wrote.
    assert!(fake.data_empty.borrow()[0]);
    assert!(!fake.data_dir.borrow().as_ref().unwrap().exists());
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn a_record_file_and_own_nodes_replace_the_wiki_and_the_built_in_ones() {
    let w = world("rec-file");
    let kit = w.t.0.join("my.zkit");
    fs::write(&kit, b"kit").unwrap();
    let (recs, _) = release_recs();
    let fake = Fake::new(recs);
    let rpc = vec![
        "https://a.example/key".to_string(),
        "https://b.example".into(),
    ];
    let got = read_with(
        &fake,
        &query(&w, Network::Sepolia, Some(&kit), &rpc),
        ROOT,
        SEPOLIA,
    );
    assert!(matches!(got, Lookup::Recorded(_)), "{got:?}");
    assert!(fake.fetches.borrow().is_empty());
    let calls = fake.calls.borrow();
    assert_eq!(flag(&calls[1], "--ledger"), kit.to_str());
    assert!(calls[0].contains(&"11155111=https://a.example/key".to_string()));
    assert!(calls[0].contains(&"11155111=https://b.example".to_string()));
    assert!(fake.basis.borrow().as_ref().unwrap().contains("\"chainId\":11155111,\"fromBlock\":11715660,\"registries\":[\"0xc29410b882c4c3b77e33659d2f06ac563e7b08a3\"]"));
}

#[test]
fn a_withdrawn_release_is_reported_with_its_note() {
    let w = world("rec-withdrawn");
    let (mut recs, _) = release_recs();
    let gone = format!("0x{}", "ee".repeat(32));
    recs[1].deleted = Some(gone.clone());
    let mut fake = Fake::new(recs);
    fake.notes = vec![(gone, "wrong build\u{1b}[31m; use 1.2.1".into())];
    assert_eq!(
        read(&fake, &query(&w, Network::Base, None, &[])),
        Lookup::Withdrawn(Some("wrong build [31m; use 1.2.1".into()))
    );
    assert_eq!(fake.verbs().last().unwrap(), "show");
    // A second record of the same manifest, not withdrawn, keeps it.
    let (mut recs, _) = release_recs();
    recs[1].deleted = Some(format!("0x{}", "ee".repeat(32)));
    let mut again = rec(3, "x", b"");
    again.content = recs[1].content.clone();
    again.file = None;
    recs.push(again);
    let fake = Fake::new(recs);
    assert!(matches!(
        read(&fake, &query(&w, Network::Base, None, &[])),
        Lookup::Recorded(_)
    ));
}

#[test]
fn a_copy_with_gaps_is_fetched_once_more_then_refused() {
    let w = world("rec-gaps");
    let (recs, _) = release_recs();
    // Fetched again, then complete.
    let fake = Fake::new(recs.clone());
    *fake.labels.borrow_mut() = vec!["GAPS", "COMPLETE"];
    assert!(matches!(
        read(&fake, &query(&w, Network::Base, None, &[])),
        Lookup::Recorded(_)
    ));
    assert_eq!(fake.fetches.borrow().len(), 2);
    assert!(
        flag(&fake.calls.borrow()[2], "--ledger")
            .unwrap()
            .ends_with("copy-1.zkit")
    );
    // Gaps twice: refused.
    let fake = Fake::new(recs.clone());
    *fake.labels.borrow_mut() = vec!["GAPS"];
    let Lookup::Refused(why) = read(&fake, &query(&w, Network::Base, None, &[])) else {
        panic!()
    };
    assert!(why.contains("GAPS"), "{why}");
    assert_eq!(fake.fetches.borrow().len(), 2);
    assert_eq!(fake.verbs(), ["scan", "audit", "audit"]);
    // A copy given with --record is not fetched again.
    let kit = w.t.0.join("old.zkit");
    fs::write(&kit, b"kit").unwrap();
    let fake = Fake::new(recs);
    *fake.labels.borrow_mut() = vec!["GAPS"];
    assert!(matches!(
        read(&fake, &query(&w, Network::Base, Some(&kit), &[])),
        Lookup::Refused(_)
    ));
    assert_eq!(fake.verbs(), ["scan", "audit"]);
    assert!(fake.fetches.borrow().is_empty());
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn broken_unproven_and_foreign_ledgers() {
    let w = world("rec-labels");
    let (recs, _) = release_recs();
    let q = query(&w, Network::Base, None, &[]);
    let fake = Fake::new(recs.clone());
    *fake.labels.borrow_mut() = vec!["BROKEN_CHAIN"];
    assert!(matches!(read(&fake, &q), Lookup::Refused(w) if w.contains("BROKEN_CHAIN")));
    let fake = Fake::new(recs.clone());
    *fake.labels.borrow_mut() = vec!["UNPROVEN"];
    assert!(matches!(read(&fake, &q), Lookup::NotRecorded(w) if w.contains("UNPROVEN")));
    // Another root's ledger, or none of the root's entries (zikaron answers
    // COMPLETE with 0 entries for a root the copy does not hold).
    let mut fake = Fake::new(recs.clone());
    fake.root = "0x00000000000000000000000000000000000000bb".into();
    assert!(
        matches!(read(&fake, &q), Lookup::Refused(w) if w.contains("no entry of the Sulam release root"))
    );
    let mut fake = Fake::new(recs.clone());
    fake.entries = 0;
    assert!(matches!(read(&fake, &q), Lookup::Refused(_)));
    // The root compared without regard to case.
    let mut fake = Fake::new(recs);
    fake.root = ROOT.to_uppercase().replace("0X", "0x");
    assert!(matches!(read(&fake, &q), Lookup::Recorded(_)));
}

#[test]
fn the_chain_not_read_is_not_recorded_and_names_no_node() {
    let w = world("rec-chain");
    let (recs, _) = release_recs();
    let rpc = vec![
        "https://a.example/secret".to_string(),
        "https://b.example/secret".into(),
    ];
    let q = query(&w, Network::Base, None, &rpc);
    let mut fake = Fake::new(recs.clone());
    fake.heads = vec![Err("could not connect".into())];
    let Lookup::NotRecorded(why) = read(&fake, &q) else {
        panic!()
    };
    assert!(why.contains("node 1 of 2"), "{why}");
    assert!(!why.contains("secret"), "{why}");
    assert!(fake.calls.borrow().is_empty());
    let mut fake = Fake::new(recs.clone());
    fake.scan = (
        4,
        r#"{"ok":false,"reason":"E_ENDPOINTS_DISAGREE","token":"DISAGREE","detail":"https://a.example/secret"}"#.into(),
    );
    let Lookup::NotRecorded(why) = read(&fake, &q) else {
        panic!()
    };
    assert!(
        why.contains("exit 4, E_ENDPOINTS_DISAGREE DISAGREE"),
        "{why}"
    );
    assert!(!why.contains("secret"), "{why}");
    let mut fake = Fake::new(recs.clone());
    fake.scan = (0, r#"{"ok":true,"singleSource":true}"#.into());
    assert!(matches!(read(&fake, &q), Lookup::NotRecorded(w) if w.contains("only one node")));
    // A head before the registry existed.
    let mut fake = Fake::new(recs);
    fake.heads = vec![Ok(100)];
    assert!(matches!(read(&fake, &q), Lookup::NotRecorded(_)));
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn a_manifest_missing_unanchored_or_for_another_version() {
    let w = world("rec-manifest");
    let q = query(&w, Network::Base, None, &[]);
    // The kit carries no manifest for this version.
    let (mut recs, _) = release_recs();
    recs[1].file = None;
    let fake = Fake::new(recs);
    assert!(
        matches!(read(&fake, &q), Lookup::NotRecorded(w) if w.contains("no manifest sulam-release-1.2.0.toml"))
    );
    // Its record is not among the root's anchored entries.
    let (mut recs, _) = release_recs();
    recs[1].anchored = false;
    let fake = Fake::new(recs);
    assert!(matches!(read(&fake, &q), Lookup::NotRecorded(w) if w.contains("not anchored")));
    // The file taken out is not the one recorded.
    let (mut recs, _) = release_recs();
    recs[1].content = hex(b"other");
    let fake = Fake::new(recs);
    assert!(matches!(read(&fake, &q), Lookup::NotRecorded(_)));
    // A manifest that names another version.
    let (mut recs, _) = release_recs();
    let m = manifest("1.1.0", &[]);
    recs[1] = rec(2, &manifest_name(VER), m.as_bytes());
    let fake = Fake::new(recs);
    assert!(matches!(read(&fake, &q), Lookup::Refused(w) if w.contains("names version 1.1.0")));
}

#[test]
fn a_newer_release_is_named_unless_withdrawn() {
    let w = world("rec-newer");
    let q = query(&w, Network::Base, None, &[]);
    let (mut recs, _) = release_recs();
    for (n, v) in [(4, "1.3.0"), (5, "1.10.0"), (6, "1.1.9")] {
        let m = manifest(v, &[]);
        recs.push(rec(n, &manifest_name(v), m.as_bytes()));
    }
    let fake = Fake::new(recs.clone());
    let Lookup::Recorded(r) = read(&fake, &q) else {
        panic!()
    };
    assert_eq!(r.newer.as_deref(), Some("1.10.0"));
    // 1.10.0 withdrawn: 1.3.0.
    recs[3].deleted = Some(format!("0x{}", "ee".repeat(32)));
    let fake = Fake::new(recs.clone());
    let Lookup::Recorded(r) = read(&fake, &q) else {
        panic!()
    };
    assert_eq!(r.newer.as_deref(), Some("1.3.0"));
    // Not anchored: not counted.
    recs[2].anchored = false;
    let fake = Fake::new(recs);
    let Lookup::Recorded(r) = read(&fake, &q) else {
        panic!()
    };
    assert_eq!(r.newer, None);
}

#[test]
fn manifests_versions_and_block_numbers_parse() {
    let m = format!(
        "version = \"{VER}\"\n[build]\nrust = \"1.90\"\n\n[[file]]\nname = \"a\"\nsha256 = \"{}\"\n\n[[file]]\nname = \"bad\"\nsha256 = \"xyz\"\n\n[chains.base.eravon]\nname = \"logic\"\nsha256 = \"{}\"\n",
        "A".repeat(64),
        "c".repeat(64)
    );
    let mut r = parse_manifest(m.as_bytes(), VER).unwrap();
    r.files.sort_by(|a, b| a.name.cmp(&b.name));
    assert_eq!(
        r.files,
        [
            FileHash {
                name: "a".into(),
                sha256: "a".repeat(64)
            },
            FileHash {
                name: "logic".into(),
                sha256: "c".repeat(64)
            },
        ]
    );
    assert!(r.has(&"c".repeat(64)) && !r.has("xyz"));
    assert!(parse_manifest(b"version = 1", VER).is_err());
    assert!(parse_manifest(b"\xff", VER).is_err());
    assert!(parse_manifest(b"[[", VER).is_err());
    assert!(is_newer("1.10.0", "1.9.0"));
    assert!(is_newer("2.0", "1.9.9"));
    assert!(!is_newer("1.2.0", "1.2.0"));
    assert!(!is_newer("1.2.0-rc1", "1.0.0"));
    assert_eq!(
        parse_block_number(r#"{"jsonrpc":"2.0","id":1,"result":"0x1a"}"#),
        Ok(26)
    );
    assert!(parse_block_number(r#"{"error":{"code":-1}}"#).is_err());
    assert!(parse_block_number("<html>").is_err());
    assert_eq!(plain("a\nb\u{7}c", 10), "a b c");
    assert_eq!(plain("abcdef", 3), "abc…");
}

/// The zikaron program out of the pinned archive in
/// `SULAM_ZIKARON_DIR` (opt-in), written into `dir`.
fn real_zikaron(dir: &Path) -> Option<PathBuf> {
    use crate::download::{Arch, Pins, RELEASE_PINS};
    let src = std::env::var_os("SULAM_ZIKARON_DIR")?;
    let here = Arch::from_std(std::env::consts::ARCH)?;
    let pins = Pins::parse(RELEASE_PINS).unwrap();
    let p = pins.resolve_one("zikaron", here).unwrap();
    let name = p.url.rsplit('/').next().unwrap();
    let data = fs::read(Path::new(&src).join(name))
        .unwrap_or_else(|e| panic!("SULAM_ZIKARON_DIR has no {name}: {e}"));
    assert_eq!(crate::download::sha256(&data), p.sha256, "{name}");
    let program = crate::download::program_bytes(&p, &data).unwrap();
    crate::download::check_elf(&program, here).unwrap();
    let bin = dir.join("zikaron");
    crate::fsutil::write_atomic(&bin, &program, 0o700).unwrap();
    Some(bin)
}

/// A recorded chain reading in the form `scan --fixture` replays: Zikaron's
/// own fixture `base/zikaron-core/fixtures/01_registry_anchor.json` (v0.2.4),
/// its basis cut to the members of a `zikaron/2` basis (`zikaron-v2.md` 9.4).
const FIXTURE: &str = r#"{"basis":{"chains":[{"chainId":31337,"fromBlock":0,"registries":["0x5fbdb2315678afecb367f032d93f642f64180aa3"],"senders":["0x70997970c51812dc3a010c7d01b50e0d17dc79c8"],"toBlock":2}]},"rpc":{"31337":[{"method":"eth_chainId","params":[],"result":"0x7a69"},{"method":"eth_getLogs","params":[{"address":["0x5fbdb2315678afecb367f032d93f642f64180aa3"],"fromBlock":"0x0","toBlock":"0x2","topics":["0xee1610244dfc4b116b1433dd4459fd7b1d3d2bf737a05fc3f6d8f173005d7147"]}],"result":[]}]}}"#;

/// The real zikaron, with `scan` replaying [`FIXTURE`] from two files (two
/// sources, as two nodes) instead of reading a chain.
struct Replay {
    bin: PathBuf,
    fixtures: [PathBuf; 2],
}

impl RecordEnv for Replay {
    fn zikaron(&self, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String> {
        let args: Vec<OsString> = if args[0] == "scan" {
            let mut a: Vec<OsString> = vec!["scan".into()];
            for f in &self.fixtures {
                a.push("--fixture".into());
                a.push(f.into());
            }
            a
        } else {
            args.to_vec()
        };
        run_zikaron(&self.bin, &args, data)
    }
    fn head(&self, _: &str) -> Result<u64, String> {
        Ok(MAINNET.from_block + 1000)
    }
    fn fetch(&self, _: &str, _: &Path) -> Result<(), String> {
        panic!("fetched")
    }
}

/// Opt-in, offline: the real zikaron 0.2.4 from `SULAM_ZIKARON_DIR`
/// (holding the pinned archive for this machine and Zikaron's own release
/// kit, `kit-7121cc01.zkit`, from the same GitHub release). Checks that it
/// takes every flag the check passes, and runs the whole check against
/// Zikaron's kit with a replayed chain reading: the kit holds only some of
/// its ledger's entries, so the audit answers GAPS and the check refuses it.
#[test]
fn the_real_zikaron_takes_the_flags_and_refuses_a_partial_kit() {
    let t = TestDir::new("rec-real");
    let Some(bin) = real_zikaron(&t.0) else {
        return;
    };
    let src = PathBuf::from(std::env::var_os("SULAM_ZIKARON_DIR").unwrap());
    let data = t.0.join("data");
    fs::create_dir_all(&data).unwrap();
    // `zikaron contract`: each verb takes the flags used.
    let (code, out) = run_zikaron(&bin, &["contract".into()], &data).unwrap();
    assert_eq!(code, 0);
    let c: Value = serde_json::from_slice(&out).unwrap();
    for (verb, flags) in USED {
        let v = c["verbs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["name"] == *verb)
            .unwrap_or_else(|| panic!("{verb}"));
        for f in *flags {
            assert!(
                v["flags"].as_array().unwrap().iter().any(|x| x == f),
                "{verb} --{f}"
            );
        }
    }
    let kit = src.join("kit-7121cc01.zkit");
    assert!(kit.is_file(), "SULAM_ZIKARON_DIR has no kit-7121cc01.zkit");
    let fixtures = [t.0.join("a.json"), t.0.join("b.json")];
    for f in &fixtures {
        fs::write(f, FIXTURE).unwrap();
    }
    // The kit's own root: audit without --root names it.
    let (_, out) = run_zikaron(
        &bin,
        &["audit".into(), "--ledger".into(), kit.clone().into()],
        &data,
    )
    .unwrap();
    let report: Value = serde_json::from_slice(&out).unwrap();
    let root = report["root"].as_str().unwrap().to_string();
    let env = Replay {
        bin: bin.clone(),
        fixtures,
    };
    let downloads = t.0.join("downloads");
    fs::create_dir_all(&downloads).unwrap();
    let q = Query {
        network: Network::Base,
        version: "0.2.4",
        downloads: &downloads,
        record_file: Some(&kit),
        rpc_urls: &[],
    };
    let got = read_with(&env, &q, &root, MAINNET);
    assert!(
        matches!(&got, Lookup::Refused(w) if w.contains("GAPS")),
        "{got:?}"
    );
    // Under another root, zikaron's audit holds no entry: refused too.
    let other = format!("0x{}", "11".repeat(20));
    let got = read_with(&env, &q, &other, MAINNET);
    assert!(
        matches!(&got, Lookup::Refused(w) if w.contains("no entry of the Sulam release root")),
        "{got:?}"
    );
    assert_eq!(fs::read_dir(&downloads).unwrap().count(), 0);
    // kit-verify's records read: Zikaron's own record of the zikaron
    // archive this installer pins.
    let reading = t.0.join("reading.json");
    let (code, out) = run_zikaron(
        &bin,
        &[
            "scan".into(),
            "--fixture".into(),
            env.fixtures[0].clone().into(),
            "--fixture".into(),
            env.fixtures[1].clone().into(),
        ],
        &data,
    )
    .unwrap();
    assert_eq!(code, 0);
    let scan: Value = serde_json::from_slice(&out).unwrap();
    assert_eq!(scan["singleSource"], Value::Bool(false));
    fs::write(&reading, out).unwrap();
    let (_, out) = run_zikaron(
        &bin,
        &[
            "kit-verify".into(),
            "--kit".into(),
            kit.into(),
            "--fragment".into(),
            reading.into(),
        ],
        &data,
    )
    .unwrap();
    let records = parse_records(&serde_json::from_slice(&out).unwrap()).unwrap();
    let pins = crate::download::Pins::parse(crate::download::RELEASE_PINS).unwrap();
    let here = crate::download::Arch::from_std(std::env::consts::ARCH).unwrap();
    let pinned = pins.resolve_one("zikaron", here).unwrap().sha256;
    assert!(
        records.iter().any(|r| r.content == format!("0x{pinned}")),
        "{records:?}"
    );
}
