//! How much memory the computer has (Encore's Preferences ▸ Memory shows "Installed RAM").
//!
//! Windows: `GlobalMemoryStatusEx` (kernel32; the `MEMORYSTATUSEX` structure of the Windows API documentation).
//! Linux: `MemTotal` and `MemAvailable` of `/proc/meminfo`. macOS: `sysctl -n hw.memsize` and what `vm_stat` tells, asked of the
//! system's own tools so that no foreign function is called there.

/// The physical memory installed, in bytes; `None` when the system does not tell.
#[must_use]
pub fn installed_memory_bytes() -> Option<u64> {
    let (total, _) = imp::memory()?;
    (total > 0).then_some(total)
}

/// M6.1054: the physical memory installed and what is free of it now, in bytes; `None` when the system does not tell.
fn memory() -> Option<(u64, u64)> {
    imp::memory()
}

/// M6.1050, M6.1054: lets the conversions ask how much memory there is: those at a time are to leave enough of it, also of what
/// is free when they begin. So are the pictures decoded ahead for them (M6.1053).
pub fn bound_transcodes_by_memory() {
    disccraft_transcode::set_memory(memory);
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    /// `MEMORYSTATUSEX`: the sizes are in bytes.
    #[repr(C)]
    struct MemoryStatusEx {
        length: u32,
        memory_load: u32,
        total_phys: u64,
        avail_phys: u64,
        total_page_file: u64,
        avail_page_file: u64,
        total_virtual: u64,
        avail_virtual: u64,
        avail_extended_virtual: u64,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalMemoryStatusEx(buffer: *mut MemoryStatusEx) -> i32;
    }

    pub(super) fn memory() -> Option<(u64, u64)> {
        let mut status = MemoryStatusEx {
            length: u32::try_from(std::mem::size_of::<MemoryStatusEx>()).ok()?,
            memory_load: 0,
            total_phys: 0,
            avail_phys: 0,
            total_page_file: 0,
            avail_page_file: 0,
            total_virtual: 0,
            avail_virtual: 0,
            avail_extended_virtual: 0,
        };
        // SAFETY: `status` is a valid, writable `MEMORYSTATUSEX` whose `dwLength` is its size, as the function
        // requires; the function writes only inside it and keeps no pointer to it.
        let ok = unsafe { GlobalMemoryStatusEx(&raw mut status) };
        (ok != 0).then_some((status.total_phys, status.avail_phys))
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub(super) fn memory() -> Option<(u64, u64)> {
        let text = std::fs::read_to_string("/proc/meminfo").ok()?;
        let of = |name: &str| {
            let line = text.lines().find(|line| line.starts_with(name))?;
            let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
            kib.checked_mul(1024)
        };
        let total = of("MemTotal:")?;
        // (Not told by kernels before 3.14.)
        Some((total, of("MemAvailable:").unwrap_or(total)))
    }
}

#[cfg(target_os = "macos")]
mod imp {
    fn said(tool: &str, arguments: &[&str]) -> Option<String> {
        let output = std::process::Command::new(tool).args(arguments).output();
        Some(String::from_utf8_lossy(&output.ok()?.stdout).into_owned())
    }

    pub(super) fn memory() -> Option<(u64, u64)> {
        let total = said("/usr/sbin/sysctl", &["-n", "hw.memsize"])?;
        let total = total.trim().parse().ok()?;
        let free = said("/usr/bin/vm_stat", &[]).and_then(|text| super::free_of_vm_stat(&text));
        Some((total, free.unwrap_or(total)))
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
mod imp {
    pub(super) fn memory() -> Option<(u64, u64)> {
        None
    }
}

/// What macOS's `vm_stat` says is free, bytes: the pages that nothing is in, and those whose contents can go at once.
#[cfg(any(target_os = "macos", test))]
fn free_of_vm_stat(text: &str) -> Option<u64> {
    // "Mach Virtual Memory Statistics: (page size of 16384 bytes)", "Pages free:                               12345."
    let page = text.split("page size of ").nth(1)?;
    let page: u64 = page.split_whitespace().next()?.parse().ok()?;
    let of = |name: &str| {
        let line = text.lines().find_map(|line| line.strip_prefix(name))?;
        line.trim().trim_end_matches('.').parse::<u64>().ok()
    };
    let pages = of("Pages free:")?
        .saturating_add(of("Pages inactive:").unwrap_or(0))
        .saturating_add(of("Pages speculative:").unwrap_or(0));
    pages.checked_mul(page)
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_computer_tells_its_memory() {
        // Every machine the tests run on has between 256 MiB and 64 TiB.
        let bytes = super::installed_memory_bytes();
        assert!(
            bytes.is_some_and(|bytes| (1 << 28..1 << 46).contains(&bytes)),
            "{bytes:?}"
        );
        let memory = super::memory();
        assert!(
            memory.is_some_and(
                |(installed, free)| Some(installed) == bytes && (1..=installed).contains(&free)
            ),
            "{memory:?}"
        );
    }

    /// As macOS's `vm_stat` says it, with numbers of our own.
    #[test]
    fn what_is_free_on_macos_is_read() {
        let text = "Mach Virtual Memory Statistics: (page size of 16384 bytes)\n\
                    Pages free:                               1000.\n\
                    Pages active:                           200000.\n\
                    Pages inactive:                           3000.\n\
                    Pages speculative:                         500.\n\
                    Pages throttled:                             0.\n\
                    Pages wired down:                        70000.\n\
                    Pages purgeable:                            24.\n";
        assert_eq!(super::free_of_vm_stat(text), Some(4500 * 16384));
        assert_eq!(super::free_of_vm_stat("nothing"), None);
    }
}
