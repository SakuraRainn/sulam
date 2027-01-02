use super::*;
use crate::fsutil::TestDir;
use std::cell::RefCell;

const VER: &str = "1.2.0";
const ROOT: &str = "0x00000000000000000000000000000000000000aa";

fn hex(b: &[u8]) -> String {
    format!("0x{}", crate::download::sha256(b))
}

fn manifest(version: &str, files: &[(&str, &str)]) -> String {
    let mut s =
        format!("format = \"sulam.release/1\"\nversion = \"{version}\"\ntag = \"v{version}\"\n");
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
    /// The key that anchored it.
    by: String,
}

fn rec(n: u8, name: &str, bytes: &[u8]) -> Rec {
    Rec {
        id: format!("0x{}", format!("{n:02x}").repeat(32)),
        file: Some((name.into(), bytes.to_vec())),
        content: hex(bytes),
        anchored: true,
        deleted: None,
        by: ROOT.into(),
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
    /// An audit answer given as is, instead of one built from `recs`.
    audit_raw: Option<String>,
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
            audit_raw: None,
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
                // As zikaron 0.2.4 (CLI-SCHEMA.md section 7): `anchored` a
                // word, `original` "missing" for a file the kit left out.
                let (anchored, first) = if r.anchored {
                    ("anchored", ",\"firstAt\":1797979428")
                } else {
                    ("notAnchored", "")
                };
                let original = if r.file.is_some() { "match" } else { "missing" };
                format!(
                    "{{\"anchored\":\"{anchored}\",\"content\":\"{}\",\"entryId\":\"{}\"{first},\"original\":\"{original}\"{del}}}",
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

/// One anchor of an `anchored` row, as the Sepolia rehearsal's audit gave it.
const ANCHOR: &str = r#"{"blockNumber":12392498,"blockTimestamp":1797979428,"chainId":11155111,"sender":"0xf02625a48fcc2ac6586a7c8e8442f9622d9093b7","tx":"0xe490a5b87acd39d82902be4ee9a91273f19af63096f432f548d0bf14f71c2880"}"#;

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
                // As zikaron's scan: only senders the basis names are read
                // (zikaron-v2.md 9.4).
                let basis = self.basis.borrow().clone().unwrap_or_default();
                let (held, not): (Vec<&Rec>, Vec<&Rec>) = self
                    .recs
                    .iter()
                    .partition(|r| r.anchored && basis.contains(&format!("\"{}\"", r.by)));
                // The report's shape (zikaron-v2.md 8.6): `anchored` rows
                // `{entry_id, anchors}`, `unanchored` a list of hex32.
                let anchored: Vec<String> = held
                    .iter()
                    .map(|r| format!("{{\"anchors\":[{ANCHOR}],\"entry_id\":\"{}\"}}", r.id))
                    .collect();
                let unanchored: Vec<String> = not.iter().map(|r| format!("\"{}\"", r.id)).collect();
                let code = match label {
                    "COMPLETE" => 0,
                    "GAPS" | "UNPROVEN" => 3,
                    _ => 1,
                };
                let report = self.audit_raw.clone().unwrap_or_else(|| {
                    format!(
                        "{{\"anchored\":[{}],\"entries\":{},\"label\":\"{label}\",\"root\":\"{}\",\"unanchored\":[{}]}}",
                        anchored.join(","),
                        self.entries,
                        self.root,
                        unanchored.join(",")
                    )
                });
                (code, report)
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

fn trusting(root: &'static str, keys: &'static [&'static str], chain: Chain) -> Trust<'static> {
    Trust { root, keys, chain }
}

fn read(fake: &Fake, q: &Query) -> Lookup {
    read_with(fake, q, trusting(ROOT, &[ROOT], MAINNET))
}

/// A world that must not be touched.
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

#[test]
fn with_no_root_pinned_nothing_is_read() {
    let w = world("rec-noroot");
    assert_eq!(
        read_with(
            &Panics,
            &query(&w, Network::Sepolia, None, &[]),
            trusting("", &[], SEPOLIA)
        ),
        Lookup::NotRecorded("Sulam's releases are not recorded in Zikaron yet".into())
    );
    for n in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
        let q = query(&w, n, None, &[]);
        let Lookup::NotRecorded(why) = read_with(&Panics, &q, trusting("", &[], MAINNET)) else {
            panic!("{n:?}")
        };
        assert!(why.starts_with("no release record yet"), "{why}");
    }
    // Nothing was written.
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn the_roots_and_chains_are_the_designs() {
    assert_eq!(
        trust(Network::Sepolia),
        trusting(SEPOLIA_TEST_ROOT, SEPOLIA_TEST_KEYS, SEPOLIA)
    );
    for n in [Network::Base, Network::OpMainnet, Network::EthereumMainnet] {
        assert_eq!(trust(n), trusting(RELEASE_ROOT, RELEASE_KEYS, MAINNET));
    }
    // Each root's key list holds the root key (today it alone).
    for t in [trust(Network::Sepolia), trust(Network::Base)] {
        assert!(t.root.is_empty() || t.keys.contains(&t.root), "{t:?}");
        assert!(t.keys.iter().all(|k| k.len() == 42 && k.starts_with("0x")));
    }
    assert_eq!(
        (MAINNET.id, MAINNET.registry, MAINNET.from_block),
        (1, "0x36ea8a857a5fe813429d4d9947000c644a88809a", 26_688_841)
    );
    assert_eq!(
        (SEPOLIA.id, SEPOLIA.registry, SEPOLIA.from_block),
        (
            11_155_111,
            "0xc29410b882c4c3b77e33659d2f06ac563e7b08a3",
            11_715_660
        )
    );
    // The mainnet release root is pinned, lower case, its key history the
    // root key alone, and it is not the test root.
    assert_eq!(RELEASE_ROOT, "0x56e432add0c5dd38816c095ce4ef9e07ae5680d7");
    assert_eq!(RELEASE_KEYS, &[RELEASE_ROOT]);
    assert_ne!(RELEASE_ROOT, SEPOLIA_TEST_ROOT);
    // The Sepolia test root is pinned, lower case, its key history the root
    // key alone.
    assert_eq!(
        SEPOLIA_TEST_ROOT,
        "0xf02625a48fcc2ac6586a7c8e8442f9622d9093b7"
    );
    assert_eq!(SEPOLIA_TEST_KEYS, &[SEPOLIA_TEST_ROOT]);
    assert_eq!(SEPOLIA_TEST_ROOT, SEPOLIA_TEST_ROOT.to_ascii_lowercase());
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
    // The basis: mainnet's registry from the release root's first
    // transaction, the root, and the
    // lower head less the margin.
    assert_eq!(
        fake.basis.borrow().as_deref(),
        Some(
            format!(
                "{{\"chains\":[{{\"chainId\":1,\"fromBlock\":26688841,\"registries\":[\"0x36ea8a857a5fe813429d4d9947000c644a88809a\"],\"senders\":[\"{ROOT}\"],\"toBlock\":{}}}]}}",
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
        trusting(ROOT, &[ROOT], SEPOLIA),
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
    assert!(matches!(read(&fake, &q), Lookup::ChainUnread(w) if w.contains("UNPROVEN")));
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
fn the_chain_not_read_is_said_apart_and_names_no_node() {
    let w = world("rec-chain");
    let (recs, _) = release_recs();
    let rpc = vec![
        "https://a.example/secret".to_string(),
        "https://b.example/secret".into(),
    ];
    let q = query(&w, Network::Base, None, &rpc);
    let mut fake = Fake::new(recs.clone());
    fake.heads = vec![Err("could not connect".into())];
    let Lookup::ChainUnread(why) = read(&fake, &q) else {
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
    let Lookup::ChainUnread(why) = read(&fake, &q) else {
        panic!()
    };
    assert!(
        why.contains("exit 4, E_ENDPOINTS_DISAGREE DISAGREE"),
        "{why}"
    );
    assert!(!why.contains("secret"), "{why}");
    let mut fake = Fake::new(recs.clone());
    fake.scan = (0, r#"{"ok":true,"singleSource":true}"#.into());
    assert!(matches!(read(&fake, &q), Lookup::ChainUnread(w) if w.contains("only one node")));
    // A head before the first block to read.
    let mut fake = Fake::new(recs);
    fake.heads = vec![Ok(100)];
    assert!(matches!(read(&fake, &q), Lookup::ChainUnread(_)));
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
    let got = read(&fake, &q);
    // It names the last block read: an anchor of the last minutes is not
    // counted yet (heads 30000000 and 30000010, less HEAD_MARGIN).
    assert!(
        matches!(&got, Lookup::NotRecorded(w) if w.contains("not anchored")
            && w.contains("up to block 29999936")
            && w.contains("once 64 blocks have passed it")),
        "{got:?}"
    );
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
        "format = \"sulam.release/1\"\nversion = \"{VER}\"\n[build]\nrustc = \"1.90\"\n\n[[file]]\nname = \"a\"\nkind = \"sulam-node\"\nsha256 = \"{}\"\n\n[[chain]]\nname = \"Base\"\n\n[pins.eravon]\nversion = \"0.1.5\"\nx86_64 = {{ url = \"https://x\", sha256 = \"{}\" }}\n",
        "A".repeat(64),
        "c".repeat(64)
    );
    let r = parse_manifest(m.as_bytes(), VER).unwrap();
    // Only [[file]] tables are files.
    assert_eq!(
        r.files,
        [FileHash {
            name: "a".into(),
            sha256: "a".repeat(64)
        }]
    );
    assert!(r.has(&"a".repeat(64)) && !r.has(&"c".repeat(64)));
    let bad_sha = m.replace(&"A".repeat(64), "xyz");
    assert!(
        parse_manifest(bad_sha.as_bytes(), VER)
            .unwrap_err()
            .contains("64 hex")
    );
    let other_format = m.replace("sulam.release/1", "sulam.release/2");
    assert!(
        parse_manifest(other_format.as_bytes(), VER)
            .unwrap_err()
            .contains("format")
    );
    assert!(parse_manifest(b"format = \"sulam.release/1\"\nversion = \"1.2.0\"\n", VER).is_err());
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
    let keys = [root.as_str()];
    let got = read_with(
        &env,
        &q,
        Trust {
            root: &root,
            keys: &keys,
            chain: MAINNET,
        },
    );
    assert!(
        matches!(&got, Lookup::Refused(w) if w.contains("GAPS")),
        "{got:?}"
    );
    // Under another root, zikaron's audit holds no entry: refused too.
    let other = format!("0x{}", "11".repeat(20));
    let keys = [other.as_str()];
    let got = read_with(
        &env,
        &q,
        Trust {
            root: &other,
            keys: &keys,
            chain: MAINNET,
        },
    );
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

#[test]
fn anchors_count_from_pinned_keys_only() {
    const KEY2: &str = "0x00000000000000000000000000000000000000cc";
    const STRANGER: &str = "0x00000000000000000000000000000000000000dd";
    let w = world("rec-keys");
    let q = query(&w, Network::Base, None, &[]);
    // The manifest was anchored by a second key of the root, after a key
    // change.
    let (mut recs, _) = release_recs();
    recs[1].by = KEY2.into();
    // Pinned: the basis scans both keys, in byte order, and it counts.
    let fake = Fake::new(recs.clone());
    let got = read_with(&fake, &q, trusting(ROOT, &[KEY2, ROOT], MAINNET));
    assert!(matches!(got, Lookup::Recorded(_)), "{got:?}");
    assert!(
        fake.basis
            .borrow()
            .as_ref()
            .unwrap()
            .contains(&format!("\"senders\":[\"{ROOT}\",\"{KEY2}\"]"))
    );
    // The audit still names the root.
    assert_eq!(flag(&fake.calls.borrow()[1], "--root"), Some(ROOT));
    // Not pinned: its anchor is not read, so the manifest is not anchored.
    let fake = Fake::new(recs.clone());
    let got = read_with(&fake, &q, trusting(ROOT, &[ROOT], MAINNET));
    assert!(
        matches!(&got, Lookup::NotRecorded(w) if w.contains("not anchored")),
        "{got:?}"
    );
    // Anchored by a key that is no key of the root: never counted.
    recs[1].by = STRANGER.into();
    let fake = Fake::new(recs);
    let got = read_with(&fake, &q, trusting(ROOT, &[KEY2, ROOT], MAINNET));
    assert!(matches!(got, Lookup::NotRecorded(_)), "{got:?}");
    // The root key is scanned even if a list leaves it out; repeats go.
    let (recs, _) = release_recs();
    let fake = Fake::new(recs);
    const UPPER: &str = "0x00000000000000000000000000000000000000AA";
    read_with(&fake, &q, trusting(ROOT, &[KEY2, UPPER], MAINNET));
    assert!(
        fake.basis
            .borrow()
            .as_ref()
            .unwrap()
            .contains(&format!("\"senders\":[\"{ROOT}\",\"{KEY2}\"]"))
    );
}

/// The manifest release/manifest writes (`sulam_release::manifest`, built
/// in-process from a release folder made as its own tests make one) is
/// read by this reader: its version, the pins file and every program.
#[test]
fn the_release_tools_manifest_is_read() {
    use sulam_release::{Inputs, assets, hex_to_bin, manifest};
    const V: &str = "0.9.0";
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let t = TestDir::new("rec-a1");
    let dir = t.0.join("assets");
    fs::create_dir_all(&dir).unwrap();
    let mut want = Vec::new();
    for a in assets(V, &["x86_64", "aarch64"]) {
        let bytes: Vec<u8> = match a.kind {
            "split-runtime" => hex_to_bin(
                &fs::read_to_string(repo.join("server/installer/assets/sulam-split.runtime.hex"))
                    .unwrap(),
            )
            .unwrap(),
            "split-initcode" => hex_to_bin(
                &fs::read_to_string(repo.join("server/installer/assets/sulam-split.initcode.hex"))
                    .unwrap(),
            )
            .unwrap(),
            "release-pins" => crate::download::RELEASE_PINS.as_bytes().to_vec(),
            "defaults" => fs::read(repo.join("release/defaults.toml")).unwrap(),
            "changeable" => fs::read(repo.join("release/changeable.toml")).unwrap(),
            _ => format!("program {} for {:?}", a.kind, a.arch).into_bytes(),
        };
        want.push((a.clone(), crate::download::sha256(&bytes)));
        fs::write(dir.join(&a.name), bytes).unwrap();
    }
    let text = manifest(&Inputs {
        version: V.into(),
        commit: "0123456789abcdef0123456789abcdef01234567".into(),
        assets: dir,
        repo,
        rustc: "rustc 1.97.1".into(),
        cargo: "cargo 1.97.1".into(),
        forge: "forge Version: 1.8.6-dev".into(),
        unavailable: vec![],
    })
    .unwrap();
    let r = parse_manifest(text.as_bytes(), V).unwrap();
    assert_eq!(r.version, V);
    let pins = crate::download::Pins::parse(crate::download::RELEASE_PINS).unwrap();
    assert_eq!(r.pins_sha256(), Some(pins.file_sha256()));
    for program in ["sulam", "sulam-control", "sulam-node"] {
        for arch in ["x86_64", "aarch64"] {
            let (_, sha) = want
                .iter()
                .find(|(a, _)| a.name == format!("{program}-{V}-linux-{arch}"))
                .unwrap();
            assert!(r.lists(program, sha), "{program} {arch}");
            assert!(r.has(sha));
        }
    }
    // Every file the tool lists, and nothing else.
    assert_eq!(r.files.len(), want.len());
    for (a, sha) in &want {
        assert!(
            r.files.contains(&FileHash {
                name: a.name.clone(),
                sha256: sha.clone()
            }),
            "{}",
            a.name
        );
    }
    assert!(
        text.contains("[pins.zikaron]"),
        "the pins copied include zikaron"
    );
}

#[test]
fn sepolia_without_a_record_kit_reads_nothing_and_never_the_wiki() {
    // The wiki's kit is the mainnet root's ledger: Sepolia must not fetch
    // it, nor ask the nodes, nor run zikaron.
    let w = world("rec-sepolia-nokit");
    let z = ZikaronRecord { env: Panics };
    assert_eq!(
        z.read(&query(&w, Network::Sepolia, None, &[])),
        Lookup::NotRecorded(SEPOLIA_NO_KIT.into())
    );
    assert_eq!(
        SEPOLIA_NO_KIT,
        "no --record kit given for the Sepolia test root"
    );
    // Even with nodes of the operator's own.
    let rpc = vec!["https://a.example".to_string(), "https://b.example".into()];
    assert_eq!(
        z.read(&query(&w, Network::Sepolia, None, &rpc)),
        Lookup::NotRecorded(SEPOLIA_NO_KIT.into())
    );
    // A Fake that would answer with a foreign (mainnet) ledger is never
    // reached either.
    let (recs, _) = release_recs();
    let mut fake = Fake::new(recs);
    fake.root = ROOT.into();
    let got = read_with(
        &fake,
        &query(&w, Network::Sepolia, None, &[]),
        trust(Network::Sepolia),
    );
    assert_eq!(got, Lookup::NotRecorded(SEPOLIA_NO_KIT.into()));
    assert!(fake.fetches.borrow().is_empty() && fake.calls.borrow().is_empty());
    assert_eq!(*fake.asked.borrow(), 0);
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

/// A fake ledger of the Sepolia test root: every record anchored by it.
fn sepolia_fake(mut recs: Vec<Rec>) -> Fake {
    for r in &mut recs {
        r.by = SEPOLIA_TEST_ROOT.into();
    }
    let mut fake = Fake::new(recs);
    fake.root = SEPOLIA_TEST_ROOT.into();
    fake
}

#[test]
fn sepolia_with_a_record_kit_is_checked_against_the_test_root() {
    let w = world("rec-sepolia-kit");
    let kit = w.t.0.join("test.zkit");
    fs::write(&kit, b"kit").unwrap();
    let z = |fake: Fake| ZikaronRecord { env: fake };

    // Recorded by the test root: read on the Sepolia chain, from the kit.
    let (recs, pins) = release_recs();
    let r = z(sepolia_fake(recs));
    let got = r.read(&query(&w, Network::Sepolia, Some(&kit), &[]));
    let Lookup::Recorded(release) = got else {
        panic!("{got:?}")
    };
    assert_eq!(release.pins_sha256(), Some(pins.as_str()));
    assert!(r.env.fetches.borrow().is_empty());
    let calls = r.env.calls.borrow();
    assert_eq!(flag(&calls[1], "--root"), Some(SEPOLIA_TEST_ROOT));
    assert_eq!(flag(&calls[1], "--ledger"), kit.to_str());
    assert!(
        calls[0]
            .iter()
            .any(|a| a.starts_with("11155111=https://sepolia."))
    );
    let basis = r.env.basis.borrow().clone().unwrap();
    assert!(basis.contains("\"chainId\":11155111"), "{basis}");
    assert!(
        basis.contains(&format!("\"senders\":[\"{SEPOLIA_TEST_ROOT}\"]")),
        "{basis}"
    );
    drop(calls);

    // A kit of another root (the mainnet one, say): refused, as on mainnet.
    let (recs, _) = release_recs();
    let mut fake = Fake::new(recs);
    fake.root = ROOT.into();
    let got = z(fake).read(&query(&w, Network::Sepolia, Some(&kit), &[]));
    assert!(
        matches!(&got, Lookup::Refused(w) if w.contains("no entry of the Sulam release root")),
        "{got:?}"
    );

    // Anchored by a key that is not the test root's: not recorded.
    let (mut recs, _) = release_recs();
    let mut fake = sepolia_fake(vec![]);
    for r in &mut recs {
        r.by = ROOT.into();
    }
    fake.recs = recs;
    let got = z(fake).read(&query(&w, Network::Sepolia, Some(&kit), &[]));
    assert!(
        matches!(&got, Lookup::NotRecorded(w) if w.contains("not anchored")),
        "{got:?}"
    );

    // Withdrawn: reported, so the install refuses.
    let (mut recs, _) = release_recs();
    recs[1].deleted = Some(format!("0x{}", "ee".repeat(32)));
    let got = z(sepolia_fake(recs)).read(&query(&w, Network::Sepolia, Some(&kit), &[]));
    assert_eq!(got, Lookup::Withdrawn(None));

    // GAPS: refused at once; a given kit is not fetched again.
    let (recs, _) = release_recs();
    let fake = sepolia_fake(recs);
    *fake.labels.borrow_mut() = vec!["GAPS"];
    let r = z(fake);
    let got = r.read(&query(&w, Network::Sepolia, Some(&kit), &[]));
    assert!(
        matches!(&got, Lookup::Refused(w) if w.contains("GAPS")),
        "{got:?}"
    );
    assert!(r.env.fetches.borrow().is_empty());
    assert_eq!(fs::read_dir(&w.downloads).unwrap().count(), 0);
}

#[test]
fn the_audits_anchored_rows_are_read_in_zikarons_shape() {
    // A row of the Sepolia rehearsal's audit report (zikaron 0.2.4).
    let id = "0x255e79c54c3ec86a645f80ce7d9ef6c58b01fc50e888f5f591804d5712a4f657";
    let report: Value = serde_json::from_str(&format!(
        r#"{{"anchored":[{{"anchors":[{ANCHOR}],"entry_id":"{}"}}],"entries":13,"label":"COMPLETE","unanchored":[]}}"#,
        id.to_ascii_uppercase().replacen("0X", "0x", 1)
    ))
    .unwrap();
    assert_eq!(anchored_ids(&report), Some(vec![id.to_string()]));
    let none: Value = serde_json::from_str(r#"{"anchored":[]}"#).unwrap();
    assert_eq!(anchored_ids(&none), Some(vec![]));
    // Any other shape is not read as "none anchored".
    for other in [
        r#"{"anchored":13}"#,
        r#"{"anchored":["0x01"]}"#,
        r#"{"anchored":[{"anchors":[]}]}"#,
        r#"{"label":"COMPLETE"}"#,
    ] {
        let v: Value = serde_json::from_str(other).unwrap();
        assert_eq!(anchored_ids(&v), None, "{other}");
    }

    // Through the check: an audit whose `anchored` is a count stops it as
    // an audit not read, never as a release not anchored.
    let w = world("rec-shape");
    let q = query(&w, Network::Base, None, &[]);
    let (recs, _) = release_recs();
    let mut fake = Fake::new(recs);
    fake.audit_raw = Some(format!(
        r#"{{"anchored":2,"entries":5,"label":"COMPLETE","root":"{ROOT}","unanchored":[]}}"#
    ));
    let got = read(&fake, &q);
    assert!(
        matches!(&got, Lookup::NotRecorded(w) if w.contains("audit could not be read")),
        "{got:?}"
    );
    assert_eq!(fake.verbs(), ["scan", "audit"]);
}

#[test]
fn left_out_originals_do_not_stop_the_check() {
    // As the Sepolia rehearsal's kit: the programs were left out
    // (`kit-export --leave-out`), so kit-verify exits 3 with E_RECORDS and
    // their records say `original: "missing"`. The manifest is still read.
    let w = world("rec-left-out");
    let q = query(&w, Network::Base, None, &[]);
    let (mut recs, pins) = release_recs();
    let mut program = rec(3, &format!("sulam-node-{VER}-linux-x86_64"), b"program");
    program.file = None;
    recs.push(program);
    let fake = Fake::new(recs);
    assert!(fake.records_json().contains(r#""original":"missing""#));
    let Lookup::Recorded(release) = read(&fake, &q) else {
        panic!()
    };
    assert_eq!(release.pins_sha256(), Some(pins.as_str()));
}

/// The real zikaron and two real nodes, for a read-only check of a kit.
struct LiveNodes {
    bin: PathBuf,
    agent: ureq::Agent,
}

impl RecordEnv for LiveNodes {
    fn zikaron(&self, args: &[OsString], data: &Path) -> Result<(i32, Vec<u8>), String> {
        run_zikaron(&self.bin, args, data)
    }
    fn head(&self, url: &str) -> Result<u64, String> {
        node_head(&self.agent, url)
    }
    fn fetch(&self, _: &str, _: &Path) -> Result<(), String> {
        panic!("fetched")
    }
}

/// Opt-in, online and read-only: the whole check of a Sepolia rehearsal
/// kit against the chain, with the real zikaron 0.2.4 (`SULAM_ZIKARON_DIR`,
/// as above), the kit in `SULAM_SEPOLIA_KIT`, the version it records in
/// `SULAM_SEPOLIA_VERSION` and two nodes, comma separated, in
/// `SULAM_SEPOLIA_RPC`. Nothing is installed or sent.
#[test]
fn a_sepolia_rehearsal_kit_reads_as_recorded() {
    let (Some(kit), Some(version), Some(rpc)) = (
        std::env::var_os("SULAM_SEPOLIA_KIT"),
        std::env::var("SULAM_SEPOLIA_VERSION").ok(),
        std::env::var("SULAM_SEPOLIA_RPC").ok(),
    ) else {
        return;
    };
    let t = TestDir::new("rec-live");
    let bin = real_zikaron(&t.0).expect("SULAM_ZIKARON_DIR");
    let rpc: Vec<String> = rpc.split(',').map(str::to_string).collect();
    assert_eq!(rpc.len(), 2, "SULAM_SEPOLIA_RPC: two nodes");
    let downloads = t.0.join("downloads");
    fs::create_dir_all(&downloads).unwrap();
    let kit = PathBuf::from(kit);
    let q = Query {
        network: Network::Sepolia,
        version: &version,
        downloads: &downloads,
        record_file: Some(&kit),
        rpc_urls: &rpc,
    };
    let env = LiveNodes {
        bin,
        agent: crate::download::fetch::agent(),
    };
    let got = read_with(&env, &q, trust(Network::Sepolia));
    let Lookup::Recorded(release) = &got else {
        panic!("{got:?}")
    };
    assert_eq!(release.version, version);
    assert!(release.pins_sha256().is_some(), "{release:?}");
    eprintln!(
        "recorded: sulam-release-{version}.toml, {} files, newer {:?}",
        release.files.len(),
        release.newer
    );
}
