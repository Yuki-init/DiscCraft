//! M6.1040: the audio tracks that go on the disc as DTS. DiscCraft has no decoder for it, so a track is either DTS all
//! along, whose core frames are taken as they are out of its clips' files (a DTS file, or the sound of an MKV, an MP4,
//! a transport or a program stream), or it is converted and has none. Moved, trimmed and joined clips are cut between
//! frames, with silent frames between them ([`disccraft_transcode::write_dts`]). Before, only a whole DTS file went on a
//! disc, and the DTS of a video was left out.

use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};

use disccraft_project::{AudioTrack, DiscKind, Project, VideoStandard};
use disccraft_transcode::{DtsSound, SoundClip, SoundMoved, dts_sound};

use crate::DvdError;
use crate::prepare::{PreparedAudio, audio_cache_key, part_tag};

/// What an audio track is for a disc that carries DTS as it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DtsTrack {
    /// It has no DTS that a disc carries.
    None,
    /// All of it is, of one form: its first clip's.
    All(DtsSound),
    /// Some of it is, or of more than one form: it can be neither converted nor joined.
    Part,
}

/// The DTS of the sound stream `stream` of the file at `path` that a disc carries as it is; of its first stream when it
/// has fewer.
#[must_use]
pub fn disc_dts(path: &Path, stream: u32) -> Option<DtsSound> {
    let sound = dts_sound(path, clip_stream(path, stream))?;
    sound.problem().is_none().then_some(sound)
}

/// The sound stream that a clip of the file at `path` plays on a track of stream `stream`: a file with fewer streams
/// plays its first.
pub(crate) fn clip_stream(path: &Path, stream: u32) -> usize {
    let stream = stream as usize;
    if stream == 0 || disccraft_transcode::audio_stream_count(path) > stream {
        stream
    } else {
        0
    }
}

/// The files of `track`'s clips, in their order.
pub(crate) fn files(project: &Project, track: &AudioTrack) -> Option<Vec<PathBuf>> {
    let clips = track.clips();
    let files = clips.iter().map(|(_, clip)| {
        let asset = project.assets.get(&clip.asset)?;
        Some(asset.media_file().into_owned())
    });
    files.collect()
}

/// Whether `track` goes on a disc as DTS.
#[must_use]
pub fn of_track(project: &Project, track: &AudioTrack) -> DtsTrack {
    let sounds = files(project, track).unwrap_or_default();
    let sounds: Vec<Option<DtsSound>> = sounds
        .iter()
        .map(|path| disc_dts(path, track.stream))
        .collect();
    let Some(first) = sounds.iter().copied().flatten().next() else {
        return DtsTrack::None;
    };
    let alike = |sound: &Option<DtsSound>| sound.is_some_and(|sound| sound.form == first.form);
    if sounds.iter().all(alike) {
        DtsTrack::All(first)
    } else {
        DtsTrack::Part
    }
}

/// The bits a second that DTS like `sound` takes on a disc of `kind` (a DVD's pack holds one frame).
pub(crate) fn bit_rate(sound: DtsSound, kind: DiscKind) -> u32 {
    match kind {
        DiscKind::Dvd => disccraft_psmux::mux::packed_dts_rate(sound.bit_rate(), sound.frame()),
        DiscKind::BluRay => sound.bit_rate(),
    }
}

/// `track`, all of which is DTS, for the multiplexer: a DTS file that is core frames and nothing else as it is, anything
/// else taken out into `cache_dir`, named by its clips.
///
/// # Errors
///
/// [`DvdError::Unsupported`] when the frames cannot be taken out, and I/O errors.
pub(crate) fn prepared(
    project: &Project,
    track: &AudioTrack,
    cache_dir: &Path,
) -> Result<PreparedAudio, DvdError> {
    let missing = || DvdError::Invalid("referenced asset does not exist".to_string());
    let files = files(project, track).ok_or_else(missing)?;
    if track.is_whole()
        && let [path] = files.as_slice()
        && disccraft_transcode::is_plain_dts(path)
    {
        return Ok(PreparedAudio::Dts(path.clone()));
    }
    let write = |clips: &[SoundClip<'_>], out: &Path| {
        disccraft_transcode::write_dts(clips, out)
            .map_err(|err| DvdError::Unsupported(format!("DTS sound: {err}")))
    };
    let (path, delay) = taken_out(project, track, &files, cache_dir, (DTS, &write))?;
    Ok(PreparedAudio::DelayedDts { path, delay })
}

/// How the sound that is taken out of its files is named in the cache: what its name is made of besides its clips, what it
/// starts with, and its extension.
pub(crate) type Named = (&'static str, &'static str, &'static str);

/// The DTS.
const DTS: Named = ("dts 3", "dtsseq", "dts");

/// Writes parts of sound ([`taken_out`]) to a file, and tells how long after the start the first frame is heard (90 kHz).
pub(crate) type WriteClips<'a> = &'a dyn Fn(&[SoundClip<'_>], &Path) -> Result<i64, DvdError>;

/// The frames of `track`, whose clips are of `files`, written by `write` into a file of `cache_dir` that its clips name (once:
/// a finished one is reused), and how long after the title's start the first is heard (27 MHz).
///
/// # Errors
///
/// What `write` says, and I/O errors.
pub(crate) fn taken_out(
    project: &Project,
    track: &AudioTrack,
    files: &[PathBuf],
    cache_dir: &Path,
    ((mark, name, extension), write): (Named, WriteClips<'_>),
) -> Result<(PathBuf, i64), DvdError> {
    // A frame of the disc in ticks of 90 kHz.
    let frame = match project.settings.standard {
        VideoStandard::Ntsc => 3003,
        VideoStandard::Pal => 3600,
    };
    let time = |frames: u32| i64::from(frames) * frame;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    mark.hash(&mut hasher);
    // M6.1070: beside pictures that close up on the disc, it is moved with them.
    let moved: Vec<_> = files
        .iter()
        .map(|path| crate::prepare::closed_up(project, path))
        .map(|closed_up| {
            closed_up.map(|closed_up| {
                closed_up.mark().hash(&mut hasher);
                move |time| closed_up.since_the_start(time)
            })
        })
        .collect();
    let mut clips = Vec::with_capacity(files.len());
    for (((_, clip), path), moved) in track.clips().iter().zip(files).zip(&moved) {
        let part = SoundClip {
            path,
            stream: clip_stream(path, track.stream),
            at: time(clip.start),
            from: time(clip.trim_start),
            to: clip.trim_end.map(time),
            moved: moved.as_ref().map(|moved| moved as SoundMoved<'_>),
        };
        let key = audio_cache_key(path)?;
        (key, part.stream, part.at, part.from, part.to).hash(&mut hasher);
        clips.push(part);
    }
    let key = format!("{name}{:016x}", hasher.finish());
    let out = crate::cache::file(cache_dir, &format!("{key}.{extension}"));
    // How long after the title's start its first frame is heard (90 kHz).
    let marker = crate::cache::file(cache_dir, &format!("{key}.ok"));
    // M6.1188: made once, however many titles want it at the same time.
    let lock = crate::cache::making(&out);
    let _alone = crate::cache::alone(&lock);
    let known = fs::read_to_string(&marker).ok();
    let known = known.and_then(|delay| delay.trim().parse::<i64>().ok());
    let delay = match known.filter(|_| out.is_file()) {
        Some(delay) => delay,
        None => {
            fs::create_dir_all(cache_dir).map_err(|err| crate::io_error(cache_dir, err))?;
            let part = format!("{key}.{}.{extension}.part", part_tag());
            let part = crate::cache::file(cache_dir, &part);
            let delay = write(&clips, &part).inspect_err(|_| {
                fs::remove_file(&part).unwrap_or(());
            })?;
            disccraft_project::finish_file(&part, &out)
                .map_err(|err| crate::io_error(&out, err))?;
            fs::write(&marker, delay.to_string()).map_err(|err| crate::io_error(&marker, err))?;
            delay
        }
    };
    Ok((out, delay.saturating_mul(300)))
}
