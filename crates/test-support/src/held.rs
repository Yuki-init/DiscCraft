//! A file held open for a moment by another thread, as a virus scanner, the search indexer or a player opens one
//! (M6.1189).

use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

/// What the holder lets others do with the file meanwhile (the `FILE_SHARE_*` bits of Windows).
pub mod share {
    /// Reading it only: writing, renaming and removing it are refused ("used by another process", os error 32).
    pub const READ: u32 = 0x1;
    /// Reading and writing it (as a virus scanner does): renaming and removing it are refused.
    pub const READ_WRITE: u32 = 0x3;
}

/// A file opened by another thread, until [`Held::release`], the time it was held for or the value's end.
#[derive(Debug)]
pub struct Held {
    release: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

/// `path` opened for reading by another thread, sharing `share` with others, for `most` at most.
///
/// # Errors
///
/// When `path` cannot be opened so.
pub fn hold(path: &Path, share: u32, most: Duration) -> std::io::Result<Held> {
    use std::os::windows::fs::OpenOptionsExt as _;
    let held = std::fs::OpenOptions::new()
        .read(true)
        .share_mode(share)
        .open(path)?;
    let (release, released) = channel::<()>();
    let thread = std::thread::spawn(move || {
        let _ = released.recv_timeout(most);
        drop(held);
    });
    Ok(Held {
        release: Some(release),
        thread: Some(thread),
    })
}

impl Held {
    /// Lets the file go now (it is when this returns).
    pub fn release(mut self) {
        self.let_go();
    }

    fn let_go(&mut self) {
        if let Some(release) = self.release.take() {
            let _ = release.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Held {
    fn drop(&mut self) {
        self.let_go();
    }
}
