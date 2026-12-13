//! Memory and disk.
//!
//! The minimums are provisional: nothing has been measured yet, so a server
//! below them gets a warning, not a failure.

use super::{Check, Status};

/// Memory below which preflight warns, in MiB.
const MIN_MEMORY_MIB: u64 = 512;
/// Free space under `/var` below which preflight warns, in MiB.
const MIN_DISK_FREE_MIB: u64 = 2048;

/// `meminfo` is the contents of `/proc/meminfo`.
pub fn check_memory(meminfo: &str) -> Check {
    let name = "Memory";
    let kib = |key: &str| {
        meminfo
            .lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix(':'))
            .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
    };
    let Some(total) = kib("MemTotal") else {
        return Check::new(name, Status::Warn, "cannot read /proc/meminfo");
    };
    let total = total / 1024;
    let free = kib("MemAvailable")
        .map(|k| format!(", {} MiB available", k / 1024))
        .unwrap_or_default();
    if total < MIN_MEMORY_MIB {
        Check::new(
            name,
            Status::Warn,
            format!("{total} MiB{free}; Sulam may need {MIN_MEMORY_MIB} MiB or more"),
        )
    } else {
        Check::new(name, Status::Ok, format!("{total} MiB{free}"))
    }
}

/// `df` is the output of `df -Pk /var` (POSIX format: a header, then one line
/// with filesystem, size, used, available, capacity, mount point).
pub fn check_disk(df: &str) -> Check {
    let name = "Disk";
    let avail = df
        .lines()
        .nth(1)
        .and_then(|l| l.split_whitespace().nth(3)?.parse::<u64>().ok());
    match avail.map(|k| k / 1024) {
        None => Check::new(
            name,
            Status::Warn,
            "cannot read the free space under /var (df)",
        ),
        Some(mib) if mib < MIN_DISK_FREE_MIB => Check::new(
            name,
            Status::Warn,
            format!("{mib} MiB free under /var; Sulam may need {MIN_DISK_FREE_MIB} MiB or more"),
        ),
        Some(mib) => Check::new(
            name,
            Status::Ok,
            format!("{} GiB free under /var", mib / 1024),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory() {
        // Oracle Cloud's smallest AMD shape.
        let c = check_memory(
            "MemTotal:         977100 kB\nMemFree:  141000 kB\nMemAvailable:     537232 kB\n",
        );
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "954 MiB, 524 MiB available")
        );
        let c = check_memory("MemTotal:  400000 kB\n");
        assert_eq!(c.status, Status::Warn);
        assert!(
            c.detail.starts_with("390 MiB; Sulam may need 512 MiB"),
            "{}",
            c.detail
        );
        assert_eq!(check_memory("").status, Status::Warn);
    }

    #[test]
    fn disk() {
        let df = "Filesystem     1024-blocks    Used Available Capacity Mounted on\n\
                  /dev/sda1         46212176 6147848  40047944      14% /\n";
        let c = check_disk(df);
        assert_eq!(
            (c.status, c.detail.as_str()),
            (Status::Ok, "38 GiB free under /var")
        );
        let small = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/vda1 5000000 4000000 1000000 80% /\n";
        let c = check_disk(small);
        assert_eq!(c.status, Status::Warn);
        assert!(c.detail.starts_with("976 MiB free"), "{}", c.detail);
        assert_eq!(check_disk("").status, Status::Warn);
    }
}
