//! Finding the programs of the other Craft apps (M6.1134).

use std::ffi::OsStr;
use std::path::PathBuf;

/// The program file `program` in the first folder of the PATH that has it.
///
/// Only folders with a full path count. An empty entry (`;;`, common on Windows) or a relative one means the folder a
/// program was started in, and DiscCraft opened by a double-click on a project starts in that project's folder: a
/// `photocraft.exe` somebody put beside the project would have been run.
#[must_use]
pub fn program_on_path(program: &str) -> Option<PathBuf> {
    on_path(&std::env::var_os("PATH")?, program)
}

fn on_path(folders: &OsStr, program: &str) -> Option<PathBuf> {
    std::env::split_paths(folders)
        .filter(|folder| folder.is_absolute())
        .map(|folder| folder.join(program))
        .find(|file| file.is_file())
}

#[cfg(test)]
mod tests {
    use super::on_path;
    use std::path::{Path, PathBuf};

    /// M6.1134: no program is taken from the folder DiscCraft was started in (here the crate's, which holds a
    /// `Cargo.toml`).
    #[test]
    fn a_program_is_not_looked_for_where_disccraft_was_started()
    -> Result<(), std::env::JoinPathsError> {
        assert!(Path::new("Cargo.toml").is_file());
        let own = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
        let around = ["", ".", "src/.."].map(PathBuf::from);
        let folders = std::env::join_paths(&around)?;
        assert_eq!(on_path(&folders, "Cargo.toml"), None);
        let folders = std::env::join_paths(around.iter().chain([&own]))?;
        assert_eq!(
            on_path(&folders, "Cargo.toml"),
            Some(own.join("Cargo.toml"))
        );
        Ok(())
    }
}
