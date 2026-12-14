//! M6.1096: the colours of films and pictures that have more of them than a disc (BT.2020, Display P3) or more light than
//! its white (HDR: HLG and PQ), as a disc shows them: the one conversion of the films `disccraft_transcode` reads and of
//! the stills read here, so that a film and a photo of one scene look alike.
//!
//! - Of standard light: the numbers are light by sRGB's curve, as an ordinary film's are taken to be; its primaries are
//!   made BT.709's (ITU-R BT.2087), and what lies outside those is cut off, as a photo's profile is converted (relative
//!   colorimetric).
//! - Of bright light: FilmCraft's conversion for a BT.709 sequence that maps the tones of its media by itself. HLG is
//!   shown as BT.2100-3 has it, for a display of 100 cd/m² (its system gamma is 0.85 there, BT.2390, not the 1.2 of one
//!   of 1,000), which is how phones show and share the films they record. PQ is light of BT.2408's reference white, 203
//!   cd/m², for the disc's white, the highlights brought under it by the knee of its EETF (BT.2408-9 annex 5, in BT.2390
//!   before): those up to 1,000 cd/m², or (M6.1123) as far as a film says its go where that is more. Colours outside BT.709
//!   are made paler until they are inside.

use craft_image_codecs::cicp::{Cicp, HLG_PEAK_NITS, REFERENCE_WHITE_NITS, linear_to_pq};
use craft_image_codecs::{Image, SampleType};
use filmcraft_color::spaces::{apply3, gamut_matrix, to_f32};
use filmcraft_color::{
    ColorInfo, ColorPipeline, ColorSpace, Gamut, HlgSdr, InputTransform, Primaries, Range,
    Transfer, WorkingSpace, linear_to_srgb, srgb_to_linear,
};
use rayon::prelude::*;

use crate::still::limits;

/// The conversion of one kind of wide or bright colours.
pub struct WideColours(Way);

enum Way {
    /// Of standard light: whether the numbers are the light itself, and its primaries to BT.709's.
    Standard { linear: bool, to_709: Matrix },
    /// Of bright light: FilmCraft's conversion, and the primaries to those it takes where they are others.
    Bright(Box<InputTransform>, Option<Matrix>),
}

type Matrix = [[f32; 3]; 3];

/// The numbers `from` to `to` are converted by, for light.
fn between(from: Gamut, to: Gamut) -> Matrix {
    to_f32(&gamut_matrix(from, to))
}

/// The brightest light PQ is taken to have (cd/m²), of a film that says nothing of it: that of the displays most are made on.
const PQ_NITS: f32 = 1000.0;

/// The brightest light PQ has numbers for (cd/m²).
const PQ_MOST_NITS: f32 = 10_000.0;

/// M6.1123: the brightest light (cd/m²) of a film in `color` that says its own goes up to `nits`, where it is taken for more
/// than PQ's otherwise is: what is brighter than that was white, all of it.
#[must_use]
pub fn brighter_light(color: ColorInfo, nits: Option<f32>) -> Option<f32> {
    let nits = nits.filter(|nits| color.transfer == Transfer::Pq && *nits > PQ_NITS)?;
    Some(nits.min(PQ_MOST_NITS))
}

impl WideColours {
    /// That of `color` (its primaries and its transfer; what it says of the planes is not looked at); `None` for the
    /// colours of an ordinary film or picture, BT.709's or BT.601's of standard light, whose numbers are the disc's.
    #[must_use]
    pub fn of(color: ColorInfo) -> Option<Self> {
        Self::up_to(color, None)
    }

    /// M6.1123: [`WideColours::of`] a film whose brightest light is `nits` cd/m² ([`brighter_light`]).
    #[must_use]
    pub fn up_to(color: ColorInfo, nits: Option<f32>) -> Option<Self> {
        let own = Gamut::from_primaries(color.primaries);
        let space = match color.transfer {
            Transfer::Pq => ColorSpace::Rec2100Pq,
            Transfer::Hlg => ColorSpace::Rec2100Hlg,
            Transfer::Bt709 | Transfer::Srgb | Transfer::Linear => {
                return match color.primaries {
                    Primaries::Bt2020 | Primaries::P3D65 => Some(Self(Way::Standard {
                        linear: color.transfer == Transfer::Linear,
                        to_709: between(own, Gamut::Bt709),
                    })),
                    Primaries::Bt709 | Primaries::Bt601_525 | Primaries::Bt601_625 => None,
                };
            }
        };
        let sequence = ColorPipeline {
            working: WorkingSpace::Rec709,
            wide_gamut: false,
            auto_tone_map: true,
            hlg_sdr: HlgSdr::Ootf,
        };
        // (Without one, the peak of PQ is taken as 1,000 cd/m² by it.)
        let peak = brighter_light(color, nits).map(f64::from);
        let conversion = InputTransform::new(space, Range::Full, &sequence, peak);
        let to_its_own = (own != space.gamut()).then(|| between(own, space.gamut()));
        Some(Self(Way::Bright(Box::new(conversion), to_its_own)))
    }

    /// What the disc shows of the numbers R'G'B' (0 to 1), as sRGB's, 0 to 1.
    #[must_use]
    pub fn shown(&self, numbers: [f32; 3]) -> [f32; 3] {
        let light = match &self.0 {
            Way::Standard { linear, to_709 } => {
                let light = if *linear {
                    numbers
                } else {
                    numbers.map(srgb_to_linear)
                };
                apply3(to_709, light)
            }
            Way::Bright(conversion, to_its_own) => {
                let light = numbers.map(|number| conversion.table.lookup(number));
                conversion.apply(match to_its_own {
                    Some(matrix) => apply3(matrix, light),
                    None => light,
                })
            }
        };
        light.map(|light| linear_to_srgb(light.clamp(0.0, 1.0)).clamp(0.0, 1.0))
    }
}

/// The colours of a still by its code points (ITU-T H.273 tables 2 and 3), as a film's of the same are read: BT.709's
/// curve and those near it are sRGB's numbers. `None` for what no film has.
fn noted(codes: Cicp) -> Option<ColorInfo> {
    Some(ColorInfo {
        primaries: match codes.primaries {
            1 | 2 => Primaries::Bt709,
            5 => Primaries::Bt601_625,
            6 | 7 => Primaries::Bt601_525,
            9 => Primaries::Bt2020,
            12 => Primaries::P3D65,
            _ => return None,
        },
        transfer: match codes.transfer {
            1 | 6 | 14 | 15 => Transfer::Bt709,
            2 | 13 => Transfer::Srgb,
            Cicp::TRANSFER_LINEAR => Transfer::Linear,
            Cicp::TRANSFER_PQ => Transfer::Pq,
            Cicp::TRANSFER_HLG => Transfer::Hlg,
            _ => return None,
        },
        ..ColorInfo::SRGB_FULL
    })
}

/// The light of a HEIC or an AVIF picture of bright colours: its reader does not give the file's numbers but the light
/// they stand for (`craft_image_codecs::cicp`: 1 is the reference white, HLG's as a display of 1,000 cd/m² shows it).
struct Light {
    /// HLG's; PQ's otherwise.
    hlg: bool,
    /// How much of the luminance each of its primaries has.
    weights: [f32; 3],
}

impl Light {
    /// That of `codes`, whose transfer is the one the file says (not linear light's, as its reader does).
    fn of(codes: Cicp) -> Option<Self> {
        let own = noted(codes)?;
        // BT.709's weights of what the primaries are in BT.709.
        let matrix = between(Gamut::from_primaries(own.primaries), Gamut::Bt709);
        let mut weights = [0.0; 3];
        for (row, share) in matrix.iter().zip([0.212_639, 0.715_169, 0.072_192]) {
            for (weight, part) in weights.iter_mut().zip(row) {
                *weight += share * part;
            }
        }
        Some(Self {
            hlg: own.transfer == Transfer::Hlg,
            weights,
        })
    }

    /// The numbers of `light` in the file.
    fn numbers(&self, light: [f32; 3]) -> [f32; 3] {
        if !self.hlg {
            return light.map(linear_to_pq);
        }
        // BT.2100-3 table 5: the display's light is the scene's, times the scene's luminance to the power of 0.2.
        let shown = light.map(|light| light.max(0.0) * (REFERENCE_WHITE_NITS / HLG_PEAK_NITS));
        let parts = shown.iter().zip(self.weights);
        let luminance: f32 = parts.map(|(shown, weight)| shown * weight).sum();
        if luminance <= 0.0 {
            return [0.0; 3];
        }
        let gain = luminance.powf(0.2 / 1.2);
        shown.map(|shown| hlg_number(shown / gain).min(1.0))
    }
}

/// HLG's number of a scene's light, both 0 to 1 (BT.2100-3 table 5).
fn hlg_number(light: f32) -> f32 {
    if light <= 1.0 / 12.0 {
        (3.0 * light).sqrt()
    } else {
        0.178_832_77 * (12.0 * light - 0.284_668_92).ln() + 0.559_910_7
    }
}

/// The pixels of `image`, a still whose colours are given by code points and no profile, as a disc shows a film of the
/// same ones: red, green, blue and a straight alpha. `bright` is the transfer the file of a HEIC or an AVIF picture says
/// when it is PQ's or HLG's. `None` for a still with a profile, which goes before the code points, for one without them,
/// and where they say what no film has.
pub(crate) fn still_as_a_film(image: &Image, bright: Option<u16>) -> Option<Vec<u8>> {
    /// About how many pixels are converted at a time.
    const PART: usize = 1 << 16;
    let mut codes = image.cicp.filter(|_| image.icc.is_none())?;
    let mut light = None;
    if codes.transfer == Cicp::TRANSFER_LINEAR && image.sample_type() == SampleType::F32 {
        // (One whose header does not say which is taken by its light, as PQ.)
        codes.transfer = bright.unwrap_or(Cicp::TRANSFER_PQ);
        light = Some(Light::of(codes)?);
    }
    let Some(wide) = WideColours::of(noted(codes)?) else {
        // Those of an ordinary film: the numbers as they are.
        return image.try_to_rgba8(&limits()).ok();
    };
    let (width, height) = image.dimensions();
    let (across, down) = (usize::try_from(width).ok()?, usize::try_from(height).ok()?);
    let line = image.data().len().checked_div(down)?;
    let lines = PART.checked_div(across)?.max(1);
    let mut rgba = Vec::new();
    let length = across.checked_mul(down)?.checked_mul(4)?;
    rgba.try_reserve_exact(length).ok()?;
    rgba.resize(length, 0);
    // (`as` saturates, and what is not a number is 0.)
    let nearest = |share: f32| (share * 255.0 + 0.5) as u8;
    rgba.par_chunks_mut(across.checked_mul(lines)?.checked_mul(4)?.max(1))
        .zip(image.data().par_chunks(line.checked_mul(lines)?.max(1)))
        .map(|(shown, stored)| {
            let height = u32::try_from(stored.len().checked_div(line)?).ok()?;
            let (layout, sample) = (image.layout(), image.sample_type());
            let part = Image::from_raw(width, height, layout, sample, stored.to_vec()).ok()?;
            let numbers = part.to_rgba_f32(&limits()).ok()?;
            let pixels = shown.as_chunks_mut::<4>().0.iter_mut();
            for (pixel, &[r, g, b, alpha]) in pixels.zip(numbers.as_chunks::<4>().0) {
                let mut numbers = [r, g, b];
                if let Some(light) = &light {
                    numbers = light.numbers(numbers);
                }
                let [r, g, b] = wide.shown(numbers).map(nearest);
                *pixel = [r, g, b, nearest(alpha)];
            }
            Some(())
        })
        .collect::<Option<()>>()?;
    Some(rgba)
}
