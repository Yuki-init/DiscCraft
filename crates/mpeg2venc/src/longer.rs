//! M6.1082: an MPEG-2 stream whose pictures are shown longer, or one fewer of them, at the end of a group of pictures. A
//! recording that was paused, or lost packets, has no pictures for a while, and clips joined by copying start a little
//! after the end of the one before, or on its last picture. Copied to a disc, the pictures follow one another: what comes
//! after is early by all that is missing. So the last picture before such a place goes on being shown ([`hold_end`],
//! [`hold_still`]), or the group there has one picture less ([`without_last`]).

use super::held::{HeldPicture, hold_start};
use super::opening::{
    FRAME_PICTURE, Headers, TYPE_B, TYPE_I, headers, macroblocks, next_start_code, renumber,
    repeat_picture, set_flags,
};
use crate::encoder::{Encoder, EncoderConfig, Format};
use crate::{Frame420, Standard};

/// The headers of the pictures of the group `gop` (decoding order, each with the headers before it), all of which are
/// frames.
fn all_headers(gop: &[&[u8]]) -> Option<Vec<Headers>> {
    let found: Vec<Headers> = gop
        .iter()
        .map(|unit| headers(unit))
        .collect::<Option<_>>()?;
    let are_frames = found.iter().all(|one| one.structure == FRAME_PICTURE);
    are_frames.then_some(found)
}

/// The picture of the group shown last, if it is the I or P picture decoded last: what a P picture after it repeats.
fn last_shown(found: &[Headers]) -> Option<Headers> {
    let reference = *found.iter().rfind(|one| one.kind != TYPE_B)?;
    let is_last = found
        .iter()
        .all(|one| one.temporal_reference <= reference.temporal_reference);
    is_last.then_some(reference)
}

/// Whether the picture shown after `last` starts with its top field: the fields go on in turn.
fn next_starts_with_top(last: &Headers) -> bool {
    last.top_field_first != last.repeat_first_field
}

/// `count` pictures, to be decoded and shown after the group of pictures `gop` (all of it, decoding order, each with the
/// headers before it), that go on showing its last one. `sequence` is a unit of the stream with a sequence header.
///
/// `None` when it cannot be done: the pictures are fields, or the one shown last is not the last that others refer to.
#[must_use]
pub fn hold_end(gop: &[&[u8]], sequence: &[u8], count: usize) -> Option<Vec<HeldPicture>> {
    let last = last_shown(&all_headers(gop)?)?;
    let top = next_starts_with_top(&last);
    let stream = headers(sequence)?;
    let size = macroblocks(
        sequence.get(stream.sequence?..)?,
        sequence.get(stream.sequence_extension?..)?,
    )?;
    (1..=count)
        .map(|after| {
            let number = last
                .temporal_reference
                .checked_add(u16::try_from(after).ok()?)
                .filter(|number| *number <= 0x3FF)?;
            let flags = (top, false, last.progressive_frame);
            Some(HeldPicture {
                data: repeat_picture(number, last.vbv_delay, flags, size),
                starts_gop: false,
            })
        })
        .collect()
}

/// `count` pictures that show `still` (a frame of the stream's size), to be decoded and shown after the group of pictures
/// `gop` ([`hold_end`]): in groups of at most `longest` pictures, each an I picture of at most `most` bytes and P pictures
/// that repeat it, with the sequence headers of the stream (those in the unit `sequence`).
///
/// `None` when it cannot be done: the frame has another size, or the stream is not one of frames in 4:2:0.
#[must_use]
pub fn hold_still(
    gop: &[&[u8]],
    sequence: &[u8],
    still: &Frame420,
    (count, longest): (usize, usize),
    most: usize,
) -> Option<Vec<HeldPicture>> {
    let found = all_headers(gop)?;
    let last = found.iter().max_by_key(|one| one.temporal_reference)?;
    let picture = still_unit(still, sequence, next_starts_with_top(last), most)?;
    let groups = count.div_ceil(longest.max(1));
    let mut out = Vec::with_capacity(count);
    for group in 0..groups {
        // Groups of about the same length.
        let end = |group: usize| count.saturating_mul(group) / groups;
        let length = end(group.saturating_add(1)).saturating_sub(end(group));
        out.extend(hold_start(&[&picture], 1, length.checked_sub(1)?, longest)?);
    }
    Some(out)
}

/// `still` as a group of one I picture of the stream whose sequence headers are in the unit `sequence`.
fn still_unit(still: &Frame420, sequence: &[u8], top: bool, most: usize) -> Option<Vec<u8>> {
    const SEQUENCE_END: &[u8] = &[0, 0, 1, 0xB7];
    /// A sequence header up to its matrices' flags, and a sequence extension (13818-2 6.2.2.1 and 6.2.2.3).
    const HEADER: usize = 8;
    const EXTENSION: usize = 6;
    let stream = headers(sequence)?;
    let (from, extension) = (stream.sequence?, stream.sequence_extension?);
    let header = sequence.get(from..from.checked_add(HEADER)?)?;
    let extension = sequence.get(extension..extension.checked_add(EXTENSION)?)?;
    let (columns, rows) = macroblocks(header, extension)?;
    // (The rows of a size such as 352 x 240 are a whole number in each field: there are lines that are not shown.)
    let lines = u16::from(rows).checked_mul(16)?;
    if u32::from(still.width) != columns.checked_mul(16)? || still.height > lines {
        return None;
    }
    let standard = match header.get(3)? & 0x0F {
        3 => Standard::Pal,
        4 => Standard::Ntsc,
        _ => return None,
    };
    let config = EncoderConfig {
        standard,
        gop_size: 1,
        bitrate: crate::STILL_RATE,
        max_bitrate: crate::STILL_RATE,
        wide: false,
        format: Format::Sd,
        pulldown: false,
    };
    let mut encoder = Encoder::new(config).ok()?;
    encoder.set_size((still.width, lines));
    let mut unit = encoder.encode_still(&with_lines(still, lines), most).ok()?;
    if unit.ends_with(SEQUENCE_END) {
        unit.truncate(unit.len().checked_sub(SEQUENCE_END.len())?);
    }
    // The stream's own headers, but for the matrices, which are the still's: the next sequence header says the stream's
    // again.
    let made = headers(&unit)?;
    let (to, to_extension) = (made.sequence?, made.sequence_extension?);
    let own = unit.get_mut(to..to.checked_add(HEADER)?)?;
    let matrices = own.last()? & 0x03;
    own.copy_from_slice(header);
    let flags = own.last_mut()?;
    *flags = (*flags & !0x03) | matrices;
    let end = to_extension.checked_add(EXTENSION)?;
    let own = unit.get_mut(to_extension..end)?;
    // (Another chroma format: the picture would be coded otherwise. It is a progressive frame, as those of a sequence of
    // nothing else are, where no field is the first.)
    if (own.get(1)? ^ extension.get(1)?) & 0x06 != 0 {
        return None;
    }
    let is_progressive = extension.get(1)? & 0x08 != 0;
    own.copy_from_slice(extension);
    set_flags(&mut unit, &made, (top && !is_progressive, false))?;
    if let Some(display) = display_extension(sequence) {
        let _ = unit.splice(end..end, display.iter().copied());
    }
    Some(unit)
}

/// The sequence display extension of a unit, with its start code.
fn display_extension(unit: &[u8]) -> Option<&[u8]> {
    let mut at = 0;
    loop {
        let (start, code) = next_start_code(unit, at)?;
        let body = start.checked_add(4)?;
        match code {
            // (A group's or a picture's header: those of the sequence are over.)
            0xB8 | 0x00..=0xAF => return None,
            0xB5 if unit.get(body)? >> 4 == 2 => {
                let (end, _) = next_start_code(unit, body)?;
                return unit.get(start..end);
            }
            _ => at = body,
        }
    }
}

/// `frame` with as many lines as it is coded in: its last one again.
fn with_lines(frame: &Frame420, lines: u16) -> Frame420 {
    let more = |plane: &[u8], width: u16, lines: u16| {
        let width = usize::from(width).max(1);
        let size = width.saturating_mul(usize::from(lines));
        let last = plane.chunks_exact(width).next_back().unwrap_or_default();
        let mut plane = plane.to_vec();
        while plane.len() < size && !last.is_empty() {
            plane.extend_from_slice(last);
        }
        plane
    };
    Frame420 {
        width: frame.width,
        height: lines,
        y: more(&frame.y, frame.width, lines),
        cb: more(&frame.cb, frame.width / 2, lines / 2),
        cr: more(&frame.cr, frame.width / 2, lines / 2),
    }
}

/// The group of pictures `gop` (all of it, decoding order, each with the headers before it) without the picture decoded
/// last, which no other of the group refers to: the numbers of the others that are changed, and their new bytes.
/// `next_is_closed`: the group after it does not refer to it either.
///
/// `None` when it cannot be done: it is the group's only one, shown for three fields, or others refer to it.
#[must_use]
pub fn without_last(gop: &[&[u8]], next_is_closed: bool) -> Option<Vec<(usize, Vec<u8>)>> {
    let found = all_headers(gop)?;
    let (last, others) = found.split_last()?;
    if others.is_empty()
        || last.kind == TYPE_I
        || (last.kind != TYPE_B && !next_is_closed)
        || last.repeat_first_field
    {
        return None;
    }
    let after = |one: &Headers| one.temporal_reference > last.temporal_reference;
    let mut changed = Vec::new();
    for (number, (one, unit)) in others.iter().zip(gop).enumerate() {
        if after(one) {
            let mut unit = unit.to_vec();
            renumber(&mut unit, one, one.temporal_reference.checked_sub(1)?)?;
            changed.push((number, unit));
        }
    }
    Some(changed)
}

/// A picture of a group of pictures in which some are shown for longer ([`hold_within`]), with the headers before it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GroupPicture {
    /// Which picture of the group it is (decoding order), numbered anew; `None` for one that repeats another.
    pub own: Option<usize>,
    /// Its number in the order the group's are shown in.
    pub number: u16,
    /// Its bytes.
    pub data: Vec<u8>,
}

/// M6.1190: the group of pictures `gop` (all of it, decoding order, each picture with the headers before it), in which the
/// pictures of `holds` are shown for longer: (the place of one in the order a decoder shows them, from 0; how many frames
/// more). Packets lost in the middle of a group leave its other pictures early on a disc, where one follows the other.
///
/// An I or P picture is repeated by P pictures of no motion (ISO/IEC 13818-2 7.6.6: exactly its samples), decoded before
/// the next I or P picture: the B pictures between the two refer to the last of them, which has the same samples. A B
/// picture, which no other refers to, is decoded again right after itself, without its user data (captions would be said
/// twice). Every picture is numbered in the order a decoder shows them (`temporal_reference`; where an I or P picture was
/// lost, the numbers did not say it), and the fields go on in turn: one put in is shown for two fields, from the one after
/// the last field of the picture before it. `sequence` is a unit of the stream with a sequence header.
///
/// `None` when it cannot be done: the pictures are fields, an I or P picture held is the last one of the group (what is
/// shown after it in the next group might refer to it: [`hold_end`] is for it), or more than 1024 would be numbered.
#[must_use]
pub fn hold_within(
    gop: &[&[u8]],
    sequence: &[u8],
    holds: &[(usize, usize)],
) -> Option<Vec<GroupPicture>> {
    let found = all_headers(gop)?;
    let stream = headers(sequence)?;
    let extension = sequence.get(stream.sequence_extension?..)?;
    let size = macroblocks(sequence.get(stream.sequence?..)?, extension)?;
    // (Each picture of a progressive sequence is one frame shown once, unless it says otherwise.)
    let is_progressive = extension.get(1)? & 0x08 != 0;
    let shown = as_decoders_show(&found);
    // How many frames more each picture (decoding order) is shown for, and the number each is shown as.
    let mut more = vec![0_usize; found.len()];
    for (at, count) in holds {
        let slot = more.get_mut(*shown.get(*at)?)?;
        *slot = slot.checked_add(*count)?;
    }
    let mut numbers = vec![0_u16; found.len()];
    let mut next = 0_u16;
    for at in &shown {
        *numbers.get_mut(*at)? = next;
        let held = u16::try_from(*more.get(*at)?).ok()?;
        next = next.checked_add(1)?.checked_add(held)?;
    }
    if next > 0x400 {
        return None;
    }
    let mut out = Vec::with_capacity(gop.len().saturating_add(more.iter().sum()));
    // The pictures that repeat an I or P picture, decoded before the next one.
    let mut waiting: Vec<GroupPicture> = Vec::new();
    for (at, (one, unit)) in found.iter().zip(gop).enumerate() {
        if one.kind != TYPE_B {
            out.append(&mut waiting);
        }
        let number = *numbers.get(at)?;
        let mut data = unit.to_vec();
        renumber(&mut data, one, number)?;
        out.push(GroupPicture {
            own: Some(at),
            number,
            data,
        });
        let top = next_starts_with_top(one) && !is_progressive;
        let bare = (one.kind == TYPE_B)
            .then(|| without_user_data(unit))
            .flatten();
        for after in 1..=*more.get(at)? {
            let number = number.checked_add(u16::try_from(after).ok()?)?;
            match &bare {
                Some(bare) => {
                    let (mut copy, found) = (bare.clone(), headers(bare)?);
                    renumber(&mut copy, &found, number)?;
                    set_flags(&mut copy, &found, (top, false))?;
                    out.push(GroupPicture {
                        own: None,
                        number,
                        data: copy,
                    });
                }
                None if one.kind == TYPE_B => return None,
                None => {
                    let flags = (top, false, one.progressive_frame);
                    waiting.push(GroupPicture {
                        own: None,
                        number,
                        data: repeat_picture(number, one.vbv_delay, flags, size),
                    });
                }
            }
        }
    }
    waiting.is_empty().then_some(out)
}

/// The pictures of a group (`found`, decoding order) in the order a decoder shows them: a B picture as soon as it is decoded,
/// an I or P picture when the next one is decoded (the last one: at the end). That is the order of their numbers, but where
/// an I or P picture was lost: the B pictures that were to be shown before it are shown before the one decoded before them.
fn as_decoders_show(found: &[Headers]) -> Vec<usize> {
    let (mut order, mut waiting) = (Vec::with_capacity(found.len()), None);
    for (at, one) in found.iter().enumerate() {
        if one.kind == TYPE_B {
            order.push(at);
        } else {
            order.extend(waiting.replace(at));
        }
    }
    order.extend(waiting);
    order
}

/// The picture in `unit` without the user data before it (captions), nor a sequence end after it.
fn without_user_data(unit: &[u8]) -> Option<Vec<u8>> {
    const USER_DATA: u8 = 0xB2;
    const SEQUENCE_END: u8 = 0xB7;
    let mut out = Vec::with_capacity(unit.len());
    let (mut kept, mut at) = (0_usize, 0_usize);
    while let Some((start, code)) = next_start_code(unit, at) {
        let body = start.checked_add(4)?;
        match code {
            USER_DATA | SEQUENCE_END => {
                out.extend_from_slice(unit.get(kept..start)?);
                kept = next_start_code(unit, body).map_or(unit.len(), |(end, _)| end);
                at = kept;
            }
            _ => at = body,
        }
    }
    out.extend_from_slice(unit.get(kept..)?);
    Some(out)
}
