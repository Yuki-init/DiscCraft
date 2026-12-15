//! M6.1054: conversions that use all of the processor leave the rest of the computer usable: while they run, DiscCraft's
//! threads come after the other programs', and those of its window and of what plays in it before its own others.
//!
//! Windows: `SetPriorityClass` with `BELOW_NORMAL_PRIORITY_CLASS`, and `SetThreadPriority` with `THREAD_PRIORITY_HIGHEST`, which
//! in a program of that class is as high as another program's usual one (kernel32, as the Windows API documentation describes
//! them). Elsewhere nothing is done: a program there may lower its priority but not raise it again.

/// Lets the program's threads come after other programs' from now on, or no longer: whether the system took it. A priority
/// that somebody gave the program, in the Task Manager, stays.
pub fn give_way(yes: bool) -> bool {
    imp::give_way(yes)
}

/// Has the calling thread, the window's, come before the program's others from now on, or no longer.
pub fn raise_this_thread(yes: bool) {
    imp::raise_this_thread(yes);
}

/// Has the threads that decode what plays in the window ([`disccraft_transcode::front`]) come before the program's others. To
/// be called before anything plays.
pub fn decode_what_is_shown_first() {
    disccraft_transcode::front::set_raise(|| raise_this_thread(true));
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    /// `NORMAL_PRIORITY_CLASS`.
    pub(super) const NORMAL: u32 = 0x0000_0020;
    /// `BELOW_NORMAL_PRIORITY_CLASS`.
    pub(super) const BELOW: u32 = 0x0000_4000;
    /// `THREAD_PRIORITY_NORMAL` and `THREAD_PRIORITY_HIGHEST`.
    pub(super) const USUAL: i32 = 0;
    pub(super) const HIGHEST: i32 = 2;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn GetPriorityClass(process: isize) -> u32;
        fn SetPriorityClass(process: isize, class: u32) -> i32;
        fn GetCurrentThread() -> isize;
        #[cfg(test)]
        fn GetThreadPriority(thread: isize) -> i32;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }

    pub(super) fn give_way(yes: bool) -> bool {
        let (from, to) = if yes {
            (NORMAL, BELOW)
        } else {
            (BELOW, NORMAL)
        };
        // SAFETY: the handle is a constant that stands for the calling process and is not closed; the functions take it and a
        // documented number by value, and touch nothing of this program's memory.
        unsafe {
            let process = GetCurrentProcess();
            GetPriorityClass(process) == from && SetPriorityClass(process, to) != 0
        }
    }

    pub(super) fn raise_this_thread(yes: bool) {
        // SAFETY: the handle is a constant that stands for the calling thread and is not closed; nothing else is passed but
        // a documented number.
        unsafe {
            SetThreadPriority(GetCurrentThread(), if yes { HIGHEST } else { USUAL });
        }
    }

    /// The program's class and the calling thread's priority in it.
    #[cfg(test)]
    pub(super) fn now() -> (u32, i32) {
        // SAFETY: as in `give_way`.
        unsafe {
            (
                GetPriorityClass(GetCurrentProcess()),
                GetThreadPriority(GetCurrentThread()),
            )
        }
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn give_way(_yes: bool) -> bool {
        false
    }

    pub(super) fn raise_this_thread(_yes: bool) {}
}

#[cfg(all(test, windows))]
mod tests {
    use super::{give_way, imp, raise_this_thread};

    #[test]
    fn the_program_gives_way_and_its_window_does_not() {
        if imp::now().0 != imp::NORMAL {
            return;
        }
        assert!(!give_way(false), "it did not give way before");
        raise_this_thread(true);
        assert!(give_way(true));
        assert_eq!(imp::now(), (imp::BELOW, imp::HIGHEST));
        let other = std::thread::spawn(imp::now).join().ok();
        assert_eq!(other, Some((imp::BELOW, imp::USUAL)));
        assert!(!give_way(true), "once");
        raise_this_thread(false);
        assert!(give_way(false));
        assert_eq!(imp::now(), (imp::NORMAL, imp::USUAL));
    }
}
