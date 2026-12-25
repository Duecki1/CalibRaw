//! Linux, Android: `/proc/meminfo` and sysfs CPU topology.

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn total_memory_bytes() -> Option<u64> {
    meminfo_bytes("MemTotal:")
}

#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn available_memory_bytes() -> Option<u64> {
    meminfo_bytes("MemAvailable:")
}

/// Counts distinct physical CPU cores from Linux sysfs topology
/// (`/sys/devices/system/cpu/cpu*/topology/{physical_package_id,core_id}`),
/// excluding SMT hyperthread siblings. Returns `None` if sysfs is absent or
/// reports no topology entries.
#[cfg(any(target_os = "linux", target_os = "android"))]
pub(super) fn physical_core_count() -> Option<usize> {
    use std::collections::BTreeSet;
    use std::path::Path;

    let mut cores = BTreeSet::new();
    for cpu in 0usize.. {
        let dir = format!("/sys/devices/system/cpu/cpu{cpu}");
        if !Path::new(&dir).is_dir() {
            break;
        }
        // Skip offline CPUs when an `online` file is present (cpu0 may omit it).
        if let Ok(online) = std::fs::read_to_string(format!("{dir}/online")) {
            if online.trim() == "0" {
                continue;
            }
        }
        let Ok(pkg_str) = std::fs::read_to_string(format!("{dir}/topology/physical_package_id"))
        else {
            continue;
        };
        let Ok(core_str) = std::fs::read_to_string(format!("{dir}/topology/core_id")) else {
            continue;
        };
        if let (Ok(pkg), Ok(core)) = (
            pkg_str.trim().parse::<i32>(),
            core_str.trim().parse::<i32>(),
        ) {
            cores.insert((pkg, core));
        }
    }
    (!cores.is_empty()).then_some(cores.len())
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn meminfo_bytes(field: &str) -> Option<u64> {
    let meminfo = std::fs::read_to_string("/proc/meminfo").ok()?;
    parse_meminfo_bytes(&meminfo, field)
}

/// The value of `field` in `/proc/meminfo`, in bytes (`MemTotal:  7812345 kB`).
fn parse_meminfo_bytes(meminfo: &str, field: &str) -> Option<u64> {
    let mut fields = meminfo
        .lines()
        .find_map(|line| line.strip_prefix(field))?
        .split_whitespace();
    let value = fields.next()?.parse::<u64>().ok()?;
    match fields.next() {
        Some("kB") => value.checked_mul(1024),
        _ => None,
    }
}
