//! The libraries a window needs on Linux (M6.1091).
//!
//! The window system's libraries are not among those the program is linked to: winit (the window) and wgpu (the drawing)
//! open them by name while DiscCraft starts, and where one was not there the program ended before its window, with a panic
//! that named no package. The packages ask for them (`packaging/linux/package.sh` has the same table); an AppImage and a
//! `.tar.gz` cannot, so DiscCraft looks for them first and says what to install.
//!
//! M6.1094: those two carry copies of some of them, in the folder `lib` beside the program. A copy is opened where the
//! system has none; winit and wgpu, which ask for the library by its name alone, then get the one that is open.
//!
//! `dlopen` as POSIX and the Linux manual pages describe it.

use std::ffi::{CStr, CString};
use std::path::Path;

/// A library, and the packages it comes in.
#[derive(Debug, PartialEq, Eq)]
struct Library {
    file: &'static CStr,
    /// Debian and Ubuntu.
    debian: &'static str,
    fedora: &'static str,
    arch: &'static str,
}

const fn library(
    file: &'static CStr,
    debian: &'static str,
    fedora: &'static str,
    arch: &'static str,
) -> Library {
    Library {
        file,
        debian,
        fedora,
        arch,
    }
}

/// The keyboard, on either window system.
const KEYBOARD: Library = library(
    c"libxkbcommon.so.0",
    "libxkbcommon0",
    "libxkbcommon",
    "libxkbcommon",
);

/// The keyboard's copies on X11 (M6.1118), each after what it needs. `libxkbcommon-x11` works with the `libxkbcommon` of
/// its own version alone (they share its inner structures), so the two are copies both or neither.
const KEYBOARD_X11_COPIES: [&CStr; 3] = [
    c"libxcb-xkb.so.1",
    c"libxkbcommon.so.0",
    c"libxkbcommon-x11.so.0",
];

/// What a desktop's windows are opened with.
#[derive(Debug, PartialEq, Eq)]
struct WindowSystem {
    /// Without one of these there is no window.
    window: &'static [Library],
    /// The window is drawn through Vulkan, or through these.
    drawing: &'static [Library],
}

const VULKAN: &CStr = c"libvulkan.so.1";
const EGL: Library = library(c"libEGL.so.1", "libegl1", "libglvnd-egl", "libglvnd");

const X11: WindowSystem = WindowSystem {
    window: &[
        library(c"libX11.so.6", "libx11-6", "libX11", "libx11"),
        library(c"libX11-xcb.so.1", "libx11-xcb1", "libX11-xcb", "libx11"),
        library(
            c"libXcursor.so.1",
            "libxcursor1",
            "libXcursor",
            "libxcursor",
        ),
        library(c"libXi.so.6", "libxi6", "libXi", "libxi"),
        library(c"libxcb.so.1", "libxcb1", "libxcb", "libxcb"),
        KEYBOARD,
        library(
            c"libxkbcommon-x11.so.0",
            "libxkbcommon-x11-0",
            "libxkbcommon-x11",
            "libxkbcommon-x11",
        ),
    ],
    drawing: &[EGL],
};

const WAYLAND: WindowSystem = WindowSystem {
    window: &[
        library(
            c"libwayland-client.so.0",
            "libwayland-client0",
            "libwayland-client",
            "wayland",
        ),
        KEYBOARD,
    ],
    drawing: &[
        EGL,
        library(
            c"libwayland-egl.so.1",
            "libwayland-egl1",
            "libwayland-egl",
            "wayland",
        ),
    ],
};

/// The desktop's window system, as its session names it; winit asks the same variables, Wayland first.
fn window_system(variable: impl Fn(&str) -> bool) -> Option<WindowSystem> {
    if variable("WAYLAND_DISPLAY") || variable("WAYLAND_SOCKET") {
        Some(WAYLAND)
    } else {
        // (No desktop at all: winit says so.)
        variable("DISPLAY").then_some(X11)
    }
}

/// What to tell when a library the window needs is not installed, with the packages that bring it; `None` when they are
/// all there.
pub fn missing_for_a_window() -> Option<String> {
    let system =
        window_system(|name| std::env::var_os(name).is_some_and(|value| !value.is_empty()))?;
    let program = std::env::current_exe().unwrap_or_default();
    for file in copies_first(&system, opens) {
        opens_copy(&program, file);
    }
    missing(&system, |file| opens(file) || opens_copy(&program, file))
}

/// The copies to open before a library of the system's is: where it has no `libxkbcommon-x11`, the copies that work with
/// it, also when the system has a `libxkbcommon`, which may be of another version.
fn copies_first(system: &WindowSystem, there: impl Fn(&CStr) -> bool) -> &'static [&'static CStr] {
    if *system == X11 && !there(c"libxkbcommon-x11.so.0") {
        &KEYBOARD_X11_COPIES
    } else {
        &[]
    }
}

fn missing(system: &WindowSystem, there: impl Fn(&CStr) -> bool) -> Option<String> {
    let absent = |library: &&'static Library| !there(library.file);
    let window = system.window.iter().filter(absent);
    // Looked for with Vulkan too: without a driver for the graphics card it draws nothing, and these do.
    let drawing: Vec<&Library> = system.drawing.iter().filter(absent).collect();
    let told = if there(VULKAN) { Vec::new() } else { drawing };
    message(window.chain(told))
}

fn message<'a>(missing: impl Iterator<Item = &'a Library>) -> Option<String> {
    let lines: Vec<String> = missing
        .map(|library| {
            let Library {
                debian,
                fedora,
                arch,
                ..
            } = library;
            let file = library.file.to_string_lossy();
            let others = if fedora == arch {
                format!("{fedora} (Fedora, Arch Linux)")
            } else {
                format!("{fedora} (Fedora), {arch} (Arch Linux)")
            };
            format!("{file} is not installed. Its package: {debian} (Debian, Ubuntu), {others}")
        })
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Whether the program has a copy of `file` of its own, in the folder `lib` beside it.
fn opens_copy(program: &Path, file: &CStr) -> bool {
    use std::os::unix::ffi::{OsStrExt, OsStringExt};

    let Some(folder) = program.parent() else {
        return false;
    };
    let copy = folder
        .join("lib")
        .join(std::ffi::OsStr::from_bytes(file.to_bytes()));
    // (Only a path from the root: any other name is looked for in the system's folders.)
    copy.is_absolute()
        && CString::new(copy.into_os_string().into_vec()).is_ok_and(|copy| opens(&copy))
}

/// Whether `file` is there. (It stays open: the window opens it again in a moment.)
#[allow(unsafe_code)]
fn opens(file: &CStr) -> bool {
    use std::ffi::{c_char, c_int, c_void};

    /// `RTLD_LAZY` (the same number on every Linux).
    const LAZY: c_int = 1;

    #[link(name = "dl")]
    unsafe extern "C" {
        fn dlopen(file: *const c_char, mode: c_int) -> *mut c_void;
    }

    // SAFETY: `file` is a string that ends in NUL and lives for the call; the libraries of the tables are the desktop's
    // own, which the window is about to open itself.
    let library = unsafe { dlopen(file.as_ptr(), LAZY) };
    !library.is_null()
}

#[cfg(test)]
mod tests {
    use super::{
        KEYBOARD_X11_COPIES, Library, WAYLAND, X11, copies_first, library, message, missing, opens,
        opens_copy, window_system,
    };
    use std::ffi::CStr;

    /// M6.1091: a library that is not there is named with its package on each distribution.
    #[test]
    fn a_missing_library_is_named_with_its_package() {
        let none = library(c"libdisccraft-none.so.0", "libnone0", "libnone", "none");
        assert!(!opens(none.file));
        assert!(opens(c"libc.so.6"));
        assert_eq!(message([].iter()), None);
        let same = library(c"libdisccraft-same.so.0", "libsame0", "libsame", "libsame");
        assert_eq!(
            message([&none, &same].into_iter()).unwrap(),
            "libdisccraft-none.so.0 is not installed. Its package: libnone0 (Debian, Ubuntu), libnone (Fedora), none (Arch Linux)\n\
             libdisccraft-same.so.0 is not installed. Its package: libsame0 (Debian, Ubuntu), libsame (Fedora, Arch Linux)"
        );
    }

    /// M6.1091: the libraries of the window system in use are looked for, and those of EGL only without Vulkan.
    #[test]
    fn the_window_system_in_use_is_looked_at() {
        let with = |set: &'static [&str]| window_system(move |name| set.contains(&name));
        assert_eq!(with(&["DISPLAY", "WAYLAND_DISPLAY"]), Some(WAYLAND));
        assert_eq!(with(&["WAYLAND_SOCKET"]), Some(WAYLAND));
        assert_eq!(with(&["DISPLAY"]), Some(X11));
        assert_eq!(with(&[]), None);

        let without = |system, gone: &[&CStr]| {
            let told = missing(&system, |file| !gone.contains(&file)).unwrap_or_default();
            let files = told.lines().filter_map(|line| line.split(' ').next());
            files.map(str::to_owned).collect::<Vec<_>>()
        };
        assert!(without(X11, &[]).is_empty());
        assert!(without(X11, &[c"libwayland-client.so.0"]).is_empty());
        let keyboard = c"libxkbcommon-x11.so.0";
        assert_eq!(without(X11, &[keyboard]), ["libxkbcommon-x11.so.0"]);
        assert!(without(WAYLAND, &[keyboard, c"libX11.so.6"]).is_empty());
        for system in [X11, WAYLAND] {
            assert!(without(system, &[c"libEGL.so.1", c"libwayland-egl.so.1"]).is_empty());
        }
        let no_vulkan = &[c"libvulkan.so.1", c"libwayland-egl.so.1"];
        assert!(without(X11, no_vulkan).is_empty());
        assert_eq!(without(WAYLAND, no_vulkan), ["libwayland-egl.so.1"]);
        assert_eq!(
            without(X11, &[c"libvulkan.so.1", c"libEGL.so.1"]),
            ["libEGL.so.1"]
        );
    }

    /// M6.1094: what draws without Vulkan is looked for (and so opened) with Vulkan too, which may have no driver.
    #[test]
    fn the_libraries_that_draw_without_vulkan_are_always_looked_for() {
        let asked = std::cell::RefCell::new(Vec::new());
        let told = missing(&WAYLAND, |file| {
            asked.borrow_mut().push(file.to_owned());
            file != c"libwayland-egl.so.1"
        });
        assert_eq!(told, None);
        let asked = asked.into_inner();
        for Library { file, .. } in WAYLAND.window.iter().chain(WAYLAND.drawing) {
            assert!(
                asked.iter().any(|name| name.as_c_str() == *file),
                "{file:?}"
            );
        }
    }

    /// M6.1094: a library the system does not have is taken from the folder `lib` beside the program, and is there by
    /// its name alone from then on (as winit and wgpu ask for it).
    #[test]
    fn a_copy_beside_the_program_stands_in_for_the_systems() {
        // A library no system has: a small one of the C library's, under another name of the same length.
        let maps = std::fs::read_to_string("/proc/self/maps").unwrap();
        let c_library = maps.lines().find(|line| line.ends_with("/libc.so.6"));
        let c_library = &c_library.unwrap()[c_library.unwrap().find('/').unwrap()..];
        let small = std::path::Path::new(c_library).with_file_name("libutil.so.1");
        let mut bytes = std::fs::read(small).unwrap();
        let mut named = 0;
        for at in 0..bytes.len().saturating_sub(12) {
            if bytes[at..].starts_with(b"libutil.so.1\0") {
                bytes[at..at + 12].copy_from_slice(b"libdcow.so.1");
                named += 1;
            }
        }
        assert!(named > 0);

        let dir = disccraft_test_support::TempDir::new("own-libraries").unwrap();
        let program = dir.path().join("disccraft");
        let name = c"libdcow.so.1";
        assert!(!opens(name) && !opens_copy(&program, name));
        std::fs::create_dir(dir.path().join("lib")).unwrap();
        std::fs::write(dir.path().join("lib/libdcow.so.1"), bytes).unwrap();
        assert!(!opens(name));
        assert!(opens_copy(&program, name));
        assert!(opens(name));
        assert!(!opens_copy(std::path::Path::new(""), name));
    }

    /// M6.1118: without a `libxkbcommon-x11` of the system's, its copy comes with the copy of `libxkbcommon`, the one it
    /// works with, also where the system has that one; with one, the system's two are used.
    #[test]
    fn the_x11_keyboards_two_libraries_are_copies_both_or_neither() {
        let without_x11 = |file: &CStr| file != c"libxkbcommon-x11.so.0";
        let copies = copies_first(&X11, without_x11);
        let place = |name: &CStr| copies.iter().position(|file| *file == name).unwrap();
        // (A copy opens only once what it needs is open.)
        assert!(place(c"libxkbcommon.so.0") < place(c"libxkbcommon-x11.so.0"));
        assert!(place(c"libxcb-xkb.so.1") < place(c"libxkbcommon-x11.so.0"));
        assert!(copies_first(&X11, |_| true).is_empty());
        assert!(copies_first(&WAYLAND, without_x11).is_empty());
    }

    /// M6.1118: the AppImage and the `.tar.gz` carry those copies.
    #[test]
    fn the_packages_carry_the_copies() {
        let script = include_str!("../../../packaging/linux/package.sh");
        let (_, carried) = script.split_once("\ncarried=\"").unwrap();
        let (carried, _) = carried.split_once('"').unwrap();
        let carried: Vec<&str> = carried
            .split_whitespace()
            .filter_map(|entry| entry.split(':').next())
            .collect();
        for file in KEYBOARD_X11_COPIES {
            assert!(carried.contains(&file.to_str().unwrap()), "{file:?}");
        }
        assert!(carried.contains(&"libwayland-egl.so.1"));
    }

    /// M6.1091: the packages (`packaging/linux/package.sh`) ask for every library the window needs, by the same names.
    #[test]
    fn the_packages_name_the_same_libraries() {
        let script = include_str!("../../../packaging/linux/package.sh");
        let (_, opened) = script.split_once("\nopened=\"").unwrap();
        let (opened, _) = opened.split_once('"').unwrap();
        for system in [X11, WAYLAND] {
            for Library {
                file, debian, arch, ..
            } in system.window.iter().chain(system.drawing)
            {
                let file = file.to_str().unwrap();
                assert!(opened.split_whitespace().any(|name| name == file), "{file}");
                let line = format!("{file}) library \"$1\" {debian} {arch} ;;");
                assert!(script.contains(&line), "package.sh has no `{line}`");
            }
        }
    }
}
