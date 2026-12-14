//! M6.1122: a few groups of pictures (GOPs) of an MPEG-2 stream coded anew among the others, which stay as they are: what
//! is asked of those that are to be decoded for it, and what the new pictures take over from them, so that the stream is
//! shown as it was: the fields of each picture (the pulldown of film, which field comes first) and what a sequence header
//! says, which is the same in all of a stream but for the quantiser matrices (ISO/IEC 13818-2, 6.1.1.6).

use crate::opening::{FRAME_PICTURE, Headers, TYPE_I, headers, next_start_code, set_flags, units};

/// How a picture is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shown {
    /// Its top field first.
    pub top_first: bool,
    /// Its first field once more.
    pub repeats: bool,
    /// Its fields are of one moment.
    pub progressive: bool,
}

impl Shown {
    /// The fields it is shown for.
    #[must_use]
    pub fn fields(self) -> i64 {
        if self.repeats { 3 } else { 2 }
    }
}

/// A GOP of MPEG-2 video, from its headers up to the next one's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Gop {
    /// Its pictures, in the order they are shown in.
    pub shown: Vec<Shown>,
    /// How many of them are shown before the first one that is coded and need the GOP before it: 0 in a closed one.
    pub leading: usize,
    /// The bytes of its first coded picture.
    pub first_bytes: usize,
    /// Where its group header starts: what is before it is a sequence header with its extensions, or nothing.
    pub group: usize,
}

impl Gop {
    /// What `gop` is. `None` when its pictures cannot be told one by one: MPEG-1 video, fields coded as pictures, a GOP
    /// that does not start with an I picture, or pictures not numbered as they have to be.
    #[must_use]
    pub fn of(gop: &[u8]) -> Option<Self> {
        let units = units(gop, usize::MAX);
        let found: Vec<Headers> = units
            .iter()
            .map(|unit| headers(unit))
            .collect::<Option<_>>()?;
        let first = found.first().filter(|first| first.kind == TYPE_I)?;
        // (The byte after the 24 bits of the time code's start: its last bit, closed_gop and broken_link.)
        let group = first.gop?;
        let is_closed = gop.get(group.checked_add(3)?)? & 0x40 != 0;
        let mut shown = vec![None; found.len()];
        for (index, picture) in found.iter().enumerate() {
            if picture.structure != FRAME_PICTURE || picture.gop.is_some() != (index == 0) {
                return None;
            }
            let place = shown.get_mut(usize::from(picture.temporal_reference))?;
            if place.is_some() {
                return None;
            }
            *place = Some(Shown {
                top_first: picture.top_field_first,
                repeats: picture.repeat_first_field,
                progressive: picture.progressive_frame,
            });
        }
        let leading = if is_closed {
            0
        } else {
            usize::from(first.temporal_reference)
        };
        Some(Self {
            shown: shown.into_iter().collect::<Option<_>>()?,
            leading,
            first_bytes: units.first()?.len(),
            group: group.checked_sub(4)?,
        })
    }
}

/// `gop` as it is to be decoded to be coded anew: each picture shown for one frame, whatever the pulldown, so that they are
/// counted one by one; and without the sequence display extension, as the new pictures have none either, so that colours and
/// shape go over as they are stored. With `progressive` its pictures say that their fields are of one moment, to be coded as
/// whole frames: a picture that shows a field once more has to be (6.3.10).
#[must_use]
pub fn one_frame_each(gop: &[u8], progressive: bool) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(gop.len());
    for unit in units(gop, usize::MAX) {
        let mut unit = unit.to_vec();
        let found = headers(&unit)?;
        set_flags(&mut unit, &found, (found.top_field_first, false))?;
        if progressive {
            set_progressive(&mut unit, &found, true)?;
        }
        let mut at = 0;
        while let Some((start, code)) = next_start_code(&unit, at) {
            let body = start.checked_add(4)?;
            if start >= found.picture {
                break;
            }
            let is_display = code == 0xB5 && unit.get(body).is_some_and(|byte| byte >> 4 == 2);
            at = body;
            if is_display {
                let (end, _) = next_start_code(&unit, body)?;
                let _ = unit.drain(start..end).count();
                at = start;
            }
        }
        out.extend(unit);
    }
    Some(out)
}

/// Writes progressive_frame into the picture in `unit`, whose headers are at `found`, and chroma_420_type, which is the same in
/// 4:2:0 (6.3.10).
fn set_progressive(unit: &mut [u8], found: &Headers, progressive: bool) -> Option<()> {
    let chroma = unit.get_mut(found.picture_extension.checked_add(3)?)?;
    *chroma = (*chroma & !0x01) | u8::from(progressive);
    let frame = unit.get_mut(found.picture_extension.checked_add(4)?)?;
    *frame = (*frame & !0x80) | (u8::from(progressive) << 7);
    Some(())
}

/// Has the pictures of `stream`, whole GOPs as [`crate::Encoder`] makes them, shown as `shown` says, in the order they are
/// shown in, and its sequence headers say what `like` says, the sequence header (with its extensions) of the stream they
/// stand in; their quantiser matrices and their profile stay their own. `None` when there are not as many pictures, or a header is missing.
#[must_use]
pub fn show_as(stream: &mut [u8], shown: &[Shown], like: &[u8]) -> Option<()> {
    /// The bytes of a sequence header up to its matrices, and of a sequence extension.
    const SEQUENCE: usize = 8;
    const EXTENSION: usize = 6;
    let (mut sequence, mut extension) = (None, None);
    let mut at = 0;
    while let Some((start, code)) = next_start_code(like, at) {
        let body = start.checked_add(4)?;
        match code {
            0xB3 => sequence = like.get(body..body.checked_add(SEQUENCE)?),
            0xB5 if like.get(body).is_some_and(|byte| byte >> 4 == 1) => {
                extension = like.get(body..body.checked_add(EXTENSION)?);
            }
            0x00 => break,
            _ => {}
        }
        at = body;
    }
    let (sequence, extension) = (sequence?, extension?);

    let lengths: Vec<usize> = units(stream, usize::MAX)
        .iter()
        .map(|unit| unit.len())
        .collect();
    let mut rest = stream;
    // The pictures before the GOP, as they are shown, and in it so far.
    let (mut before, mut pictures) = (0_usize, 0_usize);
    for length in lengths {
        let (unit, after) = rest.split_at_mut_checked(length)?;
        rest = after;
        let found = headers(unit)?;
        if found.gop.is_some() {
            before = before.checked_add(std::mem::take(&mut pictures))?;
        }
        pictures = pictures.checked_add(1)?;
        let place = before.checked_add(usize::from(found.temporal_reference))?;
        let picture = shown.get(place)?;
        set_flags(unit, &found, (picture.top_first, picture.repeats))?;
        // (frame_pred_frame_dct: one whose fields are coded apart is none of one moment.)
        let frame_only = unit.get(found.picture_extension.checked_add(3)?)? & 0x40 != 0;
        set_progressive(unit, &found, picture.progressive && frame_only)?;
        if let Some(own) = found.sequence {
            let own = unit.get_mut(own..own.checked_add(SEQUENCE)?)?;
            // (The last two bits: whether the matrices follow.)
            let matrices = own.last()? & 0x03;
            own.copy_from_slice(sequence);
            let last = own.last_mut()?;
            *last = (*last & !0x03) | matrices;
            let own = found.sequence_extension?;
            let own = unit.get_mut(own..own.checked_add(EXTENSION)?)?;
            // (The first twelve bits: the extension's number and the profile and level.)
            let (first, second) = (*own.first()?, *own.get(1)?);
            own.copy_from_slice(extension);
            *own.first_mut()? = first;
            let level = own.get_mut(1)?;
            *level = (*level & 0x0F) | (second & 0xF0);
        }
    }
    (before.checked_add(pictures)? == shown.len()).then_some(())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::{Gop, Shown, one_frame_each, show_as};
    use crate::encoder::{Encoder, EncoderConfig, Format, GopStart};
    use crate::{Frame420, Standard};

    /// GOPs of twelve flat pictures, open but the first; film with `pulldown`.
    fn gops(pulldown: bool, wide: bool) -> Vec<Vec<u8>> {
        let mut encoder = Encoder::new(EncoderConfig {
            standard: Standard::Ntsc,
            gop_size: 12,
            bitrate: 4_000_000,
            max_bitrate: 8_000_000,
            wide,
            format: Format::Sd,
            pulldown,
        })
        .unwrap();
        encoder.set_b_frames(2);
        encoder.set_open_gops(true);
        let mut coded = Vec::new();
        for index in 0..36_u8 {
            let start = match index {
                0 => GopStart::Closed,
                12 | 24 => GopStart::Open,
                _ => GopStart::Continue,
            };
            let picture = Frame420 {
                width: 720,
                height: 480,
                y: vec![40 + index * 4; 720 * 480],
                cb: vec![128; 360 * 240],
                cr: vec![128; 360 * 240],
            };
            coded.extend(encoder.push(&picture, start).unwrap());
        }
        coded.extend(encoder.flush().unwrap());
        let mut gops: Vec<Vec<u8>> = Vec::new();
        for picture in coded {
            if picture.gop_start {
                gops.push(Vec::new());
            }
            gops.last_mut().unwrap().extend(picture.data);
        }
        gops
    }

    #[test]
    fn a_gop_is_told_by_its_headers() {
        let film = gops(true, false);
        let found: Vec<Gop> = film.iter().map(|gop| Gop::of(gop).unwrap()).collect();
        let pictures: Vec<usize> = found.iter().map(|gop| gop.shown.len()).collect();
        assert_eq!(pictures, [10, 12, 14]);
        assert_eq!(
            found.iter().map(|gop| gop.leading).collect::<Vec<_>>(),
            [0, 2, 2]
        );
        // 3:2 pulldown in the order they are shown.
        let shown: Vec<Shown> = found.iter().flat_map(|gop| gop.shown.clone()).collect();
        let fields: Vec<i64> = shown.iter().map(|picture| picture.fields()).collect();
        assert_eq!(fields, [3, 2].repeat(18));
        for pair in shown.windows(2) {
            // The next one starts with the field that comes after its last.
            assert_eq!(pair[1].top_first, pair[0].top_first != pair[0].repeats);
        }
        // Without its first picture, cut off in the headers, or with a picture missing it is none.
        let gop = &film[1];
        let second = gop.len() - found[1].first_bytes;
        assert_eq!(Gop::of(&gop[gop.len() - second..]), None);
        for end in 0..60 {
            assert_eq!(Gop::of(&gop[..end]), None, "{end}");
        }
        assert_eq!(Gop::of(&[]), None);
    }

    #[test]
    fn pictures_are_shown_as_others_were() {
        let (film, plain) = (gops(true, true), gops(false, false).concat());
        let shown: Vec<Shown> = film
            .iter()
            .flat_map(|gop| Gop::of(gop).unwrap().shown)
            .collect();
        let mut made = plain.clone();
        show_as(&mut made, &shown, &film[0]).unwrap();
        assert_eq!(made.len(), plain.len());
        let units = crate::opening::units(&made, usize::MAX);
        let headers: Vec<_> = units
            .iter()
            .map(|unit| crate::opening::headers(unit).unwrap())
            .collect();
        // The aspect of the others' sequence header (16:9), and their pulldown, picture for picture.
        let first = headers[0].sequence.unwrap();
        assert_eq!(made[first + 3] >> 4, 3);
        assert_eq!(plain[first + 3] >> 4, 2);
        let mut again = Vec::new();
        let mut gop: Vec<(u16, Shown)> = Vec::new();
        for picture in headers.iter().chain(headers.first()) {
            if picture.gop.is_some() {
                gop.sort_by_key(|(number, _)| *number);
                again.extend(gop.drain(..).map(|(_, shown)| shown));
            }
            let shown = Shown {
                top_first: picture.top_field_first,
                repeats: picture.repeat_first_field,
                progressive: picture.progressive_frame,
            };
            gop.push((picture.temporal_reference, shown));
        }
        assert_eq!(again, shown);
        // Not for another number of pictures, nor without a header to go by.
        assert_eq!(show_as(&mut made, &shown[1..], &film[0]), None);
        assert_eq!(
            show_as(
                &mut made,
                &[shown.clone(), shown.clone()].concat(),
                &film[0]
            ),
            None
        );
        assert_eq!(show_as(&mut made, &shown, &[]), None);
    }

    #[test]
    fn each_picture_is_decoded_for_one_frame() {
        let film = gops(true, false);
        // A sequence display extension behind the sequence extension.
        let gop = &film[1];
        let at = Gop::of(gop).unwrap().group;
        let display = [0, 0, 1, 0xB5, 0x2B, 5, 5, 5, 0x2D, 0x02, 0x1E, 0];
        let with: Vec<u8> = [&gop[..at], &display, &gop[at..]].concat();
        assert_eq!(Gop::of(&with).unwrap().shown, Gop::of(gop).unwrap().shown);
        for progressive in [false, true] {
            let made = one_frame_each(&with, progressive).unwrap();
            assert_eq!(made.len(), gop.len());
            let found = Gop::of(&made).unwrap();
            assert_eq!((found.shown.len(), found.leading), (12, 2));
            assert!(found.shown.iter().all(|picture| picture.fields() == 2));
        }
        let interlaced = gops(false, false);
        let made = one_frame_each(&interlaced[0], false).unwrap();
        assert!(made == interlaced[0]);
    }
}
