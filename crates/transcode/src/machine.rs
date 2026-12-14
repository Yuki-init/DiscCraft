//! M6.1054: what there is of the computer for the conversions: the processor's threads and the memory.
//!
//! `DISCCRAFT_THREADS` (a number) and `DISCCRAFT_MEMORY` (what is installed and what is free of it, in MB: `8192,4096`) say
//! other ones, to see on a larger computer what DiscCraft does on a smaller one.

use std::sync::{LazyLock, OnceLock};

/// Tells the memory in bytes: what is installed and what is free.
type Memory = fn() -> Option<(u64, u64)>;

static MEMORY: OnceLock<Memory> = OnceLock::new();

/// The processor's threads.
#[must_use]
pub fn threads() -> usize {
    static THREADS: LazyLock<usize> = LazyLock::new(|| {
        std::env::var("DISCCRAFT_THREADS")
            .ok()
            .and_then(|threads| threads.parse().ok())
            .filter(|threads| *threads > 0)
            .unwrap_or_else(|| {
                std::thread::available_parallelism().map_or(1, std::num::NonZero::get)
            })
    });
    *THREADS
}

/// Who tells the computer's memory, once for the program. The conversions at a time take no more than half of what is
/// installed and three quarters of what is free (M6.1050, M6.1054), if one alone does not.
pub fn set_memory(memory: Memory) {
    let _ = MEMORY.set(memory);
}

/// The memory installed and what is free of it now, bytes; `None`: not known.
fn memory() -> Option<(u64, u64)> {
    static SAID: LazyLock<Option<(u64, u64)>> = LazyLock::new(|| {
        let said = std::env::var("DISCCRAFT_MEMORY").ok()?;
        let (installed, free) = said.split_once(',')?;
        let bytes = |mega: &str| mega.trim().parse::<u64>().ok()?.checked_mul(1 << 20);
        Some((bytes(installed)?, bytes(free)?))
    });
    SAID.or_else(|| MEMORY.get().and_then(|memory| memory()))
        .filter(|(installed, _)| *installed > 0)
}

/// The memory installed, bytes; 0: not known.
pub(crate) fn installed_memory() -> u64 {
    static KNOWN: OnceLock<u64> = OnceLock::new();
    if let Some(installed) = KNOWN.get() {
        return *installed;
    }
    memory().map_or(0, |(installed, _)| *KNOWN.get_or_init(|| installed))
}

/// How much memory the conversions take at most, bytes, if one alone does not take more; 0: not known.
#[must_use]
pub fn memory_for_conversions() -> u64 {
    memory().map_or(0, share)
}

/// Of so much memory `installed`, of which so much is `free`: half of it, and a quarter of what is free is left.
fn share((installed, free): (u64, u64)) -> u64 {
    (installed / 2).min(free / 4 * 3).max(1)
}

#[cfg(test)]
mod tests {
    use super::share;

    #[test]
    fn the_conversions_take_half_of_the_memory_and_leave_a_quarter_of_what_is_free() {
        let giga = |giga: u64| giga << 30;
        assert_eq!(share((giga(128), giga(100))), giga(64));
        assert_eq!(share((giga(8), giga(7))), giga(4));
        assert_eq!(share((giga(8), giga(4))), giga(3));
        assert_eq!(share((giga(8), 0)), 1);
    }
}
