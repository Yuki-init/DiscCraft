//! M6.1154: two fields of one picture of a film, which are all its lines, put together. Whether they are of one picture
//! is told by the comb that fields of two pictures have: the lines of the one between the other's do not fit them.

use std::sync::Arc;

use filmcraft_frame::{Chroma, PixelData, VideoFrame};

/// The blocks a picture is cut into, across and down.
const BLOCKS: (usize, usize) = (16, 9);
/// How many of them count: those where two fields fit less than others do by most.
const MOST: usize = 8;
/// The lines of the one field that are compared with the other's.
const LINES: usize = 270;
/// The comb (in levels of 255) that two fields may have more than others of the same picture, by their coding; and, M6.1177,
/// as a share of what fields of two pictures have more there: where much of a picture is fine and moves, its coding is
/// coarser too (up to 2.4 levels, where those of two pictures have 38 more).
const NONE: f32 = 0.75;
const SHARE: f32 = 1.0 / 12.0;

/// How much two fields do not fit one another, in each of a picture's blocks, in levels of 255.
pub(crate) struct Comb([[f32; BLOCKS.0]; BLOCKS.1]);

impl Comb {
    /// Whether these two fields are of one picture, where `others` are the combs of the two pairs that each of them makes
    /// with the field on its other side: what moves has no comb in them, but in one of the others.
    pub(crate) fn is_of_one_picture(&self, others: &[Self]) -> bool {
        let mut more = Vec::with_capacity(BLOCKS.0 * BLOCKS.1);
        let mut apart = Vec::with_capacity(BLOCKS.0 * BLOCKS.1);
        for (down, blocks) in self.0.iter().enumerate() {
            for (across, comb) in blocks.iter().enumerate() {
                let there =
                    |other: &Self| other.0.get(down).and_then(|row| row.get(across)).copied();
                let (least, most) = others
                    .iter()
                    .filter_map(there)
                    .fold((f32::MAX, 0.0_f32), |(least, most), other| {
                        (least.min(other), most.max(other))
                    });
                more.push(comb - least);
                apart.push((most - least).max(0.0));
            }
        }
        let [more, apart] = [more, apart].map(|mut blocks: Vec<f32>| {
            blocks.sort_by(|one, other| other.total_cmp(one));
            blocks.iter().take(MOST).sum::<f32>() / MOST as f32
        });
        more <= NONE.max(apart * SHARE)
    }
}

/// The comb of the top field of `top` and the bottom field of `bottom`; `None` when they do not go together.
pub(crate) fn comb(top: &VideoFrame, bottom: &VideoFrame) -> Option<Comb> {
    if (top.width, top.height) != (bottom.width, bottom.height) {
        return None;
    }
    let width = usize::try_from(top.width).ok()?;
    let height = usize::try_from(top.height).ok()?;
    match (&top.data, &bottom.data) {
        (
            PixelData::Yuv8 {
                planes: [a, ..], ..
            },
            PixelData::Yuv8 {
                planes: [b, ..], ..
            },
        ) => comb_of([a, b], (width, height), 1.0),
        (
            PixelData::Yuv16 {
                planes: [a, ..],
                bits,
                ..
            },
            PixelData::Yuv16 {
                planes: [b, ..], ..
            },
        ) => {
            let level = 1_u32 << (bits.clamp(&8, &16) - 8);
            comb_of([a, b], (width, height), level as f32)
        }
        (PixelData::Rgba8(a), PixelData::Rgba8(b)) => {
            comb_of([a, b], (width.checked_mul(4)?, height), 1.0)
        }
        _ => None,
    }
}

/// [`comb`] of two planes of `width` samples and `height` lines, `level` of theirs to one of 255.
pub(crate) fn comb_of<T: Copy + Into<i32>>(
    [top, bottom]: [&[T]; 2],
    (width, height): (usize, usize),
    level: f32,
) -> Option<Comb> {
    let (across, down) = BLOCKS;
    let wide = width / across;
    if wide == 0 || height < 2 * down {
        return None;
    }
    let line = |plane: &'_ [T], row: usize| -> Option<std::ops::Range<usize>> {
        let start = row.checked_mul(width)?;
        let end = start.checked_add(width)?;
        (end <= plane.len()).then_some(start..end)
    };
    let mut sums = [[0_u64; BLOCKS.0]; BLOCKS.1];
    let mut lines = [0_u64; BLOCKS.1];
    // (Lines of the bottom field, and those of the top one above and below.)
    let apart = (height / 2 / LINES).max(1) * 2;
    for row in (1..height - 1).step_by(apart) {
        let above = top.get(line(top, row - 1)?)?;
        let below = top.get(line(top, row + 1)?)?;
        let between = bottom.get(line(bottom, row)?)?;
        let block = row * down / height;
        *lines.get_mut(block)? += 1;
        let parts = between.chunks_exact(wide);
        let parts = parts.zip(above.chunks_exact(wide).zip(below.chunks_exact(wide)));
        for (sum, (between, (above, below))) in sums.get_mut(block)?.iter_mut().zip(parts) {
            *sum += u64::from(misfit(between, above, below));
        }
    }
    let mut comb = Comb([[0.0; BLOCKS.0]; BLOCKS.1]);
    for ((blocks, sums), lines) in comb.0.iter_mut().zip(sums).zip(lines) {
        let samples = (lines.max(1) * u64::try_from(wide).ok()?) as f32;
        for (block, sum) in blocks.iter_mut().zip(sums) {
            // (In halves.)
            *block = sum as f32 / (2.0 * level * samples);
        }
    }
    Some(comb)
}

/// How far (in halves) the samples of a line are from the middle of those above and below, more than those are apart.
fn misfit<T: Copy + Into<i32>>(between: &[T], above: &[T], below: &[T]) -> u32 {
    let samples = between.iter().zip(above.iter().zip(below));
    samples
        .map(|(between, (above, below))| {
            let (between, above, below): (i32, i32, i32) =
                ((*between).into(), (*above).into(), (*below).into());
            let off = (2 * between - above - below).abs() - (above - below).abs();
            off.max(0).unsigned_abs()
        })
        .sum()
}

/// The picture whose lines are in turn those of `top` (its first one, its third one, …) and those of `bottom`; `None` when
/// they do not go together.
pub(crate) fn put_together(top: &VideoFrame, bottom: &VideoFrame) -> Option<VideoFrame> {
    if (top.width, top.height) != (bottom.width, bottom.height) {
        return None;
    }
    let height = usize::try_from(top.height).ok()?;
    let lines_of = |chroma: Chroma| match chroma {
        Chroma::C420 => height.div_ceil(2),
        Chroma::C422 | Chroma::C444 => height,
    };
    let data = match (&top.data, &bottom.data) {
        (
            PixelData::Yuv8 {
                planes: [y, u, v],
                chroma,
                alpha: None,
            },
            PixelData::Yuv8 {
                planes: [y_below, u_below, v_below],
                chroma: other,
                alpha: None,
            },
        ) if chroma == other => {
            let lines = lines_of(*chroma);
            PixelData::Yuv8 {
                planes: [
                    Arc::new(weave(y, y_below, height)?),
                    Arc::new(weave(u, u_below, lines)?),
                    Arc::new(weave(v, v_below, lines)?),
                ],
                chroma: *chroma,
                alpha: None,
            }
        }
        (
            PixelData::Yuv16 {
                planes: [y, u, v],
                chroma,
                bits,
                alpha: None,
            },
            PixelData::Yuv16 {
                planes: [y_below, u_below, v_below],
                chroma: other,
                bits: same,
                alpha: None,
            },
        ) if chroma == other && bits == same => {
            let lines = lines_of(*chroma);
            PixelData::Yuv16 {
                planes: [
                    Arc::new(weave(y, y_below, height)?),
                    Arc::new(weave(u, u_below, lines)?),
                    Arc::new(weave(v, v_below, lines)?),
                ],
                chroma: *chroma,
                bits: *bits,
                alpha: None,
            }
        }
        (PixelData::Rgba8(a), PixelData::Rgba8(b)) => {
            PixelData::Rgba8(Arc::new(weave(a, b, height)?))
        }
        _ => return None,
    };
    Some(VideoFrame {
        width: top.width,
        height: top.height,
        data,
        color: top.color,
        par: top.par,
        pts: top.pts,
    })
}

/// A plane of `lines` lines, the first, the third, … from `top` and the others from `bottom`.
fn weave<T: Copy>(top: &[T], bottom: &[T], lines: usize) -> Option<Vec<T>> {
    let width = top.len().checked_div(lines).filter(|width| *width > 0)?;
    if top.len() != bottom.len() || width * lines != top.len() {
        return None;
    }
    let mut woven = top.to_vec();
    for (line, below) in woven
        .chunks_exact_mut(width)
        .zip(bottom.chunks_exact(width))
        .skip(1)
        .step_by(2)
    {
        line.copy_from_slice(below);
    }
    Some(woven)
}

#[cfg(test)]
mod tests {
    use super::{BLOCKS, Comb};

    /// The same comb in all blocks but the first line of them, which has another.
    fn comb(first: f32, others: f32) -> Comb {
        let mut blocks = [[others; BLOCKS.0]; BLOCKS.1];
        if let Some(line) = blocks.first_mut() {
            *line = [first; BLOCKS.0];
        }
        Comb(blocks)
    }

    /// M6.1177: what the coding does to fine detail that moves, next to what fields of two pictures have there.
    #[test]
    fn coarse_fields_of_one_picture_go_together() {
        let (same, another) = (comb(4.0, 1.0), comb(34.0, 1.0));
        assert!(comb(6.4, 1.0).is_of_one_picture(&[another, same]));
        // A little that moves in a picture that is still otherwise, and between two fields of what moves much.
        let same = || comb(4.0, 1.0);
        assert!(!comb(6.4, 1.0).is_of_one_picture(&[same(), same()]));
        assert!(comb(4.7, 1.0).is_of_one_picture(&[same(), same()]));
        assert!(!comb(7.0, 1.0).is_of_one_picture(&[comb(34.0, 1.0), same()]));
        // Two fields of two pictures, each with the other one of its own.
        assert!(!comb(34.0, 1.0).is_of_one_picture(&[same(), same()]));
    }
}
