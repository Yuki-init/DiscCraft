//! Links for the tests of what follows them (M6.1132).

use std::path::Path;

/// A link at `link` to the folder `target`: a symbolic link, on Windows a junction, which needs no rights of its own.
///
/// # Errors
///
/// When it cannot be made.
pub fn link_folder(target: &Path, link: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link);
    #[cfg(not(unix))]
    {
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([link, target])
            .output()?;
        if made.status.success() {
            Ok(())
        } else {
            let told = String::from_utf8_lossy(&made.stderr);
            Err(std::io::Error::other(told.into_owned()))
        }
    }
}

/// A symbolic link at `link` to the file `target`; `false` when this account may make none (Windows without its developer
/// mode), and the test is to pass over what needs it.
#[must_use]
pub fn link_file(target: &Path, link: &Path) -> bool {
    #[cfg(windows)]
    return std::os::windows::fs::symlink_file(target, link).is_ok();
    #[cfg(unix)]
    return std::os::unix::fs::symlink(target, link).is_ok();
    #[cfg(not(any(windows, unix)))]
    return false;
}
