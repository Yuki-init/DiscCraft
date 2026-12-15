//! M6.1173: the last picture of an MPEG-2 recording shown again, for the clip behind it to start where the timeline has it
//! (M6.1165), without a picture encoded for it.
//!
//! What a file of N pictures lacks of its place on the timeline was one I picture, encoded: a group of one picture between the
//! recordings, with a sequence header that says other rates than theirs. Where the file has no more pictures it shows the last
//! one again, and that takes a P picture without motion or residue behind the last group of the recording
//! ([`disccraft_mpeg2venc::hold_end`], as M6.1082 has them on a DVD): less than a kilobyte, exactly the same picture, the group
//! one longer, and the sequence header stays the recording's.

use std::path::Path;

use disccraft_transcode::hd::AccessUnit;

use super::chapter_gops::Part;
use super::hd::{HdReader, HdSource, frame_of_90k, frame_to_90k, frames_of, making};
use super::{BdError, invalid, io_error};

/// `count` more pictures of `rate` a second that show the last one of the recording `own`, kept in the cache file `path`.
///
/// `None` when it cannot be done (its last picture is not one that others refer to, or its pictures are fields), or its last
/// group of pictures would be longer than a second, and than its others.
pub(crate) fn shown_again(
    own: &Part,
    (count, rate): (u32, (u32, u32)),
    path: &Path,
) -> Result<Option<Part>, BdError> {
    let (_, units) = own;
    let Some((bytes, lengths)) = pictures(own, (count, rate)) else {
        return Ok(None);
    };
    // The frames after the recording's last picture is shown, and after its last unit is decoded.
    let out_of_range = || invalid("HD time stamp out of range");
    let shown = i64::try_from(frames_of(units, rate)).map_err(|_| out_of_range())?;
    let decoded = units.last().and_then(|unit| frame_of_90k(unit.dts, rate));
    let decoded = decoded
        .and_then(|frame| frame.checked_sub(shown)?.checked_add(1))
        .ok_or_else(out_of_range)?;
    let mut offset = 0_u64;
    let mut again = Vec::with_capacity(lengths.len());
    for (number, len) in (0_i64..).zip(lengths) {
        let time = |frame: i64| frame_to_90k(frame, rate).ok_or_else(out_of_range);
        again.push(AccessUnit {
            offset,
            len,
            pts: time(number)?,
            dts: time(decoded.saturating_add(number).min(number))?,
            keyframe: false,
        });
        offset = offset.saturating_add(len.into());
    }
    let lock = making(path);
    let _made_alone = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if std::fs::read(path).ok().as_ref() != Some(&bytes) {
        if let Some(folder) = path.parent() {
            std::fs::create_dir_all(folder).map_err(|error| io_error(folder, error))?;
        }
        let part = disccraft_project::part_of(path);
        std::fs::write(&part, &bytes).map_err(|error| io_error(&part, error))?;
        disccraft_project::finish_file(&part, path).map_err(|error| io_error(path, error))?;
    }
    Ok(Some((HdSource::Encoded(path.to_path_buf()), again)))
}

/// The bytes of the pictures of [`shown_again`], and how many each has.
fn pictures(own: &Part, (count, rate): (u32, (u32, u32))) -> Option<(Vec<u8>, Vec<u32>)> {
    let (source, units) = own;
    let last = units.iter().rposition(|unit| unit.keyframe)?;
    let count = usize::try_from(count).ok()?;
    let length = units.len().checked_sub(last)?.checked_add(count)?;
    let longest = (units.chunk_by(|_, next| !next.keyframe).map(<[_]>::len)).max()?;
    let second = usize::try_from(rate.0.div_ceil(rate.1.max(1))).ok()?;
    if length > longest.max(second) {
        return None;
    }
    let reader = HdReader::of(vec![(0, 0, source.clone())], units);
    let read = |unit: usize| reader.read_coded(unit).ok();
    let group = (last..units.len()).map(read).collect::<Option<Vec<_>>>()?;
    let group: Vec<&[u8]> = group.iter().map(Vec::as_slice).collect();
    let again = disccraft_mpeg2venc::hold_end(&group, &read(0)?, count)?;
    let lengths = again.iter().map(|one| u32::try_from(one.data.len()));
    let lengths = lengths.collect::<Result<_, _>>().ok()?;
    let bytes = again.into_iter().flat_map(|one| one.data).collect();
    Some((bytes, lengths))
}
