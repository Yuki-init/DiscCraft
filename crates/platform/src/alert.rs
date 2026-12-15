//! The system's own sound for "this is done" (M6.1144): a long job has ended while nobody looked.
//!
//! Windows: `MessageBeep` (user32), which plays the sound the user's sound scheme has for a notice or an error, and
//! returns before it is heard, as the Windows API documentation describes it. macOS: the alert sound chosen in System
//! Settings, by AppleScript's `beep`. Linux: the desktop's sound theme by `canberra-gtk-play`, where the desktop has that
//! program. Elsewhere, and where the program is missing, nothing is heard.

/// Plays the system's sound for a job that ended: `well`, or with an error. Does not wait for it, and whether anything is
/// heard is not known.
pub fn job_ended(well: bool) {
    imp::play(well);
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use windows::Win32::System::Diagnostics::Debug::MessageBeep;
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION};

    pub(super) fn play(well: bool) {
        let sound = if well {
            MB_ICONINFORMATION
        } else {
            MB_ICONERROR
        };
        // SAFETY: a call without pointers; `sound` is one of the values it documents.
        let _ = unsafe { MessageBeep(sound) };
    }
}

#[cfg(target_os = "macos")]
mod imp {
    pub(super) fn play(_well: bool) {
        super::run("/usr/bin/osascript", &["-e", "beep"]);
    }
}

#[cfg(target_os = "linux")]
mod imp {
    pub(super) fn play(well: bool) {
        // (Names of the freedesktop.org sound theme.)
        let sound: &[&str] = if well {
            &["-i", "complete"]
        } else {
            &["-i", "dialog-error"]
        };
        super::run("canberra-gtk-play", sound);
    }
}

#[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
mod imp {
    pub(super) fn play(_well: bool) {}
}

/// Runs a program of the system that plays a sound, on a thread that waits for its end. One that is not there is silent.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn run(program: &'static str, arguments: &'static [&'static str]) {
    use std::process::{Command, Stdio};
    let _ = std::thread::spawn(move || {
        let _ = Command::new(program)
            .args(arguments)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}
