//! HD titles (ROADMAP M10): a timeline's video, or a slideshow's pictures (M10.6), encoded to H.264 at the disc's
//! HD format (`BdVideo`), or to MPEG-2 for the interlaced formats (1080i, M10.14), in place of its SD MPEG-2 video. The audio, chapters and timing stay those of the title's SD streams; subtitles are drawn
//! again at the HD size.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use disccraft_bdmv::StreamCoding;
use disccraft_dvd::{SubtitleTrack, TitleSource, TitleStreams};
use disccraft_m2tsmux::StreamKind;
use disccraft_project::Tick;
use disccraft_project::{BdCodec, BdVideo};
use disccraft_project::{Project, TimelineId};
use disccraft_transcode::h264_hrd::{self, Hrd};
use disccraft_transcode::h264_joins::{self, Joint};
use disccraft_transcode::hd::{
    AccessUnit, HdCodec, HdOptions, HdPart, file_fits_the_buffer, keep_h264_to_the_buffer,
    read_h264_index, transcode_h264_part,
};

/// Ticks in a second (the project's time base).
const TICKS_PER_SECOND: i64 = 254_016_000_000;

use crate::at_a_time;
use crate::at_pictures::{Places, Start};
use crate::chapter_gops::{Encode, Title as ChapterTitle, on_chapters};
use crate::clip_joins::in_time;
use crate::one_rate;
use crate::over_room::{self, chosen_rates};
use crate::own_times::as_they_say;
use crate::shown_again::shown_again;
use crate::{BdError, invalid, io_error};

/// The bitrates of the disc's HD menus (a still ignores them: it is coded at a fixed quantiser).
pub(crate) fn menu_rates(choice: BdCodec, video: BdVideo) -> (u32, u32) {
    // ([`codec`] makes no HEVC: an Ultra HD disc is not built, M12.43.)
    disccraft_dvd::hd_menu_kbps(codec(choice, video) == HdCodec::Mpeg2)
}

/// How the disc's HD video in format `video` is coded on a disc whose codec is `choice` (M12.28): MPEG-2 for the
/// interlaced formats unless the disc asks for H.264 (then coded as interlaced frames), else H.264.
pub(crate) fn codec(choice: BdCodec, video: BdVideo) -> HdCodec {
    if choice.mpeg2(video) {
        HdCodec::Mpeg2
    } else {
        HdCodec::H264
    }
}

/// The multiplexer's stream kind of the disc's HD video.
pub(crate) fn kind(choice: BdCodec, video: BdVideo) -> StreamKind {
    kind_of(codec(choice, video))
}

/// The multiplexer's stream kind of HD video coded as `codec`.
pub(crate) fn kind_of(codec: HdCodec) -> StreamKind {
    match codec {
        HdCodec::Mpeg2 => StreamKind::Mpeg2Video,
        // HEVC is never multiplexed onto a disc yet (M12.43: no Ultra HD Blu-ray), [`codec`] makes none.
        HdCodec::H264 | HdCodec::Hevc => StreamKind::H264Video,
    }
}

/// The clip and playlist attributes of video in the HD format `video` (`None` for SD): the format code (4 for
/// 1080i, 5 for 720p, 6 for 1080p), the frame rate code (1 23.976, 2 24, 3 25, 4 29.97, 6 50, 7 59.94; an
/// interlaced format has its frames' rate) and 16:9 (a 4:3 source is pillarboxed in the HD frame).
pub(crate) fn coding(choice: BdCodec, video: BdVideo) -> Option<StreamCoding> {
    coding_of(video, codec(choice, video))
}

/// [`coding`] of video in the format `video` that is coded as `codec` (a title whose own H.264 went on the disc as
/// it is, on a disc whose encoded video is MPEG-2).
pub(crate) fn coding_of(video: BdVideo, codec: HdCodec) -> Option<StreamCoding> {
    let (_, height, num, den) = video.hd()?;
    let video_format = if video.interlaced() {
        4
    } else if height >= 1080 {
        6
    } else {
        5
    };
    let frame_rate = match (num, den) {
        (24_000, 1001) => 1,
        (24, 1) => 2,
        (25, 1) => 3,
        (50, 1) => 6,
        (60_000, 1001) => 7,
        _ => 4,
    };
    Some(match codec {
        HdCodec::Mpeg2 => StreamCoding::Mpeg2Video {
            video_format,
            frame_rate,
            aspect: 3,
        },
        // As in [`kind_of`]: no HEVC on a disc yet.
        HdCodec::H264 | HdCodec::Hevc => StreamCoding::H264Video {
            video_format,
            frame_rate,
            aspect: 3,
        },
    })
}

/// The encoder's settings for the disc's HD format at a target and peak bitrate in kilobits per second; `None`
/// for SD.
pub(crate) fn options(
    choice: BdCodec,
    video: BdVideo,
    (target_kbps, max_kbps): (u32, u32),
) -> Option<HdOptions> {
    let (width, height, fps_num, fps_den) = video.hd()?;
    let codec = codec(choice, video);
    Some(HdOptions {
        width,
        height,
        fps_num,
        fps_den,
        target_kbps,
        max_kbps,
        codec,
        quality: disccraft_transcode::BEST_QUALITY,
        rendering: disccraft_transcode::Rendering::default(),
        mode: disccraft_transcode::RateMode::Vbr,
        // H.264 of a 1080i format: coded as interlaced frames (M12.28).
        interlaced: codec == HdCodec::H264 && video.interlaced(),
        wide: false,
    })
}

/// The encoder's settings for an SD Blu-ray's H.264 (M10.41): 720 x 480 at 29.97 or 720 x 576 at 25 frames a second,
/// coded as interlaced frames, shown 16:9 when `wide` (else 4:3), at a target and peak bitrate in kilobits per
/// second; `None` unless the disc is SD in H.264.
pub(crate) fn sd_options(
    project: &Project,
    wide: bool,
    (target_kbps, max_kbps): (u32, u32),
) -> Option<HdOptions> {
    if !project.settings.bd_sd_h264() {
        return None;
    }
    let (height, fps_num, fps_den) = match project.settings.standard {
        disccraft_project::VideoStandard::Ntsc => (480, 30_000, 1001),
        disccraft_project::VideoStandard::Pal => (576, 25, 1),
    };
    Some(HdOptions {
        width: 720,
        height,
        fps_num,
        fps_den,
        target_kbps,
        max_kbps,
        codec: HdCodec::H264,
        quality: disccraft_transcode::BEST_QUALITY,
        rendering: disccraft_transcode::Rendering::default(),
        mode: disccraft_transcode::RateMode::Vbr,
        interlaced: true,
        wide,
    })
}

/// What the cache's file names say of an SD Blu-ray's H.264 besides [`format_key`] (M10.41): its lines and whether
/// it is shown 16:9.
pub(crate) fn sd_key(options: &HdOptions) -> String {
    format!("-{}{}", options.height, if options.wide { "w" } else { "" })
}

/// The cache's name for the coding of `timeline`'s title in format `format` and `codec`, as [`hd_title`] names it
/// (an HDV title made narrower aside).
fn title_key(
    project: &Project,
    timeline: &disccraft_project::Timeline,
    format: BdVideo,
    codec: HdCodec,
) -> String {
    let mut key = format_key(format, codec, None);
    if format.is_sd()
        && let Some(options) = sd_options(project, timeline.wide(&project.settings), (0, 0))
    {
        key.push_str(&sd_key(&options));
    }
    key
}

/// Whether a title of the coding `format` ([`format_key`], [`sd_key`]) is coded at `size`: pictures of another are scaled.
/// An SD one counts as of another size whatever it is: how its frame is shown depends on the title.
fn is_coded_at(format: &str, (width, height): (u32, u32)) -> bool {
    BdVideo::ALL
        .into_iter()
        .find(|video| format.starts_with(video.id()))
        .and_then(|video| Some((video.video_width()?, video.hd()?.1)))
        .is_some_and(|(own, lines)| {
            let own = if format.ends_with("-1440") { 1440 } else { own };
            (width, height) == (own, lines)
        })
}

/// The frames a second (numerator, denominator) of a title in format `format`, and whether it is interlaced.
fn title_rate(project: &Project, format: BdVideo) -> ((u32, u32), bool) {
    match format.hd().filter(|_| !format.is_sd()) {
        Some((_, _, num, den)) => ((num, den), format.interlaced()),
        None => (standard_rate(project), format.is_sd()),
    }
}

/// Reads an HD title's access units from its cached streams one at a time, as the multiplexer writes them.
pub(crate) struct HdReader {
    /// The title's files, each with the offset its first byte and the number its first unit have in the title's
    /// stream.
    files: Vec<(u64, usize, HdSource)>,
    /// The one that is read now, by its place among them (M6.877: a title has hundreds, and a disc many titles; their
    /// units are asked for one after the other).
    open: std::sync::Mutex<Option<(usize, std::fs::File)>>,
    /// Each unit's offset and length.
    units: Vec<(u64, u32)>,
    /// M6.931: what its units say of a player's buffer ([`HdTitle::hrd`]).
    hrd: Option<Hrd>,
    /// M6.1158: the units that start a recording behind another one ([`HdTitle::joints`]).
    joints: Vec<(usize, Joint)>,
    /// M6.1159: the rate and the buffer the sequence headers of its MPEG-2 clips say ([`HdTitle::one_rate`]).
    rate: Option<one_rate::Said>,
}

impl disccraft_m2tsmux::UnitData for HdReader {
    fn read(&self, unit: usize) -> std::io::Result<Vec<u8>> {
        let mut data = self.read_coded(unit)?;
        if let Some(rate) = self.rate {
            one_rate::say(&mut data, rate);
            one_rate::say_no_delay(&mut data);
        }
        if let Some(joint) = self.joint(unit) {
            return Ok(joint.write(&data).unwrap_or(data));
        }
        Ok(match &self.hrd {
            // (One that is not made like the others stays as it is.)
            Some(hrd) => hrd.write(unit, &data).unwrap_or(data),
            None => data,
        })
    }

    fn len(&self, unit: usize) -> usize {
        let added = self.hrd.as_ref().map_or(0, |hrd| hrd.added(unit));
        let added = added + self.joint(unit).map_or(0, |_| h264_joins::MOST_ADDED);
        self.units
            .get(unit)
            .map_or(0, |(_, len)| (*len as usize).saturating_add(added))
    }

    /// What is read as it was coded is as long as its index says; else it is read to know.
    fn size(&self, unit: usize) -> std::io::Result<usize> {
        let (offset, len) = self.units.get(unit).copied().unwrap_or_default();
        let file = self.files.partition_point(|(base, ..)| *base <= offset);
        let source = file.checked_sub(1).and_then(|file| self.files.get(file));
        match source {
            Some((_, _, HdSource::Encoded(_) | HdSource::File(_)))
                if self.hrd.is_none() && self.joint(unit).is_none() =>
            {
                Ok(len as usize)
            }
            _ => disccraft_m2tsmux::UnitData::read(self, unit).map(|data| data.len()),
        }
    }
}

impl HdReader {
    /// What reads `units` out of `files` ([`HdTitle::streams`]) as they were coded.
    pub(crate) fn of(files: Vec<(u64, usize, HdSource)>, units: &[AccessUnit]) -> Self {
        Self {
            files,
            open: std::sync::Mutex::new(None),
            units: units.iter().map(|unit| (unit.offset, unit.len)).collect(),
            hrd: None,
            joints: Vec::new(),
            rate: None,
        }
    }

    fn joint(&self, unit: usize) -> Option<&Joint> {
        let at = self
            .joints
            .binary_search_by_key(&unit, |(unit, _)| *unit)
            .ok()?;
        self.joints.get(at).map(|(_, joint)| joint)
    }

    /// Unit `unit` as it was coded.
    pub(crate) fn read_coded(&self, unit: usize) -> std::io::Result<Vec<u8>> {
        let (offset, len) = self.units.get(unit).copied().ok_or_else(|| {
            std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("no unit {unit}"))
        })?;
        // The file the unit is in: the last that starts at or before it (a unit lies in one file).
        let at = self
            .files
            .partition_point(|(base, ..)| *base <= offset)
            .checked_sub(1);
        let (at, (base, first, source)) = at
            .and_then(|at| Some((at, self.files.get(at)?)))
            .ok_or_else(|| {
                std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("no unit {unit}"))
            })?;
        let mut open = self
            .open
            .lock()
            .map_err(|_| std::io::Error::other("the HD stream reader was poisoned"))?;
        let file = match open.take() {
            Some((opened, file)) if opened == at => file,
            _ => {
                let path = source.path();
                std::fs::File::open(path).map_err(|error| {
                    std::io::Error::new(error.kind(), format!("{}: {error}", path.display()))
                })?
            }
        };
        let file = &mut open.insert((at, file)).1;
        // Pictures left in their own file are read from it as access units.
        match source {
            HdSource::Samples(samples) => {
                return samples.read(file, unit.saturating_sub(*first));
            }
            HdSource::Transport(ts) => return ts.read(file, unit.saturating_sub(*first)),
            HdSource::Encoded(_) | HdSource::File(_) => {}
        }
        disccraft_transcode::hd::read_unit(file, offset.saturating_sub(*base), len)
    }
}

/// Where a part of a title's HD video is read from.
#[derive(Debug, Clone)]
pub(crate) enum HdSource {
    /// A cached elementary stream DiscCraft encoded.
    Encoded(PathBuf),
    /// A cached elementary stream that goes on the disc as it is, taken out of a file.
    File(PathBuf),
    /// The pictures of a Matroska or MP4 file whose H.264 goes on the disc as it is, left in that file.
    Samples(std::sync::Arc<disccraft_dvd::H264Samples>),
    /// The pictures of a transport stream whose H.264 goes on the disc as it is, left in that file (M6.367).
    Transport(std::sync::Arc<disccraft_dvd::TsUnits>),
}

impl HdSource {
    fn path(&self) -> &Path {
        match self {
            Self::Encoded(path) | Self::File(path) => path,
            Self::Samples(samples) => samples.path(),
            Self::Transport(ts) => ts.path(),
        }
    }
}

/// A title's HD video.
pub(crate) struct HdTitle {
    /// The disc's HD format.
    pub(crate) video: BdVideo,
    /// How this title's video is coded: the disc's coding, or H.264 that went on the disc as it is.
    pub(crate) codec: HdCodec,
    /// The cached elementary streams (H.264 Annex B, or MPEG-2) that make the title's stream one after another
    /// (one for each clip and gap), each with the offset of its first byte in that stream. Read a unit at a time
    /// as the clip is written.
    pub(crate) streams: Vec<(u64, usize, HdSource)>,
    /// Its access units (offsets in the title's stream), time stamps in 90 kHz from 0.
    pub(crate) units: Vec<AccessUnit>,
    /// Frame size.
    pub(crate) width: u16,
    /// Frame height.
    pub(crate) height: u16,
    /// Frame rate (numerator, denominator).
    pub(crate) rate: (u32, u32),
    /// Subtitle tracks drawn at the HD size.
    pub(crate) subtitles: Vec<SubtitleTrack>,
    /// M6.829: where its clips start, when that is not where the timeline has them.
    pub(crate) places: Option<Places>,
    /// When the first picture of each of its clips is shown (90 kHz from 0); none of a slideshow.
    pub(crate) clips: Vec<i64>,
}

impl HdTitle {
    /// A reader of its access units for the multiplexer.
    pub(crate) fn reader(&self) -> Result<HdReader, BdError> {
        for (_, _, source) in &self.streams {
            let path = source.path();
            let _ = std::fs::metadata(path).map_err(|error| io_error(path, error))?;
        }
        let mut reader = HdReader::of(self.streams.clone(), &self.units);
        reader.hrd = self.hrd(&reader)?;
        reader.joints = self.joints(&reader)?;
        reader.rate = self.one_rate(&reader)?;
        Ok(reader)
    }

    /// M6.1159: the rate and the size of the buffer the sequence headers of its MPEG-2 clips say: the most any has, when they
    /// do not all say the same. M6.1171: those that go on the disc as they are as well.
    fn one_rate(&self, reader: &HdReader) -> Result<Option<one_rate::Said>, BdError> {
        if self.codec != HdCodec::Mpeg2 {
            return Ok(None);
        }
        let mut headers = Vec::new();
        for (_, first, source) in &self.streams {
            let unit = reader.read_coded(*first);
            let unit = unit.map_err(|error| io_error(source.path(), error))?;
            headers.extend(one_rate::said(&unit));
        }
        let most = headers.iter().copied().reduce(one_rate::Said::both);
        Ok(most.filter(|most| headers.iter().any(|own| own != most)))
    }

    /// M6.1158: what the first pictures of its recordings say of a player's buffer where they go on the disc as they are behind
    /// another one, when that is not what they say themselves.
    fn joints(&self, reader: &HdReader) -> Result<Vec<(usize, Joint)>, BdError> {
        let mut found = Vec::new();
        if self.codec != HdCodec::H264 {
            return Ok(found);
        }
        for [(_, before, own), (_, first, next)] in self.streams.array_windows() {
            let encoded = |source: &HdSource| matches!(source, HdSource::Encoded(_));
            let units = self.units.get(*before..*first).unwrap_or_default();
            let Some(period) = units.iter().rposition(|unit| unit.keyframe) else {
                continue;
            };
            if encoded(own) || encoded(next) {
                continue;
            }
            let read = |unit: usize, source: &HdSource| {
                let data = reader.read_coded(unit);
                data.map_err(|error| io_error(source.path(), error))
            };
            let (start, unit) = (read(before + period, own)?, read(*first, next)?);
            let time = self.units.get(*first).map_or(0, |unit| unit.dts);
            let last = units.get(period..).unwrap_or_default();
            let joint = Joint::new((&start, last), (&unit, time));
            found.extend(joint.map(|joint| (*first, joint)));
        }
        Ok(found)
    }

    /// M6.931: what the title's units (read by `reader`) say of a player's buffer: those of H.264 that DiscCraft encoded,
    /// all of it (M6.934: whichever encoder made each of its files). M6.933: in another title, what NVIDIA's encoder said of
    /// its own in the encodes of earlier versions is taken out (M6.1165: and they say that a decoder keeps as many frames as
    /// the clips do that go on the disc as they are). `None`: they go on the disc as they are.
    fn hrd(&self, reader: &HdReader) -> Result<Option<Hrd>, BdError> {
        if self.codec != HdCodec::H264 {
            return Ok(None);
        }
        let mut recorded = Vec::new();
        let parts = self
            .streams
            .iter()
            .map(|(_, first, source)| {
                let unit = reader
                    .read_coded(*first)
                    .map_err(|error| io_error(source.path(), error))?;
                let encoded = matches!(source, HdSource::Encoded(_));
                if !encoded {
                    recorded.extend(h264_hrd::kept_by(&unit));
                }
                let set = encoded.then(|| h264_hrd::parameter_set(&unit));
                Ok((*first, set.flatten()))
            })
            .collect::<Result<Vec<_>, BdError>>()?;
        Ok(Hrd::beside(&parts, &recorded, &self.units))
    }

    /// One frame in 90 kHz units.
    pub(crate) fn frame_90k(&self) -> i64 {
        let (num, den) = self.rate;
        i64::from(den)
            .saturating_mul(90_000)
            .checked_div(i64::from(num.max(1)))
            .unwrap_or(3003)
    }
}

/// M6.931: the buffer of a menu's video coded as `codec` ([`HdTitle::hrd`]): its access units are `units`, `first` the first
/// one's bytes.
pub(crate) fn menu_hrd(codec: HdCodec, first: &[u8], units: &[AccessUnit]) -> Option<Hrd> {
    if codec != HdCodec::H264 {
        return None;
    }
    Hrd::new(&h264_hrd::parameter_set(first)?, units)
}

/// The HD format `title` is made in: a timeline's its video's own (M6.325) or the project's, a slideshow's the
/// project's.
pub(crate) fn title_video(project: &Project, title: &TitleStreams) -> BdVideo {
    match title.source {
        TitleSource::Timeline(id) => project
            .timelines
            .get(&TimelineId(id))
            .map_or(project.settings.bd_video, |timeline| {
                project.title_bd_video(timeline)
            }),
        TitleSource::Slideshow(_) => project.settings.bd_video,
    }
}

/// The codec choice `title` is made with: a timeline's its video's own (M10.39) or the project's, a slideshow's the
/// project's.
pub(crate) fn title_codec(project: &Project, title: &TitleStreams) -> BdCodec {
    match title.source {
        TitleSource::Timeline(id) => project
            .timelines
            .get(&TimelineId(id))
            .map_or(project.settings.bd_codec, |timeline| {
                project.title_bd_codec(timeline)
            }),
        TitleSource::Slideshow(_) => project.settings.bd_codec,
    }
}

/// The rates (target and peak, kilobits per second) `title` is encoded at from the project's `budget`: those of
/// its codec ([`disccraft_dvd::HdBudget::rates_for`]); nothing without a budget.
pub(crate) fn title_rates(
    project: &Project,
    title: &TitleStreams,
    budget: Option<&disccraft_dvd::HdBudget>,
) -> (u32, u32) {
    budget.map_or((0, 0), |budget| {
        budget.rates_for(title_codec(project, title).mpeg2(title_video(project, title)))
    })
}

/// The part of the cache's file names that says how a title's video is coded: the format's id, then the coding
/// when it is not the format's automatic one (1080i as H.264, M12.28; a progressive format as MPEG-2, M10.39), then
/// HDV's narrower width (M6.388).
pub(crate) fn format_key(video: BdVideo, codec: HdCodec, narrow: Option<u32>) -> String {
    let mut key = video.id().to_owned();
    let mpeg2 = codec == HdCodec::Mpeg2;
    if mpeg2 != BdCodec::Auto.mpeg2(video) {
        key.push_str(if mpeg2 { "-mpeg2" } else { "-h264" });
    }
    if let Some(narrow) = narrow {
        key.push_str(&format!("-{narrow}"));
    }
    key
}

/// The most titles made side by side ([`hd_titles`]).
const MOST_TITLES_AT_ONCE: usize = 4;

/// The HD video of every title (see [`hd_title`]), several made side by side (M6.368): the MPEG-2 encoder of a
/// 1080i title works on one core, so titles made one after another left most of the machine idle (long H.264 is encoded in
/// several stretches at a time by itself, M6.1050, and short clips are several at a time, M6.1097: no more of them for all the
/// titles together than for one). One title for every eight cores, up to [`MOST_TITLES_AT_ONCE`]; the progress of each comes
/// back here. The first failure is returned: no further title is started after it, and those being made are given up.
pub(crate) fn hd_titles(
    project: &Project,
    titles: &[TitleStreams],
    cache_dir: &Path,
    budget: Option<&disccraft_dvd::HdBudget>,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Vec<Option<HdTitle>>, BdError> {
    let made = |title: &TitleStreams, progress: &mut dyn FnMut(&str, f32)| {
        let rates = title_rates(project, title, budget);
        let made = hd_title(project, title, cache_dir, rates, progress)?;
        if let Some(made) = &made {
            over_room::check(project, title, made)?;
        }
        Ok(made)
    };
    several_titles(project, titles, &made, progress)
}

/// M6.1097: the HD video of every title is made, several side by side as in a build, for the build that finds it in the cache.
pub(crate) fn encode_titles(
    project: &Project,
    titles: &[TitleStreams],
    cache_dir: &Path,
    budget: Option<&disccraft_dvd::HdBudget>,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<(), BdError> {
    let made = |title: &TitleStreams, progress: &mut dyn FnMut(&str, f32)| {
        let rates = title_rates(project, title, budget);
        hd_title(project, title, cache_dir, rates, progress).map(|_| ())
    };
    several_titles(project, titles, &made, progress).map(|_| ())
}

/// What `made` makes of each of the `titles`, several at a time.
fn several_titles<R: Send>(
    project: &Project,
    titles: &[TitleStreams],
    made: &(dyn Fn(&TitleStreams, &mut dyn FnMut(&str, f32)) -> Result<R, BdError> + Sync),
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Vec<R>, BdError> {
    let workers = disccraft_transcode::threads()
        .div_euclid(8)
        .clamp(1, MOST_TITLES_AT_ONCE)
        .min(titles.len());
    // M6.1031: a title that a player would not have in time stops the build as soon as its video is made, and those that may
    // be one are made first.
    let sources: Vec<TitleSource> = titles.iter().map(|title| title.source).collect();
    let order = over_room::order(project, &sources);
    at_a_time::each(
        (titles, &order),
        workers,
        &|title, report| {
            made(title, &mut |label, fraction| {
                report((label.to_owned(), fraction));
            })
        },
        &mut |_, (label, fraction)| progress(&label, fraction),
    )
}

/// The lock of the cache file `path` while it is made (M6.368): titles made side by side may play the same clip,
/// whose encode the second waits for and then finds made. (The cache's, M6.1188: sound made side by side shares it.)
pub(crate) use disccraft_dvd::cache::making;

/// The HD video of `title` when the disc's titles are HD: a timeline's video or a slideshow's pictures, encoded
/// once at `rates` (target and peak, kilobits per second: [`title_rates`]) in its format ([`title_video`]) and kept
/// in `cache_dir` (a timeline's by the video file, its size and time, the format and the rates).
pub(crate) fn hd_title(
    project: &Project,
    title: &TitleStreams,
    cache_dir: &Path,
    rates: (u32, u32),
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Option<HdTitle>, BdError> {
    let video = title_video(project, title);
    let video_format = video;
    // An HD title, or an SD Blu-ray's H.264 one (M10.41).
    let Some(options) = options(title_codec(project, title), video, rates)
        .or_else(|| sd_options(project, title.wide, rates))
    else {
        return Ok(None);
    };
    let (width, height, fps_num, fps_den) = (
        options.width,
        options.height,
        options.fps_num,
        options.fps_den,
    );
    let size = |value: u32| u16::try_from(value).map_err(|_| invalid("HD size too large"));
    // The width the format's video is coded at (M10.40: 1440 for the 1440 x 1080 formats; the graphics stay the
    // frame's 1920).
    let coded_width = video.video_width().unwrap_or(width);
    let id = match title.source {
        TitleSource::Timeline(id) => id,
        TitleSource::Slideshow(id) => {
            let slideshow = project
                .slideshows
                .get(&id)
                .ok_or_else(|| invalid("slideshow does not exist"))?;
            let encode = HdOptions {
                width: coded_width,
                ..options.clone()
            };
            let (es, index) = disccraft_dvd::encode_hd_slideshow(
                project, slideshow, cache_dir, &encode, progress,
            )
            .map_err(|error| BdError::Prepare(error.to_string()))?;
            let units =
                read_h264_index(&index).map_err(|error| BdError::Prepare(error.to_string()))?;
            // The slides' subtitles (Create Subtitle), drawn for the HD frame.
            let subtitles = disccraft_dvd::slide_subtitles_sized(
                project,
                slideshow,
                title,
                Some((size(width)?, size(height)?)),
            )
            .map_err(|error| BdError::Prepare(error.to_string()))?;
            return Ok(Some(HdTitle {
                video,
                codec: options.codec,
                streams: vec![(0, 0, HdSource::Encoded(es))],
                units,
                width: size(width)?,
                height: size(height)?,
                rate: (fps_num, fps_den),
                subtitles,
                places: None,
                clips: Vec::new(),
            }));
        }
    };
    let timeline = project
        .timelines
        .get(&TimelineId(id))
        .ok_or_else(|| invalid("timeline does not exist"))?;
    // Each video clip is encoded by itself (its trimmed part only) and kept in the cache; the title is the clips
    // one after another. Every encode starts with an IDR picture and its parameter sets, so the join decodes.
    let standard_rate = standard_rate(project);
    let videos = timeline.videos();
    let plans = clip_pictures(project, timeline, (fps_num, fps_den));
    let format = disccraft_dvd::BdVideoFormat {
        width: coded_width,
        height,
        rate: (fps_num, fps_den),
        interlaced: video_format.interlaced(),
    };
    // M6.388 / M6.393: a title whose clips that go on as they are are mostly HDV's 1440 x 1080 is made at 1440: those
    // join as they are, and its other clips and gaps are encoded at 1440 (shown 16:9). The disc's graphics stay
    // 1920 x 1080. (A 1440 x 1080 format's title is that wide anyway: M10.40.)
    let narrow = if options.codec == HdCodec::Mpeg2 && coded_width == width {
        disccraft_dvd::narrow_mpeg2_width(project, timeline, format)
    } else {
        None
    };
    let title_width = narrow.unwrap_or(coded_width);
    let options = HdOptions {
        width: title_width,
        ..options
    };
    // Another coding of the format is another stream: another cache file.
    let mut key = format_key(video, options.codec, narrow);
    if video.is_sd() {
        key.push_str(&sd_key(&options));
    }
    let format_id = key.as_str();
    // Which of the parts is each clip's first own one, and which picture of it is the clip's first (M6.990: not its first
    // when the clip goes on from the one before). M6.1165: and how many of the clip's are not shown before that.
    let mut firsts: Vec<(usize, u64, u64)> = Vec::with_capacity(videos.len());
    // M6.1165: the picture of the title that what comes next starts with.
    let mut at = 0_u64;
    // How each part that was encoded was made (M6.877; `None`: the black of a gap).
    let mut encodes = std::collections::BTreeMap::new();
    let (parts, title_codec) = {
        let mut parts = Vec::with_capacity(videos.len());
        let mut to_encode = Vec::new();
        let mut title_codec = options.codec;
        for (clip, video) in videos.iter().enumerate() {
            if firsts.len() > clip {
                // (Part of the file with the one before it.)
                continue;
            }
            let asset = project
                .assets
                .get(video)
                .ok_or_else(|| invalid("timeline video does not exist"))?;
            let media = asset.media_file();
            let source: &Path = &media;
            let trim = timeline.video_trim(clip);
            // The empty stretch in front of the clip plays black.
            let gap = timeline.video_gap(clip);
            let pictures = plans.get(clip).copied().unwrap_or_default();
            if gap > 0 {
                let _ = encodes.insert(parts.len(), None);
                let black = pictures.start.saturating_sub(at).max(1);
                parts.push(black_part(cache_dir, black, format_id, &options)?);
                at = at.saturating_add(black);
            }
            // Video that fits the disc goes on it as it is ([`kept_clips`]); anything else is encoded. A Blu-ray preset of
            // its own transcodes it all the same (Encore's preset picked for a compliant asset).
            let forced = asset.bluray_transcode.is_some();
            // The legacy mux may accept nearby rates. In source-only mode we must not silently retime them.
            if project.settings.bd_source_video_only && !forced {
                let (num, den) = disccraft_transcode::source_frame_rate(source)
                    .map_err(|error| BdError::Prepare(format!("{}: {error}", asset.name)))?;
                // M6.738: as near as a clip that goes on as it is must be (M6.737: 24 is not 23.976), so a rate
                // a file gives only rounded is not refused.
                let fps = f64::from(num) / f64::from(den.max(1));
                if !disccraft_dvd::same_bd_rate(fps, (fps_num, fps_den)) {
                    return Err(BdError::Prepare(format!(
                        "{}: clip {} has source frame rate {num}/{den}, not the selected {fps_num}/{fps_den}; choose a matching profile or select an explicit transcode preset",
                        asset.name,
                        clip.saturating_add(1)
                    )));
                }
            }
            // M6.990: with the clips after it that are one part of the file with it, if that can be; else by itself.
            let (count, stretch) = timeline.video_stretch(clip);
            let mut tried = vec![(count, stretch)];
            if count > 1 {
                tried.push((1, trim));
            }
            let mut kept = None;
            for (count, trim) in tried.into_iter().filter(|_| !forced) {
                let starts: Vec<u32> = (clip..clip.saturating_add(count))
                    .skip(1)
                    .map(|clip| timeline.video_trim(clip).start)
                    .collect();
                kept = kept_clips(
                    project,
                    (cache_dir, source, asset),
                    (trim, &starts),
                    (video_format, format, &options),
                    Room {
                        // The only clip of its title.
                        alone: count == videos.len() && gap == 0,
                        start: at,
                        until: plans
                            .get(clip.saturating_add(count).saturating_sub(1))
                            .and_then(|plan| plan.until),
                        last: clip.saturating_add(count) >= videos.len(),
                    },
                    progress,
                )?;
                if kept.is_some() {
                    break;
                }
            }
            if let Some(kept) = kept {
                firsts.push((parts.len(), 0, 0));
                firsts.extend(kept.later.iter().map(|into| (parts.len(), *into, 0)));
                let pictures = |part: &(_, Vec<_>)| frames_of(&part.1, (fps_num, fps_den));
                at = at.saturating_add(kept.parts.iter().map(pictures).sum());
                parts.extend(kept.parts);
                title_codec = kept.codec;
                continue;
            }
            if project.settings.bd_source_video_only && !forced {
                return Err(BdError::Prepare(format!(
                    "{}: clip {} cannot be copied to the selected HD Blu-ray profile as edited; choose a compatible profile or select an explicit transcode preset",
                    asset.name,
                    clip.saturating_add(1)
                )));
            }
            let (own, hidden) = pictures.starting(at, (standard_rate, (fps_num, fps_den)));
            firsts.push((parts.len(), 0, hidden));
            at = at.saturating_add(own.unwrap_or(pictures.natural));
            // The clip's own bit rate (M6.251), when its asset has one.
            let chosen = chosen_rates(project, timeline, asset, clip_rates(asset, rates));
            let (es, index, scan) = cached_paths(
                cache_dir,
                source,
                (
                    (format_id, title_rate(project, video_format)),
                    chosen,
                    clip_coding(asset),
                ),
                Stretch::Clip(trim, own, hidden),
            )?;
            let options = HdOptions {
                target_kbps: chosen.0,
                max_kbps: chosen.1,
                quality: clip_quality(asset),
                rendering: clip_rendering(asset),
                mode: clip_mode(asset),
                ..options.clone()
            };
            let hidden = u32::try_from(hidden).map_err(|_| invalid("trim point out of range"))?;
            let range = (
                Tick(
                    trim_tick(trim.start, standard_rate)?
                        .0
                        .saturating_add(trim_tick(hidden, (fps_num, fps_den))?.0),
                ),
                trim.end
                    .map(|end| trim_tick(end, standard_rate))
                    .transpose()?,
            );
            let encode = Encode {
                source: source.to_path_buf(),
                from: range.0,
                options,
                coding: clip_coding(asset),
                label: format!("HD: {}", asset.name),
            };
            // (What it is made of, once the title's other clips are known.)
            to_encode.push(ToEncode {
                part: parts.len(),
                encode: encode.clone(),
                files: (es.clone(), index, scan),
                own: HdPart {
                    range,
                    pictures: own,
                    between: false,
                },
            });
            let _ = encodes.insert(parts.len(), Some(encode));
            parts.push((HdSource::Encoded(es), Vec::new()));
        }
        for (clip, units) in to_encode.iter().zip(clips_encoded(&to_encode, progress)?) {
            if let Some((_, made)) = parts.get_mut(clip.part) {
                *made = units;
            }
        }
        (parts, title_codec)
    };
    // The clips and gaps one after another. Each is read from its own cache file as the clip is written: hours
    // of video are never held in memory, nor written a second time as one file.
    let mut before = 0_u64;
    let starts: Vec<u64> = parts
        .iter()
        .map(|(_, units)| {
            let start = before;
            before = before.saturating_add(frames_of(units, (fps_num, fps_den)));
            start
        })
        .collect();
    // (A clip always has a part.)
    let first_pictures: Vec<u64> = firsts
        .iter()
        .map(|(first, into, _)| {
            let first = starts.get(*first).copied().unwrap_or(before);
            first.saturating_add(*into)
        })
        .collect();
    let places = {
        let clips = plans.iter().zip(&first_pictures).zip(&firsts);
        let clips = clips.map(|((clip, first), (_, into, hidden))| Start {
            frame: clip.frame,
            picture: *first,
            hidden: *hidden,
            goes_on: *into > 0,
        });
        Places::of(clips, standard_rate, (fps_num, fps_den))
    };
    let clips = first_pictures
        .iter()
        .map(|first| {
            let first = i64::try_from(*first).ok()?;
            frame_to_90k(first, (fps_num, fps_den))
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| invalid("HD video too long"))?;
    // M6.877: a group of pictures on each chapter, where its clip was encoded.
    let chapters: Vec<i64> = title
        .chapter_starts
        .iter()
        .map(|time| places.as_ref().map_or(*time, |places| places.time(*time)))
        .collect();
    let made = ChapterTitle {
        cache_dir,
        format: format_id,
        rate: title_rate(project, video_format),
        options: &options,
    };
    let pieces = on_chapters(parts, (&encodes, &starts), &chapters, &made, progress)?;
    // M6.1030: and the joins in the player's buffer in time.
    let parts = in_time(pieces, &made, progress)?;
    let parts = if title_codec == HdCodec::H264 {
        as_they_say(parts, (fps_num, fps_den))
    } else {
        parts
    };
    let (streams, units) = join_hd_clips(parts, (fps_num, fps_den))?;
    let mut subtitles = disccraft_dvd::subtitle_tracks_sized(
        project,
        timeline,
        title.first_pts,
        (size(width)?, size(height)?),
    )
    .map_err(|error| BdError::Prepare(error.to_string()))?;
    if let Some(places) = &places {
        for track in &mut subtitles {
            places.move_subtitles(track, title.first_pts);
        }
    }
    Ok(Some(HdTitle {
        video: video_format,
        codec: title_codec,
        streams,
        units,
        width: size(width)?,
        height: size(height)?,
        rate: (fps_num, fps_den),
        subtitles,
        places,
        clips,
    }))
}

/// A clip of a title that is encoded.
struct ToEncode {
    /// Which of the title's parts it is.
    part: usize,
    encode: Encode,
    /// The cache files: the stream, its index, and where its scan is kept.
    files: (PathBuf, PathBuf, Option<PathBuf>),
    /// What of its source it is.
    own: HdPart,
}

/// The access units of the `clips` of a title, each encoded unless it is in the cache. M6.1097: several at a time, but for
/// those that fill the computer by themselves: these are made one after the other (a build that is stopped then has most of
/// them in the cache).
fn clips_encoded(
    clips: &[ToEncode],
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Vec<Vec<AccessUnit>>, BdError> {
    let alone = |clip: &ToEncode| {
        let (es, index, _) = &clip.files;
        !(es.is_file() && index.is_file())
            && disccraft_transcode::hd::fills_the_computer(
                &clip.encode.source,
                &clip.encode.options,
                &clip.own,
            )
    };
    let (long, short): (Vec<usize>, Vec<usize>) =
        (0..clips.len()).partition(|clip| clips.get(*clip).is_some_and(alone));
    // How far each is, as a share of those with its label: clips of one file are one step of the build.
    let mut steps = Steps::of(clips);
    let mut made: Vec<Vec<AccessUnit>> = clips.iter().map(|_| Vec::new()).collect();
    for (numbers, at_a_time) in [
        (short, disccraft_transcode::hd::encodes_at_a_time()),
        (long, 1),
    ] {
        let some: Vec<&ToEncode> = numbers.iter().filter_map(|clip| clips.get(*clip)).collect();
        let order: Vec<usize> = (0..some.len()).collect();
        let units = at_a_time::each(
            (&some, &order),
            at_a_time,
            &|clip, report| {
                let (es, index, scan) = &clip.files;
                let mut told = false;
                let units = encoded(
                    &clip.encode.source,
                    (es, index, scan.as_deref()),
                    (&clip.encode.options, &clip.own),
                    &mut |fraction| {
                        told = true;
                        report((fraction, true));
                    },
                )?;
                report((1.0, told));
                Ok(units)
            },
            &mut |clip, (fraction, told)| {
                if let Some(clip) = numbers.get(clip)
                    && let Some((label, fraction)) = steps.told(*clip, fraction, told)
                {
                    progress(label, fraction);
                }
            },
        )?;
        for (clip, units) in numbers.iter().zip(units) {
            if let Some(made) = made.get_mut(*clip) {
                *made = units;
            }
        }
    }
    Ok(made)
}

/// How far the clips of a title are that are encoded at a time.
struct Steps<'a> {
    /// Of each: its label, how many pictures it is of, and how far it is.
    clips: Vec<(&'a str, f64, f64)>,
    /// The labels that something was told of.
    begun: std::collections::BTreeSet<&'a str>,
}

impl<'a> Steps<'a> {
    fn of(clips: &'a [ToEncode]) -> Self {
        // (`as` is exact enough for a share.)
        let pictures = |clip: &ToEncode| {
            let (from, to) = clip.own.range;
            let options = &clip.encode.options;
            let rate = f64::from(options.fps_num) / f64::from(options.fps_den.max(1));
            let seconds = |to: Tick| to.0.saturating_sub(from.0) as f64 / TICKS_PER_SECOND as f64;
            let counted = clip.own.pictures.map(|pictures| pictures as f64);
            let counted = counted.or_else(|| to.map(|to| seconds(to) * rate));
            counted.unwrap_or(1.0).max(1.0)
        };
        let clips = clips
            .iter()
            .map(|clip| (clip.encode.label.as_str(), pictures(clip), 0.0));
        Self {
            clips: clips.collect(),
            begun: std::collections::BTreeSet::new(),
        }
    }

    /// Clip number `clip` is so far: what there is to say of it, its label and how far all the clips with it are. Nothing of
    /// a clip that was in the cache (not `told`), when nothing was said of the others.
    fn told(&mut self, clip: usize, fraction: f32, told: bool) -> Option<(&'a str, f32)> {
        let (label, _, done) = self.clips.get_mut(clip)?;
        *done = done.max(f64::from(fraction));
        let label = *label;
        if told {
            let _ = self.begun.insert(label);
        } else if !self.begun.contains(label) {
            return None;
        }
        let same = || self.clips.iter().filter(|(other, ..)| *other == label);
        let done: f64 = same().map(|(_, pictures, done)| pictures * done).sum();
        let all: f64 = same().map(|(_, pictures, _)| pictures).sum();
        Some((label, (done / all.max(1.0)) as f32))
    }
}

/// The video of clips of one part of a file that goes on the disc as it is ([`kept_clips`]).
struct KeptClips {
    /// Where its units are read from, and they.
    parts: Vec<(HdSource, Vec<AccessUnit>)>,
    codec: HdCodec,
    /// How many of its pictures are shown before the first one of each clip but the first.
    later: Vec<u64>,
}

/// The video of the part `trim` of `source` (the file of `asset`) as it goes on the disc without being encoded, or but for a
/// few pictures at its ends; `None` when it cannot. The part is a clip's, or (M6.990) that of several, of which the later
/// ones start on the frames `starts` of the file. M6.1165: as long as the `room` for it in the title, if it can be.
fn kept_clips(
    project: &Project,
    (cache_dir, source, asset): (&Path, &Path, &disccraft_project::Asset),
    (trim, starts): (disccraft_project::ClipTrim, &[u32]),
    (video, format, options): (BdVideo, disccraft_dvd::BdVideoFormat, &HdOptions),
    room: Room,
    progress: &mut dyn FnMut(&str, f32),
) -> Result<Option<KeptClips>, BdError> {
    use disccraft_dvd::Passthrough;
    let alone = room.alone;
    // M6.994: one whose pictures change on the way is encoded.
    if disccraft_dvd::plays_other_kinds(project, source) {
        return Ok(None);
    }
    let prepare = |error: disccraft_dvd::DvdError| BdError::Prepare(error.to_string());
    let label = format!("HD: {}", asset.name);
    // A Blu-ray's own H.264 (in an .m2ts, .mkv or .mp4) that fits the disc goes on it as it is: a clip used
    // whole, or trimmed at its key pictures. On a disc whose encoded video is MPEG-2 (1080i), only a title of that one
    // clip: H.264 and MPEG-2 do not join into one stream.
    let passthrough = if options.codec == HdCodec::H264 || alone {
        disccraft_dvd::demux_h264_for_bd(source, cache_dir, format, &mut |fraction| {
            progress(&label, fraction);
        })
        .map_err(prepare)?
    } else {
        None
    };
    // HD MPEG-2 (HDV, a broadcast recording: M10.22; an .m2v: M6.370) goes on the disc as it is too: as the
    // only clip of its title, or (M6.385) beside the title's other clips when the title's video is MPEG-2 and
    // the file's pictures are the title's width (the disc's 1920, or HDV's 1440: M6.388 / M6.393). Trimmed,
    // it is cut at its GOPs.
    let joins = options.codec == HdCodec::Mpeg2
        && disccraft_transcode::probe_video(source).is_ok_and(|probe| probe.width == options.width);
    let passthrough = match passthrough {
        None if alone || joins => {
            disccraft_dvd::demux_mpeg2_for_bd(source, cache_dir, format).map_err(prepare)?
        }
        other => other,
    };
    let Some(found) = passthrough else {
        return Ok(None);
    };
    let standard = standard_rate(project);
    let hd = (options.fps_num, options.fps_den);
    let mut later = Vec::with_capacity(starts.len());
    if !starts.is_empty() {
        let times = found.times_within(trim.start, starts, standard);
        for time in times.map_err(prepare)? {
            let picture = time.and_then(|time| frame_of_90k(time, hd));
            let Some(picture) = picture.and_then(|picture| u64::try_from(picture).ok()) else {
                return Ok(None);
            };
            later.push(picture);
        }
    }
    // M6.1165: a picture more or fewer, for the clip after it to start where the timeline has it: what the clip is then, or
    // `None` when it stays as it is.
    let encodes = !project.settings.bd_source_video_only;
    let fitted = |natural: u64, progress: &mut dyn FnMut(&str, f32)| {
        let wanted = room.pictures(natural, (standard, hd));
        if wanted == natural {
            return Ok(None);
        }
        // One that is as short as what is encoded of another is encoded, all of it (it may be a single group of pictures).
        let second = u64::from(hd.0.div_ceil(hd.1.max(1)));
        let short = wanted <= second.saturating_mul(disccraft_dvd::LONGEST_AGAIN);
        let other = (encodes && starts.is_empty() && short).then_some(None);
        let clip = found
            .trimmed_to((trim, standard), (hd, wanted), encodes, &mut |fraction| {
                progress(&label, fraction)
            })
            .map_err(prepare)?;
        let Some(clip) = clip else {
            return Ok(other);
        };
        let codec = codec_of(&clip);
        let parts = own_clip(
            project,
            (cache_dir, source, asset),
            clip,
            (video, options),
            &mut |fraction| progress(&label, fraction),
        )?;
        // (Not when a player's buffer does not hold what is encoded, or the file does not have it.)
        let long = |parts: &Vec<(_, Vec<_>)>| {
            parts.iter().map(|part| frames_of(&part.1, hd)).sum::<u64>() == wanted
        };
        let Some(parts) = parts.filter(long) else {
            return Ok(other);
        };
        let inside = |into: &u64| (*into).min(wanted.saturating_sub(1));
        Ok::<_, BdError>(Some(Some(KeptClips {
            parts,
            codec,
            later: later.iter().map(inside).collect(),
        })))
    };
    // A trimmed clip: the pictures between its in and out points, when the stream can be cut there. M6.788: and
    // one whose file starts in the middle of a group of pictures, the ones before the next group encoded.
    if trim != disccraft_project::ClipTrim::default() || found.encoded_start().is_some() {
        let found = found
            .trimmed(trim, standard, &mut |fraction| progress(&label, fraction))
            .map_err(prepare)?
            .filter(|clip| clip.before.is_none() || encodes)
            .map(|clip| disccraft_dvd::TrimmedClip {
                // (Nothing is encoded then: the last picture stays on screen instead.)
                after: clip.after.filter(|_| encodes),
                ..clip
            });
        let Some(clip) = found else {
            return Ok(None);
        };
        if let Some(kept) = fitted(pictures_of(&clip, hd), progress)? {
            return Ok(kept);
        }
        let codec = codec_of(&clip);
        let parts = own_clip(
            project,
            (cache_dir, source, asset),
            clip,
            (video, options),
            &mut |fraction| progress(&label, fraction),
        )?;
        return Ok(parts.map(|parts| KeptClips {
            parts,
            codec,
            later,
        }));
    }
    if room.until.is_some() && !alone {
        let units = found.units().map_err(prepare)?;
        if let Some(kept) = fitted(frames_of(&units, hd), progress)? {
            return Ok(kept);
        }
    }
    let codec = match &found {
        Passthrough::Mpeg2 { .. } | Passthrough::TransportMpeg2(_) => HdCodec::Mpeg2,
        _ => HdCodec::H264,
    };
    let part = match found {
        Passthrough::Samples(samples) => {
            let units = samples.units().to_vec();
            (HdSource::Samples(std::sync::Arc::new(samples)), units)
        }
        Passthrough::Transport(ts) | Passthrough::TransportMpeg2(ts) => {
            let units = ts.units().to_vec();
            (HdSource::Transport(std::sync::Arc::new(ts)), units)
        }
        Passthrough::Stream { es, index } | Passthrough::Mpeg2 { es, index } => {
            let units =
                read_h264_index(&index).map_err(|error| BdError::Prepare(error.to_string()))?;
            (HdSource::File(es), units)
        }
    };
    Ok(Some(KeptClips {
        parts: vec![part],
        codec,
        later,
    }))
}

/// Where in a title a clip, or several of one part of a file, go on the disc as they are (M6.1165).
#[derive(Debug, Clone, Copy)]
struct Room {
    /// They are all the title has.
    alone: bool,
    /// The picture of the title they start with.
    start: u64,
    /// The frame of the timeline they end at, if it is known.
    until: Option<u64>,
    /// None comes after them.
    last: bool,
}

impl Room {
    /// How many pictures clips of `natural` ones are to be (of a disc that counts `standard` frames a second, and shows `hd`
    /// pictures): up to the one nearest their end on the timeline. The last ones are as they are, unless the title would be
    /// more than a picture from its length on the timeline.
    fn pictures(&self, natural: u64, (standard, hd): ((u32, u32), (u32, u32))) -> u64 {
        let Some(until) = self.until.filter(|_| !self.alone) else {
            return natural;
        };
        // (Times the two rates: whole numbers.)
        let picture = u128::from(hd.1) * u128::from(standard.0);
        let end = u128::from(self.start.saturating_add(natural)) * picture;
        let wanted = u128::from(until) * u128::from(standard.1) * u128::from(hd.0);
        if self.last && end.abs_diff(wanted) <= picture {
            return natural;
        }
        hd_pictures(until, standard, hd)
            .saturating_sub(self.start)
            .max(1)
    }
}

/// How a clip that goes on the disc as it is is coded.
fn codec_of(clip: &disccraft_dvd::TrimmedClip) -> HdCodec {
    if clip.own.is_mpeg2() {
        HdCodec::Mpeg2
    } else {
        HdCodec::H264
    }
}

/// The pictures (of `rate` a second) `clip` is shown for, with those that are encoded beside its own.
fn pictures_of(clip: &disccraft_dvd::TrimmedClip, rate: (u32, u32)) -> u64 {
    let beside = |pictures: Option<disccraft_dvd::Encoded>| {
        pictures.map_or(0, |pictures| u64::from(pictures.frames))
    };
    beside(clip.before)
        .saturating_add(frames_of(clip.own.units(), rate))
        .saturating_add(beside(clip.after))
}

/// Encodes the part `part` of `source` into the cache files `es` and `index` (`scan`: where its scan is kept), unless they
/// are there: its access units.
pub(crate) fn encoded(
    source: &Path,
    (es, index, scan): (&Path, &Path, Option<&Path>),
    (options, part): (&HdOptions, &HdPart),
    progress: &mut dyn FnMut(f32),
) -> Result<Vec<AccessUnit>, BdError> {
    let lock = making(es);
    let _made_alone = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let (es_part, index_part) = (
        disccraft_project::part_of(es),
        disccraft_project::part_of(index),
    );
    let out: (&Path, &Path) = (&es_part, &index_part);
    let in_place = || {
        disccraft_project::finish_file(&es_part, es).map_err(|error| io_error(es, error))?;
        disccraft_project::finish_file(&index_part, index).map_err(|error| io_error(index, error))
    };
    let units = || read_h264_index(index).map_err(|error| BdError::Prepare(error.to_string()));
    if !(es.is_file() && index.is_file()) || fills_a_larger_buffer(es, index) {
        if let Some(cache_dir) = es.parent() {
            std::fs::create_dir_all(cache_dir).map_err(|error| io_error(cache_dir, error))?;
        }
        let _ = transcode_h264_part(source, out, options, part, scan, progress)
            .map_err(|error| BdError::Prepare(error.to_string()))?;
        in_place()?;
        return units();
    }
    let made = units()?;
    if file_fits_the_buffer(es, &made, options) {
        return Ok(made);
    }
    // M6.1028: an encode from before M6.1027 with pictures a player gets late: those are encoded again. Under other names
    // meanwhile: a build that ends there leaves no half of one in the cache.
    disccraft_project::finish_file(index, &index_part).map_err(|error| io_error(index, error))?;
    disccraft_project::finish_file(es, &es_part).map_err(|error| io_error(es, error))?;
    let kept = keep_h264_to_the_buffer(source, out, options, part);
    in_place()?;
    match kept {
        // (Any other error leaves the encode as good as it was.)
        Err(error) if disccraft_transcode::stop_requested() => {
            Err(BdError::Prepare(error.to_string()))
        }
        Ok(false) => Ok(made),
        Ok(true) | Err(_) => units(),
    }
}

/// M6.933: whether the encode in the cache files `es` and `index` is one NVIDIA's encoder made for a buffer of a second at
/// its peak rate (up to 40 Mbit, before this version) and needs more of it than a Blu-ray player has.
fn fills_a_larger_buffer(es: &Path, index: &Path) -> bool {
    use std::io::Read;
    let Ok(units) = read_h264_index(index) else {
        return false;
    };
    if disccraft_dvd::fits_the_buffer(&units) {
        return false;
    }
    let mut first = Vec::new();
    let length = units.first().map_or(0, |unit| unit.len);
    std::fs::File::open(es)
        .and_then(|file| file.take(length.into()).read_to_end(&mut first))
        .ok()
        .and_then(|_| h264_hrd::buffer_said(&h264_hrd::parameter_set(&first)?))
        .is_some_and(|bits| bits > h264_hrd::CPB_SIZE.into())
}

/// The most kilobits a second (on average, and at its peak) of the pictures encoded beside a clip's own ones.
const MOST_BESIDE_KBPS: (u32, u32) = (30_000, 38_000);

/// M6.788: the streams of a clip of `asset` (its file `source`) that goes on a title of format `video` as it is: `clip`'s
/// own pictures, and in front of them (M6.789: and after them) the ones that have to be encoded, in the codec and size of
/// its own and at half as much again of their rate, if that is more than `options` ask for (there are few of them). `None`
/// when a player's buffer would not hold those in front and its own one after the other; those after them are left out then
/// (the last picture stays on screen).
fn own_clip(
    project: &Project,
    (cache_dir, source, asset): (&Path, &Path, &disccraft_project::Asset),
    clip: disccraft_dvd::TrimmedClip,
    (video, options): (BdVideo, &HdOptions),
    progress: &mut dyn FnMut(f32),
) -> Result<Option<Vec<(HdSource, Vec<AccessUnit>)>>, BdError> {
    use disccraft_dvd::TrimmedPassthrough;
    let codec = codec_of(&clip);
    let (own, units) = match clip.own {
        TrimmedPassthrough::Samples(samples) => {
            let units = samples.units().to_vec();
            (HdSource::Samples(std::sync::Arc::new(samples)), units)
        }
        TrimmedPassthrough::Transport(ts) | TrimmedPassthrough::Mpeg2Transport(ts) => {
            let units = ts.units().to_vec();
            (HdSource::Transport(std::sync::Arc::new(ts)), units)
        }
        TrimmedPassthrough::Stream { es, units }
        | TrimmedPassthrough::Mpeg2Stream { es, units } => (HdSource::File(es), units),
    };
    if clip.before.is_none() && clip.after.is_none() {
        return Ok(Some(vec![(own, units)]));
    }
    let rate = (options.fps_num, options.fps_den);
    let interlaced = video.is_sd() || video.interlaced();
    // Its own pictures' size (1440 x 1080 goes on a 1920 x 1080 title), so a decoder keeps its buffers.
    let width = disccraft_transcode::probe_video(source).map_or(options.width, |probe| probe.width);
    let kbps = {
        let bits = units
            .iter()
            .map(|unit| f64::from(unit.len) * 8.0)
            .sum::<f64>();
        let seconds = units.len().max(1) as f64 * f64::from(rate.1) / f64::from(rate.0.max(1));
        let (target, peak) = clip_rates(asset, (options.target_kbps, options.max_kbps));
        // `as` saturates.
        let target = target
            .max((bits / seconds / 1000.0 * 1.5) as u32)
            .min(MOST_BESIDE_KBPS.0.max(target));
        (
            target,
            peak.max(target.saturating_mul(3) / 2)
                .min(MOST_BESIDE_KBPS.1.max(peak)),
        )
    };
    let options = HdOptions {
        width,
        codec,
        interlaced: codec == HdCodec::H264 && (options.interlaced || video.interlaced()),
        target_kbps: kbps.0,
        max_kbps: kbps.1,
        quality: clip_quality(asset),
        // (A picture for each of the file's: none is between two.)
        rendering: disccraft_transcode::Rendering {
            frame_blend: false,
            ..clip_rendering(asset)
        },
        mode: clip_mode(asset),
        ..options.clone()
    };
    let mut key = format_key(
        video,
        codec,
        (video.video_width() != Some(width)).then_some(width),
    );
    if video.is_sd() {
        key.push_str(&sd_key(&options));
    }
    // Those pictures encoded; nothing when the file does not have them all.
    let mut made = |pictures: disccraft_dvd::Encoded| {
        let (es, index, scan) = cached_paths(
            cache_dir,
            source,
            ((&key, title_rate(project, video)), kbps, clip_coding(asset)),
            Stretch::Pictures(pictures),
        )?;
        let end = pictures
            .from
            .0
            .checked_add(trim_tick(pictures.frames, rate)?.0)
            .ok_or_else(|| invalid("trim point out of range"))?;
        let made = encoded(
            source,
            (&es, &index, scan.as_deref()),
            (
                &options,
                &HdPart {
                    range: (pictures.from, Some(Tick(end))),
                    pictures: pictures.held.then_some(pictures.frames.into()),
                    between: true,
                },
            ),
            &mut *progress,
        )?;
        let made = told_apart((&es, &index), codec, made)?;
        let all = made.len() == pictures.frames as usize;
        Ok::<_, BdError>(all.then_some((HdSource::Encoded(es), made)))
    };
    // (What a player's buffer does not hold of its own pictures alone is not for this to tell.)
    let held = disccraft_dvd::fits_the_buffer;
    let alone = held(&units);
    let fit = |parts: &[(HdSource, Vec<AccessUnit>)]| -> Result<bool, BdError> {
        let (_, joined) = join_hd_clips(parts.to_vec(), rate)?;
        Ok(!alone || held(&joined))
    };
    let mut parts = vec![(own, units)];
    if let Some(before) = clip.before {
        let Some(before) = made(before)? else {
            return Ok(None);
        };
        parts.insert(0, before);
        if !fit(&parts)? {
            return Ok(None);
        }
    }
    let after = match (clip.after, parts.last()) {
        // M6.1173: one that is no new picture of a progressive recording is not encoded, when that can be.
        (Some(after), Some(own)) if clip.shown_again && codec == HdCodec::Mpeg2 && !interlaced => {
            let (es, ..) = cached_paths(
                cache_dir,
                source,
                ((&key, title_rate(project, video)), kbps, clip_coding(asset)),
                Stretch::Pictures(after),
            )?;
            let again = shown_again(own, (after.frames, rate), &es.with_extension("again"))?;
            again.map_or_else(|| made(after), |again| Ok(Some(again)))?
        }
        (after, _) => after.map(&mut made).transpose()?.flatten(),
    };
    if let Some(after) = after {
        parts.push(after);
        if !fit(&parts)? {
            let _ = parts.pop();
        }
    }
    Ok(Some(parts))
}

/// The number (`idr_pic_id`) of a picture that is encoded alone: not one that encoders count from 0 on give the next one.
const ALONE: u16 = 0x8000;

/// M6.1165: the access units `units` of the encode in the cache files `es` and `index`, a single picture told apart from the one
/// after it, which starts a group of pictures as it does ([`disccraft_transcode::h264_start::numbered`]).
fn told_apart(
    (es, index): (&Path, &Path),
    codec: HdCodec,
    units: Vec<AccessUnit>,
) -> Result<Vec<AccessUnit>, BdError> {
    let [unit] = units.as_slice() else {
        return Ok(units);
    };
    if codec != HdCodec::H264 {
        return Ok(units);
    }
    let lock = making(es);
    let _made_alone = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let bytes = std::fs::read(es).map_err(|error| io_error(es, error))?;
    let Some(numbered) = disccraft_transcode::h264_start::numbered(&bytes, ALONE) else {
        return Ok(units);
    };
    let len = u32::try_from(numbered.len()).map_err(|_| invalid("HD unit too large"))?;
    let units = vec![AccessUnit {
        offset: 0,
        len,
        ..unit.clone()
    }];
    if numbered != bytes {
        // (Without its index it is not taken, whenever that ends.)
        let (es_part, index_part) = (
            disccraft_project::part_of(es),
            disccraft_project::part_of(index),
        );
        std::fs::write(&es_part, &numbered).map_err(|error| io_error(&es_part, error))?;
        disccraft_transcode::hd::write_h264_index(&index_part, &units)
            .map_err(|error| BdError::Prepare(error.to_string()))?;
        std::fs::remove_file(index).map_err(|error| io_error(index, error))?;
        disccraft_project::finish_file(&es_part, es).map_err(|error| io_error(es, error))?;
        disccraft_project::finish_file(&index_part, index)
            .map_err(|error| io_error(index, error))?;
    }
    Ok(units)
}

/// How hard a clip of `asset` is searched for motion when it is encoded as MPEG-2 (M6.326): its own Blu-ray
/// preset's quality (Encore's "Long Form" MPEG-2's 3), else the best.
fn clip_quality(asset: &disccraft_project::Asset) -> u8 {
    asset
        .bluray_transcode
        .as_ref()
        .map_or(disccraft_transcode::BEST_QUALITY, |setting| {
            setting.quality.clamp(
                disccraft_project::MIN_QUALITY,
                disccraft_project::BEST_QUALITY,
            )
        })
}

/// How a clip of `asset` makes its pictures (M6.327): Encore's rendering checkboxes.
fn clip_rendering(asset: &disccraft_project::Asset) -> disccraft_transcode::Rendering {
    disccraft_transcode::Rendering {
        max_quality: asset.max_render_quality,
        frame_blend: asset.frame_blend,
    }
}

/// How a clip of `asset` keeps its rate (M6.328): its own Blu-ray setting's way (Encore's presets: one-pass VBR).
fn clip_mode(asset: &disccraft_project::Asset) -> disccraft_transcode::RateMode {
    use disccraft_project::TranscodeMode;
    use disccraft_transcode::RateMode;
    match asset
        .bluray_transcode
        .as_ref()
        .map(|setting| setting.mode)
        .unwrap_or_default()
    {
        TranscodeMode::Vbr => RateMode::Vbr,
        TranscodeMode::Vbr2Pass => RateMode::Vbr2Pass,
        TranscodeMode::Cbr => RateMode::Cbr,
    }
}

/// What besides the format and rates makes a clip's encode another one: its quality, rendering and way of keeping
/// the rate.
fn clip_coding(asset: &disccraft_project::Asset) -> ClipCoding {
    (clip_quality(asset), clip_rendering(asset), clip_mode(asset))
}

/// A clip's quality, rendering and way of keeping the rate ([`clip_coding`]).
pub(crate) type ClipCoding = (
    u8,
    disccraft_transcode::Rendering,
    disccraft_transcode::RateMode,
);

/// The target and peak bit rates (kbit/s) a clip of `asset` is encoded at: the asset's own Blu-ray transcode
/// setting (Encore's Blu-ray quality preset: its target and peak), else the disc's `rates`.
pub(crate) fn clip_rates(asset: &disccraft_project::Asset, rates: (u32, u32)) -> (u32, u32) {
    match &asset.bluray_transcode {
        Some(setting) => {
            let kbps = setting.kbps.clamp(
                disccraft_project::MIN_TRANSCODE_KBPS,
                disccraft_project::MAX_TRANSCODE_KBPS,
            );
            let peak = setting
                .max_kbps
                .clamp(kbps, disccraft_project::MAX_TRANSCODE_KBPS);
            (kbps, peak)
        }
        None => rates,
    }
}

/// The frames a second (numerator, denominator) of the disc's standard: what timelines and trims count.
fn standard_rate(project: &Project) -> (u32, u32) {
    match project.settings.standard {
        disccraft_project::VideoStandard::Ntsc => (30_000, 1001),
        disccraft_project::VideoStandard::Pal => (25, 1),
    }
}

/// How many pictures of the title's HD rate a clip of a timeline and the gap in front of it take (M6.810).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct ClipPictures {
    /// The frame of the timeline the clip starts at, behind the gap.
    frame: u64,
    /// The picture it starts with: the one nearest to that (at least one after the gap's start, when there is a gap).
    start: u64,
    /// The clip's, when they are not the number its own length makes ([`transcode_h264_range`]).
    own: Option<u64>,
    /// The number its own length makes; 0 when that is not known.
    natural: u64,
    /// The frame of the timeline it ends at, if it is known.
    until: Option<u64>,
    /// Another clip comes after it.
    followed: bool,
}

impl ClipPictures {
    /// How many pictures the clip is encoded as (`None`: what its own length makes) when it starts with the picture `at` of
    /// the title, and how many of its own are not shown before that. M6.1165: a clip before it that goes on the disc as it is
    /// may end later than it should, when it cannot be cut there; this one then starts later, and ends where it would have.
    /// (`standard`, `hd`: the timeline's frames and the title's pictures a second.)
    fn starting(&self, at: u64, (standard, hd): ((u32, u32), (u32, u32))) -> (Option<u64>, u64) {
        if at == self.start {
            return (self.own, 0);
        }
        let until = self
            .until
            .map_or(u64::MAX, |until| hd_pictures(until, standard, hd));
        let pictures = until.saturating_sub(at).max(1);
        let own = until.saturating_sub(self.start).max(1);
        let hidden = at.saturating_sub(self.start).min(own.saturating_sub(1));
        (self.followed.then_some(pictures), hidden)
    }
}

/// How many HD pictures (`hd`: their rate) each clip of `timeline` and the gap in front of it take when they are encoded.
///
/// M6.810: the timeline, its sounds, chapters and subtitles are counted in frames of the disc's standard rate, of which
/// five are four pictures of 23.976p. Every clip made as many pictures as are nearest to its own length moved the ones
/// after it by up to half a picture, one clip after another: seconds on a timeline of many short ones. So each ends at
/// the picture nearest its end on the timeline instead. The last clip has none after it: it keeps its own number.
fn clip_pictures(
    project: &Project,
    timeline: &disccraft_project::Timeline,
    hd: (u32, u32),
) -> Vec<ClipPictures> {
    let standard = standard_rate(project);
    let videos = timeline.videos();
    let mut found: Vec<ClipPictures> = Vec::with_capacity(videos.len());
    // Where the clip starts: in the timeline's frames, and in pictures.
    let (mut frames, mut pictures) = (0_u64, 0_u64);
    for (clip, video) in videos.iter().enumerate() {
        let gap = u64::from(timeline.video_gap(clip));
        frames = frames.saturating_add(gap);
        let gap = if gap == 0 {
            0
        } else {
            hd_pictures(frames, standard, hd)
                .saturating_sub(pictures)
                .max(1)
        };
        pictures = pictures.saturating_add(gap);
        let mut plan = ClipPictures {
            frame: frames,
            start: pictures,
            followed: clip.saturating_add(1) < videos.len(),
            ..ClipPictures::default()
        };
        let seconds = project
            .assets
            .get(video)
            .and_then(|asset| disccraft_transcode::probe_video(&asset.media_file()).ok())
            .map(|probe| probe.seconds);
        if let Some(seconds) = seconds {
            // `as` saturates, and takes what is no number as 0.
            let whole = (seconds * f64::from(standard.0) / f64::from(standard.1)).round() as u64;
            let trim = timeline.video_trim(clip);
            let start = u64::from(trim.start);
            let end = trim.end.map_or(whole, |end| u64::from(end).min(whole));
            frames = frames.saturating_add(end.saturating_sub(start));
            let count = hd_pictures(frames, standard, hd)
                .saturating_sub(pictures)
                .max(1);
            pictures = pictures.saturating_add(count);
            // What the encode of its part of the file would make of itself.
            let second = |frame: u64| frame as f64 * f64::from(standard.1) / f64::from(standard.0);
            let end = trim
                .end
                .map_or(seconds, |end| second(u64::from(end)).min(seconds));
            let natural = ((end - second(start)).max(0.0) * f64::from(hd.0)
                / f64::from(hd.1.max(1)))
            .round()
            .max(1.0) as u64;
            plan.own = (count != natural && plan.followed).then_some(count);
            plan.natural = natural;
            plan.until = Some(frames);
        }
        found.push(plan);
    }
    found
}

/// The picture of the HD rate `hd` nearest the start of frame `frame` of the rate `standard`.
fn hd_pictures(frame: u64, standard: (u32, u32), hd: (u32, u32)) -> u64 {
    let numerator = u128::from(frame) * u128::from(standard.1) * u128::from(hd.0);
    let denominator = (u128::from(standard.0) * u128::from(hd.1)).max(1);
    u64::try_from((numerator + denominator / 2) / denominator).unwrap_or(u64::MAX)
}

/// `frames` black pictures in the HD format, encoded once and kept in the cache (by their number and the format).
pub(crate) fn black_part(
    cache_dir: &Path,
    frames: u64,
    format: &str,
    options: &HdOptions,
) -> Result<(HdSource, Vec<AccessUnit>), BdError> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "black".hash(&mut hasher);
    frames.hash(&mut hasher);
    format.hash(&mut hasher);
    options.target_kbps.hash(&mut hasher);
    options.max_kbps.hash(&mut hasher);
    let key = hasher.finish();
    let es = disccraft_dvd::cache::file(cache_dir, &format!("hd-{key:016x}.h264"));
    let index = disccraft_dvd::cache::file(cache_dir, &format!("hd-{key:016x}.idx"));
    // (Titles made side by side may have gaps of the same length.)
    let lock = making(&es);
    let _made_alone = lock
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if !(es.is_file() && index.is_file()) {
        std::fs::create_dir_all(cache_dir).map_err(|error| io_error(cache_dir, error))?;
        let (es_part, index_part) = (
            disccraft_project::part_of(&es),
            disccraft_project::part_of(&index),
        );
        let _ = disccraft_transcode::hd::encode_h264_black(frames, &es_part, &index_part, options)
            .map_err(|error| BdError::Prepare(error.to_string()))?;
        disccraft_project::finish_file(&es_part, &es).map_err(|error| io_error(&es, error))?;
        disccraft_project::finish_file(&index_part, &index)
            .map_err(|error| io_error(&index, error))?;
    }
    let units = read_h264_index(&index).map_err(|error| BdError::Prepare(error.to_string()))?;
    Ok((HdSource::Encoded(es), units))
}

/// The time of a trim point: `frame` frames of the disc's standard rate (a clip's trims count those).
pub(crate) fn trim_tick(frame: u32, rate: (u32, u32)) -> Result<Tick, BdError> {
    if rate.0 == 0 {
        return Err(invalid("frame rate is zero"));
    }
    let ticks = i128::from(frame)
        .checked_mul(i128::from(TICKS_PER_SECOND))
        .and_then(|value| value.checked_mul(i128::from(rate.1)))
        .map(|value| value / i128::from(rate.0))
        .and_then(|value| i64::try_from(value).ok())
        .ok_or_else(|| invalid("trim point out of range"))?;
    Ok(Tick(ticks))
}

/// The frame number of a 90 kHz time at `rate`, rounded to the nearest frame (times are whole frames rounded down).
pub(crate) fn frame_of_90k(time: i64, rate: (u32, u32)) -> Option<i64> {
    let denominator = i128::from(rate.1).checked_mul(90_000)?;
    if denominator == 0 {
        return None;
    }
    let numerator = i128::from(time).checked_mul(i128::from(rate.0))?;
    let frame = numerator
        .checked_mul(2)?
        .checked_add(denominator)?
        .div_euclid(denominator.checked_mul(2)?);
    i64::try_from(frame).ok()
}

/// The 90 kHz time of a frame number at `rate`, rounded down.
pub(crate) fn frame_to_90k(frame: i64, rate: (u32, u32)) -> Option<i64> {
    if rate.0 == 0 {
        return None;
    }
    let value = i128::from(frame)
        .checked_mul(90_000)?
        .checked_mul(i128::from(rate.1))?
        .div_euclid(i128::from(rate.0));
    i64::try_from(value).ok()
}

/// M6.788: gives the clip that starts at `first` of `units` and what is before it decoding times one after the other, in
/// frames of `rate`. A clip whose pictures wait for fewer others to be shown than this one's do (an encode, in front of a
/// camcorder's) has its last ones decoded with this one's first: those, and as many before them as it takes, are decoded
/// earlier.
fn decoded_in_turn(
    units: &mut [AccessUnit],
    first: usize,
    rate: (u32, u32),
) -> Result<(), BdError> {
    let out_of_range = || invalid("HD time stamp out of range");
    let frame = |time: i64| frame_of_90k(time, rate).ok_or_else(out_of_range);
    let time = |frame: i64| frame_to_90k(frame, rate).ok_or_else(out_of_range);
    if first == 0 {
        return Ok(());
    }
    // The I picture of an open group whose leading pictures are not of the clip: decoded where the last of those would be,
    // not before them, so the clip before it keeps its times.
    if let Some([key, next]) = units
        .get_mut(first..)
        .and_then(<[AccessUnit]>::first_chunk_mut::<2>)
    {
        let latest = frame(next.dts)?.saturating_sub(1).min(frame(key.pts)?);
        if frame(key.dts)? < latest {
            key.dts = time(latest)?;
        }
    }
    for at in (1..=first).rev() {
        let Some([before, after]) = units
            .get_mut(at - 1..)
            .and_then(<[AccessUnit]>::first_chunk_mut::<2>)
        else {
            continue;
        };
        let latest = frame(after.dts)?.saturating_sub(1);
        if frame(before.dts)? <= latest {
            break;
        }
        before.dts = time(latest)?;
    }
    Ok(())
}

/// The frames (of `rate`) a clip of `units` lasts: to the end of the last picture it shows, though one before it is
/// missing (M6.810).
pub(crate) fn frames_of(units: &[AccessUnit], rate: (u32, u32)) -> u64 {
    let shown = units
        .iter()
        .filter_map(|unit| frame_of_90k(unit.pts, rate))
        .max()
        .map_or(0, |last| last.saturating_add(1));
    u64::try_from(shown)
        .unwrap_or(0)
        .max(u64::try_from(units.len()).unwrap_or(u64::MAX))
}

/// Encoded clips one after another as one stream: each clip's file with the offset it starts at, and its access
/// units moved behind the bytes and the pictures before it (times stay on the frame grid of `rate`). M6.810: a clip that
/// goes on as it is and has a picture missing here and there lasts until after its last one: counted by its pictures, it
/// was too short for that, and the next one's first pictures had the times of its last.
pub(crate) fn join_hd_clips(
    parts: Vec<(HdSource, Vec<AccessUnit>)>,
    rate: (u32, u32),
) -> Result<(Vec<(u64, usize, HdSource)>, Vec<AccessUnit>), BdError> {
    let mut streams = Vec::with_capacity(parts.len());
    let mut units = Vec::new();
    let mut base = 0_u64;
    let mut frames_before = 0_i64;
    for (path, clip_units) in parts {
        let moved = |time: i64| {
            frame_of_90k(time, rate)
                .and_then(|frame| frame.checked_add(frames_before))
                .and_then(|frame| frame_to_90k(frame, rate))
                .ok_or_else(|| invalid("HD time stamp out of range"))
        };
        // The clip takes the bytes its units reach to, and the frames its last picture is shown in.
        let first = units.len();
        let mut end = base;
        let frames = i64::try_from(frames_of(&clip_units, rate)).unwrap_or(i64::MAX);
        for unit in &clip_units {
            let offset = unit
                .offset
                .checked_add(base)
                .ok_or_else(|| invalid("HD unit offset too large"))?;
            end = end.max(
                offset
                    .checked_add(u64::from(unit.len))
                    .ok_or_else(|| invalid("HD unit offset too large"))?,
            );
            units.push(AccessUnit {
                offset,
                len: unit.len,
                pts: moved(unit.pts)?,
                dts: moved(unit.dts)?,
                keyframe: unit.keyframe,
            });
        }
        decoded_in_turn(&mut units, first, rate)?;
        frames_before = frames_before
            .checked_add(frames)
            .ok_or_else(|| invalid("too many HD pictures"))?;
        // A clip without pictures has no bytes to find.
        if end > base {
            streams.push((base, first, path));
        }
        base = end;
    }
    Ok((streams, units))
}

/// Whether the HD video of every timeline clip that plays `asset` is in `cache_dir`, encoded for the project as
/// it is now (its format, its bitrates, the clips' trims): a build would encode none of it again. `false` for an
/// asset no timeline plays as video, and for a project that is not an HD Blu-ray.
pub(crate) fn hd_transcoded(
    project: &Project,
    cache_dir: &Path,
    asset: disccraft_project::AssetId,
) -> bool {
    let Ok(Some(budget)) = disccraft_dvd::hd_budget(project) else {
        return false;
    };
    let mut clips = 0usize;
    for timeline in project.timelines.values() {
        for (clip, video) in timeline.videos().into_iter().enumerate() {
            if video != asset {
                continue;
            }
            clips += 1;
            let cached = clip_paths(project, cache_dir, &budget, (timeline, clip, asset))
                .is_some_and(|(es, index, _)| es.is_file() && index.is_file());
            if !cached {
                return false;
            }
        }
    }
    clips > 0
}

/// Where the HD video of clip `clip` (playing `asset`) of `timeline` is kept in `cache_dir`: the ES, its index and
/// its scan ([`cached_paths`]), for the project as it is now (the asset's format and codec, at its rates and coding, of
/// the clip's trim).
fn clip_paths(
    project: &Project,
    cache_dir: &Path,
    budget: &disccraft_dvd::HdBudget,
    (timeline, clip, asset): (
        &disccraft_project::Timeline,
        usize,
        disccraft_project::AssetId,
    ),
) -> Option<(PathBuf, PathBuf, Option<PathBuf>)> {
    // In its own format (M6.325) and codec (M10.39), at that codec's rates.
    let format = project.asset_bd_video(asset);
    let codec = codec(project.asset_bd_codec(asset), format);
    let rates = budget.rates_for(codec == HdCodec::Mpeg2);
    let found = project.assets.get(&asset)?;
    // At the asset's own bit rate, when it has one.
    let rates = chosen_rates(project, timeline, found, clip_rates(found, rates));
    let coding = clip_coding(found);
    // As many pictures as a build makes of it (M6.810).
    let rate = format
        .hd()
        .map_or_else(|| standard_rate(project), |(_, _, num, den)| (num, den));
    let pictures = clip_pictures(project, timeline, rate)
        .get(clip)
        .and_then(|pictures| pictures.own);
    let media = found.media_file();
    cached_paths(
        cache_dir,
        &media,
        (
            (
                title_key(project, timeline, format, codec).as_str(),
                title_rate(project, format),
            ),
            rates,
            coding,
        ),
        Stretch::Clip(timeline.video_trim(clip), pictures, 0),
    )
    .ok()
}

/// M6.572: the HD video (an elementary stream) of clip `clip` of timeline `timeline` in `cache_dir`, as the disc
/// carries it, when it is there: the clip's trimmed stretch of its file, from the clip's in point. `None` for a
/// project that is not an HD Blu-ray, a clip that is not there, or one not encoded yet.
pub(crate) fn hd_clip_video(
    project: &Project,
    cache_dir: &Path,
    timeline: disccraft_project::TimelineId,
    clip: usize,
) -> Option<PathBuf> {
    let budget = disccraft_dvd::hd_budget(project).ok()??;
    let timeline = project.timeline(timeline)?;
    let asset = *timeline.videos().get(clip)?;
    let (es, index, _) = clip_paths(project, cache_dir, &budget, (timeline, clip, asset))?;
    (es.is_file() && index.is_file()).then_some(es)
}

/// Removes from `cache_dir` the HD video of every timeline clip that plays `asset` (see [`hd_transcoded`]), and its
/// scan (M6.760); returns how many files went.
pub(crate) fn revert_hd(
    project: &Project,
    cache_dir: &Path,
    asset: disccraft_project::AssetId,
) -> usize {
    let Ok(Some(budget)) = disccraft_dvd::hd_budget(project) else {
        return 0;
    };
    let mut removed = 0usize;
    for timeline in project.timelines.values() {
        for (clip, video) in timeline.videos().into_iter().enumerate() {
            if video != asset {
                continue;
            }
            let Some((es, index, scan)) =
                clip_paths(project, cache_dir, &budget, (timeline, clip, asset))
            else {
                continue;
            };
            for file in [Some(es), Some(index), scan].into_iter().flatten() {
                if file.is_file() && std::fs::remove_file(&file).is_ok() {
                    removed += 1;
                }
            }
        }
    }
    removed
}

/// What of a file is encoded: a clip's trimmed part (M6.810: as so many pictures; M6.1165: without so many of its first
/// ones), or (M6.788) the pictures of a clip that cannot go on as they are.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stretch {
    Clip(disccraft_project::ClipTrim, Option<u64>, u64),
    Pictures(disccraft_dvd::Encoded),
}

/// What of [`cached_paths`]' key says that the pictures of `source` on a title of `rate` frames a second were not the right
/// ones before (the keys of the others stay as they were).
fn hash_wrong_pictures(
    source: &Path,
    rate: (u32, u32),
    stretch: Stretch,
    hasher: &mut std::collections::hash_map::DefaultHasher,
) {
    // M6.813: the pictures of a Matroska file of nearly the disc's rate were chosen by their rounded times.
    if disccraft_transcode::times_are_rounded(source, rate) {
        "rounded times".hash(hasher);
    }
    // M6.814: film with 3:2 pulldown was made with its pictures at the wrong times.
    if disccraft_transcode::film_is_pulled_down(source, rate) {
        "pulled down".hash(hasher);
    }
    // M6.1184: and film whose stream says times of pictures a field before their own was made with those early.
    if disccraft_transcode::film_says_times_too_soon(source) {
        "times too soon".hash(hasher);
    }
    // M6.1195: and so was that of an MP4 whose pictures are timed for two and three fields of 59.94.
    if disccraft_transcode::mp4_film_is_in_fields(source, rate) {
        "film in fields".hash(hasher);
    }
    // M6.838: the first picture was the one before the file's cut.
    if disccraft_transcode::started_before_its_cut(source) {
        "cut start".hash(hasher);
    }
    // M6.827: the last pictures of an MP4 that holds them back were left out of a clip that plays to its end.
    if matches!(stretch, Stretch::Clip(trim, ..) if trim.end.is_none())
        && disccraft_transcode::seconds_without_the_last_pictures(source).is_some()
    {
        "last pictures".hash(hasher);
    }
    // M6.859: the last picture of an AVI was held for as long as its sound ran on.
    if matches!(stretch, Stretch::Clip(trim, ..) if trim.end.is_none())
        && disccraft_transcode::seconds_with_the_sound_after(source).is_some()
    {
        "held picture".hash(hasher);
    }
}

/// Adds to an encode's name that the pictures of `source`, a transport or program stream, were not all read, or not one after
/// the other (the keys of the others stay as they were).
fn hash_misread_streams(source: &Path, hasher: &mut std::collections::hash_map::DefaultHasher) {
    // M6.776: recordings joined end to end were encoded with one's pictures between another's.
    if disccraft_transcode::ts_index::is_joined(source) {
        "joined".hash(hasher);
    }
    // M6.1124: and those with DTS or LPCM of 24 bits were after that, too.
    if disccraft_transcode::ts_index::was_read_as_clocked(source) {
        "as clocked".hash(hasher);
    }
    // M6.1151: of a stream of several programmes another one was encoded, the first.
    if disccraft_transcode::was_another_programme(source) {
        "largest picture".hash(hasher);
    }
    // M6.777: a stream with pictures missing, or damaged, was encoded with the others at the wrong times.
    if disccraft_transcode::has_lost_pictures(source) {
        "lost pictures".hash(hasher);
    }
    // M6.783: one that stops in the middle of a picture was encoded up to that one.
    if disccraft_transcode::ends_in_a_picture(source) {
        "cut end".hash(hasher);
    }
}

/// Adds to an encode's name that the pictures of `source` were encoded another way round, at other times (M6.1019), or in
/// other colours (M6.1096), than its file says they are shown.
fn hash_shown_otherwise(source: &Path, hasher: &mut std::collections::hash_map::DefaultHasher) {
    use std::hash::Hash;
    // M6.847: the graphics card did not turn a Matroska file's pictures, when they are coded in the size they are shown in.
    if disccraft_transcode::card_left_it_unturned(source) {
        "turned".hash(hasher);
    }
    // M6.959: pictures shown mirrored were encoded as they are coded.
    if disccraft_transcode::is_mirrored(source) {
        "mirrored".hash(hasher);
    }
    // M6.1096: HDR and wide colours were encoded as if they were an ordinary film's.
    if disccraft_transcode::has_wide_colours(source) {
        "wide colours".hash(hasher);
    }
    // M6.1123: the brightest parts of an HDR film of more light than most were white.
    if disccraft_transcode::is_bright_film(source) {
        "bright film".hash(hasher);
    }
    // M6.1019: clips joined by copying were encoded with their pictures evenly spread over the file.
    if disccraft_transcode::is_joined_apart(source) {
        "joined apart".hash(hasher);
    }
    // M6.1191: and where one starts on the last picture of the one before, a frame longer at each such place.
    if disccraft_transcode::was_counted_over_joints(source) {
        "counted over joints".hash(hasher);
    }
    // M6.1199: MPEG-2 a field off the fields of its pictures, or without an open GOP's leading pictures.
    if disccraft_transcode::is_counted_by_its_fields(source) {
        "counted by its fields".hash(hasher);
    }
}

/// Adds to an encode's name what makes its pictures move otherwise than they did before, for `source` in a format of `rate`
/// (numerator, denominator) frames a second, `interlaced` or not, with Encore's frame blending (`blends`) or without.
fn hash_pace(
    source: &Path,
    rate: (u32, u32),
    (interlaced, blends): (bool, bool),
    hasher: &mut std::collections::hash_map::DefaultHasher,
) {
    use std::hash::Hash;
    // M6.785: progressive video of about twice an interlaced format's frames was encoded with every second one.
    if interlaced && disccraft_transcode::has_a_frame_a_field(source, rate) {
        "a frame a field".hash(hasher);
    }
    // M6.955: film and other progressive video of another rate was encoded a whole frame at a time, one of its pictures
    // in a few shown twice as long as the others.
    if interlaced && disccraft_transcode::is_paced_by_fields(source, rate) {
        "by fields".hash(hasher);
    }
    // M6.956: interlaced video of another rate was encoded one moment a frame, half of them left out.
    if interlaced && disccraft_transcode::has_moments_of_another_rate(source, rate) {
        "moments".hash(hasher);
    }
    // M6.956: and for a progressive format it was mixed whole frames at a time, two moments in each, with frame blending.
    if !interlaced && blends && disccraft_transcode::is_interlaced(source) {
        "mixed moments".hash(hasher);
    }
    // M6.1148: film in a file of more pictures (24p or 25p in 59.94p, …; M6.1154: in 59.94i) was encoded with some of its
    // pictures twice and others left out.
    if !blends && disccraft_transcode::has_film_in_more_pictures(source, rate, interlaced) {
        "film in more pictures".hash(hasher);
        // M6.1195: and some of its first pictures were the file's at their times.
        if disccraft_transcode::film_is_told_late(source) {
            "film from its start".hash(hasher);
        }
    }
}

/// Where the HD encode of `source` in `format` (of `rate` frames a second, `interlaced` or not) is kept, of the part of it
/// that `stretch` names: the ES, its index and, for one-pass VBR, the scan of its frames (M6.760: `hd-<key>.scan`, the key
/// without the rates, so an encode at only another rate reads it; [`transcode_h264_range`]).
pub(crate) fn cached_paths(
    cache_dir: &Path,
    source: &Path,
    ((format, (rate, interlaced)), rates, (quality, rendering, mode)): (
        (&str, ((u32, u32), bool)),
        (u32, u32),
        ClipCoding,
    ),
    stretch: Stretch,
) -> Result<(PathBuf, PathBuf, Option<PathBuf>), BdError> {
    let metadata =
        disccraft_transcode::document_metadata(source).map_err(|error| io_error(source, error))?;
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_secs());
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    source.hash(&mut hasher);
    metadata.len().hash(&mut hasher);
    modified.hash(&mut hasher);
    format.hash(&mut hasher);
    match stretch {
        Stretch::Clip(trim, pictures, hidden) => {
            if trim != disccraft_project::ClipTrim::default() {
                trim.start.hash(&mut hasher);
                trim.end.hash(&mut hasher);
            }
            // M6.810: not the number its own length makes (the keys of the others stay as they were).
            if let Some(pictures) = pictures {
                "as pictures".hash(&mut hasher);
                pictures.hash(&mut hasher);
            }
            if hidden > 0 {
                "without".hash(&mut hasher);
                hidden.hash(&mut hasher);
            }
        }
        Stretch::Pictures(pictures) => {
            "pictures".hash(&mut hasher);
            pictures.from.0.hash(&mut hasher);
            pictures.frames.hash(&mut hasher);
            if pictures.held {
                "held".hash(&mut hasher);
            }
        }
    }
    // Interpret Footage: pixels of another shape make another picture.
    if let Some(aspect) = disccraft_transcode::chosen_pixel_aspect(source) {
        "par".hash(&mut hasher);
        aspect.hash(&mut hasher);
    }
    // The encode's version (2: frame counts round to the nearest frame).
    2u8.hash(&mut hasher);
    // M6.769: pictures that are not shown at the head of the file: the encode starts at their time (the keys of the
    // others stay as they were).
    if disccraft_transcode::starts_with_unshown_pictures(source) {
        "leading".hash(&mut hasher);
    }
    // M6.772: H.264 coded as fields was encoded at the wrong speed before it was counted in frames.
    if disccraft_transcode::codes_fields_apart(source) {
        "field pairs".hash(&mut hasher);
    }
    // M6.773: an MPEG-2 stream of 23.976 or 59.94 frames a second was encoded with its pictures at the wrong times.
    if disccraft_transcode::is_mpeg2_of_broken_frames(source) {
        "broken frames".hash(&mut hasher);
    }
    hash_misread_streams(source, &mut hasher);
    // M6.779: the graphics card showed pictures that start after the file's sound too early.
    if disccraft_transcode::starts_apart(source) {
        "starts apart".hash(&mut hasher);
    }
    hash_shown_otherwise(source, &mut hasher);
    hash_pace(
        source,
        rate,
        (interlaced, rendering.frame_blend),
        &mut hasher,
    );
    // M6.790: interlaced video with more than 8-bit 4:2:0 was encoded with its two fields' colours mixed, or scaled a
    // field at a time.
    if disccraft_transcode::is_interlaced_with_full_chroma(source) {
        "full chroma".hash(&mut hasher);
    }
    // M6.794: interlaced ProRes, DNxHD, FFV1, … was encoded as progressive video, its two fields mixed, and some
    // progressive video (FFV1, HEVC, …) as interlaced video.
    if disccraft_transcode::fields_were_misread(source) {
        "container fields".hash(&mut hasher);
    }
    // M6.799: the fields of some H.264 (its order counts against its `pic_struct`) were taken the wrong way round.
    if disccraft_transcode::fields_were_swapped(source) {
        "swapped fields".hash(&mut hasher);
    }
    hash_wrong_pictures(source, rate, stretch, &mut hasher);
    let resized = !rendering.max_quality
        && disccraft_transcode::picture_size(source).is_some_and(|size| !is_coded_at(format, size));
    // M6.760: the scan's key is the encode's without the rates.
    let mut scan = hasher.clone();
    "scan".hash(&mut scan);
    rates.0.hash(&mut hasher);
    rates.1.hash(&mut hasher);
    for hasher in [&mut hasher, &mut scan] {
        // A lower quality makes another MPEG-2 stream (the best leaves the keys as they were).
        if quality != disccraft_transcode::BEST_QUALITY {
            "quality".hash(hasher);
            quality.hash(hasher);
        }
        // So do Encore's rendering checkboxes (both off leaves the keys as they were).
        if rendering.max_quality {
            "max-render-quality".hash(hasher);
        } else if resized {
            // M6.951: scaled without it, the pictures came out a little dark.
            "whole levels".hash(hasher);
        }
        if rendering.frame_blend {
            "frame-blend".hash(hasher);
        }
        // So do two passes or a constant rate (one-pass VBR leaves the keys as they were).
        match mode {
            disccraft_transcode::RateMode::Vbr => {}
            disccraft_transcode::RateMode::Vbr2Pass => "vbr2pass".hash(hasher),
            disccraft_transcode::RateMode::Cbr => "cbr".hash(hasher),
        }
    }
    let key = hasher.finish();
    let scan = scan.finish();
    Ok((
        disccraft_dvd::cache::file(cache_dir, &format!("hd-{key:016x}.h264")),
        disccraft_dvd::cache::file(cache_dir, &format!("hd-{key:016x}.idx")),
        (mode == disccraft_transcode::RateMode::Vbr)
            .then(|| disccraft_dvd::cache::file(cache_dir, &format!("hd-{scan:016x}.scan"))),
    ))
}

#[cfg(test)]
mod tests {
    use super::{ClipPictures, HdSource, HdTitle, Room, coding, coding_of, kind, kind_of, options};
    use disccraft_bdmv::StreamCoding;
    use disccraft_m2tsmux::StreamKind;
    use disccraft_project::{BdCodec, BdVideo};
    use disccraft_transcode::hd::HdCodec;

    #[test]
    fn h264_that_went_on_a_1080i_disc_as_it_is_is_declared_h264() {
        assert_eq!(
            coding_of(BdVideo::Hd1080i59, HdCodec::H264),
            Some(StreamCoding::H264Video {
                video_format: 4,
                frame_rate: 4,
                aspect: 3,
            })
        );
        assert_eq!(kind_of(HdCodec::H264), StreamKind::H264Video);
        assert_eq!(
            kind(BdCodec::Auto, BdVideo::Hd1080i59),
            StreamKind::Mpeg2Video
        );
    }

    fn title(rate: (u32, u32), height: u16) -> HdTitle {
        HdTitle {
            video: BdVideo::Hd1080p23,
            codec: HdCodec::H264,
            streams: Vec::new(),
            units: Vec::new(),
            width: 1920,
            height,
            rate,
            subtitles: Vec::new(),
            places: None,
            clips: Vec::new(),
        }
    }

    #[test]
    fn every_hd_format_has_its_codes() {
        assert_eq!(coding(BdCodec::Auto, BdVideo::Sd), None);
        for video in BdVideo::ALL {
            let Some((_, height, num, den)) = video.hd() else {
                continue;
            };
            let expected_rate = match (num, den) {
                (24_000, 1001) => 1,
                (24, 1) => 2,
                (25, 1) => 3,
                (30_000, 1001) => 4,
                (50, 1) => 6,
                _ => 7,
            };
            let expected_format = match (video.interlaced(), height) {
                (true, _) => 4,
                (false, 1080) => 6,
                _ => 5,
            };
            // An interlaced format is MPEG-2 everywhere (encoder, multiplexer, clip attributes); the others H.264.
            let (format, rate, mpeg2) = match coding(BdCodec::Auto, video) {
                Some(StreamCoding::Mpeg2Video {
                    video_format,
                    frame_rate,
                    aspect: 3,
                }) => (video_format, frame_rate, true),
                Some(StreamCoding::H264Video {
                    video_format,
                    frame_rate,
                    aspect: 3,
                }) => (video_format, frame_rate, false),
                other => panic!("{video:?}: {other:?}"),
            };
            assert_eq!(
                (format, rate),
                (expected_format, expected_rate),
                "{video:?}"
            );
            assert_eq!(mpeg2, video.interlaced(), "{video:?}");
            assert_eq!(
                kind(BdCodec::Auto, video) == StreamKind::Mpeg2Video,
                video.interlaced(),
                "{video:?}"
            );
            let rates = disccraft_dvd::hd_default_kbps(video.interlaced());
            let options = options(BdCodec::Auto, video, rates).unwrap();
            assert_eq!(options.codec == HdCodec::Mpeg2, video.interlaced());
            // Within a Blu-ray's 40 Mbps of video, the menus too.
            for (target, max) in [rates, super::menu_rates(BdCodec::Auto, video)] {
                assert!(target <= max && max <= 40_000, "{video:?}");
            }
        }
    }

    #[test]
    fn interlaced_formats_are_1080i_mpeg2() {
        assert_eq!(
            coding(BdCodec::Auto, BdVideo::Hd1080i59),
            Some(StreamCoding::Mpeg2Video {
                video_format: 4,
                frame_rate: 4,
                aspect: 3
            })
        );
        assert_eq!(
            coding(BdCodec::Auto, BdVideo::Hd1080i50),
            Some(StreamCoding::Mpeg2Video {
                video_format: 4,
                frame_rate: 3,
                aspect: 3
            })
        );
        assert_eq!(
            super::menu_rates(BdCodec::Auto, BdVideo::Hd1080i59),
            (25_000, 35_000)
        );
        assert_eq!(
            super::menu_rates(BdCodec::Auto, BdVideo::Hd1080p23),
            (15_000, 30_000)
        );
    }

    /// M12.28: with the disc's codec set to H.264, 1080i is H.264 coded as interlaced frames (the clip says H.264,
    /// 1080i); MPEG-2 and the automatic choice keep MPEG-2 for 1080i. M10.39: the progressive formats are H.264
    /// unless MPEG-2 is chosen, then MPEG-2 (the clip says MPEG-2, 1080p or 720p, at the format's rate), each kept in
    /// a cache file of its own.
    #[test]
    fn the_disc_codec_chooses_1080i_h264_or_mpeg2() {
        let h264 = options(BdCodec::H264, BdVideo::Hd1080i59, (20_000, 30_000)).unwrap();
        assert_eq!(h264.codec, HdCodec::H264);
        assert!(h264.interlaced);
        assert_eq!(
            kind(BdCodec::H264, BdVideo::Hd1080i50),
            StreamKind::H264Video
        );
        assert_eq!(
            coding(BdCodec::H264, BdVideo::Hd1080i59),
            Some(StreamCoding::H264Video {
                video_format: 4,
                frame_rate: 4,
                aspect: 3
            })
        );
        assert_eq!(
            super::menu_rates(BdCodec::H264, BdVideo::Hd1080i59),
            disccraft_dvd::hd_menu_kbps(false)
        );
        for choice in [BdCodec::Auto, BdCodec::Mpeg2] {
            let mpeg2 = options(choice, BdVideo::Hd1080i59, (20_000, 30_000)).unwrap();
            assert_eq!(mpeg2.codec, HdCodec::Mpeg2);
            assert!(!mpeg2.interlaced);
        }
        for (choice, codec) in [
            (BdCodec::Auto, HdCodec::H264),
            (BdCodec::H264, HdCodec::H264),
            (BdCodec::Mpeg2, HdCodec::Mpeg2),
        ] {
            let progressive = options(choice, BdVideo::Hd1080p23, (20_000, 30_000)).unwrap();
            assert_eq!((progressive.codec, progressive.interlaced), (codec, false));
        }
        assert_eq!(
            coding(BdCodec::Mpeg2, BdVideo::Hd720p59),
            Some(StreamCoding::Mpeg2Video {
                video_format: 5,
                frame_rate: 7,
                aspect: 3
            })
        );
        assert_eq!(
            coding(BdCodec::Mpeg2, BdVideo::Hd1080p24),
            Some(StreamCoding::Mpeg2Video {
                video_format: 6,
                frame_rate: 2,
                aspect: 3
            })
        );
        // The automatic coding keeps the format's name; another is another file.
        assert_eq!(
            super::format_key(BdVideo::Hd1080p23, HdCodec::H264, None),
            "1080p23.976"
        );
        assert_eq!(
            super::format_key(BdVideo::Hd1080p23, HdCodec::Mpeg2, None),
            "1080p23.976-mpeg2"
        );
        assert_eq!(
            super::format_key(BdVideo::Hd1080i59, HdCodec::H264, None),
            "1080i59.94-h264"
        );
        assert_eq!(
            super::format_key(BdVideo::Hd1080i59, HdCodec::Mpeg2, Some(1440)),
            "1080i59.94-1440"
        );
    }

    /// M6.951: which pictures are scaled for a title, for its cache's name.
    #[test]
    fn pictures_of_another_size_than_the_title_are_scaled() {
        let at = |format: &str, size| super::is_coded_at(format, size);
        assert!(at("1080p23.976", (1920, 1080)));
        assert!(at("1080p24-mpeg2", (1920, 1080)));
        assert!(!at("1080p24", (1280, 720)));
        assert!(at("720p59.94", (1280, 720)));
        assert!(!at("720p59.94", (1920, 1080)));
        assert!(at("1440i50", (1440, 1080)));
        assert!(!at("1440i50", (1920, 1080)));
        assert!(at("1080i59.94-1440", (1440, 1080)));
        assert!(!at("1080i59.94-1440", (1920, 1080)));
        assert!(!at("1080i59.94", (1440, 1080)));
        assert!(!at("sd-480w", (720, 480)));
    }

    /// Clips are joined without being copied: each unit is read from its own clip's file, and the second clip's
    /// times follow the first's pictures.
    #[test]
    fn joined_clips_are_read_from_their_own_files() {
        use disccraft_m2tsmux::UnitData;
        use disccraft_transcode::hd::AccessUnit;
        let dir = std::env::temp_dir().join(format!("disccraft-hd-join-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (first, second) = (dir.join("a.h264"), dir.join("b.h264"));
        std::fs::write(&first, b"AAAABBB").unwrap();
        std::fs::write(&second, b"CCDDDDD").unwrap();
        let unit = |offset, len, frame: i64, keyframe| AccessUnit {
            offset,
            len,
            pts: frame * 3003,
            dts: frame * 3003,
            keyframe,
        };
        let parts = vec![
            (
                HdSource::File(first),
                vec![unit(0, 4, 0, true), unit(4, 3, 1, false)],
            ),
            (HdSource::File(dir.join("empty.h264")), Vec::new()),
            (
                HdSource::File(second),
                vec![unit(0, 2, 0, true), unit(2, 5, 1, false)],
            ),
        ];
        let (streams, units) = super::join_hd_clips(parts, (30_000, 1001)).unwrap();
        assert_eq!(
            streams
                .iter()
                .map(|(base, first, _)| (*base, *first))
                .collect::<Vec<_>>(),
            [(0, 0), (7, 2)]
        );
        assert_eq!(
            units.iter().map(|u| (u.offset, u.pts)).collect::<Vec<_>>(),
            [(0, 0), (4, 3003), (7, 6006), (9, 9009)]
        );
        let mut hd = title((30_000, 1001), 1080);
        hd.streams = streams;
        hd.units = units;
        let reader = hd.reader().unwrap();
        let read: Vec<Vec<u8>> = (0..4).map(|unit| reader.read(unit).unwrap()).collect();
        assert!(reader.read(4).is_err());
        drop(reader);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(read, [&b"AAAA"[..], b"BBB", b"CC", b"DDDDD"]);
    }

    /// M6.931: a title says what buffer it needs when DiscCraft encoded all of it with the same parameters; one with a clip
    /// that goes on as it is, or coded otherwise, stays as it was coded.
    #[test]
    fn only_what_was_encoded_says_its_buffer() {
        use disccraft_m2tsmux::UnitData;
        use disccraft_transcode::{h264_sps, hd::AccessUnit};
        // Parameter sets of the encoder's 1080p 23.976 (`level` 4.1 or another; `tick`: its clock, or another) and an IDR
        // picture.
        let coded = |level: u8, tick: u8| {
            let mut unit = vec![0, 0, 0, 1, 9, 0x10, 0, 0, 0, 1];
            unit.extend([0x67, 0x64, 0, level, 0xac, 0x2c, 0xa4, 1, 0xe0, 8, 0x9f]);
            unit.extend([0x97, 1, 0x6a, 2, 2, 2, 0x80, 0, 1, 0xf4, tick, 0, 0x5d]);
            unit.extend([
                0xc0, 0x47, 0x8c, 0x18, 0x89, 0, 0, 0, 1, 0x68, 0xee, 0xbc, 0xb0,
            ]);
            unit.extend([0, 0, 0, 1, 0x65, 0xb8, 0x22, 0x33]);
            unit
        };
        let dir = disccraft_test_support::TempDir::new("bd-hd-buffer").unwrap();
        let files = [
            ("a", 41, 0x80),
            ("b", 41, 0x80),
            ("c", 40, 0x80),
            ("d", 41, 0),
        ];
        let [first, same, another, other] = files.map(|(name, level, tick)| {
            let path = dir.join(name);
            std::fs::write(&path, coded(level, tick)).unwrap();
            path
        });
        let encoded = |path: &std::path::PathBuf| HdSource::Encoded(path.clone());
        let read = |sources: Vec<HdSource>, codec: HdCodec| {
            let parts = sources.into_iter().map(|source| {
                let unit = AccessUnit {
                    offset: 0,
                    len: coded(41, 0x80).len() as u32,
                    pts: 0,
                    dts: 0,
                    keyframe: true,
                };
                (source, vec![unit])
            });
            let (streams, units) = super::join_hd_clips(parts.collect(), (24_000, 1001)).unwrap();
            let hd = HdTitle {
                streams,
                units,
                codec,
                ..title((24_000, 1001), 1080)
            };
            let reader = hd.reader().unwrap();
            let units: Vec<Vec<u8>> = (0..2).map(|unit| reader.read(unit).unwrap()).collect();
            assert!((0..2).all(|unit| reader.len(unit) >= units[unit].len()));
            units
        };
        // M6.934: (what another encoder made, too)
        for second in [&same, &another] {
            let said = read(vec![encoded(&first), encoded(second)], HdCodec::H264);
            for unit in &said {
                let sps = h264_sps::first_in_annex_b(unit).unwrap();
                assert_eq!(sps.pic_timing, Some((18, 18)));
                assert!(unit.len() > coded(41, 0x80).len() + 40, "{}", unit.len());
            }
        }
        for (sources, codec, tick) in [
            (vec![encoded(&first), encoded(&other)], HdCodec::H264, 0),
            (
                vec![encoded(&first), HdSource::File(same.clone())],
                HdCodec::H264,
                0x80,
            ),
            (vec![encoded(&first), encoded(&same)], HdCodec::Mpeg2, 0x80),
        ] {
            assert_eq!(read(sources, codec), [coded(41, 0x80), coded(41, tick)]);
        }
    }

    /// M6.933: an encode in the cache that NVIDIA's encoder made for a buffer of 40 Mbit (its 1080p 23.976 at a constant
    /// 40 Mbps) is made again only if it needs more than a player's 30.
    #[test]
    fn an_encode_for_a_larger_buffer_is_made_again() {
        use disccraft_transcode::hd::{AccessUnit, write_h264_index};
        let dir = disccraft_test_support::TempDir::new("bd-hd-larger-buffer").unwrap();
        let (es, index) = (dir.join("a.h264"), dir.join("a.idx"));
        // Parameter sets, the first one's end with its buffer or without, and an IDR picture.
        let card = |buffer: &[u8]| {
            let mut unit = vec![0, 0, 0, 1, 9, 0x10, 0, 0, 0, 1];
            unit.extend([
                0x67, 0x64, 0, 0x29, 0xac, 0x2b, 0x20, 0x0f, 0, 0x44, 0xfc, 0xb8,
            ]);
            unit.extend([0x0b, 0x50, 0x10, 0x10, 0x14, 0, 0, 0x0f, 0xa4, 0, 2, 0xee]);
            unit.extend(buffer);
            unit.extend([0, 0, 0, 1, 0x68, 0xeb, 0x8f, 0x2c, 0, 0, 0, 1]);
            unit.extend([0x65, 0xb8, 4, 4, 0x7f]);
            unit
        };
        let large = [
            3, 0x80, 0, 0, 9, 0x89, 0x68, 0, 0, 4, 0xc4, 0xb4, 0x1b, 0xbc, 0xb8, 0x28,
        ];
        let again = |coded: &[u8], bytes: [u32; 2]| {
            let mut offset = 0;
            let units = [(0, coded.len() as u32), (1, bytes[0]), (2, bytes[1])].map(|(at, len)| {
                offset += u64::from(len);
                AccessUnit {
                    offset: offset - u64::from(len),
                    len,
                    pts: at * 15_015 / 4,
                    dts: at * 15_015 / 4,
                    keyframe: at == 0,
                }
            });
            std::fs::write(&es, coded).unwrap();
            write_h264_index(&index, &units).unwrap();
            super::fills_a_larger_buffer(&es, &index)
        };
        // Two pictures of 12 Mbit, and of 20.
        assert!(!again(&card(&large), [1_500_000; 2]));
        assert!(again(&card(&large), [2_500_000; 2]));
        // What was not made for a buffer, and what is not an encode, is not.
        assert!(!again(&card(&[2, 0x10]), [2_500_000; 2]));
        assert!(!again(&[], [2_500_000; 2]));
        assert!(!super::fills_a_larger_buffer(&es, &dir.join("none")));
    }

    /// M6.810: a clip with a picture missing lasts until its last one has been shown.
    #[test]
    fn a_clip_with_a_picture_missing_is_as_long_as_it_is_shown() {
        use disccraft_transcode::hd::AccessUnit;
        let clip = |frames: &[i64]| {
            let units = frames
                .iter()
                .map(|&frame| AccessUnit {
                    offset: frame as u64 * 10,
                    len: 10,
                    pts: frame * 3003 / 2,
                    dts: frame * 3003 / 2,
                    keyframe: frame == 0,
                })
                .collect::<Vec<_>>();
            (HdSource::File("none.h264".into()), units)
        };
        let parts = vec![clip(&[0, 1, 3, 4]), clip(&[0, 1, 2]), clip(&[0, 1])];
        let (_, units) = super::join_hd_clips(parts, (60_000, 1001)).unwrap();
        assert_eq!(
            units
                .iter()
                .map(|unit| super::frame_of_90k(unit.pts, (60_000, 1001)).unwrap())
                .collect::<Vec<_>>(),
            [0, 1, 3, 4, 5, 6, 7, 8, 9]
        );
    }

    /// M6.788: a clip whose pictures wait for one other to be shown, before one whose pictures wait for two, is decoded a
    /// frame earlier (and the clip before it one more, when that has none to wait for): no two are decoded together.
    #[test]
    fn joined_clips_are_decoded_one_picture_after_the_other() {
        use disccraft_transcode::hd::AccessUnit;
        // (Shown in this order, as many frames after the decoding of the first one as `delay` says.)
        let clip = |delay: i64| {
            let units = (0..6)
                .map(|frame| AccessUnit {
                    offset: frame as u64 * 10,
                    len: 10,
                    pts: frame * 3003,
                    dts: (frame - delay) * 3003,
                    keyframe: frame == 0,
                })
                .collect::<Vec<_>>();
            (HdSource::File("none.h264".into()), units)
        };
        for delays in [[0, 1, 2], [1, 0, 2], [2, 2, 0], [0, 0, 0]] {
            let parts = delays.map(clip).to_vec();
            let (_, units) = super::join_hd_clips(parts, (30_000, 1001)).unwrap();
            assert!(
                units.array_windows().all(|[a, b]| a.dts < b.dts),
                "{delays:?}: {units:?}"
            );
            assert!(units.iter().all(|unit| unit.dts <= unit.pts));
            assert_eq!(
                units.iter().map(|unit| unit.pts / 3003).collect::<Vec<_>>(),
                (0..18).collect::<Vec<_>>()
            );
            // The last clip as it is, and nothing earlier than it has to be.
            assert_eq!(units[12].dts, (12 - delays[2]) * 3003);
            let most = *delays.iter().max().unwrap();
            assert_eq!(units[0].dts, -most * 3003, "{delays:?}");
        }
    }

    /// M6.1165: a clip that goes on the disc as it is is to end at the picture nearest its end on the timeline.
    #[test]
    fn a_clip_is_as_long_as_there_is_room_for_it() {
        const FILM: ((u32, u32), (u32, u32)) = ((30_000, 1001), (24_000, 1001));
        // 226 frames from picture 290 on: to 470.4.
        let room = Room {
            alone: false,
            start: 290,
            until: Some(588),
            last: false,
        };
        assert_eq!(
            [180, 181, 182].map(|own| room.pictures(own, FILM)),
            [180; 3]
        );
        // The last one only when the title would be more than a picture from the timeline's length.
        let last = Room { last: true, ..room };
        let lengths = [178, 179, 180, 181, 182].map(|own| last.pictures(own, FILM));
        assert_eq!(lengths, [180, 180, 180, 181, 180]);
        // Where the timeline has nothing to say of it.
        let alone = Room {
            alone: true,
            ..last
        };
        assert_eq!(alone.pictures(999, FILM), 999);
        let unknown = Room {
            until: None,
            ..room
        };
        assert_eq!(unknown.pictures(999, FILM), 999);
        // One whose place is taken has a picture left.
        let late = Room { start: 480, ..room };
        assert_eq!(late.pictures(40, FILM), 1);
        assert_eq!(
            room.pictures(u64::MAX, ((1, 1), (u32::MAX, 1))),
            588 * 4_294_967_295 - 290
        );
    }

    /// M6.1165: a clip that is encoded ends where it would have, whatever picture it starts with.
    #[test]
    fn an_encoded_clip_starts_where_the_one_before_it_ends() {
        const FILM: ((u32, u32), (u32, u32)) = ((30_000, 1001), (24_000, 1001));
        // Frames 588 to 688: pictures 470 to 550.
        let clip = ClipPictures {
            frame: 588,
            start: 470,
            own: None,
            natural: 80,
            until: Some(688),
            followed: true,
        };
        assert_eq!(clip.starting(470, FILM), (None, 0));
        let planned = ClipPictures {
            own: Some(81),
            ..clip
        };
        assert_eq!(planned.starting(470, FILM), (Some(81), 0));
        assert_eq!(clip.starting(471, FILM), (Some(79), 1));
        assert_eq!(clip.starting(468, FILM), (Some(82), 0));
        assert_eq!(clip.starting(560, FILM), (Some(1), 79));
        let last = ClipPictures {
            followed: false,
            ..clip
        };
        assert_eq!(last.starting(471, FILM), (None, 1));
    }

    /// M6.788: clips that start at an open group's I picture, whose three leading pictures are not of the clip (there is
    /// nothing to decode for that long after it): however many there are, none moves the ones before it.
    #[test]
    fn many_clips_cut_at_open_groups_keep_their_decoding_times() {
        use disccraft_transcode::hd::AccessUnit;
        let clip = || {
            let units = (0..12)
                .map(|frame| AccessUnit {
                    offset: frame as u64 * 10,
                    len: 10,
                    pts: frame * 3003,
                    dts: if frame == 0 {
                        -5 * 3003
                    } else {
                        (frame - 2) * 3003
                    },
                    keyframe: frame == 0,
                })
                .collect::<Vec<_>>();
            (HdSource::File("none.h264".into()), units)
        };
        let parts = (0..50).map(|_| clip()).collect();
        let (_, units) = super::join_hd_clips(parts, (30_000, 1001)).unwrap();
        // (The first clip is as it was cut.)
        assert_eq!(units[0].dts, -5 * 3003);
        for (at, unit) in units.iter().enumerate().skip(1) {
            assert_eq!(unit.dts, (at as i64 - 2) * 3003, "{at}");
        }
    }

    #[test]
    fn frames_have_their_length() {
        assert_eq!(title((24_000, 1001), 1080).frame_90k(), 3753);
        assert_eq!(title((30_000, 1001), 1080).frame_90k(), 3003);
        assert_eq!(title((24, 1), 1080).frame_90k(), 3750);
    }
}
