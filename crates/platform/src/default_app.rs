//! Opening a file in the system's default app for it (M6.578), and showing one in the file manager.
//!
//! A project may come from someone else, and what it names as a picture or a label may be a program. So only the kinds of
//! file DiscCraft works with are opened ([`KINDS`]: pictures, video, sound, subtitles, labels, the Craft apps'
//! documents), on every system, by the file's name and by the name of what a link leads to, and none that begins as a
//! program, a script or a launcher does (M6.1133; before, Windows alone refused programs, by the types it marks as
//! dangerous). What an unknown kind would start is not known here: the list of what is safe is short, that of what runs
//! code (`.command`, `.desktop`, `.app`, `.jar`, `.hta`, `.webloc`, …) is another on each system and grows.
//!
//! Windows: `ShellExecuteW` (shell32) with the default verb, as the Windows API documentation describes it. No
//! command shell is involved, so a file name with `&`, `|`, `^` or `%` is only a name (an earlier `cmd /C start`
//! ran what followed a `&` in a name without spaces). A type Windows itself marks as dangerous (`AssocIsDangerous`,
//! shlwapi) is refused besides. macOS: `open`. Others: `xdg-open`. Both take the path as one argument, without a shell,
//! and say by their exit code when no app opened it (M6.1067). The path is made absolute first, so none is read as an
//! option (`-x.png`) or an address (`file://…`).

use std::io;
use std::path::{Path, PathBuf};

/// The names (extensions) of the files opened in other apps: what DiscCraft imports (a test of `disccraft-ui-egui` compares
/// the two), and what a disc label may be made in. None of them runs code when its app opens it.
const KINDS: [&[&str]; 6] = [VIDEO, SOUND, PICTURES, SUBTITLES, CRAFT, LABELS];

const VIDEO: &[&str] = &[
    "mp4", "mov", "qt", "m4v", "f4v", "flv", "avi", "mkv", "webm", "mxf", "m2v", "mpv", "m1v",
    "mpg", "mpeg", "mpe", "m2p", "vob", "vro", "mod", "m2ts", "mts", "m2t", "ts", "tod", "dv",
    "dif", "ogv", "3gp", "3g2",
];

const SOUND: &[&str] = &[
    "wav", "ac3", "eac3", "ec3", "dts", "dtshd", "dtsma", "mp3", "aac", "m4a", "m4b", "mka", "mp2",
    "mpa", "ogg", "oga", "opus", "flac", "aif", "aiff", "aifc", "caf", "w64", "au", "snd",
];

const PICTURES: &[&str] = &[
    "png", "jpg", "jpeg", "jpe", "bmp", "tif", "tiff", "psd", "psb", "svg", "heic", "heif", "hif",
    "avif", "webp", "gif", "tga",
];

const SUBTITLES: &[&str] = &[
    "srt", "vtt", "ass", "ssa", "scc", "mcc", "stl", "ttml", "dfxp", "smi", "sami", "idx", "sub",
    "sup", "txt",
];

/// The Craft apps' documents.
const CRAFT: &[&str] = &["pcraft", "designcraft", "ecproj", "scraft", "fcproj"];

/// What a disc label may be made in besides: layout, drawing and text documents that hold no macros.
const LABELS: &[&str] = &[
    "pdf", "ai", "indd", "idml", "afdesign", "afphoto", "afpub", "cdr", "xcf", "kra", "odg", "odt",
    "docx",
];

/// How much of a file's beginning is looked at.
const HEAD: u64 = 1024;

/// Opens the file at `path` in the system's default app for its type.
///
/// # Errors
/// The file is of no kind DiscCraft opens in other apps ([`KINDS`]) or runs code (a program, script or launcher), it is
/// not there, the path holds a NUL, or the system could not open it (no app for the type).
pub fn open_with_default_app(path: &Path) -> io::Result<()> {
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "no file to open",
        ));
    }
    let path = std::path::absolute(path)?;
    let refused = |why: &str| {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} {why}", path.display()),
        )
    };
    // (By its name first: what may not be opened is not looked at either.)
    if let Some(why) = refused_name(&path) {
        return Err(refused(why));
    }
    let real = resolved(&path)?;
    if let Some(why) = refused_name(&real) {
        return Err(refused(why));
    }
    if !real.is_file() {
        return Err(refused("is not a file; it is not opened"));
    }
    if runs(&head(&real)?) {
        return Err(refused(PROGRAM));
    }
    imp::open(&path)
}

const PROGRAM: &str = "is a program or script; it is not opened";

/// Why the file named `path` is not opened, when its name says so.
fn refused_name(path: &Path) -> Option<&'static str> {
    const UNKNOWN: &str = "is of a kind that DiscCraft does not open in other apps (it opens pictures, video, sound, \
                           subtitles and disc labels); open it yourself if you know what it is";
    // Windows: a stream of another file (`program.exe:x.png`). Elsewhere a name may hold a colon.
    let stream = cfg!(windows)
        && path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().contains(':'));
    let known = path
        .extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(opens_kind);
    (stream || !known).then_some(UNKNOWN)
}

/// Whether DiscCraft opens files with this extension in other apps.
#[must_use]
pub fn opens_kind(extension: &str) -> bool {
    KINDS
        .iter()
        .flat_map(|kinds| kinds.iter())
        .any(|known| extension.eq_ignore_ascii_case(known))
}

/// Where `path` leads: the file itself, not a link to it.
fn resolved(path: &Path) -> io::Result<PathBuf> {
    let failed = match path.canonicalize() {
        Ok(real) => return Ok(real),
        Err(error) => error,
    };
    match std::fs::symlink_metadata(path) {
        // Some drives of other makers have no final path to tell; the file is there and no link.
        Ok(found) if found.is_file() => Ok(path.to_path_buf()),
        _ if failed.kind() == io::ErrorKind::NotFound => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} was not found", path.display()),
        )),
        _ => Err(io::Error::new(
            failed.kind(),
            format!("{}: {failed}", path.display()),
        )),
    }
}

/// The first [`HEAD`] bytes of the file at `path`.
fn head(path: &Path) -> io::Result<Vec<u8>> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path)
        .and_then(|file| file.take(HEAD).read_to_end(&mut head))
        .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", path.display())))?;
    Ok(head)
}

/// Whether a file that begins with `head` runs code or leads to another file, whatever its name is: a program of Linux,
/// macOS or Windows, a script that names its interpreter, a desktop's launcher, an alias of the Finder. (The execute bit
/// says nothing: every file on a drive formatted for Windows has it under macOS and Linux.)
fn runs(head: &[u8]) -> bool {
    const STARTS: [&[u8]; 9] = [
        b"#!",
        b"\x7fELF",
        // Mach-O, in both byte orders, and several in one file.
        &[0xFE, 0xED, 0xFA, 0xCE],
        &[0xFE, 0xED, 0xFA, 0xCF],
        &[0xCE, 0xFA, 0xED, 0xFE],
        &[0xCF, 0xFA, 0xED, 0xFE],
        &[0xCA, 0xFE, 0xBA, 0xBE],
        &[0xCA, 0xFE, 0xBA, 0xBF],
        b"book\0\0\0\0mark\0\0\0\0",
    ];
    // (Text may begin with "MZ"; a program of Windows has zeros in its first header.)
    let windows = head.starts_with(b"MZ") && head.iter().take(64).any(|byte| *byte == 0);
    let text = head.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(head);
    let launcher = text
        .split(|byte| *byte == b'\n')
        .any(|line| line.trim_ascii().eq_ignore_ascii_case(b"[Desktop Entry]"));
    windows || launcher || STARTS.iter().any(|start| text.starts_with(start))
}

/// Shows the file (or folder) at `path` in the system's file manager: selected in its folder (Explorer, the Finder), or
/// its folder opened.
///
/// # Errors
/// There is nothing at `path`, or the file manager could not be started.
pub fn show_in_file_manager(path: &Path) -> io::Result<()> {
    let path = std::path::absolute(path)?;
    if std::fs::symlink_metadata(&path).is_err() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("{} was not found", path.display()),
        ));
    }
    imp::show(&path)
}

/// Opens the web page `address` in the system's browser (M6.1067; on Windows the window has its own way).
///
/// # Errors
/// Nothing opened it, or ([`io::ErrorKind::NotFound`]) the system has no program to open it with.
#[cfg(not(windows))]
pub fn open_address(address: &str) -> io::Result<()> {
    open_through(imp::OPENER, Path::new(address))
}

#[cfg(windows)]
#[allow(unsafe_code)]
mod imp {
    use std::io;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::Win32::UI::Shell::{AssocIsDangerous, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    use windows::core::PCWSTR;

    /// A NUL-terminated UTF-16 copy of `text`, or `None` when it holds a NUL itself.
    fn wide(text: &std::ffi::OsStr) -> Option<Vec<u16>> {
        let mut units: Vec<u16> = text.encode_wide().collect();
        if units.contains(&0) {
            return None;
        }
        units.push(0);
        Some(units)
    }

    /// Whether Windows marks files with `path`'s extension as running code; a path without an extension is
    /// treated as one (a program can be named without one).
    pub(super) fn dangerous(path: &Path) -> bool {
        let Some(extension) = path.extension() else {
            return true;
        };
        let mut dotted = std::ffi::OsString::from(".");
        dotted.push(extension);
        let Some(extension) = wide(&dotted) else {
            return true;
        };
        // SAFETY: `extension` is a NUL-terminated UTF-16 string that lives across the call; the function only reads
        // it (and the registry).
        unsafe { AssocIsDangerous(PCWSTR(extension.as_ptr())) }.as_bool()
    }

    /// What Explorer is given to select the file at `path`: in quotation marks (which no name on Windows holds), so that a
    /// comma in the path begins no other option.
    pub(super) fn select(path: &Path) -> std::ffi::OsString {
        let mut argument = std::ffi::OsString::from("/select,\"");
        argument.push(path);
        argument.push("\"");
        argument
    }

    pub(super) fn show(path: &Path) -> io::Result<()> {
        use std::os::windows::process::CommandExt as _;
        std::process::Command::new("explorer")
            .raw_arg(select(path))
            .spawn()
            .map(|_| ())
    }

    pub(super) fn open(path: &Path) -> io::Result<()> {
        if dangerous(path) {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{} {}", path.display(), super::PROGRAM),
            ));
        }
        let Some(file) = wide(path.as_os_str()) else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "the path holds a NUL character",
            ));
        };
        // SAFETY: `file` is a NUL-terminated UTF-16 string that lives across the call; the other strings are null
        // (the default verb, no parameters, the default folder) and there is no owner window. The shell copies what
        // it needs before it returns.
        let result = unsafe {
            ShellExecuteW(
                None,
                PCWSTR::null(),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                SW_SHOWNORMAL,
            )
        };
        // The documented result: a value above 32 is success, otherwise one of the SE_ERR_* codes.
        let code = result.0 as isize;
        match code {
            33.. => Ok(()),
            2 | 3 => Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("{} was not found", path.display()),
            )),
            5 => Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("access to {} was denied", path.display()),
            )),
            31 => Err(io::Error::other(format!(
                "no app is set to open {}",
                path.display()
            ))),
            _ => Err(io::Error::other(format!(
                "{} could not be opened (ShellExecute {code})",
                path.display()
            ))),
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::io;
    use std::path::Path;

    #[cfg(target_os = "macos")]
    pub(super) const OPENER: &str = "open";
    #[cfg(not(target_os = "macos"))]
    pub(super) const OPENER: &str = "xdg-open";

    pub(super) fn open(path: &Path) -> io::Result<()> {
        super::open_through(OPENER, path)
    }

    #[cfg(target_os = "macos")]
    pub(super) fn show(path: &Path) -> io::Result<()> {
        std::process::Command::new(OPENER)
            .arg("-R")
            .arg(path)
            .spawn()
            .map(|_| ())
    }

    /// The folder `path` is in, opened: a folder is shown by the desktop's file manager.
    #[cfg(not(target_os = "macos"))]
    pub(super) fn show(path: &Path) -> io::Result<()> {
        super::open_through(OPENER, path.parent().unwrap_or(path))
    }
}

/// Opens `path` through the program `opener`, which ends once an app has taken the file, or with a code of its own when
/// none did.
#[cfg(any(not(windows), test))]
fn open_through(opener: &str, path: &Path) -> io::Result<()> {
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    /// How long its answer is waited for. (On some desktops `xdg-open` is the app itself, and runs as long as that.)
    const WAIT: Duration = Duration::from_millis(700);

    let mut child = Command::new(opener)
        .arg(path)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        // ("No such file or directory" alone read as if the file to open was not there.)
        .map_err(|error| io::Error::new(error.kind(), format!("{opener}: {error}")))?;
    let begun = Instant::now();
    while begun.elapsed() < WAIT {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(io::Error::other(format!(
                    "no app opened {} ({opener}: {status})",
                    path.display()
                )))
            };
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    // Its end is taken when it comes (else it stays in the system's list until DiscCraft ends).
    let _ = std::thread::Builder::new()
        .name("opened-app".to_owned())
        .spawn(move || child.wait());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{open_with_default_app, opens_kind, refused_name, runs};
    use disccraft_test_support::TempDir;
    use std::io::ErrorKind;
    use std::path::Path;

    #[test]
    fn an_empty_path_is_refused() {
        assert!(open_with_default_app(Path::new("")).is_err());
    }

    /// M6.1133: on every system, a file whose name is not one of a kind DiscCraft works with is not opened, so no program,
    /// script, launcher or installer is, whatever its system calls it.
    #[test]
    fn only_the_kinds_disccraft_works_with_are_opened() {
        for name in [
            "/home/u/menu.psd",
            "/Users/u/My disc.designcraft",
            "relative/clip.MP4",
            "-x.png",
            "label 100%.pdf",
            "a&b.srt",
            "two.dots.jpeg",
        ] {
            assert_eq!(refused_name(Path::new(name)), None, "{name}");
        }
        for name in [
            // macOS.
            "x.command",
            "x.app",
            "Slides.app/Contents/MacOS/Slides",
            "x.tool",
            "x.workflow",
            "x.scpt",
            "x.terminal",
            "x.pkg",
            "x.dmg",
            "x.webloc",
            "x.fileloc",
            "x.inetloc",
            "x.prefPane",
            // Linux.
            "x.desktop",
            "x.sh",
            "x.run",
            "x.AppImage",
            "x.deb",
            "x.rpm",
            "x.flatpakref",
            // Windows.
            "x.exe",
            "x.com",
            "x.bat",
            "x.cmd",
            "x.ps1",
            "x.vbs",
            "x.js",
            "x.hta",
            "x.lnk",
            "x.url",
            "x.scr",
            "x.msi",
            "x.reg",
            "x.scf",
            "x.library-ms",
            "x.settingcontent-ms",
            "x.appinstaller",
            "x.iso",
            // Everywhere.
            "x.py",
            "x.jar",
            "x.html",
            "x.docm",
            "x.xlsm",
            "x.dcproj",
            "x.unknown",
            "noextension",
            "",
            "folder/..",
            "x.png.command",
            "x.png ",
            "x.png.",
        ] {
            assert!(refused_name(Path::new(name)).is_some(), "{name}");
        }
        assert!(opens_kind("PSD") && !opens_kind("exe") && !opens_kind(""));
        // A stream of another file on Windows; a name like any other elsewhere.
        assert_eq!(
            refused_name(Path::new("x.exe:a.png")).is_some(),
            cfg!(windows)
        );
    }

    /// M6.1133: what a file is counts as well as what it is called.
    #[test]
    fn a_program_called_a_picture_is_not_opened() {
        let program = [b"MZ\x90\0\x03\0\0\0".as_slice(), &[0; 64]].concat();
        for head in [
            b"#!/bin/sh\necho\n".as_slice(),
            b"\xEF\xBB\xBF#!/usr/bin/env python3",
            b"\x7fELF\x02\x01\x01",
            &[0xCF, 0xFA, 0xED, 0xFE, 7, 0, 0, 1],
            &[0xCA, 0xFE, 0xBA, 0xBE, 0, 0, 0, 2],
            b"# a comment\r\n[Desktop Entry]\r\nExec=sh\r\n",
            b"book\0\0\0\0mark\0\0\0\0\x30",
            &program,
        ] {
            assert!(runs(head), "{head:?}");
        }
        for head in [
            b"".as_slice(),
            b"\x89PNG\r\n\x1a\n",
            b"8BPS\0\x01",
            b"1\r\n00:00:01,000 --> 00:00:02,000\r\n# Hello! #!\r\n",
            b"MZ is how this line of text begins",
            b"%PDF-1.7",
            b"<svg xmlns=\"http://www.w3.org/2000/svg\"/>",
        ] {
            assert!(!runs(head), "{head:?}");
        }

        let folder = TempDir::new("open-kinds").expect("a folder");
        let script = folder.join("holiday.png");
        std::fs::write(&script, b"#!/bin/sh\n").expect("written");
        let refused = open_with_default_app(&script).expect_err("a script");
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied, "{refused}");
        // A folder called so (macOS: a bundle), and no file at all.
        let bundle = folder.join("slides.mov");
        std::fs::create_dir(&bundle).expect("a folder");
        let refused = open_with_default_app(&bundle).expect_err("a folder");
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied, "{refused}");
        let missing = open_with_default_app(&folder.join("gone.mov")).expect_err("missing");
        assert_eq!(missing.kind(), ErrorKind::NotFound, "{missing}");
        let missing = super::show_in_file_manager(&folder.join("gone.mov")).expect_err("missing");
        assert_eq!(missing.kind(), ErrorKind::NotFound, "{missing}");
    }

    /// M6.1133: a link goes by what it leads to.
    #[test]
    fn a_link_to_a_program_is_not_opened() {
        let folder = TempDir::new("open-link").expect("a folder");
        let (program, link) = (folder.join("x.command"), folder.join("x.png"));
        std::fs::write(&program, b"echo").expect("written");
        #[cfg(windows)]
        let made = std::os::windows::fs::symlink_file(&program, &link);
        #[cfg(not(windows))]
        let made = std::os::unix::fs::symlink(&program, &link);
        if made.is_err() {
            println!("skipped: this account may make no links");
            return;
        }
        let refused = open_with_default_app(&link).expect_err("a link to a program");
        assert_eq!(refused.kind(), ErrorKind::PermissionDenied, "{refused}");
    }

    /// M6.1133: a path that reads as an address or an option is a file of that name, which is not there.
    #[test]
    fn an_address_is_no_file() {
        for name in [
            "http://example.com/x.png",
            "file:///x.png",
            "search-ms:query=x&crumb=.png",
            "-a.png",
        ] {
            let refused = open_with_default_app(Path::new(name)).expect_err(name);
            assert!(
                matches!(
                    refused.kind(),
                    ErrorKind::NotFound | ErrorKind::PermissionDenied | ErrorKind::InvalidFilename
                ),
                "{name}: {refused} ({:?})",
                refused.kind()
            );
        }
    }

    /// M6.1133: Explorer selects a file whose path has a comma or a space in it.
    #[cfg(windows)]
    #[test]
    fn explorer_is_given_the_path_whole() {
        assert_eq!(
            super::imp::select(Path::new("C:\\My discs\\a, b.png")),
            "/select,\"C:\\My discs\\a, b.png\""
        );
    }

    /// M6.1067: a system without the program that opens files says which one is missing, and a file that no app opens
    /// says so. One that an app took, at once or while it runs, is opened.
    #[test]
    fn a_file_no_app_opens_says_so() {
        use super::open_through;
        let missing = open_through("disccraft-no-such-opener", Path::new("menu.psd"));
        let missing = missing.expect_err("no opener").to_string();
        assert!(
            missing.starts_with("disccraft-no-such-opener: "),
            "{missing}"
        );
        if cfg!(windows) {
            return;
        }
        let refused = open_through("false", Path::new("/nowhere/menu.psd"));
        let refused = refused.expect_err("refused").to_string();
        assert!(
            refused.contains("no app opened /nowhere/menu.psd"),
            "{refused}"
        );
        assert!(open_through("true", Path::new("menu.psd")).is_ok());
        let begun = std::time::Instant::now();
        assert!(open_through("sleep", Path::new("10")).is_ok());
        assert!(begun.elapsed() < std::time::Duration::from_secs(10));
    }

    /// The name that once ran a command through `cmd /C start`: now a program's type is refused before anything
    /// runs, and nothing after the `&` is executed.
    #[test]
    fn programs_and_scripts_are_refused_whatever_their_names() {
        let folder = std::env::temp_dir().join(format!("disccraft-open-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&folder);
        let marker = folder.join("marker.txt");
        for name in [
            "a&echo>marker.txt&.bat",
            "x.cmd",
            "x.exe",
            "x.ps1",
            "x.lnk",
            "noextension",
        ] {
            let path = folder.join(name);
            let error = open_with_default_app(&path).expect_err(name);
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied, "{name}");
        }
        assert!(!marker.exists());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[cfg(windows)]
    #[test]
    fn media_and_pictures_are_not_dangerous() {
        for name in ["menu.psd", "label.designcraft", "clip.mp4", "still.png"] {
            assert!(!super::imp::dangerous(Path::new(name)), "{name}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn a_nul_in_the_path_is_refused() {
        use std::os::windows::ffi::OsStringExt;
        let units: Vec<u16> = "a\0b.png".encode_utf16().collect();
        let path = std::ffi::OsString::from_wide(&units);
        let error = open_with_default_app(Path::new(&path)).expect_err("NUL");
        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
    }
}
