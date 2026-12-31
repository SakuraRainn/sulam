//! The command that continues an install, as this operator can type it.
//!
//! The messages say `sulam install --resume`. That works once `sulam` is
//! installed as a command, as the wiki does it. Run from another folder,
//! `sudo sulam` is "command not found".

use std::path::Path;

use crate::download::RecordOpts;

/// Folders on both root's PATH and sudo's usual `secure_path`.
const ON_PATH: [&str; 6] = [
    "/usr/local/sbin",
    "/usr/local/bin",
    "/usr/sbin",
    "/usr/bin",
    "/sbin",
    "/bin",
];

/// This program as sudo finds it: `sulam`, or its whole path.
pub fn program() -> String {
    // The tests' own program is not `sulam`.
    if cfg!(test) {
        return "sulam".into();
    }
    std::env::current_exe().map_or_else(|_| "sulam".into(), |exe| named(&exe))
}

fn named(exe: &Path) -> String {
    let on_path = exe
        .parent()
        .is_some_and(|dir| ON_PATH.iter().any(|p| dir == Path::new(p)));
    if on_path && exe.file_name().is_some_and(|n| n == "sulam") {
        "sulam".into()
    } else {
        quoted(exe)
    }
}

/// `path` as one word for the shell.
fn quoted(path: &Path) -> String {
    let s = path.display().to_string();
    if s.chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-+".contains(c))
    {
        s
    } else {
        format!("'{}'", s.replace('\'', r"'\''"))
    }
}

/// The whole command. The options `--resume` does not remember are given
/// again. `config` is a settings file not recorded yet. A join token is a
/// secret and never one of them.
pub fn resume(
    program: &str,
    config: Option<&Path>,
    binaries: Option<&Path>,
    record: &RecordOpts,
) -> String {
    let mut c = format!("sudo {program} install --resume");
    if let Some(file) = config {
        c.push_str(&format!(" --config {}", quoted(file)));
    }
    if let Some(dir) = binaries {
        c.push_str(&format!(" --binaries {}", quoted(dir)));
    }
    if let Some(file) = &record.file {
        c.push_str(&format!(" --record {}", quoted(file)));
    }
    if record.skip {
        c.push_str(" --no-record-check");
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sulam_is_named_by_its_path_unless_sudo_finds_it() {
        assert_eq!(named(Path::new("/usr/local/bin/sulam")), "sulam");
        assert_eq!(named(Path::new("/home/a/b/sulam")), "/home/a/b/sulam");
        assert_eq!(
            named(Path::new("/usr/local/bin/sulam-0.0.4")),
            "/usr/local/bin/sulam-0.0.4"
        );
        assert_eq!(named(Path::new("/home/a b/it's")), r"'/home/a b/it'\''s'");
    }

    #[test]
    fn the_command_repeats_what_resume_does_not_remember() {
        let none = RecordOpts::default();
        assert_eq!(
            resume("sulam", None, None, &none),
            "sudo sulam install --resume"
        );
        assert_eq!(
            resume("sulam", Some(Path::new("/root/my shop.toml")), None, &none),
            "sudo sulam install --resume --config '/root/my shop.toml'"
        );
        let record = RecordOpts {
            file: Some("/root/r.zkit".into()),
            skip: true,
        };
        assert_eq!(
            resume("/b/sulam", None, Some(Path::new("/b")), &record),
            "sudo /b/sulam install --resume --binaries /b --record /root/r.zkit \
             --no-record-check"
        );
    }
}
