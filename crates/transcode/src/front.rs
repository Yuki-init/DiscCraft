//! M6.1054: the threads of what is shown in the window while conversions use the whole processor.
//!
//! The decoder shares its work over the pool of the thread that asks: for the player that was the program's one shared pool,
//! which the MPEG-2 encoder's slices fill, so a picture waited behind them; and every thread of a program that gives way to
//! others ([`set_raise`]) waits behind those as well. What is shown now has a few threads of its own, which the system
//! serves first.
//!
//! Each picture that is made at the same time as another has them to itself: a thread that waits for a part of its work takes
//! up any other work of its pool meanwhile, and that may be the next picture of the same file, whose decoder it holds itself
//! (as in M6.869 and M6.1106).

use std::sync::{Mutex, OnceLock, PoisonError};

use rayon::{ThreadPool, ThreadPoolBuilder};

static RAISE: OnceLock<fn()> = OnceLock::new();

/// Sets what lets the system serve the calling thread before the program's others (the platform's; without one the threads
/// stay as they are). To be set before the first [`in_front`].
pub fn set_raise(raise: fn()) {
    let _ = RAISE.set(raise);
}

/// Has the system serve the calling thread before the program's others, where it can: for a thread that shows or plays.
pub fn raise() {
    if let Some(raise) = RAISE.get() {
        raise();
    }
}

/// The threads that no picture is made on now.
static FREE: Mutex<Vec<ThreadPool>> = Mutex::new(Vec::new());
/// The most of them that are kept: for what plays, and what is loaded to be shown beside it.
const KEPT: usize = 2;

fn free() -> std::sync::MutexGuard<'static, Vec<ThreadPool>> {
    FREE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn threads() -> Option<ThreadPool> {
    ThreadPoolBuilder::new()
        .num_threads((crate::machine::threads() / 4).clamp(2, 8))
        .thread_name(|index| format!("disccraft-shown-{index}"))
        .start_handler(|_| raise())
        .build()
        .ok()
}

/// Runs `work`, the decoding of a picture that is waited for in the window, on the threads for that: a quarter of the
/// processor's, two to eight. Where they cannot be started it runs on the calling thread and the shared ones.
pub fn in_front<R: Send>(work: impl FnOnce() -> R + Send) -> R {
    let spare = free().pop();
    let Some(pool) = spare.or_else(threads) else {
        return work();
    };
    let made = pool.install(work);
    let mut free = free();
    if free.len() < KEPT {
        free.push(pool);
    }
    made
}

#[cfg(test)]
mod tests {
    use super::{KEPT, free, in_front, set_raise};
    use std::cell::Cell;
    use std::sync::{Mutex, PoisonError};
    use std::time::Duration;

    std::thread_local! {
        static RAISED: Cell<bool> = const { Cell::new(false) };
    }

    /// What is shown is decoded on the raised threads, also the work the decoder shares out, and not on the pool that the
    /// conversions fill.
    #[test]
    fn what_is_shown_has_threads_of_its_own() {
        set_raise(|| RAISED.set(true));
        let (one, other) = in_front(|| rayon::join(|| RAISED.get(), || RAISED.get()));
        assert!(one && other);
        assert!(!RAISED.get(), "this thread is as it was");
    }

    /// Pictures of one file, whose decoder each has for itself while it shares out its work, are made at the same time: a
    /// thread that waited for a part took up the next picture, and waited for itself.
    #[test]
    fn what_is_shown_at_the_same_time_does_not_wait_for_itself() {
        // The threads made here may be the ones that the test above gets.
        set_raise(|| RAISED.set(true));
        static DECODER: Mutex<()> = Mutex::new(());
        let part = |length| move || std::thread::sleep(Duration::from_micros(length));
        let (sender, done) = std::sync::mpsc::channel();
        for _ in 0..4 {
            let sender = sender.clone();
            let _ = std::thread::spawn(move || {
                for _ in 0..50 {
                    in_front(|| {
                        let _held = DECODER.lock().unwrap_or_else(PoisonError::into_inner);
                        let _ = rayon::join(part(100), part(700));
                    });
                }
                let _ = sender.send(());
            });
        }
        for _ in 0..4 {
            let ended = done.recv_timeout(disccraft_test_support::LONGEST_WAIT);
            assert!(ended.is_ok(), "a picture waits for itself");
        }
        assert!(free().len() <= KEPT);
    }
}
