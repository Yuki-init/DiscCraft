//! M6.1096: which videos have wide or bright colours (HDR: HLG and PQ; BT.2020, Display P3), for the names of what was
//! made of them: it was made of their numbers taken for BT.709's, and is made again. Those of every other video keep
//! theirs. M6.1123: and which of them say that they are brighter than is taken for PQ otherwise ([`crate::bright_film`]).

use std::path::Path;

use disccraft_photo::WideColours;

/// What is remembered of a file: one of the next three. (M6.1123: "wide colours" did not say how bright they are.)
const FACT: &str = "colours";
const ORDINARY: &str = "ordinary";
const WIDE: &str = "wide";
const BRIGHT: &str = "bright";

/// What the colours of the video of `path` are, as it says itself or its file does. Opens the file the first time (a long one
/// takes seconds), and remembers it with the file's other facts. `None` for a file that cannot be opened.
fn colours(path: &Path) -> Option<&'static str> {
    if let Some(known) = crate::media_cache::fact(FACT, path) {
        let known = [WIDE, BRIGHT].into_iter().find(|kind| known == *kind);
        return Some(known.unwrap_or(ORDINARY));
    }
    let source = crate::source::Source::open(path).ok()?;
    let video = source.info().video.as_ref();
    let kind = if source.is_bright() {
        BRIGHT
    } else if video.is_some_and(|video| WideColours::of(video.color).is_some()) {
        WIDE
    } else {
        ORDINARY
    };
    crate::media_cache::remember(FACT, path, kind);
    Some(kind)
}

/// Whether the video of `path` has wide or bright colours, as it says itself or its file does. Opens the file the first
/// time (a long one takes seconds), and remembers it with the file's other facts. False for a file that cannot be opened,
/// and for one without video.
#[must_use]
pub fn has_wide_colours(path: &Path) -> bool {
    colours(path).is_some_and(|kind| kind != ORDINARY)
}

/// M6.1123: whether the video of `path` is an HDR film that says it has more light than is taken for one that says nothing:
/// what was made of it had its brightest parts white. Asked as [`has_wide_colours`] is.
#[must_use]
pub fn is_bright_film(path: &Path) -> bool {
    colours(path) == Some(BRIGHT)
}

/// Whether [`has_wide_colours`] answers at once: it is remembered, or the file is open (or cannot be).
#[must_use]
pub fn colours_known(path: &Path) -> bool {
    crate::media_cache::fact(FACT, path).is_some() || crate::media_open(path)
}
