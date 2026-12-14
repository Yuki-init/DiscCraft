//! M6.1123: HDR films graded brighter than most. PQ's numbers stand for light up to 10,000 cd/m², and how far a film goes is
//! not in them: without more, its highlights are brought under the disc's white from 1,000 cd/m² down, and what is brighter
//! is white, all of it (M6.1096). Many films say it beside the video: the brightest pixel (MaxCLL), or the display they were
//! made on (SMPTE ST 2086), in the `clli` and `mdcv` boxes of an MP4 or a MOV, or in a Matroska track's colours. Where that
//! is more than 1,000, their pictures are made BT.709's here, behind the reader, with the highlights up to their own
//! brightest light brought under white: for the disc, the monitor and the thumbnails alike. Every other film is read as it
//! was.

use std::sync::Arc;

use disccraft_photo::brighter_light;
use filmcraft_color::{ColorInfo, Matrix, Transfer};
use filmcraft_frame::{AudioBuffer, PixelData, VideoFrame};
use filmcraft_media::{FrameRequest, MediaError, MediaInfo, MediaSource};

use crate::mirrored::LastMade;

/// The brightest light (cd/m²) of `media`'s film, where it says that it is more than is taken for it otherwise.
pub(crate) fn brightest(media: &dyn MediaSource) -> Option<f32> {
    let video = media.info().video.as_ref()?;
    brighter_light(video.color, video.hdr.as_ref()?.peak_nits())
}

/// `media` with its pictures as a disc shows them of a film whose brightest light is `nits`.
pub(crate) fn as_shown(media: Arc<dyn MediaSource>, nits: f32) -> Arc<dyn MediaSource> {
    Arc::new(Bright {
        media,
        nits,
        made: LastMade::default(),
    })
}

/// A film whose pictures are made BT.709's. (Its information stays the file's: what was made of it goes by that.)
struct Bright {
    media: Arc<dyn MediaSource>,
    nits: f32,
    made: LastMade,
}

impl MediaSource for Bright {
    fn info(&self) -> &MediaInfo {
        self.media.info()
    }

    fn video_frame(&self, request: FrameRequest) -> Result<Arc<VideoFrame>, MediaError> {
        let frame = self.media.video_frame(request)?;
        if frame.color.transfer != Transfer::Pq {
            return Ok(frame);
        }
        Ok(self.made.of(frame, |frame| standard(frame, self.nits)))
    }

    fn audio(
        &self,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        self.media.audio(start, frames, sample_rate)
    }

    fn audio_stream(
        &self,
        stream: usize,
        start: i64,
        frames: usize,
        sample_rate: u32,
    ) -> Result<AudioBuffer, MediaError> {
        self.media.audio_stream(stream, start, frames, sample_rate)
    }
}

/// `frame` in BT.709's colours: in planes, or as RGB where it has an alpha or an odd size. (One of RGB samples says its
/// colours itself, as before.)
fn standard(frame: &VideoFrame, nits: f32) -> VideoFrame {
    use crate::colour_table::{standard_picture_up_to, wide_rgba};
    let light = Some(nits);
    standard_picture_up_to(frame, Matrix::Bt709, light)
        .or_else(|| {
            Some(VideoFrame {
                data: PixelData::Rgba8(Arc::new(wide_rgba(frame, light)?)),
                color: ColorInfo::SRGB_FULL,
                ..frame.clone()
            })
        })
        .unwrap_or_else(|| frame.clone())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::{as_shown, brightest};
    use filmcraft_color::{ColorInfo, HdrMetadata, Matrix, Primaries, Range, Transfer};
    use filmcraft_frame::{AudioBuffer, Chroma, PixelData, VideoFrame};
    use filmcraft_media::{
        FrameRequest, MediaError, MediaInfo, MediaKind, MediaSource, VideoStreamInfo,
    };
    use filmcraft_time::{FrameRate, Tick};
    use std::sync::Arc;

    const PQ: ColorInfo = ColorInfo {
        primaries: Primaries::Bt2020,
        transfer: Transfer::Pq,
        matrix: Matrix::Bt2020Ncl,
        range: Range::Limited,
    };

    /// The light (cd/m²) of the film's squares, and its luma at 10 bits (SMPTE ST 2084, BT.2100-3 table 9).
    const GREYS: [(f32, u16); 8] = [
        (10.0, 327),
        (100.0, 509),
        (203.0, 573),
        (600.0, 675),
        (1000.0, 723),
        (2000.0, 789),
        (3000.0, 828),
        (4000.0, 855),
    ];

    /// A film of one picture, 2 x 2 pixels of each of [`GREYS`].
    struct Film(MediaInfo, Arc<VideoFrame>);

    impl Film {
        fn new(color: ColorInfo, hdr: Option<HdrMetadata>, alpha: bool) -> Arc<Self> {
            let (width, height) = (2 * GREYS.len(), 2);
            let luma = (0..width * height).map(|at| GREYS[at % width / 2].1);
            let grey = Arc::new(vec![512; width / 2]);
            let picture = VideoFrame {
                width: 16,
                height: 2,
                data: PixelData::Yuv16 {
                    planes: [Arc::new(luma.collect()), grey.clone(), grey],
                    chroma: Chroma::C420,
                    bits: 10,
                    alpha: alpha.then(|| Arc::new(vec![1023; width * height])),
                },
                color,
                par: (1, 1),
                pts: Tick(7),
            };
            let info = MediaInfo {
                name: "film.mp4".to_owned(),
                kind: MediaKind::Movie,
                duration: Tick(1),
                video: Some(VideoStreamInfo {
                    width: 16,
                    height: 2,
                    frame_rate: FrameRate { num: 24, den: 1 },
                    par: (1, 1),
                    codec: "HEVC".to_owned(),
                    pixel_format: "yuv420p10le".to_owned(),
                    color,
                    has_alpha: alpha,
                    bitrate: None,
                    hdr,
                    color_assumed: None,
                }),
                audio_streams: Vec::new(),
                container: "MP4".to_owned(),
                start_timecode: None,
                file_size: None,
            };
            Arc::new(Self(info, Arc::new(picture)))
        }
    }

    impl MediaSource for Film {
        fn info(&self) -> &MediaInfo {
            &self.0
        }

        fn video_frame(&self, _: FrameRequest) -> Result<Arc<VideoFrame>, MediaError> {
            Ok(Arc::clone(&self.1))
        }

        fn audio(&self, _: i64, _: usize, _: u32) -> Result<AudioBuffer, MediaError> {
            Err(MediaError::NoStream("audio"))
        }
    }

    fn light(max_cll: Option<f32>, mastering_max_nits: Option<f32>) -> Option<HdrMetadata> {
        Some(HdrMetadata {
            max_cll,
            mastering_max_nits,
            ..HdrMetadata::default()
        })
    }

    /// M6.1123: only a film of PQ that says that its light goes beyond 1,000 cd/m² is read another way: by its brightest
    /// pixel where it says that (no brighter than the display it was made on), by that display otherwise.
    #[test]
    fn a_film_is_bright_when_it_says_so() {
        let hlg = ColorInfo {
            transfer: Transfer::Hlg,
            ..PQ
        };
        for (color, hdr, nits) in [
            (PQ, None, None),
            (PQ, light(None, None), None),
            (PQ, light(Some(0.0), Some(0.0)), None),
            (PQ, light(Some(600.0), Some(4000.0)), None),
            (PQ, light(Some(1000.0), Some(1000.0)), None),
            (PQ, light(None, Some(1000.0)), None),
            (PQ, light(Some(f32::NAN), None), None),
            (PQ, light(None, Some(4000.0)), Some(4000.0)),
            (PQ, light(Some(0.0), Some(4000.0)), Some(4000.0)),
            (PQ, light(Some(2500.0), Some(4000.0)), Some(2500.0)),
            (PQ, light(Some(2500.0), Some(1000.0)), None),
            (PQ, light(Some(65_535.0), None), Some(10_000.0)),
            (hlg, light(Some(4000.0), Some(4000.0)), None),
            (ColorInfo::SRGB_FULL, light(Some(4000.0), None), None),
        ] {
            assert_eq!(brightest(&*Film::new(color, hdr, false)), nits, "{hdr:?}");
        }
    }

    /// M6.1123: 600, 1,000 and 2,000 cd/m² are told apart, which were all white; what is dark stays as it is. A picture that
    /// is asked for again is the same one.
    #[test]
    fn the_highlights_of_a_bright_film_stay_apart() {
        let film = Film::new(PQ, light(Some(4000.0), Some(4000.0)), false);
        let coded = film.video_frame(FrameRequest::full(Tick(0))).unwrap();
        let luma = |picture: &VideoFrame| {
            assert_eq!((picture.width, picture.height, picture.pts.0), (16, 2, 7));
            assert_eq!(picture.color.transfer, Transfer::Bt709);
            let PixelData::Yuv8 {
                planes: [y, cb, cr],
                chroma: Chroma::C420,
                alpha: None,
            } = &picture.data
            else {
                return Vec::new();
            };
            assert!(cb.iter().chain(&**cr).all(|chroma| *chroma == 128));
            GREYS.iter().enumerate().map(|(at, _)| y[2 * at]).collect()
        };
        let before = crate::colour_table::standard_picture(&coded, Matrix::Bt709).unwrap();
        let before: Vec<u8> = luma(&before);
        // (All of it as white as a disc's table makes it, 232 of 235.)
        assert!(
            before[3..].iter().all(|luma| *luma == before[7]),
            "{before:?}"
        );

        let shown = as_shown(film.clone(), 4000.0);
        assert_eq!(shown.info(), film.info());
        let picture = shown.video_frame(FrameRequest::full(Tick(0))).unwrap();
        let now = luma(&picture);
        assert!(now.is_sorted(), "{now:?}");
        assert!(now[3] + 5 < now[4] && now[4] + 3 < now[5], "{now:?}");
        assert!(now[7].abs_diff(before[7]) <= 2, "{now:?}");
        assert_eq!(before[0], now[0]);
        let again = shown.video_frame(FrameRequest::full(Tick(0))).unwrap();
        assert!(Arc::ptr_eq(&picture, &again));
    }

    /// M6.1123: a picture with an alpha has the same colours, as RGB; one whose numbers are not PQ's is not touched.
    #[test]
    fn other_pictures_of_a_bright_film() {
        let shown = |color, alpha| {
            let film = Film::new(color, light(Some(4000.0), None), alpha);
            let shown = as_shown(film.clone(), 4000.0);
            let picture = shown.video_frame(FrameRequest::full(Tick(0))).unwrap();
            (film.1.clone(), picture)
        };
        let (_, planes) = shown(PQ, false);
        let (_, alpha) = shown(PQ, true);
        assert!(matches!(alpha.data, PixelData::Rgba8(_)));
        for (one, other) in planes.to_rgba8().iter().zip(alpha.to_rgba8()) {
            assert!(one.abs_diff(other) <= 1);
        }
        let ordinary = ColorInfo {
            transfer: Transfer::Bt709,
            ..PQ
        };
        let (coded, same) = shown(ordinary, false);
        assert!(Arc::ptr_eq(&coded, &same));
    }
}
