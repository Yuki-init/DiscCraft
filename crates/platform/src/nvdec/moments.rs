//! M12.69: the moments of an interlaced picture's two fields, made on the card by DiscCraft's own kernel
//! (`moments.ptx`) with the arithmetic of the processor's path (crates/transcode/src/deinterlace.rs) and scaled there
//! ([`super::scale`]), so the pictures are the same to the bit. NVIDIA's own deinterlacers in the decoder
//! (`cudaVideoDeinterlaceMode_Adaptive`) were tried first and came out some seven VMAF points behind it
//! (docs/adr/0002-gpu-conversion.md).
//!
//! The decoder gives each frame woven and unscaled; the frame before and the one after it stay in device memory
//! beside it, and its moments are made when the one after it comes (or the stream ends).

use std::ffi::c_void;

use super::scale::{Frames, Plane, Scaler, blocks};
use super::{GpuMoments, field_parity, field_rows};
use crate::cuda::imp::Context;

/// The kernel's PTX, compiled by the driver when loaded.
const MOMENTS_PTX: &str = include_str!("moments.ptx");

/// What makes the moments of an interlaced source's fields.
pub(super) struct Moments {
    module: *mut c_void,
    /// The kernel `field_moment`.
    kernel: *mut c_void,
    top_first: bool,
    half: i64,
    /// The size the source's pictures are shown at (its frames in device memory have it).
    shown: (u32, u32),
    frames: Frames,
    /// What scales the moments; none: the pictures keep their size.
    scaler: Option<Scaler>,
    /// The bytes a row of the source's frames in device memory (the decoder's surfaces'), 0 before the first.
    pitch: u32,
    /// The source's frames around the one whose moments are made next: before it, it and after it, each with its
    /// time.
    window: [Option<(u64, i64)>; 3],
    spare: Vec<u64>,
    /// A moment before it is scaled, or (M6.1166) the two fields of a film's picture.
    moment: u64,
    /// All the device memory, freed by [`Moments::close`].
    made: Vec<u64>,
}

impl Moments {
    /// Loads the kernel (the context current). The moments are scaled by `scaler` (made for pictures `shown` large),
    /// or without one keep their size; woven ([`Moments::make`]) only with one.
    pub(super) fn open(
        context: &Context,
        wanted: &GpuMoments,
        shown: (u32, u32),
        frames: Frames,
        scaler: Option<Scaler>,
    ) -> Result<Self, String> {
        let mut moments = Self {
            module: std::ptr::null_mut(),
            kernel: std::ptr::null_mut(),
            top_first: wanted.top_first,
            half: wanted.half,
            shown,
            frames,
            scaler,
            pitch: 0,
            window: [None; 3],
            spare: Vec::new(),
            moment: 0,
            made: Vec::new(),
        };
        match moments.load(context) {
            Ok(()) => Ok(moments),
            Err(error) => {
                moments.close(context);
                Err(error)
            }
        }
    }

    /// The module and its kernel, for pictures of a size they take.
    fn load(&mut self, context: &Context) -> Result<(), String> {
        GpuMoments::check(self.shown)?;
        let [_, _, width, height] = self.frames.area;
        if self.scaler.is_none() && self.shown != (width, height) {
            return Err("GPU transcode: no scaler for the fields' moments".to_string());
        }
        let ptx = std::ffi::CString::new(MOMENTS_PTX)
            .map_err(|_| "GPU transcode: the kernels' text".to_string())?;
        self.module = context.load(&ptx)?;
        self.kernel = context.function(self.module, c"field_moment")?;
        Ok(())
    }

    /// `rows` rows of `pitch` bytes of device memory, freed at the end.
    fn alloc(&mut self, context: &Context, (pitch, rows): (u32, u32)) -> Result<u64, String> {
        let bytes = u64::from(pitch).saturating_mul(u64::from(rows));
        let memory = context.alloc(usize::try_from(bytes).unwrap_or(usize::MAX))?;
        self.made.push(memory);
        Ok(memory)
    }

    /// Copies the decoder's next picture (woven, the size shown, NV12 at `surface`: its address and bytes a row)
    /// shown at `time` in as the frame after. The copy runs on the card: the surface may go back to the decoder after
    /// a [`Context::synchronize`].
    pub(super) fn take(
        &mut self,
        context: &Context,
        (surface, pitch): Plane,
        time: i64,
    ) -> Result<(), String> {
        self.of_pitch(context, pitch)?;
        let size = (pitch, self.frame_rows());
        let to = match self.spare.pop() {
            Some(to) => to,
            None => self.alloc(context, size)?,
        };
        let bytes = u64::from(size.0).saturating_mul(u64::from(size.1));
        context.copy(to, surface, usize::try_from(bytes).unwrap_or(0))?;
        let [_, _, after] = &mut self.window;
        self.spare
            .extend(after.replace((to, time)).map(|(frame, _)| frame));
        Ok(())
    }

    /// The decoder's pictures have rows of `pitch` bytes.
    pub(super) fn of_pitch(&mut self, context: &Context, pitch: u32) -> Result<(), String> {
        if self.pitch == 0 && pitch >= self.shown.0 {
            self.pitch = pitch;
            self.moment = self.alloc(context, (pitch, self.frame_rows()))?;
        }
        if pitch != self.pitch {
            return Err("NVDEC: the pictures' rows change within the stream".to_string());
        }
        Ok(())
    }

    /// The bytes of a whole frame of the source.
    pub(super) fn frame_bytes(&self) -> usize {
        let bytes = u64::from(self.pitch).saturating_mul(u64::from(self.frame_rows()));
        usize::try_from(bytes).unwrap_or(usize::MAX)
    }

    /// The rows of a whole NV12 frame of the source: its luma's and its chroma's.
    fn frame_rows(&self) -> u32 {
        self.shown.1.saturating_add(self.shown.1 / 2)
    }

    /// The times of the first field's moment and the second's of the frame whose moments are next, once there is one.
    pub(super) fn next(&self) -> Option<[i64; 2]> {
        let [_, now, _] = self.window;
        now.map(|(_, time)| [time, time.saturating_add(self.half.max(0))])
    }

    /// The next frame's turn: the one after it is now, it is before.
    pub(super) fn advance(&mut self) {
        let [before, now, after] = self.window;
        self.spare.extend(before.map(|(frame, _)| frame));
        self.window = [now, after, None];
    }

    /// Makes the moment of the frame's second field or its first (`second`) in its place in the frame at `to`: the
    /// whole picture, or with `woven` only the lines of the frame that belong to that field. The kernels run on the
    /// card in the order given.
    pub(super) fn make(
        &self,
        context: &Context,
        second: bool,
        woven: bool,
        to: u64,
    ) -> Result<(), String> {
        let around = self.window.map(|frame| frame.map(|(frame, _)| frame));
        self.make_of(context, around, (second, woven), to)
    }

    /// [`Moments::make`] of the frame in the middle of the three `around` it, which are the source's as the decoder gave
    /// them (a frame before, it and one after).
    pub(super) fn make_of(
        &self,
        context: &Context,
        [before, now, after]: [Option<u64>; 3],
        (second, woven): (bool, bool),
        to: u64,
    ) -> Result<(), String> {
        let Some(now) = now else {
            return Err("GPU transcode: no picture to make a moment of".to_string());
        };
        // The neighbouring frame on the kept field's side in time, and the one on the other side (0: none).
        let (other, far) = if second {
            (after, before)
        } else {
            (before, after)
        };
        let kept = field_parity(self.top_first, second);
        if woven && self.scaler.is_none() {
            return Err("GPU transcode: no scaler for the fields' lines".to_string());
        }
        // To be scaled: into a picture of the source's size first; else straight into its place in the frame.
        let (made, made_at) = match self.scaler {
            Some(_) => {
                let whole = Frames {
                    area: [0, 0, self.shown.0, self.shown.1],
                    pitch: self.pitch,
                    rows: self.shown.1,
                };
                (whole, self.moment)
            }
            None => (self.frames, to),
        };
        for chroma in [false, true] {
            let rows = if chroma {
                self.shown.1 / 2
            } else {
                self.shown.1
            };
            let source = |frame: u64| {
                let luma_rows = if chroma { self.shown.1 } else { 0 };
                frame.saturating_add(u64::from(self.pitch).saturating_mul(u64::from(luma_rows)))
            };
            let sources = [now, other.unwrap_or(0), far.unwrap_or(0)]
                .map(|frame| if frame == 0 { 0 } else { source(frame) });
            let place = made.place(made_at, chroma);
            self.field_moment(context, place, sources, (self.shown.0, rows), kept)?;
        }
        match &self.scaler {
            Some(scaler) => scaler.picture(
                context,
                (self.moment, self.pitch),
                to,
                woven.then_some(kept),
            ),
            None => Ok(()),
        }
    }

    /// M6.1166: the picture whose lines are the top field's of the source's frame at `top` and the bottom field's of the one
    /// at `bottom`, in its place in the frame at `to`.
    pub(super) fn put_together(
        &self,
        context: &Context,
        [top, bottom]: [u64; 2],
        to: u64,
    ) -> Result<(), String> {
        let size = |value: u32| usize::try_from(value).unwrap_or(0);
        let pitch = size(self.pitch);
        let whole = if top == bottom {
            top
        } else {
            // The rows of the luma's and then the chroma's, each plane's in turn the one field's and the other's.
            for (above, plane) in [(0, self.shown.1), (self.shown.1, self.shown.1 / 2)] {
                for (parity, from) in [(0, top), (1, bottom)] {
                    let first = u64::from(self.pitch)
                        .saturating_mul(u64::from(above).saturating_add(u64::from(parity)));
                    context.copy_rows(
                        (self.moment.saturating_add(first), pitch.saturating_mul(2)),
                        (from.saturating_add(first), pitch.saturating_mul(2)),
                        (size(self.shown.0), size(field_rows(plane, parity))),
                    )?;
                }
            }
            self.moment
        };
        if let Some(scaler) = &self.scaler {
            return scaler.picture(context, (whole, self.pitch), to, None);
        }
        let chroma = u64::from(self.pitch).saturating_mul(u64::from(self.shown.1));
        for (is_chroma, from, rows) in [
            (false, whole, self.shown.1),
            (true, whole.saturating_add(chroma), self.shown.1 / 2),
        ] {
            let (place, place_pitch) = self.frames.place(to, is_chroma);
            context.copy_rows(
                (place, size(place_pitch)),
                (from, pitch),
                (size(self.shown.0), size(rows)),
            )?;
        }
        Ok(())
    }

    /// Runs `field_moment` for a plane of `width` bytes by `height` rows.
    fn field_moment(
        &self,
        context: &Context,
        (mut to, mut to_pitch): Plane,
        [mut now, mut other, mut far]: [u64; 3],
        (mut width, mut height): (u32, u32),
        mut kept: u32,
    ) -> Result<(), String> {
        let mut pitch = self.pitch;
        let mut arguments: [*mut c_void; 9] = [
            (&raw mut to).cast(),
            (&raw mut to_pitch).cast(),
            (&raw mut now).cast(),
            (&raw mut other).cast(),
            (&raw mut far).cast(),
            (&raw mut pitch).cast(),
            (&raw mut width).cast(),
            (&raw mut height).cast(),
            (&raw mut kept).cast(),
        ];
        // SAFETY: `field_moment` takes exactly (u64, u32, u64 x 3, u32 x 4), as these values are. Its threads inside
        // `width` x `height` (at least 2 rows, `GpuMoments::check`) read the planes at `now`, `other` and `far` (0:
        // not read), frames of `pitch` bytes a row this holds, only at rows within `height`, and write one byte each
        // of the moment's plane (a frame of the same size) or of the pictures' area of a frame buffer.
        unsafe { context.launch(self.kernel, blocks(width, height), &mut arguments) }
    }

    /// Frees the device memory and the kernels (the context current, its work done).
    pub(super) fn close(self, context: &Context) {
        for memory in self.made {
            context.free(memory);
        }
        if let Some(scaler) = self.scaler {
            scaler.close(context);
        }
        if !self.module.is_null() {
            context.unload(self.module);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::super::GpuMoments;
    use super::super::scale::tests::{Planes, nv12, same, woven};
    use super::{Frames, Moments, Scaler};
    use crate::cuda::imp::Context;
    use disccraft_transcode::hd::{GpuScale, reference_moment, reference_picture};

    /// The kernels' moments of three frames of `shown`'s size in `area` of a `frame`, as whole pictures or (`fields`)
    /// woven: each sample the processor's path's, the rest of the frame as it was.
    fn check(
        context: &Context,
        shown: (u32, u32),
        (area, frame): ([u32; 4], (u32, u32)),
        (top_first, fields): (bool, bool),
    ) {
        let size = |value: u32| value as usize;
        let shown_size = (size(shown.0), size(shown.1));
        let area_size = (size(area[2]), size(area[3]));
        let wanted = GpuMoments {
            top_first,
            half: 200_000,
            from: 0,
        };
        let frames = Frames {
            area,
            pitch: frame.0.div_ceil(256) * 256,
            rows: frame.1,
        };
        // As `gpu_pass` gives it: none for moments of the pictures' own size.
        let scaler = (fields || shown != (area[2], area[3])).then(|| {
            let scale = GpuScale::new(shown, (area[2], area[3]), fields).unwrap();
            let scale = crate::hw_video::scale_of(&scale);
            Scaler::open(context, &scale, shown, frames).unwrap()
        });
        let mut moments = Moments::open(context, &wanted, shown, frames, scaler).unwrap();
        let sources: Vec<Planes> = (0..3).map(|index| woven(shown_size, index)).collect();
        // The decoder's surface stands in a buffer of another pitch than the frame's.
        let pitch = shown.0.div_ceil(64) * 64 + 64;
        let surface_bytes = size(pitch) * shown_size.1 * 3 / 2;
        let surface = context.alloc(surface_bytes).unwrap();
        let out_bytes = size(frames.pitch) * size(frame.1) * 3 / 2;
        let out = context.alloc(out_bytes).unwrap();
        let blank = vec![0xAA; out_bytes];
        let mut made = 0usize;
        for index in 0..=sources.len() {
            if let Some(source) = sources.get(index) {
                let bytes = nv12(source, shown_size, size(pitch));
                context.upload(surface, &bytes).unwrap();
                moments
                    .take(context, (surface, pitch), 400_000 * index as i64)
                    .unwrap();
            }
            if let Some([first, second]) = moments.next() {
                let now = made;
                made += 1;
                assert_eq!(first, 400_000 * now as i64);
                assert_eq!(second, first + 200_000);
                let around = [now.checked_sub(1), Some(now), Some(now + 1)].map(|at| {
                    at.and_then(|at| sources.get(at))
                        .map(|planes| planes.each_ref().map(Vec::as_slice))
                });
                let references = [false, true].map(|second| {
                    reference_moment(around, shown_size, (top_first, second), area_size, fields)
                        .unwrap()
                });
                context.upload(out, &blank).unwrap();
                for (second, reference) in [false, true].into_iter().zip(&references) {
                    moments.make(context, second, fields, out).unwrap();
                    if !fields {
                        let given = context.download(out, out_bytes).unwrap();
                        same(&given, frames, (frame.0, [0xAA; 2]), |_| reference);
                        context.upload(out, &blank).unwrap();
                    }
                }
                if fields {
                    // Woven: the frame's even lines from the top field's moment, its odd ones from the bottom's.
                    let [first, second] = &references;
                    let (top, bottom) = if top_first {
                        (first, second)
                    } else {
                        (second, first)
                    };
                    let given = context.download(out, out_bytes).unwrap();
                    same(&given, frames, (frame.0, [0xAA; 2]), |line| {
                        if line % 2 == 0 { top } else { bottom }
                    });
                }
            }
            moments.advance();
        }
        assert_eq!(made, sources.len());
        context.synchronize().unwrap();
        context.free(surface);
        context.free(out);
        moments.close(context);
    }

    /// M12.69: the card's moments of an interlaced source's fields are the processor's path's to the bit: at the
    /// source's size, made smaller and larger, in an area with black around it, woven into another height's fields,
    /// the top field first and the bottom; the first frame without one before it, the last without one after. Nothing
    /// without an NVIDIA card.
    #[test]
    fn the_cards_moments_are_the_processors() {
        let Ok(context) = Context::create() else {
            eprintln!("skipped: no NVIDIA card");
            return;
        };
        for top_first in [true, false] {
            for (shown, area, frame) in [
                // At its own size, and within a wider frame.
                ((320, 240), [0, 0, 320, 240], (320, 240)),
                ((320, 240), [32, 0, 320, 240], (384, 240)),
                // Made smaller (1080i to 720p's scale, and by more than half), with bands above and below.
                ((480, 270), [0, 0, 320, 180], (320, 180)),
                ((480, 270), [0, 6, 192, 108], (192, 120)),
                // Made larger.
                ((180, 120), [46, 0, 388, 270], (480, 270)),
            ] {
                check(&context, shown, (area, frame), (top_first, false));
            }
            for (shown, area, frame) in [
                // 1080i's lines on an SD disc's, and SD's on 1080i's; the area from an odd chroma line too.
                ((480, 270), [0, 0, 180, 120], (180, 120)),
                ((480, 270), [0, 6, 180, 108], (180, 120)),
                ((180, 120), [0, 0, 480, 270], (480, 270)),
            ] {
                check(&context, shown, (area, frame), (top_first, true));
            }
        }
        context.pop();
    }

    /// M6.1166: the top field of one frame and the bottom field of another, put together on the card and scaled, are to the
    /// bit what the processor's path makes of them; so is one frame as it is. Nothing without an NVIDIA card.
    #[test]
    fn two_fields_put_together_are_the_processors() {
        let Ok(context) = Context::create() else {
            eprintln!("skipped: no NVIDIA card");
            return;
        };
        for (shown, area, frame) in [
            ((320, 240), [32, 0, 320, 240], (384_u32, 240)),
            ((480, 270), [0, 6, 192, 108], (192, 120)),
            ((180, 120), [46, 0, 388, 270], (480, 270)),
        ] {
            let size = |value: u32| value as usize;
            let shown_size = (size(shown.0), size(shown.1));
            let wanted = GpuMoments {
                top_first: true,
                half: 200_000,
                from: 0,
            };
            let frames = Frames {
                area,
                pitch: frame.0.div_ceil(256) * 256,
                rows: frame.1,
            };
            let scaler = (shown != (area[2], area[3])).then(|| {
                let scale = GpuScale::new(shown, (area[2], area[3]), false).unwrap();
                let scale = crate::hw_video::scale_of(&scale);
                Scaler::open(&context, &scale, shown, frames).unwrap()
            });
            let mut moments = Moments::open(&context, &wanted, shown, frames, scaler).unwrap();
            let pitch = shown.0.div_ceil(64) * 64 + 64;
            moments.of_pitch(&context, pitch).unwrap();
            let sources = [0, 1].map(|index| woven(shown_size, index));
            let held = sources.each_ref().map(|source| {
                let buffer = context.alloc(moments.frame_bytes()).unwrap();
                let bytes = nv12(source, shown_size, size(pitch));
                context.upload(buffer, &bytes).unwrap();
                buffer
            });
            let out_bytes = size(frames.pitch) * size(frame.1) * 3 / 2;
            let out = context.alloc(out_bytes).unwrap();
            for [top, bottom] in [[0, 1], [1, 0], [1, 1]] {
                context.upload(out, &vec![0xAA; out_bytes]).unwrap();
                let fields = [held[top], held[bottom]];
                moments.put_together(&context, fields, out).unwrap();
                let mut whole = sources[top].clone();
                for (plane, width) in [
                    (0, shown_size.0),
                    (1, shown_size.0 / 2),
                    (2, shown_size.0 / 2),
                ] {
                    let lines = whole[plane].chunks_exact_mut(width);
                    let below = sources[bottom][plane].chunks_exact(width);
                    for (line, below) in lines.zip(below).skip(1).step_by(2) {
                        line.copy_from_slice(below);
                    }
                }
                let planes = whole.each_ref().map(Vec::as_slice);
                let area_size = (size(area[2]), size(area[3]));
                let reference = reference_picture(planes, shown_size, area_size, false).unwrap();
                let given = context.download(out, out_bytes).unwrap();
                same(&given, frames, (frame.0, [0xAA; 2]), |_| &reference);
            }
            context.synchronize().unwrap();
            for buffer in held.into_iter().chain([out]) {
                context.free(buffer);
            }
            moments.close(&context);
        }
        context.pop();
    }

    /// M12.69: frames well before the pictures wanted are passed over, the ones beside the first wanted are not.
    #[test]
    fn frames_before_the_pictures_wanted_are_passed_over() {
        let second = 10_000_000;
        let moments = GpuMoments {
            top_first: true,
            half: 200_000,
            from: second,
        };
        // 25 frames a second: the frame at 1 s, the one before it and one more are taken.
        for (frame, passed) in [(0, true), (21, true), (22, false), (24, false), (25, false)] {
            assert_eq!(moments.passed(frame * 400_000), passed, "frame {frame}");
        }
        assert!(!moments.passed(i64::MAX));
    }
}
