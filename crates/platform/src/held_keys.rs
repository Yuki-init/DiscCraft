//! The keys held while DiscCraft starts (M6.1194): Ctrl and Shift held then reset the preferences, as Encore's help
//! says of Encore ("Keys for resetting application defaults": Ctrl + Shift while Encore starts), after a question
//! (M6.1198: on Windows the same keys with a click on a program's icon run it as administrator).
//!
//! Windows: `GetAsyncKeyState` (user32), as the Windows API documentation describes it. Other systems: no key is read
//! before the window opens (Encore's help has its Mac users remove the preferences file instead).

/// Whether Ctrl and Shift are both held down now.
pub fn control_and_shift_held() -> bool {
    imp::control_and_shift_held()
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_CONTROL, VK_SHIFT};

    pub(super) fn control_and_shift_held() -> bool {
        down(i32::from(VK_CONTROL.0)) && down(i32::from(VK_SHIFT.0))
    }

    /// Whether the virtual key `key` is down: the state's top bit.
    fn down(key: i32) -> bool {
        // SAFETY: a call with a plain key code; the system reads nothing of this process's memory and only answers
        // with the key's state (0 when the call cannot tell, as for a process without the desktop's input).
        let state = unsafe { GetAsyncKeyState(key) };
        state < 0
    }
}

#[cfg(not(windows))]
mod imp {
    pub(super) fn control_and_shift_held() -> bool {
        false
    }
}
