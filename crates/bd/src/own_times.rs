//! M6.1158: when the pictures of recordings that go on a Blu-ray as they are are decoded.
//!
//! A file says when a picture is shown, and it is decoded as many pictures earlier as the recording's order asks for. A
//! recording that says what buffer it needs says that too, picture by picture (`dpb_output_delay`), and the times of the
//! packets have to be the same (ITU-T H.222.0 2.4.3.7). x264 counts on two pictures waiting for others (a B picture that others
//! refer to), also in a recording where never more than one does: each of its pictures was decoded a picture later on the disc
//! than it says itself.

use disccraft_transcode::h264_joins::shown_after;

use super::chapter_gops::Part;
use super::hd::{HdReader, HdSource, frame_of_90k, frame_to_90k};

/// The most pictures a decoder keeps.
const MOST_KEPT: i64 = 16;

/// The parts of a title of `rate` with the pictures of its recordings, which go on the disc as they are, decoded when they say
/// themselves. A title with a recording that says nothing stays as it is. M6.1165: what is encoded says nothing: it is decoded
/// in time for the recording behind it ([`super::hd::join_hd_clips`]).
pub(crate) fn as_they_say(mut parts: Vec<Part>, rate: (u32, u32)) -> Vec<Part> {
    let sooner = parts.iter().map(|part| match part.0 {
        HdSource::Encoded(_) => Some(0),
        _ => sooner(part, rate),
    });
    let Some(sooner) = sooner.collect::<Option<Vec<i64>>>() else {
        return parts;
    };
    for ((_, units), frames) in parts.iter_mut().zip(sooner) {
        for unit in units {
            let moved = frame_of_90k(unit.dts, rate)
                .and_then(|frame| frame_to_90k(frame.checked_sub(frames)?, rate));
            unit.dts = moved.unwrap_or(unit.dts);
        }
    }
    parts
}

/// How many pictures sooner the pictures of `part` are decoded by their own messages. `None` when they do not say, and not all
/// of those looked at say the same.
fn sooner((source, units): &Part, rate: (u32, u32)) -> Option<i64> {
    let reader = HdReader::of(vec![(0, 0, source.clone())], units);
    let first = reader.read_coded(0).ok()?;
    let last = units.len().checked_sub(1)?;
    let mut found = None;
    // (The first one of a recording cut at an open group may have been moved: it counts only alone.)
    for at in [last.min(1), last / 2, last] {
        let unit = units.get(at)?;
        let said = shown_after(&first, &reader.read_coded(at).ok()?)?;
        let frames = frame_of_90k(said, rate)?;
        let own = frame_of_90k(unit.pts, rate)?.checked_sub(frame_of_90k(unit.dts, rate)?)?;
        let sooner = frames.checked_sub(own)?;
        if *found.get_or_insert(sooner) != sooner {
            return None;
        }
    }
    found.filter(|frames| (0..=MOST_KEPT).contains(frames))
}
