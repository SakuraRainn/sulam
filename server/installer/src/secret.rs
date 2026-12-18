//! Secrets the installer makes: the Eravon vault passcode and the seller
//! key's twelve recovery words (docs/design/installer.md, "Setup flow",
//! step 4), and the short-lived files that hand them to `eravon`.
//!
//! - Randomness comes from the kernel (`getrandom(2)`), which blocks until
//!   its pool is seeded.
//! - The passcode has Eravon's shape: eight ASCII letters or digits, not all
//!   the same character. Eravon also refuses all-digit runs and dates
//!   (../eravon/crates/eravon-vault/src/rules.rs, tests
//!   `the_shape_takes_eight_ascii_letters_or_digits_and_nothing_else`,
//!   `all_same_is_refused_for_any_passcode_and_first_after_shape`,
//!   `runs_and_dates_are_judged_only_for_all_digit_passcodes`); a passcode
//!   with at least one letter never meets those two rules.
//! - `seller-vault-init` does not make recovery words: it takes them in
//!   `--phrase` or `--phrase-file` ("generating and showing them is the
//!   desktop's first-run wizard", ../eravon/crates/eravon-cli/src/seller/vault.rs
//!   `vault_init`; CLI-SCHEMA.md §5 `<seat>-vault-init`). Eravon reads them as
//!   standard BIP-39 English words with their checksum
//!   (../eravon/crates/eravon-vault/src/words.rs, `fresh` makes 16 random
//!   bytes into words). So the installer makes them the same way: 128 random
//!   bits, a 4-bit SHA-256 checksum, 12 words from the BIP-39 English list
//!   (`seller/bip39-english.txt`, checked against its published SHA-256).
//! - A secret is handed to `eravon` only as a file (CLI-SCHEMA.md §1 rule 8:
//!   readable by its owner only), in a 0700 folder on `/run` (memory, not
//!   disk), owned by the user `eravon` runs as. The file is overwritten and
//!   deleted as soon as the command is done.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

/// The BIP-39 English word list, one word a line.
const WORDS_TXT: &str = include_str!("seller/bip39-english.txt");
/// SHA-256 of `WORDS_TXT` as published with BIP-39
/// (https://github.com/bitcoin/bips/blob/master/bip-0039/english.txt).
#[cfg(test)]
const WORDS_SHA256: &str = "2f5eed53a4727b4bf8880d8f3f199efc90e58503646d9ff8eff3a2ed3b24dbda";

/// Fills `buf` from the kernel's random source.
pub fn fill(buf: &mut [u8]) -> Result<(), String> {
    getrandom::fill(buf).map_err(|e| format!("the system random source failed: {e}"))
}

/// A uniform random number below `n` (rejection sampling, no modulo bias).
fn below(n: u8) -> Result<u8, String> {
    // The largest multiple of n not above 256: bytes at or above it are
    // thrown away, so every remainder is equally likely.
    let limit = 256 / u16::from(n) * u16::from(n);
    loop {
        let mut b = [0u8; 1];
        fill(&mut b)?;
        if u16::from(b[0]) < limit {
            return Ok(b[0] % n);
        }
    }
}

const ALNUM: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";

/// A new vault passcode: 8 letters or digits, at least one letter, not all
/// the same character.
pub fn passcode() -> Result<String, String> {
    loop {
        let mut p = String::with_capacity(8);
        for _ in 0..8 {
            p.push(ALNUM[usize::from(below(ALNUM.len() as u8)?)] as char);
        }
        if passcode_ok(&p) {
            return Ok(p);
        }
    }
}

/// Eravon's passcode rules, as far as a passcode with a letter meets them.
pub fn passcode_ok(p: &str) -> bool {
    p.len() == 8
        && p.bytes().all(|b| b.is_ascii_alphanumeric())
        && p.bytes().any(|b| b.is_ascii_alphabetic())
        && !p.bytes().all(|b| b == p.as_bytes()[0])
}

fn words() -> Vec<&'static str> {
    WORDS_TXT.lines().collect()
}

/// Twelve recovery words (BIP-39, English) for 16 bytes of entropy.
pub fn mnemonic_of(entropy: &[u8; 16]) -> Words {
    let list = words();
    let check = Sha256::digest(entropy)[0] >> 4;
    // 128 bits of entropy and 4 bits of checksum: 132 bits, 12 groups of 11.
    let mut bits = Vec::with_capacity(132);
    for byte in entropy {
        for i in (0..8).rev() {
            bits.push((byte >> i) & 1);
        }
    }
    for i in (0..4).rev() {
        bits.push((check >> i) & 1);
    }
    let picked = bits
        .chunks(11)
        .map(|c| list[c.iter().fold(0usize, |a, b| (a << 1) | usize::from(*b))])
        .collect();
    Words(picked)
}

/// Twelve fresh recovery words.
pub fn mnemonic() -> Result<Words, String> {
    let mut e = [0u8; 16];
    fill(&mut e)?;
    let w = mnemonic_of(&e);
    e.fill(0);
    Ok(w)
}

/// Recovery words. Never printed by `Debug`, never serialized.
pub struct Words(Vec<&'static str>);

impl Words {
    pub fn list(&self) -> &[&'static str] {
        &self.0
    }

    /// The words as `--phrase-file` takes them: separated by spaces.
    pub fn phrase(&self) -> String {
        self.0.join(" ")
    }
}

impl std::fmt::Debug for Words {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Words(…)")
    }
}

/// Recovery words as `eravon` answered them (`phrase`, words separated by
/// spaces). Never printed by `Debug`, never serialized; zeroed when
/// dropped.
pub struct Phrase(String);

impl Phrase {
    pub fn new(words: String) -> Phrase {
        Phrase(words)
    }

    pub fn list(&self) -> Vec<&str> {
        self.0.split_whitespace().collect()
    }
}

impl std::fmt::Debug for Phrase {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phrase(…)")
    }
}

impl Drop for Phrase {
    fn drop(&mut self) {
        let mut b = std::mem::take(&mut self.0).into_bytes();
        b.fill(0);
        std::hint::black_box(&b);
    }
}

/// A 0700 folder for secret files, owned by the user `eravon` runs as.
/// Its files are overwritten and deleted when it is dropped.
pub struct SecretDir {
    dir: PathBuf,
    owner: Option<(u32, u32)>,
}

impl SecretDir {
    /// Makes `dir` (0700) and gives it to `owner` (uid, gid). A leftover
    /// from an earlier run is emptied first.
    pub fn new(dir: PathBuf, owner: Option<(u32, u32)>) -> Result<SecretDir, String> {
        if dir.exists() {
            wipe_dir(&dir);
        }
        fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", dir.display()))?;
        if let Some((u, g)) = owner {
            std::os::unix::fs::chown(&dir, Some(u), Some(g))
                .map_err(|e| format!("chown {}: {e}", dir.display()))?;
        }
        Ok(SecretDir { dir, owner })
    }

    /// Writes `secret` to `<dir>/<name>`, 0600, owned by the folder's owner.
    pub fn write(&self, name: &str, secret: &str) -> Result<SecretFile, String> {
        let path = self.dir.join(name);
        let _ = fs::remove_file(&path);
        let mut f = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        f.set_permissions(fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("{}: {e}", path.display()))?;
        if let Some((u, g)) = self.owner {
            std::os::unix::fs::chown(&path, Some(u), Some(g))
                .map_err(|e| format!("chown {}: {e}", path.display()))?;
        }
        f.write_all(secret.as_bytes())
            .map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(SecretFile(path))
    }

    /// A fresh, empty 0700 folder `<dir>/<name>`, owned by the folder's
    /// owner, for one `eravon` run on a data root of its own. A leftover of
    /// the same name is removed first. Removed, with all it holds, when
    /// dropped.
    pub fn scratch(&self, name: &str) -> Result<ScratchDir, String> {
        let path = self.dir.join(name);
        if fs::symlink_metadata(&path).is_ok() {
            remove_tree(&path);
        }
        fs::DirBuilder::new()
            .mode(0o700)
            .create(&path)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let dir = ScratchDir(path);
        fs::set_permissions(&dir.0, fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("{}: {e}", dir.0.display()))?;
        if let Some((u, g)) = self.owner {
            std::os::unix::fs::chown(&dir.0, Some(u), Some(g))
                .map_err(|e| format!("chown {}: {e}", dir.0.display()))?;
        }
        Ok(dir)
    }
}

impl Drop for SecretDir {
    fn drop(&mut self) {
        wipe_dir(&self.dir);
    }
}

/// A scratch folder made by [`SecretDir::scratch`]; removed with all it
/// holds when dropped.
pub struct ScratchDir(PathBuf);

impl ScratchDir {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ScratchDir {
    fn drop(&mut self) {
        remove_tree(&self.0);
    }
}

/// Removes a folder and all it holds; files are overwritten first.
fn remove_tree(dir: &Path) {
    wipe_dir(dir);
    let _ = fs::remove_dir_all(dir);
}

/// A secret file; overwritten and deleted when dropped.
pub struct SecretFile(PathBuf);

impl SecretFile {
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for SecretFile {
    fn drop(&mut self) {
        wipe(&self.0);
    }
}

/// Overwrites the file at `path` with zeros and deletes it; nothing when
/// it is not there.
pub fn wipe(path: &Path) {
    if let Ok(meta) = fs::metadata(path) {
        // A length that does not fit in memory is not written over; the
        // file is still deleted.
        if let Ok(len) = usize::try_from(meta.len())
            && let Ok(mut f) = OpenOptions::new().write(true).open(path)
        {
            let _ = f.write_all(&vec![0u8; len]);
            let _ = f.sync_all();
        }
        let _ = fs::remove_file(path);
    }
}

fn wipe_dir(dir: &Path) {
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            match e.file_type() {
                Ok(t) if t.is_dir() => remove_tree(&e.path()),
                Ok(t) if t.is_symlink() => {
                    let _ = fs::remove_file(e.path());
                }
                _ => wipe(&e.path()),
            }
        }
    }
    let _ = fs::remove_dir(dir);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsutil::{TestDir, mode_of};

    #[test]
    fn the_word_list_is_bip39_english() {
        assert_eq!(hex(&Sha256::digest(WORDS_TXT.as_bytes())), WORDS_SHA256);
        assert_eq!(words().len(), 2048);
    }

    fn hex(b: &[u8]) -> String {
        b.iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn known_vectors() {
        // BIP-39 test vectors (Trezor's vectors.json, English).
        assert_eq!(
            mnemonic_of(&[0; 16]).phrase(),
            "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about"
        );
        assert_eq!(
            mnemonic_of(&[0x7f; 16]).phrase(),
            "legal winner thank year wave sausage worth useful legal winner thank yellow"
        );
        assert_eq!(
            mnemonic_of(&[0x80; 16]).phrase(),
            "letter advice cage absurd amount doctor acoustic avoid letter advice cage above"
        );
        assert_eq!(
            mnemonic_of(&[0xff; 16]).phrase(),
            "zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo zoo wrong"
        );
    }

    #[test]
    fn fresh_words_differ_and_debug_hides_them() {
        let a = mnemonic().unwrap();
        let b = mnemonic().unwrap();
        assert_eq!(a.list().len(), 12);
        assert_ne!(a.phrase(), b.phrase());
        assert_eq!(format!("{a:?}"), "Words(…)");
    }

    #[test]
    fn a_phrase_lists_its_words_and_debug_hides_them() {
        let p = Phrase::new("legal winner thank year".into());
        assert_eq!(p.list(), ["legal", "winner", "thank", "year"]);
        assert_eq!(format!("{p:?}"), "Phrase(…)");
    }

    #[test]
    fn passcodes_have_eravons_shape() {
        for _ in 0..200 {
            let p = passcode().unwrap();
            assert!(passcode_ok(&p), "{p}");
        }
        assert!(!passcode_ok("12345678"));
        assert!(!passcode_ok("aaaaaaaa"));
        assert!(!passcode_ok("abc"));
        assert!(!passcode_ok("abcd efg"));
        assert!(passcode_ok("Ab3dE7gH"));
    }

    #[test]
    fn below_is_in_range() {
        for _ in 0..500 {
            assert!(below(62).unwrap() < 62);
        }
    }

    #[test]
    fn secret_files_are_private_and_gone_after_use() {
        let t = TestDir::new("secret");
        let dir = t.0.join("run/sulam-install");
        let d = SecretDir::new(dir.clone(), None).unwrap();
        assert_eq!(mode_of(&dir).unwrap(), 0o700);
        let f = d.write("pass", "Ab3dE7gH").unwrap();
        assert_eq!(mode_of(f.path()).unwrap(), 0o600);
        assert_eq!(fs::read_to_string(f.path()).unwrap(), "Ab3dE7gH");
        let p = f.path().to_path_buf();
        drop(f);
        assert!(!p.exists());
        let _g = d.write("phrase", "words").unwrap();
        drop(d);
        assert!(!dir.exists());
    }

    #[test]
    fn a_scratch_folder_is_fresh_private_and_gone_after_use() {
        let t = TestDir::new("secret-scratch");
        let dir = t.0.join("run/sulam-install");
        let d = SecretDir::new(dir.clone(), None).unwrap();
        // A leftover of the same name is removed first.
        fs::create_dir_all(dir.join("root/old")).unwrap();
        fs::write(dir.join("root/old/f"), "x").unwrap();
        let s = d.scratch("root").unwrap();
        assert_eq!(s.path(), dir.join("root"));
        assert_eq!(mode_of(s.path()).unwrap(), 0o700);
        assert_eq!(fs::read_dir(s.path()).unwrap().count(), 0);
        // What a run leaves in it goes with it.
        fs::create_dir_all(s.path().join("a/b")).unwrap();
        fs::write(s.path().join("a/b/c"), "y").unwrap();
        drop(s);
        assert!(!dir.join("root").exists());
        // A scratch folder still there when the step's folder goes, goes too.
        let s = d.scratch("root").unwrap();
        fs::create_dir_all(s.path().join("a")).unwrap();
        std::mem::forget(s);
        drop(d);
        assert!(!dir.exists());
    }
}
