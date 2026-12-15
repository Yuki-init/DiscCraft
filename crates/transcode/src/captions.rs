//! M6.1126: captions of a recording that are text, whichever way they were sent ([`crate::arib_captions`],
//! [`crate::teletext`]): what is on the screen from each time on becomes subtitles with a beginning and an end.

/// The longest a caption stays, in 90 kHz. A receiver that gets nothing for three minutes starts anew (ARIB TR-B14, volume
/// 3, section 4); for teletext, whose standard has no such rule, it is the same.
const LONGEST: i64 = 180 * 90_000;

/// What is on the screen from a time on (90 kHz), as text, and how many characters of it are not known.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Screen {
    pub(crate) from: i64,
    /// Empty: nothing is shown.
    pub(crate) text: String,
    pub(crate) unknown: usize,
}

/// A caption: its times in 90 kHz, and its lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Caption {
    pub(crate) from: i64,
    pub(crate) to: i64,
    pub(crate) text: String,
}

/// The captions that the screens `shown` make, and how many characters of them are not known. Each stays until the next
/// one, but not longer than the video, which ends at `end`.
pub(crate) fn captions(mut shown: Vec<Screen>, end: i64) -> (Vec<Caption>, usize) {
    // (A clock that is set back: they come in the order of their times.)
    shown.sort_by_key(|screen| screen.from);
    let ends: Vec<i64> = shown.iter().skip(1).map(|next| next.from).collect();
    let mut captions: Vec<Caption> = Vec::new();
    let mut unknown = 0usize;
    for (screen, next) in shown.into_iter().zip(ends.into_iter().chain([i64::MAX])) {
        let to = next.min(screen.from.saturating_add(LONGEST)).min(end);
        let from = screen.from.max(0);
        if screen.text.is_empty() || to <= from {
            continue;
        }
        match captions.last_mut() {
            // The same once more is the same one.
            Some(last) if last.to == from && last.text == screen.text => last.to = to,
            _ => {
                unknown += screen.unknown;
                captions.push(Caption {
                    from,
                    to,
                    text: screen.text,
                });
            }
        }
    }
    (captions, unknown)
}

/// The lines `text`, with their place in front as SubRip files give it when that is not the bottom. `foot`: how far down
/// the foot of the last line is, in percent of the screen's height.
pub(crate) fn placed(text: &str, foot: i32) -> String {
    let place = match foot {
        _ if text.is_empty() => "",
        ..=45 => "{\\an8}",
        46..=70 => "{\\an5}",
        _ => "",
    };
    format!("{place}{text}")
}
