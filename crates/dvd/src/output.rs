use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use crate::DvdError;

/// Create or clean `out_dir/VIDEO_TS` and return its path.
pub(crate) fn prepare_video_ts(out_dir: &Path) -> Result<PathBuf, DvdError> {
    let video_ts = out_dir.join("VIDEO_TS");

    match fs::metadata(&video_ts) {
        Ok(metadata) => {
            if !metadata.is_dir() {
                return Err(DvdError::Invalid(format!(
                    "{} is not a directory",
                    video_ts.display()
                )));
            }
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            fs::create_dir_all(&video_ts).map_err(|err| crate::io_error(&video_ts, err))?;
        }
        Err(err) => return Err(crate::io_error(&video_ts, err)),
    }

    clean_video_ts(&video_ts)?;
    Ok(video_ts)
}

/// Write one file and return its byte length. M6.1189: again while another program reads the one there for a moment
/// ([`disccraft_project::retried`]).
pub(crate) fn write_file(path: &Path, bytes: &[u8]) -> Result<u64, DvdError> {
    disccraft_project::retried(path, || fs::write(path, bytes))
        .map_err(|err| crate::io_error(path, err))?;
    u64::try_from(bytes.len()).map_err(|_| DvdError::Invalid("file too large".to_string()))
}

/// Return a file size in bytes.
pub(crate) fn file_size(path: &Path) -> Result<u64, DvdError> {
    fs::metadata(path)
        .map(|metadata| metadata.len())
        .map_err(|err| crate::io_error(path, err))
}

fn clean_video_ts(dir: &Path) -> Result<(), DvdError> {
    let entries = fs::read_dir(dir).map_err(|err| crate::io_error(dir, err))?;

    for entry in entries {
        let entry = entry.map_err(|err| crate::io_error(dir, err))?;
        let file_type = entry.file_type().map_err(|err| crate::io_error(dir, err))?;
        if !file_type.is_file() {
            continue;
        }

        let name = entry.file_name().to_string_lossy().into_owned();
        if !is_cleanup_target(&name) {
            continue;
        }

        let path = entry.path();
        // M6.1189: the last build's files, which a virus scanner, the search indexer or a player may be reading for a
        // moment.
        disccraft_project::retried(&path, || fs::remove_file(&path))
            .map_err(|err| crate::io_error(&path, err))?;
    }

    Ok(())
}

fn is_cleanup_target(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();

    if upper == "VIDEO_TS.IFO" || upper == "VIDEO_TS.BUP" || upper == "VIDEO_TS.VOB" {
        return true;
    }

    let Some(rest) = upper.strip_prefix("VTS_") else {
        return false;
    };
    let Some((nums, ext)) = rest.split_once('.') else {
        return false;
    };
    if ext != "IFO" && ext != "BUP" && ext != "VOB" {
        return false;
    }

    let Some((vts, file)) = nums.split_once('_') else {
        return false;
    };

    !vts.is_empty()
        && vts.bytes().all(|b| b.is_ascii_digit())
        && !file.is_empty()
        && file.bytes().all(|b| b.is_ascii_digit())
}

#[cfg(all(test, windows))]
mod tests {
    use super::{prepare_video_ts, write_file};
    use disccraft_test_support::TempDir;
    use disccraft_test_support::held::{hold, share};
    use std::error::Error;
    use std::fs;
    use std::time::Duration;

    /// M6.1189: the last build's files in VIDEO_TS, read for a moment by another program when the next build starts
    /// (a virus scanner, the search indexer), are removed and written again once it lets go. Before, the build
    /// stopped: "used by another process".
    #[test]
    fn the_last_builds_files_held_for_a_moment_are_replaced() -> Result<(), Box<dyn Error>> {
        let dir = TempDir::new("video-ts-held")?;
        let video_ts = dir.join("VIDEO_TS");
        fs::create_dir_all(&video_ts)?;
        let vob = video_ts.join("VTS_01_1.VOB");
        fs::write(&vob, b"last build")?;
        let held = hold(&vob, share::READ_WRITE, Duration::from_millis(300))?;
        prepare_video_ts(&dir)?;
        assert!(!vob.exists());
        held.release();
        let ifo = video_ts.join("VTS_01_0.IFO");
        fs::write(&ifo, b"last build")?;
        let held = hold(&ifo, share::READ, Duration::from_millis(300))?;
        assert_eq!(write_file(&ifo, b"this build")?, 10);
        assert_eq!(fs::read(&ifo)?, b"this build");
        held.release();
        Ok(())
    }
}
