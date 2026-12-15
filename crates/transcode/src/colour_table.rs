//! M12.58: the colours of a source that the planes do not take (HDR: HLG or PQ; BT.2020, Display P3;
//! [`crate::plane_colour`]) as a table the graphics card interpolates ([`crate::hd`]'s transcode on the card). Each
//! pixel's colour on the disc is a function of its one Y'CbCr sample; the table holds it at a grid of samples.
//!
//! M12.71: the processor interpolates it too ([`standard_picture`]), instead of making an RGB picture of every one: a 4K
//! HLG picture took it about a tenth of a second.
//!
//! M6.1096: that function is [`WideColours`], the conversion of wide and bright colours that stills go through as well,
//! and a picture that is rendered through RGB takes it from the same grid ([`rgba`]): every picture of a film has the
//! same colours, whichever way it is made. (It had been the media reader's `to_rgba8`, which takes the numbers of
//! every set of primaries as BT.709's, so that BT.2020 came out pale, and shows all of PQ above 100 cd/m² as white.)

use std::sync::{Arc, Mutex, PoisonError};

use disccraft_photo::WideColours;
use filmcraft_color::{
    ColorInfo, Matrix, Primaries, Range, Transfer, normalize_c, normalize_y, ycbcr_to_rgb,
};
use filmcraft_frame::{Chroma, PixelData, VideoFrame};
use filmcraft_time::Tick;
use rayon::prelude::*;

/// Points along each axis of a table: 128 cells, 8 code values apart at 10 bits (2 at 8). (With 64 cells, M6.1096, one
/// colour in a hundred of a PQ film was off by 4 and more, ΔE, where a cell holds the disc's white or the edge of its
/// colours; with these by 2, and a picture takes no longer: it needs few of them.)
pub(crate) const TABLE_POINTS: u32 = 129;

/// The code value of grid point `index` of `points` at `bits`: spread evenly over the whole range of codes.
fn code(index: u32, points: u32, bits: u32) -> u16 {
    let top = (1u32 << bits) - 1;
    let value = (index * top + (points - 1) / 2) / (points - 1);
    u16::try_from(value).unwrap_or(u16::MAX)
}

/// BT.709 Y'CbCr at 16–235 of an RGB pixel of 0 to 255, unrounded (the processor's `luma_u8` and `chroma_u8` before
/// their rounding).
fn bt709(pixel: [f32; 3]) -> [f32; 3] {
    standard(pixel, (0.2126, 0.0722))
}

/// Y'CbCr at 16–235 of an RGB pixel of 0 to 255, unrounded, by the matrix whose red and blue weigh `kr` and `kb`.
fn standard(pixel: [f32; 3], (kr, kb): (f64, f64)) -> [f32; 3] {
    let [r, g, b] = pixel.map(f64::from);
    let luma = kr * r + (1.0 - kr - kb) * g + kb * b;
    let values = [
        16.0 + 219.0 * luma / 255.0,
        128.0 + 224.0 * (b - luma) / (2.0 * (1.0 - kb) * 255.0),
        128.0 + 224.0 * (r - luma) / (2.0 * (1.0 - kr) * 255.0),
    ];
    // f32 holds them to a thousandth of a code.
    values.map(|value| value as f32)
}

/// The table of `color` at `bits` (8 to 10): for each grid point (Y', Cb, Cr) of [`TABLE_POINTS`] code values each,
/// Y' slowest and Cr fastest, its BT.709 Y'CbCr at 16–235 (three values, unrounded).
/// `None` for another depth. `nits`: the brightest light of a film that says so ([`crate::bright_film`]).
pub(crate) fn colour_table(color: ColorInfo, bits: u32, nits: Option<f32>) -> Option<Vec<f32>> {
    let points = rgb_points(color, bits, nits)?;
    Some(points.into_iter().flat_map(bt709).collect())
}

/// The RGB pixel (0 to 255) a disc shows for each point of [`colour_table`]'s grid.
fn rgb_points(color: ColorInfo, bits: u32, nits: Option<f32>) -> Option<Vec<[f32; 3]>> {
    if !(8..=10).contains(&bits) {
        return None;
    }
    let points = TABLE_POINTS;
    let across = points * points;
    let codes = |index: u32| code(index, points, bits);
    if let Some(wide) = WideColours::up_to(color, nits) {
        // (Where the grid's points are, also between two codes.)
        let top = (1u32 << bits) - 1;
        let share = |index: u32| index as f32 / (points - 1) as f32;
        let along = |[first, last]: [f32; 2], index| first + (last - first) * share(index);
        let luma = [0, top].map(|code| normalize_y(code, bits, color.range));
        let chroma = [0, top].map(|code| normalize_c(code, bits, color.range));
        let of = |index: u32| {
            let [y, cb, cr] = [index / across, index / points % points, index % points];
            let [cb, cr] = [cb, cr].map(|index| along(chroma, index));
            let numbers = ycbcr_to_rgb(along(luma, y), cb, cr, color.matrix);
            wide.shown(numbers.map(|value| value.clamp(0.0, 1.0)))
                .map(|value| value * 255.0)
        };
        let all = (0..across * points).into_par_iter().with_min_len(1 << 12);
        return Some(all.map(of).collect());
    }
    // Other colours the planes do not take (sRGB's curve, light itself, BT.2020's matrix alone), by the media reader.
    // A 4:4:4 picture of the grid: row `y` holds every (Cb, Cr) for Y' point `y`, Cr fastest.
    let (luma, (cb, cr)): (Vec<u16>, (Vec<u16>, Vec<u16>)) = (0..points)
        .flat_map(|y| (0..across).map(move |column| (y, column / points, column % points)))
        .map(|(y, b, r)| (codes(y), (codes(b), codes(r))))
        .unzip();
    let data = if bits == 8 {
        let narrow = |plane: Vec<u16>| {
            Arc::new(
                plane
                    .into_iter()
                    .map(|value| u8::try_from(value).unwrap_or(u8::MAX))
                    .collect::<Vec<u8>>(),
            )
        };
        PixelData::Yuv8 {
            planes: [narrow(luma), narrow(cb), narrow(cr)],
            chroma: Chroma::C444,
            alpha: None,
        }
    } else {
        PixelData::Yuv16 {
            planes: [Arc::new(luma), Arc::new(cb), Arc::new(cr)],
            chroma: Chroma::C444,
            bits,
            alpha: None,
        }
    };
    let frame = VideoFrame {
        width: across,
        height: points,
        data,
        color,
        par: (1, 1),
        pts: Tick(0),
    };
    let rgba = frame.to_rgba8();
    let pixels = rgba.as_chunks::<4>().0;
    if pixels.len() != usize::try_from(across * points).ok()? {
        return None;
    }
    let pixel = |&[r, g, b, _]: &[u8; 4]| [r, g, b].map(f32::from);
    Some(pixels.iter().map(pixel).collect())
}

/// [`TABLE_POINTS`], as an index.
const POINTS: usize = 129;

/// From a point of the grid to the last of the eight around a sample, and one more.
const REACH: usize = POINTS * POINTS + POINTS + 2;

/// M12.71: a picture's colours as the standard's at 16–235 (BT.709's, or a DVD's BT.601), or M6.1096 as RGB's at 0–255,
/// for each grid point one value for the luma, the two chromas and nothing, or for red, green, blue and nothing.
struct Table {
    values: Vec<[f32; 4]>,
    /// Grid cells a code value (of [`Self::bits`]).
    scale: f32,
    /// The depth of the samples it takes.
    bits: u32,
}

impl Table {
    /// (RGB's without a `target`.)
    fn new(color: ColorInfo, bits: u32, target: Option<Matrix>, nits: Option<f32>) -> Option<Self> {
        let weights = match target {
            None => None,
            Some(Matrix::Bt601) => Some((0.299, 0.114)),
            Some(Matrix::Bt709) => Some((0.2126, 0.0722)),
            Some(Matrix::Bt2020Ncl) => return None,
        };
        // (Samples of more than 10 bits fall between a 10-bit table's codes.)
        let bits = bits.min(10);
        let values = rgb_points(color, bits, nits)?
            .into_iter()
            .map(|pixel| {
                let [a, b, c] = weights.map_or(pixel, |weights| standard(pixel, weights));
                [a, b, c, 0.0]
            })
            .collect();
        let top = u16::try_from((1u32 << bits) - 1).ok()?;
        Some(Self {
            values,
            scale: (POINTS - 1) as f32 / f32::from(top),
            bits,
        })
    }

    /// The table's value at a place in its grid (in cells along each axis), between the eight points around it.
    #[inline(always)]
    fn at(&self, [y, cb, cr]: [f32; 3]) -> [f32; 4] {
        /// The cell a place is in, and how far in it. (`as` saturates: less than 0 is 0.)
        #[inline(always)]
        fn cell(place: f32) -> (usize, f32) {
            let cell = (place as usize).min(POINTS - 2);
            (cell, place - cell as f32)
        }
        #[inline(always)]
        fn between(a: [f32; 4], b: [f32; 4], part: f32) -> [f32; 4] {
            std::array::from_fn(|index| {
                let a = a.get(index).copied().unwrap_or_default();
                a + (b.get(index).copied().unwrap_or_default() - a) * part
            })
        }
        let ((y, in_y), (cb, in_cb), (cr, in_cr)) = (cell(y), cell(cb), cell(cr));
        let Some(near) = self
            .values
            .get((y * POINTS + cb) * POINTS + cr..)
            .and_then(|rest| rest.first_chunk::<REACH>())
        else {
            return [0.0; 4];
        };
        let face = |from: usize| {
            let point = |index: usize| near.get(from + index).copied().unwrap_or_default();
            between(
                between(point(0), point(1), in_cr),
                between(point(POINTS), point(POINTS + 1), in_cr),
                in_cb,
            )
        };
        between(face(0), face(POINTS * POINTS), in_y)
    }
}

/// The tables made last (a source's pictures all have the same colours), the newest first.
fn table(
    color: ColorInfo,
    bits: u32,
    target: Option<Matrix>,
    nits: Option<f32>,
) -> Option<Arc<Table>> {
    type Made = ((ColorInfo, u32, Option<Matrix>, Option<u32>), Arc<Table>);
    /// (A disc of HLG, PQ and BT.2020 films, whose menus show them too.)
    const KEPT: usize = 6;
    static MADE: Mutex<Vec<Made>> = Mutex::new(Vec::new());
    let key = (color, bits, target, nits.map(f32::to_bits));
    let made = || MADE.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((_, table)) = made().iter().find(|(of, _)| *of == key) {
        return Some(Arc::clone(table));
    }
    // Made outside the lock: a pictures' thread that waits for its own part of it may take up another picture, which wants
    // the table too (M6.1095).
    let table = Arc::new(Table::new(color, bits, target, nits)?);
    let mut made = made();
    made.insert(0, (key, Arc::clone(&table)));
    made.truncate(KEPT);
    Some(table)
}

/// A sample of a decoded plane.
trait Sample: Copy + Send + Sync {
    fn value(self) -> f32;
}

impl Sample for u8 {
    #[inline(always)]
    fn value(self) -> f32 {
        f32::from(self)
    }
}

impl Sample for u16 {
    #[inline(always)]
    fn value(self) -> f32 {
        f32::from(self)
    }
}

/// M12.71: a progressive `frame` in colours the planes do not take ([`crate::plane_colour::colour_map`]: HDR, BT.2020,
/// other primaries) as an 8-bit 4:2:0 one in `target`'s matrix at 16–235, by the table of the conversion through RGB
/// ([`Table`]): each pixel takes its chroma from between the samples around it, and a chroma sample is the mean of the
/// colours around it, as that conversion makes it (M6.795: across, its own pixel twice and the two beside it once each).
/// `None`: RGB, alpha, or an odd size.
pub(crate) fn standard_picture(frame: &VideoFrame, target: Matrix) -> Option<VideoFrame> {
    standard_picture_up_to(frame, target, None)
}

/// [`standard_picture`] of a film whose brightest light is `nits` cd/m² ([`crate::bright_film`]).
pub(crate) fn standard_picture_up_to(
    frame: &VideoFrame,
    target: Matrix,
    nits: Option<f32>,
) -> Option<VideoFrame> {
    let size = (
        usize::try_from(frame.width).ok()?,
        usize::try_from(frame.height).ok()?,
    );
    let [y, u, v] = match &frame.data {
        PixelData::Yuv8 {
            planes: [y, u, v],
            chroma,
            alpha: None,
        } => {
            let table = table(frame.color, 8, Some(target), nits)?;
            converted(&table, 1.0, ([y, u, v], *chroma), size)?
        }
        PixelData::Yuv16 {
            planes: [y, u, v],
            chroma,
            bits,
            alpha: None,
        } if (8..=16).contains(bits) => {
            let table = table(frame.color, *bits, Some(target), nits)?;
            let codes = f32::from(u16::try_from(1u32 << (bits - table.bits)).ok()?);
            converted(&table, codes, ([y, u, v], *chroma), size)?
        }
        _ => return None,
    };
    Some(VideoFrame {
        width: frame.width,
        height: frame.height,
        data: PixelData::Yuv8 {
            planes: [Arc::new(y), Arc::new(u), Arc::new(v)],
            chroma: Chroma::C420,
            alpha: None,
        },
        color: ColorInfo {
            primaries: Primaries::Bt709,
            transfer: Transfer::Bt709,
            matrix: target,
            range: Range::Limited,
        },
        par: frame.par,
        pts: frame.pts,
    })
}

/// The planes of a `width` x `height` picture, `codes` of whose sample values make one of `table`'s, as 4:2:0 in
/// `table`'s colours.
fn converted<T: Sample>(
    table: &Table,
    codes: f32,
    ([y, u, v], chroma): ([&[T]; 3], Chroma),
    (width, height): (usize, usize),
) -> Option<[Vec<u8>; 3]> {
    if width == 0 || height == 0 || width % 2 != 0 || height % 2 != 0 {
        return None;
    }
    let pixels = width.checked_mul(height)?;
    // How many times fewer chroma samples there are across and down.
    let (across, down) = match chroma {
        Chroma::C420 => (2, 2),
        Chroma::C422 => (2, 1),
        Chroma::C444 => (1, 1),
    };
    let (cw, ch) = (width / across, height / down);
    if y.len() != pixels || u.len() != cw * ch || v.len() != cw * ch {
        return None;
    }
    let scale = table.scale / codes;
    let half = width / 2;
    let mut out = [
        vec![0_u8; pixels],
        vec![0_u8; pixels / 4],
        vec![0_u8; pixels / 4],
    ];
    let [out_y, out_u, out_v] = &mut out;
    // Two lines of pixels and the chroma line they make, at a time; some of those for each thread.
    const PAIRS: usize = 8;
    out_y
        .par_chunks_mut(2 * width * PAIRS)
        .zip(out_u.par_chunks_mut(half * PAIRS))
        .zip(out_v.par_chunks_mut(half * PAIRS))
        .enumerate()
        .for_each_init(
            || (vec![0.0_f32; width], vec![0.0_f32; width]),
            |(cb, cr), (block, ((luma, out_u), out_v))| {
                let mut sums = vec![[0.0_f32; 2]; half];
                let lines = luma.chunks_mut(2 * width);
                let chroma_lines = out_u.chunks_mut(half).zip(out_v.chunks_mut(half));
                for (pair, (luma, (out_u, out_v))) in lines.zip(chroma_lines).enumerate() {
                    sums.fill([0.0; 2]);
                    for (odd, out) in luma.chunks_mut(width).enumerate() {
                        let row = 2 * (block * PAIRS + pair) + odd;
                        chroma_line(u, (cw, ch), (across, down), row, scale, cb);
                        chroma_line(v, (cw, ch), (across, down), row, scale, cr);
                        let source = y.get(row * width..).unwrap_or_default();
                        let pixels = out
                            .as_chunks_mut::<2>()
                            .0
                            .iter_mut()
                            .zip(source.as_chunks::<2>().0)
                            .zip(cb.as_chunks::<2>().0.iter().zip(cr.as_chunks::<2>().0));
                        // Each chroma sample lies on the first pixel of its two.
                        let mut before = None;
                        for (((out, luma), (cb, cr)), sum) in pixels.zip(&mut sums) {
                            let [own, beside] = [0, 1].map(|at: usize| {
                                let of = |values: &[f32; 2]| values.get(at).copied();
                                let luma = luma.get(at).map_or(0.0, |luma| luma.value() * scale);
                                let place = [luma, of(cb).unwrap_or(0.0), of(cr).unwrap_or(0.0)];
                                let [y, u, v, _] = table.at(place);
                                if let Some(out) = out.get_mut(at) {
                                    *out = rounded(y);
                                }
                                [u, v]
                            });
                            let last = before.unwrap_or(own);
                            for (((sum, last), own), beside) in
                                sum.iter_mut().zip(last).zip(own).zip(beside)
                            {
                                *sum += 0.25 * (last + beside) + 0.5 * own;
                            }
                            before = Some(beside);
                        }
                    }
                    for ((sum, u), v) in sums.iter().zip(out_u).zip(out_v) {
                        *u = rounded(sum[0] / 2.0);
                        *v = rounded(sum[1] / 2.0);
                    }
                }
            },
        );
    Some(out)
}

/// The picture `frame` as RGBA of 8 bits, its alpha straight, as a disc shows it: the media reader's for the colours of an
/// ordinary film, and for wide or bright ones M6.1096 by the same grid as [`standard_picture`]'s.
pub(crate) fn rgba(frame: &VideoFrame) -> Vec<u8> {
    wide_rgba(frame, None).unwrap_or_else(|| frame.to_rgba8())
}

/// [`rgba`] of a picture of wide or bright colours in planes, of a film whose brightest light is `nits` cd/m² where it says
/// so ([`crate::bright_film`]); `None` for any other.
pub(crate) fn wide_rgba(frame: &VideoFrame, nits: Option<f32>) -> Option<Vec<u8>> {
    let _ = WideColours::of(frame.color)?;
    let size = (
        usize::try_from(frame.width).ok()?,
        usize::try_from(frame.height).ok()?,
    );
    match &frame.data {
        PixelData::Yuv8 {
            planes: [y, u, v],
            chroma,
            alpha,
        } => {
            let table = table(frame.color, 8, None, nits)?;
            let alpha = alpha.as_ref().map(|alpha| alpha.as_slice());
            rgba_of(&table, 8, ([y, u, v], *chroma), alpha, size)
        }
        PixelData::Yuv16 {
            planes: [y, u, v],
            chroma,
            bits,
            alpha,
        } if (8..=16).contains(bits) => {
            let table = table(frame.color, *bits, None, nits)?;
            let alpha = alpha.as_ref().map(|alpha| alpha.as_slice());
            rgba_of(&table, *bits, ([y, u, v], *chroma), alpha, size)
        }
        _ => None,
    }
}

/// The planes (of `bits`) of a `width` x `height` picture, and its alpha's, as RGBA by `table`, which holds RGB.
fn rgba_of<T: Sample>(
    table: &Table,
    bits: u32,
    ([y, u, v], chroma): ([&[T]; 3], Chroma),
    alpha: Option<&[T]>,
    (width, height): (usize, usize),
) -> Option<Vec<u8>> {
    let pixels = width.checked_mul(height)?;
    let (across, down) = match chroma {
        Chroma::C420 => (2, 2),
        Chroma::C422 => (2, 1),
        Chroma::C444 => (1, 1),
    };
    let (cw, ch) = (width.div_ceil(across), height.div_ceil(down));
    let whole = |plane: &[T], length: usize| plane.len() == length;
    if pixels == 0
        || !whole(y, pixels)
        || !whole(u, cw * ch)
        || !whole(v, cw * ch)
        || alpha.is_some_and(|alpha| !whole(alpha, pixels))
    {
        return None;
    }
    let codes = f32::from(u16::try_from(1u32 << bits.saturating_sub(table.bits)).ok()?);
    let scale = table.scale / codes;
    let opaque = 255.0 / f32::from(u16::try_from((1u32 << bits) - 1).ok()?);
    /// Lines for a thread at a time.
    const LINES: usize = 16;
    let mut out = vec![0_u8; pixels.checked_mul(4)?];
    out.par_chunks_mut(4 * width * LINES)
        .enumerate()
        .for_each_init(
            // (Two pixels take their chroma together.)
            || [0, 1].map(|_| vec![0.0_f32; width.next_multiple_of(2)]),
            |[cb, cr], (block, lines)| {
                for (line, out) in lines.chunks_mut(4 * width).enumerate() {
                    let row = block * LINES + line;
                    chroma_line(u, (cw, ch), (across, down), row, scale, cb);
                    chroma_line(v, (cw, ch), (across, down), row, scale, cr);
                    let luma = y.get(row * width..).unwrap_or_default();
                    let pixels = out.as_chunks_mut::<4>().0.iter_mut().zip(luma);
                    for ((pixel, luma), (cb, cr)) in pixels.zip(cb.iter().zip(cr.iter())) {
                        let [r, g, b, _] = table.at([luma.value() * scale, *cb, *cr]);
                        *pixel = [rounded(r), rounded(g), rounded(b), u8::MAX];
                    }
                    let alpha = alpha.and_then(|alpha| alpha.get(row * width..));
                    for (pixel, alpha) in out
                        .as_chunks_mut::<4>()
                        .0
                        .iter_mut()
                        .zip(alpha.unwrap_or_default())
                    {
                        pixel[3] = rounded(alpha.value() * opaque);
                    }
                }
            },
        );
    Some(out)
}

/// `value` as the nearest sample. (`as` saturates.)
#[inline(always)]
fn rounded(value: f32) -> u8 {
    (value + 0.5) as u8
}

/// The chroma of each pixel of line `row`, in the grid's cells, from `plane` (`cw` x `ch` samples, `across` and `down`
/// times fewer than the pixels): a sample lies between two lines, so a line takes three quarters of its own and one of
/// the neighbour on its other side, and on every second pixel (M6.795), so the pixel between two takes half of each.
fn chroma_line<T: Sample>(
    plane: &[T],
    (cw, ch): (usize, usize),
    (across, down): (usize, usize),
    row: usize,
    scale: f32,
    out: &mut [f32],
) {
    let line = |index: usize| {
        plane
            .get(index * cw..)
            .and_then(|rest| rest.get(..cw))
            .unwrap_or_default()
    };
    let beside = |at: usize, last: usize| {
        let own = at / 2;
        let other = if at.is_multiple_of(2) {
            own.saturating_sub(1)
        } else {
            (own + 1).min(last)
        };
        (own, other)
    };
    let (near, far) = if down == 2 {
        beside(row, ch.saturating_sub(1))
    } else {
        (row, row)
    };
    let (near, far) = (line(near), line(far));
    let of_lines = scale / 4.0;
    let down = |near: T, far: T| (3.0 * near.value() + far.value()) * of_lines;
    if across == 1 {
        for ((out, near), far) in out.iter_mut().zip(near).zip(far) {
            *out = down(*near, *far);
        }
        return;
    }
    // This sample at its own pixel, and between it and the one after it.
    let samples = || near.iter().zip(far).map(|(near, far)| down(*near, *far));
    let mut after = samples().skip(1);
    for (out, own) in out.as_chunks_mut::<2>().0.iter_mut().zip(samples()) {
        let next = after.next().unwrap_or(own);
        *out = [own, 0.5 * (own + next)];
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing, clippy::panic)]
mod tests {
    use filmcraft_color::{ColorInfo, Matrix, Primaries, Range, Transfer};

    use super::*;

    /// HLG (as phones record), PQ (HDR10), SDR BT.2020 and Display P3, PQ of P3's primaries, and HLG of the full range.
    fn colours() -> [ColorInfo; 6] {
        let hlg = ColorInfo {
            primaries: Primaries::Bt2020,
            transfer: Transfer::Hlg,
            matrix: Matrix::Bt2020Ncl,
            range: Range::Limited,
        };
        let of = |primaries, transfer, matrix| ColorInfo {
            primaries,
            transfer,
            matrix,
            ..hlg
        };
        [
            hlg,
            of(Primaries::Bt2020, Transfer::Pq, Matrix::Bt2020Ncl),
            of(Primaries::Bt2020, Transfer::Bt709, Matrix::Bt2020Ncl),
            of(Primaries::P3D65, Transfer::Bt709, Matrix::Bt709),
            of(Primaries::P3D65, Transfer::Pq, Matrix::Bt2020Ncl),
            ColorInfo {
                range: Range::Full,
                ..hlg
            },
        ]
    }

    /// What a disc shows of `sample` (10-bit codes): red, green and blue, 0 to 255, unrounded.
    fn exact(color: ColorInfo, sample: [u16; 3]) -> [f32; 3] {
        let [y, cb, cr] = sample.map(u32::from);
        let luma = normalize_y(y, 10, color.range);
        let [cb, cr] = [cb, cr].map(|code| normalize_c(code, 10, color.range));
        let numbers = ycbcr_to_rgb(luma, cb, cr, color.matrix);
        let wide = WideColours::of(color).unwrap();
        wide.shown(numbers.map(|value| value.clamp(0.0, 1.0)))
            .map(|value| value * 255.0)
    }

    /// A 4:4:4 picture of `samples` (Y', Cb, Cr at 10 bits) in a row.
    fn picture(color: ColorInfo, samples: &[[u16; 3]]) -> VideoFrame {
        let plane = |at: usize| Arc::new(samples.iter().map(|sample| sample[at]).collect());
        VideoFrame {
            width: u32::try_from(samples.len()).unwrap(),
            height: 1,
            data: PixelData::Yuv16 {
                planes: [plane(0), plane(1), plane(2)],
                chroma: Chroma::C444,
                bits: 10,
                alpha: None,
            },
            color,
            par: (1, 1),
            pts: Tick(0),
        }
    }

    /// The table at a sample (10-bit codes), interpolated between its eight neighbours (as the card does).
    fn interpolated(table: &[f32], sample: [u16; 3]) -> [f32; 3] {
        let points = TABLE_POINTS as usize;
        let scale = (points - 1) as f32 / 1023.0;
        let at = sample.map(|value| f32::from(value) * scale);
        let cell = at.map(|value| (value.floor() as usize).min(points - 2));
        let fraction = [0, 1, 2].map(|axis| at[axis] - cell[axis] as f32);
        let mut out = [0.0; 3];
        for corner in 0..8 {
            let step = [corner >> 2 & 1, corner >> 1 & 1, corner & 1];
            let weight: f32 = (0..3)
                .map(|axis| {
                    if step[axis] == 1 {
                        fraction[axis]
                    } else {
                        1.0 - fraction[axis]
                    }
                })
                .product();
            let index =
                ((cell[0] + step[0]) * points + cell[1] + step[1]) * points + cell[2] + step[2];
            for channel in 0..3 {
                out[channel] += weight * table[index * 3 + channel];
            }
        }
        out
    }

    /// Samples spread over the codes a video uses (and a little past them).
    fn samples() -> Vec<[u16; 3]> {
        let mut seed = 0x9e37_79b9_u32;
        let mut next = |low: u16, high: u16| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            low + u16::try_from(seed % u32::from(high - low + 1)).unwrap()
        };
        (0..4000)
            .map(|_| [next(40, 960), next(40, 984), next(40, 984)])
            .collect()
    }

    /// M6.1096: an ordinary film's RGB picture is the media reader's, to the bit, whatever its layout.
    #[test]
    fn ordinary_colours_stay_as_they_are() {
        let many = samples();
        for (primaries, matrix) in [
            (Primaries::Bt709, Matrix::Bt709),
            (Primaries::Bt601_525, Matrix::Bt601),
            (Primaries::Bt601_625, Matrix::Bt601),
        ] {
            for range in [Range::Limited, Range::Full] {
                let color = ColorInfo {
                    primaries,
                    transfer: Transfer::Bt709,
                    matrix,
                    range,
                };
                let frame = picture(color, &many);
                assert!(WideColours::of(color).is_none());
                assert_eq!(rgba(&frame), frame.to_rgba8());
            }
        }
    }

    #[test]
    fn the_table_interpolates_the_conversion() {
        for color in colours() {
            let table = colour_table(color, 10, None).unwrap();
            assert_eq!(table.len(), (TABLE_POINTS.pow(3) * 3) as usize);
            let many = samples();
            let (mut worst, mut total) = (0.0f32, 0.0f32);
            // Those at the edge of the disc's colours, where a little more light of the colour that is not in them is many
            // codes (most of these samples lie there or beyond, a film's hardly ever).
            let mut far = 0;
            for sample in &many {
                let want = bt709(exact(color, *sample));
                let got = interpolated(&table, *sample);
                for channel in 0..3 {
                    let off = (got[channel] - want[channel]).abs();
                    worst = worst.max(off);
                    total += off;
                    far += u32::from(off > 3.0);
                }
            }
            let mean = total / (many.len() * 3) as f32;
            eprintln!("{color:?}: worst {worst:.2}, mean {mean:.3} codes, {far} far");
            assert!(mean < 0.1, "{color:?}: mean {mean}");
            assert!(far < 60 && worst < 15.0, "{color:?}: {far}, {worst}");
        }
    }

    /// M12.71: the processor's own pictures by the table: each colour as through RGB, in a DVD's matrix too, whatever the
    /// chroma's layout and the depth.
    #[test]
    fn a_picture_takes_the_tables_colours() {
        // Patches of 8 x 8 pixels of one colour each, as 4:2:0 to 4:4:4 have them alike.
        let (across, down) = (16usize, 8usize);
        let (width, height) = (across * 8, down * 8);
        let patches: Vec<[u16; 3]> = samples().into_iter().step_by(31).collect();
        let patch = |x: usize, y: usize| patches[(y / 8 * across + x / 8) % patches.len()];
        for color in colours() {
            for (chroma, bits) in [
                (Chroma::C420, 10),
                (Chroma::C422, 12),
                (Chroma::C444, 10),
                (Chroma::C420, 8),
            ] {
                let (w, h) = match chroma {
                    Chroma::C420 => (2, 2),
                    Chroma::C422 => (2, 1),
                    Chroma::C444 => (1, 1),
                };
                let plane = |at: usize, w: usize, h: usize| -> Vec<u16> {
                    (0..height / h)
                        .flat_map(|y| (0..width / w).map(move |x| (x * w, y * h)))
                        .map(|(x, y)| {
                            let code = patch(x, y)[at];
                            if bits >= 10 {
                                code << (bits - 10)
                            } else {
                                code >> (10 - bits)
                            }
                        })
                        .collect()
                };
                let planes = [plane(0, 1, 1), plane(1, w, h), plane(2, w, h)];
                let data = if bits == 8 {
                    PixelData::Yuv8 {
                        planes: planes
                            .map(|plane| Arc::new(plane.iter().map(|code| *code as u8).collect())),
                        chroma,
                        alpha: None,
                    }
                } else {
                    PixelData::Yuv16 {
                        planes: planes.map(Arc::new),
                        chroma,
                        bits,
                        alpha: None,
                    }
                };
                let frame = VideoFrame {
                    width: u32::try_from(width).unwrap(),
                    height: u32::try_from(height).unwrap(),
                    data,
                    color,
                    par: (1, 1),
                    pts: Tick(7),
                };
                let shown = rgba(&frame);
                for (target, weights) in [
                    (Matrix::Bt709, (0.2126, 0.0722)),
                    (Matrix::Bt601, (0.299, 0.114)),
                ] {
                    let made = standard_picture(&frame, target).unwrap();
                    assert_eq!((made.pts, made.color.matrix), (Tick(7), target));
                    let PixelData::Yuv8 {
                        planes: [y, u, v],
                        chroma: Chroma::C420,
                        alpha: None,
                    } = &made.data
                    else {
                        panic!("not 8-bit 4:2:0");
                    };
                    let (mut worst, mut total) = (0.0f32, 0.0f32);
                    let (mut worst_rgb, mut total_rgb) = (0.0f32, 0.0f32);
                    for at in 0..across * down {
                        // The middle of the patch, where nothing of its neighbours is.
                        let (x, row) = (at % across * 8 + 4, at / across * 8 + 4);
                        // (Of 8 bits, the codes the picture has.)
                        let sample = if bits == 8 {
                            patch(x, row).map(|code| code >> 2 << 2)
                        } else {
                            patch(x, row)
                        };
                        let color_of = exact(color, sample);
                        let pixel = &shown[(row * width + x) * 4..][..4];
                        for (want, got) in color_of.into_iter().zip(pixel) {
                            let off = (want - f32::from(*got)).abs();
                            worst_rgb = worst_rgb.max(off);
                            total_rgb += off;
                        }
                        assert_eq!(pixel[3], 255);
                        let want = standard(color_of, weights);
                        let half = row / 2 * (width / 2) + x / 2;
                        let got = [y[row * width + x], u[half], v[half]];
                        for (want, got) in want.into_iter().zip(got) {
                            let off = (want - f32::from(got)).abs();
                            worst = worst.max(off);
                            total += off;
                        }
                    }
                    let [mean, mean_rgb] =
                        [total, total_rgb].map(|total| total / (across * down * 3) as f32);
                    eprintln!(
                        "{color:?} {chroma:?} {bits} {target:?}: worst {worst:.2}, mean {mean:.3}; RGB \
                         {worst_rgb:.2}, {mean_rgb:.3}"
                    );
                    assert!(mean < 0.4 && worst < 4.0);
                    assert!(mean_rgb < 0.4 && worst_rgb < 8.0);
                }
            }
        }
        // RGB, and an odd width.
        let mut frame = picture(colours()[0], &[[500, 500, 500]; 3]);
        assert!(standard_picture(&frame, Matrix::Bt709).is_none());
        frame.data = PixelData::Rgba8(Arc::new(vec![0; 12]));
        assert!(standard_picture(&frame, Matrix::Bt709).is_none());
    }

    #[test]
    fn eight_bit_tables_and_other_depths() {
        let table = colour_table(colours()[0], 8, None).unwrap();
        assert_eq!(table.len(), (TABLE_POINTS.pow(3) * 3) as usize);
        assert!(colour_table(colours()[0], 12, None).is_none());
        assert_eq!(code(0, 65, 10), 0);
        assert_eq!(code(64, 65, 10), 1023);
        assert_eq!(code(64, 65, 8), 255);
    }

    /// M6.1095: films of other colours that are converted at the same time, on the same few threads, all get their tables.
    /// (A thread that made one held the lock over them, and while it waited for a part of its work it took up another film's
    /// picture, which waited for that lock.)
    #[test]
    fn tables_are_made_at_the_same_time() {
        const FILMS: usize = 2;
        let pool = rayon::ThreadPoolBuilder::new().num_threads(2);
        let pool = Arc::new(pool.build().unwrap());
        // (More than are kept.)
        let wanted: Vec<(ColorInfo, u32)> = colours()
            .into_iter()
            .flat_map(|color| [8, 10].map(|bits| (color, bits)))
            .collect();
        assert!(wanted.len() > 4);
        let (done, ended) = std::sync::mpsc::channel();
        for film in 0..FILMS {
            let (pool, wanted, done) = (Arc::clone(&pool), wanted.clone(), done.clone());
            let _ = std::thread::spawn(move || {
                let target = [Matrix::Bt601, Matrix::Bt709][film];
                for picture in 0..100 {
                    let (color, bits) = wanted[picture % wanted.len()];
                    assert!(
                        pool.install(|| table(color, bits, Some(target), None))
                            .is_some()
                    );
                    let pause = (film * 5 + picture * 7) % 11;
                    std::thread::sleep(std::time::Duration::from_micros(pause as u64 * 300));
                }
                let _ = done.send(());
            });
        }
        for film in 0..FILMS {
            let limit = std::time::Duration::from_secs(60);
            assert_eq!(ended.recv_timeout(limit), Ok(()), "{film} of {FILMS}");
        }
    }
}
