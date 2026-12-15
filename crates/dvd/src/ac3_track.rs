//! M6.1107: the audio tracks whose Dolby Digital is inside an MKV, an MP4 or a QuickTime file, or (M6.1110) a transport or
//! program stream, and goes on the disc as it is:
//! whole, moved, trimmed and joined, cut between its frames as DTS is ([`crate::dts_track`]). Before, it was decoded and made
//! Dolby Digital again, at 192 kbit/s for stereo and 448 for 5.1.
//!
//! Such a track can always be converted too, so what does not fit (another bit rate or layout on the way, a clip of other
//! sound beside it, a rate that is too high for the disc) is converted as before.

use std::path::Path;

use disccraft_project::{AssetId, AudioTrack, DiscKind, Project};
use disccraft_transcode::{Ac3Form, SoundClip, TranscodeError, ac3_sound};

use crate::DvdError;
use crate::dts_track::{clip_stream, files, taken_out};
use crate::prepare::{PreparedAudio, container_ac3, passes_through, wants_pcm};

/// The AC-3 of the sound stream `stream` of the file at `path` that a disc of `kind` carries as it is; of its first stream when
/// it has fewer.
pub(crate) fn disc_ac3(path: &Path, stream: u32, kind: DiscKind) -> Option<Ac3Form> {
    let fits = |form: &Ac3Form| {
        form.sample_rate == 48_000 && form.kbps <= crate::demux::max_ac3_kbps(kind)
    };
    ac3_sound(path, clip_stream(path, stream)).filter(fits)
}

/// What the Dolby Digital of `track` is when all of it is of one form and taken out of its files for the disc. (A track of AC-3
/// files alone is joined by [`crate::prepare`], and all of a stream's first sound is taken out there when nothing of it is
/// missing. And sound that is to be PCM is converted.)
pub(crate) fn of_track(project: &Project, track: &AudioTrack) -> Option<Ac3Form> {
    let form = form_of(project, track)?;
    let is_taken_there = track.is_whole()
        && files(project, track).is_some_and(|files| {
            matches!(files.as_slice(), [path] if clip_stream(path, track.stream) == 0
                && container_ac3(project, path).is_some())
        });
    (!is_taken_there).then_some(form)
}

/// [`of_track`], also of what is taken out elsewhere.
fn form_of(project: &Project, track: &AudioTrack) -> Option<Ac3Form> {
    let kind = project.settings.kind;
    if wants_pcm(project, track.asset) {
        return None;
    }
    let files = files(project, track)?;
    if files.iter().all(|path| is_ac3_file(path)) {
        return None;
    }
    let mut forms = files.iter().map(|path| disc_ac3(path, track.stream, kind));
    let first = forms.next()??;
    forms.all(|form| form == Some(first)).then_some(first)
}

/// Whether `path` is named as an AC-3 file.
fn is_ac3_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("ac3"))
}

/// Whether the own sound of the video `asset` goes on the disc so, as an audio track. Beside a picture that is converted for a
/// DVD or an SD Blu-ray, also that of a stream whose sound comes along with a picture that is not.
pub(crate) fn plays_its_ac3(project: &Project, asset: AssetId) -> bool {
    let track = AudioTrack::of(asset);
    let is_converted = || {
        let path = project.assets.get(&asset).map(|asset| asset.media_file());
        crate::BdVideoFormat::of(project).is_none()
            && path.is_some_and(|path| !passes_through(project, &path))
    };
    match of_track(project, &track) {
        Some(_) => true,
        None => form_of(project, &track).is_some() && is_converted(),
    }
}

/// `track` for the multiplexer, its frames taken out into `cache_dir`; `None` when it has to be converted.
///
/// # Errors
///
/// When a file cannot be read or written.
pub(crate) fn prepared(
    project: &Project,
    track: &AudioTrack,
    cache_dir: &Path,
) -> Result<Option<PreparedAudio>, DvdError> {
    if of_track(project, track).is_none() {
        return Ok(None);
    }
    let Some(files) = files(project, track) else {
        return Ok(None);
    };
    // (That the sound changes on the way may show only now.)
    let converted = std::cell::Cell::new(false);
    let write = |clips: &[SoundClip<'_>], out: &Path| {
        disccraft_transcode::write_ac3(clips, out).map_err(|err| {
            converted.set(matches!(
                err,
                TranscodeError::Unsupported(_) | TranscodeError::Decode(_)
            ));
            DvdError::Unsupported(format!("Dolby Digital sound: {err}"))
        })
    };
    let names = ("ac3 3", "ac3in", "ac3");
    match taken_out(project, track, &files, cache_dir, (names, &write)) {
        Ok((path, delay)) => Ok(Some(PreparedAudio::DelayedAc3 { path, delay })),
        Err(_) if converted.get() => Ok(None),
        Err(error) => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use super::{of_track, plays_its_ac3};
    use disccraft_project::{AudioClip, AudioTrack, DiscKind, Project, TranscodeAudio};
    use std::error::Error;
    use std::path::Path;
    use std::process::Command;

    fn ffmpeg(tool: &Path, dir: &Path, args: &str) -> Result<(), Box<dyn Error>> {
        let done = Command::new(tool)
            .args(["-v", "error", "-nostdin", "-y"])
            .args(args.split(' '))
            .current_dir(dir)
            .status()?;
        done.success().then_some(()).ok_or_else(|| args.into())
    }

    /// M6.1110: of a recording (a transport or a program stream) with its sound in two languages, the second one goes on the
    /// disc as it is, and so does the first one moved or cut short; all of the first one is taken out as before.
    #[test]
    fn a_recording_s_languages_go_as_they_are() -> Result<(), Box<dyn Error>> {
        let Some(tool) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return Ok(());
        };
        let dir = disccraft_test_support::TempDir::new("ac3-recording")?;
        for name in ["a.ts", "a.mpg"] {
            ffmpeg(
                &tool,
                dir.path(),
                &format!(
                    "-f lavfi -i testsrc2=s=720x480:r=30000/1001:d=3 -f lavfi -i sine=r=48000:d=3 -map 0 -map 1 -map 1 \
                     -c:v mpeg2video -c:a ac3 -ac:a:0 2 -b:a:0 224k -ac:a:1 6 -b:a:1 384k {} {name}",
                    if name == "a.mpg" {
                        "-f vob"
                    } else {
                        "-f mpegts"
                    }
                ),
            )?;
            let mut project = Project::default();
            let film = project.add_asset(&dir.path().join(name))?;
            let _ = project.add_timeline(film, None)?;
            for kind in [DiscKind::Dvd, DiscKind::BluRay] {
                project.settings.kind = kind;
                let kbps = |track: &AudioTrack| of_track(&project, track).map(|form| form.kbps);
                let first = AudioTrack::of(film);
                let second = AudioTrack {
                    stream: 1,
                    ..first.clone()
                };
                let moved = AudioTrack {
                    start: 15,
                    ..first.clone()
                };
                let short = AudioTrack {
                    trim_end: Some(45),
                    ..first.clone()
                };
                let found = [&first, &second, &moved, &short].map(kbps);
                let expected = [None, Some(384), Some(224), Some(224)];
                assert_eq!(found, expected, "{name} {kind:?}");
                let path = dir.path().join(name);
                assert!(crate::prepare::container_ac3(&project, &path).is_some());
            }
        }
        Ok(())
    }

    /// M6.1107: of a film with its sound in several languages, each track whose Dolby Digital the disc carries goes on it as
    /// it is, at its own rate; the others, and what is to be PCM, are converted.
    #[test]
    fn each_language_that_fits_goes_as_it_is() -> Result<(), Box<dyn Error>> {
        let Some(tool) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return Ok(());
        };
        let dir = disccraft_test_support::TempDir::new("ac3-languages")?;
        ffmpeg(
            &tool,
            dir.path(),
            "-f lavfi -i testsrc2=s=320x240:r=25:d=2 -f lavfi -i sine=r=48000:d=2 -f lavfi -i sine=r=44100:d=2 \
             -map 0 -map 1 -map 1 -map 1 -map 2 -c:v mpeg2video -c:a ac3 -c:a:2 eac3 \
             -ac:a:0 2 -b:a:0 224k -ac:a:1 6 -b:a:1 640k -b:a:2 192k -b:a:3 192k film.mkv",
        )?;
        ffmpeg(
            &tool,
            dir.path(),
            "-i film.mkv -map 0:v -map 0:a:0 -c copy other.mp4",
        )?;
        ffmpeg(
            &tool,
            dir.path(),
            "-i film.mkv -map 0:a:0 -c copy sound.ac3",
        )?;
        ffmpeg(
            &tool,
            dir.path(),
            "-i film.mkv -map 0:a:0 -c copy sound.mka",
        )?;
        let mut project = Project::default();
        let mut add = |name: &str| project.add_asset(&dir.path().join(name));
        let (film, other) = (add("film.mkv")?, add("other.mp4")?);
        let (sound, inside) = (add("sound.ac3")?, add("sound.mka")?);
        let timeline = project.add_timeline(film, None)?;
        let kbps = |project: &Project, track: &AudioTrack| {
            let form = of_track(project, track);
            form.map(|form| (form.kbps, form.acmod))
        };
        let stream = |stream: u32| AudioTrack {
            stream,
            ..AudioTrack::of(film)
        };
        for kind in [DiscKind::Dvd, DiscKind::BluRay] {
            project.settings.kind = kind;
            let most = (kind == DiscKind::BluRay).then_some((640, 7));
            let found = [0, 1, 2, 3].map(|number| kbps(&project, &stream(number)));
            assert_eq!(found, [Some((224, 2)), most, None, None], "{kind:?}");
            assert!(plays_its_ac3(&project, film), "{kind:?}");
            // What it takes of the disc.
            let rate = crate::prepare::track_sound(&project, &stream(0), 2.0)?;
            assert_eq!((rate.playing, rate.average), (224_000, 224_000), "{kind:?}");
            // Joined with the same sound of another file, an AC-3 file among them; not with other sound.
            let joined = |asset, stream| AudioTrack {
                more: vec![AudioClip {
                    asset,
                    start: 90,
                    trim_start: 10,
                    trim_end: None,
                }],
                stream,
                ..AudioTrack::of(film)
            };
            assert_eq!(kbps(&project, &joined(other, 0)), Some((224, 2)));
            assert_eq!(kbps(&project, &joined(sound, 0)), Some((224, 2)));
            assert_eq!(kbps(&project, &joined(other, 1)), None, "{kind:?}");
            // (An AC-3 file goes on the disc itself.)
            assert_eq!(kbps(&project, &AudioTrack::of(sound)), None);
            let status = crate::transcode_status(&project, None);
            let unneeded = Some(&crate::TranscodeStatus::Unneeded);
            assert_eq!(status.get(&inside), unneeded, "{kind:?}");
        }
        project.settings.kind = DiscKind::Dvd;
        assert!(project.timelines.contains_key(&timeline));
        for asset in project.assets.values_mut() {
            asset.transcode_audio = TranscodeAudio::Pcm;
        }
        assert_eq!(kbps(&project, &stream(0)), None);
        Ok(())
    }
}
