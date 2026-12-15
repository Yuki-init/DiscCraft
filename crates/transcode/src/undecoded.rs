//! Sound DiscCraft has no decoder for (M6.962): DTS, Dolby TrueHD and MLP (craft-audio decodes none of them). A DTS file
//! goes on a disc as it is, as a whole track of a timeline; wherever else it was chosen (a menu's or a slideshow's
//! sound, the sound of a video), the build stopped at it, at the very end. Here is which sound it is, so that it is said
//! when it is chosen and by Project Check.
//!
//! Whether a file's sound decodes is tried, not guessed from its name. What cannot be decoded is named by its first
//! bytes: the sync words of DTS (ETSI TS 102 114: the core's, in its four forms, and an extension substream's) and of
//! Dolby TrueHD and MLP (Dolby, "Dolby TrueHD (MLP) high-level bitstream description": `format_sync` behind the first
//! four bytes of an access unit).
//!
//! M6.1040: DTS inside a video goes on the disc as it is too, its core frames taken out ([`crate::dts`]). M6.1072: and of a
//! transport stream's Dolby TrueHD, the Dolby Digital beside it is read ([`crate::true_hd_ac3`]).

use std::io::Read;
use std::path::Path;

use craft_media::isobmff;
use craft_media::mpegts::{Codec, File, Kind, StreamId};
use filmcraft_media::reader::{FileReader, SharedReader};
use filmcraft_media::{MediaError, MediaSource};
use std::sync::Arc;

use crate::TICKS_PER_SECOND;
use crate::dts::DtsSound;
use crate::source::Source;
use crate::true_hd_ac3::{self, Ac3Sound};
use crate::{ps_streams, ts_streams};

const DTS: &str = "DTS";
const TRUE_HD: &str = "Dolby TrueHD";
const MLP: &str = "MLP";
/// What the media reader calls a sound it does not know.
const UNNAMED: &str = "unknown";
/// How much of a file is looked at for what it is.
const HEAD: u64 = 4096;
/// How many samples are decoded to see whether a sound decodes.
const TRIED: usize = 2_048;
/// How many PES packets of a stream are looked at for what it is (a Blu-ray's Dolby TrueHD has Dolby Digital between).
const TRIED_PES: usize = 8;
/// Where it is remembered which sounds of a file do not decode. ("undecoded sound" was told before M6.1040, without the DTS
/// of a transport stream, and "undecoded sound 2" before M6.1072, without the Dolby Digital beside its Dolby TrueHD.)
const FACT: &str = "undecoded sound 3";
/// What is between their names there (names have no such character).
const BETWEEN: char = '|';

/// What the sound that starts with `bytes` is, when it is one DiscCraft has no decoder for.
fn kind_of(bytes: &[u8]) -> Option<&'static str> {
    const DTS_SYNCS: [[u8; 4]; 5] = [
        // 16 bits a word, 14 bits a word, each with either byte first; then an extension substream alone.
        [0x7F, 0xFE, 0x80, 0x01],
        [0xFE, 0x7F, 0x01, 0x80],
        [0x1F, 0xFF, 0xE8, 0x00],
        [0xFF, 0x1F, 0x00, 0xE8],
        [0x64, 0x58, 0x20, 0x25],
    ];
    match bytes.get(4..8) {
        Some([0xF8, 0x72, 0x6F, 0xBA]) => return Some(TRUE_HD),
        Some([0xF8, 0x72, 0x6F, 0xBB]) => return Some(MLP),
        _ => {}
    }
    // (A DTS-HD file has a header of its own in front.)
    (DTS_SYNCS.iter().any(|sync| bytes.starts_with(sync)) || bytes.starts_with(b"DTSHDHDR"))
        .then_some(DTS)
}

/// Whether the file at `path` is named as one of DTS: `.dts`, and (M6.1073) the `.dtshd` and `.dtsma` of DTS-HD, whose core
/// is taken.
#[must_use]
pub fn is_dts_file(path: &Path) -> bool {
    let is_one = |extension: &std::ffi::OsStr| {
        let names = ["dts", "dtshd", "dtsma"];
        names
            .iter()
            .any(|name| extension.eq_ignore_ascii_case(name))
    };
    path.extension().is_some_and(is_one)
}

/// M6.1073: whether the file at `path` is DTS and nothing else: a file named so, or a WAV of it.
#[must_use]
pub fn is_dts_alone(path: &Path) -> bool {
    undecoded_file(path).is_some_and(is_dts_name)
}

/// The kind of sound the file at `path` holds and nothing else, when it is one DiscCraft has no decoder for: a DTS file
/// (also in a WAV, M6.1073: that says it is PCM too), a Dolby TrueHD (`.thd`) or an MLP (`.mlp`) one.
#[must_use]
pub fn undecoded_file(path: &Path) -> Option<&'static str> {
    if is_dts_file(path) {
        return Some(DTS);
    }
    let mut head = Vec::new();
    let _ = std::fs::File::open(path)
        .ok()?
        .take(HEAD)
        .read_to_end(&mut head)
        .ok()?;
    if let Some(kind) = kind_of(&head) {
        return Some(kind);
    }
    if !matches!(head.get(..4), Some(b"RIFF" | b"RF64" | b"BW64")) {
        return None;
    }
    if crate::coded_words::in_wave(path).is_some_and(|coded| coded.is_dts()) {
        return Some(DTS);
    }
    let reader: SharedReader = Arc::new(FileReader::open(path).ok()?);
    let wave = crate::sound_containers::wave(&reader, &head)?;
    // (DTS's tag is 0x2001.)
    (wave.format.get(..2) == Some(&[0x01, 0x20])).then_some(DTS)
}

/// What sound the file at `path` has in its stream `stream` (from 0), when DiscCraft has no decoder for it: `DTS`,
/// `Dolby TrueHD`, `MLP`, or what the file calls it. `None` when it decodes, and for a file that cannot be read at all. (A
/// file with fewer streams plays its first.)
#[must_use]
pub fn undecoded_sound(path: &Path, stream: usize) -> Option<String> {
    if let Some(kind) = undecoded_file(path) {
        return Some(kind.to_owned());
    }
    let streams = undecoded_streams(path);
    let stream = if stream < streams.len() { stream } else { 0 };
    streams.get(stream).cloned().flatten()
}

/// Whether sound of this `kind`, as it is named here, is DTS (M6.1040).
pub(crate) fn is_dts_name(kind: &str) -> bool {
    kind == DTS
}

/// Whether the sound that starts with `bytes` is DTS.
pub(crate) fn is_dts(bytes: &[u8]) -> bool {
    kind_of(bytes) == Some(DTS)
}

/// M6.1152: whether the file at `path` has sound and none of it can be had: nothing of it decodes, nor is any DTS that a
/// disc carries as it is. Such a video (a telephone's old `.3gp`, whose sound is AMR) is one without sound.
#[must_use]
pub fn nothing_decodes(path: &Path) -> bool {
    none_of(path, &undecoded_streams(path))
}

/// [`nothing_decodes`], as far as it is known without a look into the file.
pub(crate) fn is_known_mute(path: &Path) -> bool {
    remembered(path, &listed_sound(path)).is_some_and(|streams| none_of(path, &streams))
}

/// Whether none of the sound `streams` of the file at `path` can be had, and there are some.
fn none_of(path: &Path, streams: &[Option<String>]) -> bool {
    let is_had = |stream: usize| {
        crate::dts_sound(path, stream).is_some_and(|sound| sound.problem().is_none())
    };
    let mut streams = streams.iter().enumerate().peekable();
    streams.peek().is_some() && streams.all(|(stream, kind)| kind.is_some() && !is_had(stream))
}

/// [`undecoded_sound`] of every sound stream the media reader lists of a file. The answer is remembered.
#[must_use]
pub fn undecoded_streams(path: &Path) -> Vec<Option<String>> {
    // A raw Dolby Digital file decodes, and a Craft document is rendered to sound that does.
    let is_known = path.extension().is_some_and(|extension| {
        ["ac3", "eac3", "ec3", "scraft", "ecproj"]
            .iter()
            .any(|known| extension.eq_ignore_ascii_case(known))
    });
    if is_known {
        return Vec::new();
    }
    let own = listed_sound(path);
    if let Some(told) = remembered(path, &own) {
        return told;
    }
    let Ok(source) = Source::open(path).or_else(|_| Source::open_audio_or_extracted(path)) else {
        return Vec::new();
    };
    let media = source.media();
    // (The Dolby Digital beside Dolby TrueHD is known to decode by its check words; to try it, all of the file is read.)
    let read = source.audio_streams().saturating_sub(own.len());
    let is_checked = |stream: usize| {
        let own = stream.checked_sub(read).and_then(|stream| own.get(stream));
        matches!(own, Some((_, Carried::Ac3(_))))
    };
    let mut may_be_remembered = true;
    let found: Vec<Option<String>> = (0..source.audio_streams())
        .map(|stream| match decodes(path, &*media, stream) {
            _ if is_checked(stream) => None,
            Ok(decodes) => (!decodes).then(|| name_of(path, &*media, stream)),
            // A file that cannot be read now (a network folder) is asked again.
            Err(_) => {
                may_be_remembered = false;
                None
            }
        })
        .collect();
    if may_be_remembered {
        let names: Vec<&str> = found
            .iter()
            .map(|name| name.as_deref().unwrap_or_default())
            .collect();
        crate::media_cache::remember(FACT, path, &names.join(&BETWEEN.to_string()));
    }
    found
}

/// What [`undecoded_streams`] remembers of the file at `path`, of which DiscCraft lists the sounds `own` itself.
fn remembered(path: &Path, own: &[(StreamId, Carried)]) -> Option<Vec<Option<String>>> {
    // (M6.1111: one that had no name is looked at again. M6.1113: so is a program stream whose DTS was not listed.)
    let is_known = |told: &String| {
        let names: Vec<&str> = told.split(BETWEEN).collect();
        let last = names.len().checked_sub(own.len());
        let behind = last.and_then(|last| names.get(last..)).unwrap_or_default();
        let dts = own.iter().zip(behind);
        let mut dts = dts.filter(|((_, sound), _)| sound.dts().is_some());
        !names.contains(&UNNAMED) && last.is_some() && dts.all(|(_, name)| *name == DTS)
    };
    let told = crate::media_cache::fact(FACT, path).filter(is_known)?;
    let names = told.split(BETWEEN);
    let names = names.map(|name| (!name.is_empty()).then(|| name.to_owned()));
    Some(names.collect())
}

/// Whether any of `stream`'s sound decodes: at its start, or (damage there) further in. M6.1040: silence says nothing when
/// there is sound further in that does not decode: it is what is heard before sound that starts after the picture.
fn decodes(path: &Path, media: &dyn MediaSource, stream: usize) -> Result<bool, MediaError> {
    let info = media.info();
    let Some(rate) = info.audio_streams.get(stream).map(|info| info.sample_rate) else {
        return Ok(false);
    };
    let length =
        i128::from(info.duration.0.max(0)) * i128::from(rate) / i128::from(TICKS_PER_SECOND);
    let length = i64::try_from(length).unwrap_or(0);
    let (mut silent, mut failed) = (false, false);
    for start in [0, length / 4, length / 2] {
        let read = if stream == 0 {
            media.audio(start, TRIED, rate)
        } else {
            media.audio_stream(stream, start, TRIED, rate)
        };
        match read {
            Ok(sound) if sound.peaks().iter().any(|peak| *peak > 0.0) => {
                return Ok(true);
            }
            Ok(_) => silent = true,
            Err(MediaError::Io(error)) => return Err(MediaError::Io(error)),
            Err(_) => failed = true,
        }
    }
    // (Damage further in says nothing either, unless it is what does not decode.)
    let undecoded = || [DTS, TRUE_HD, MLP].contains(&&*name_of(path, media, stream));
    Ok(silent && !(failed && undecoded()))
}

/// What to call the sound of `stream`, which does not decode.
fn name_of(path: &Path, media: &dyn MediaSource, stream: usize) -> String {
    let in_mp4 = in_mp4(path, stream);
    if let Some((Some(kind), _)) = in_mp4 {
        return kind.to_owned();
    }
    let codec = media
        .info()
        .audio_streams
        .get(stream)
        .map_or("", |stream| &*stream.codec);
    if let Some((_, format)) = in_mp4
        && codec == UNNAMED
    {
        return name_of_format(format);
    }
    let name = codec.to_ascii_lowercase();
    if name.contains("dts") {
        DTS.to_owned()
    } else if name.contains("truehd") || name.contains("mlpa") {
        TRUE_HD.to_owned()
    } else if name.contains("mlp") {
        MLP.to_owned()
    } else {
        codec.replace(['|', '\t', '\n', '\r'], " ")
    }
}

/// M6.1111: what to call a sound of an MP4 or QuickTime file that the media reader does not know, by the four characters of
/// its sample entry (the MP4 Registration Authority's list of codecs, and QuickTime's own).
fn name_of_format(format: [u8; 4]) -> String {
    let name = match &format {
        // The telephones' (3GPP TS 26.244, 3GPP2 C.S0050).
        b"samr" => "AMR",
        b"sawb" => "AMR-WB",
        b"sawp" => "AMR-WB+",
        b"sqcp" | b"Qclp" => "QCELP",
        b"sevc" => "EVRC",
        b"apac" => "Apple Positional Audio (APAC)",
        b"QDM2" | b"QDMC" => "QDesign Music",
        b"MAC3" | b"MAC6" => "MACE",
        _ => {
            let code: String = format
                .iter()
                .map(|byte| char::from(*byte))
                .filter(|sign| sign.is_ascii_graphic() && *sign != '|')
                .collect();
            return if code.is_empty() {
                UNNAMED.to_owned()
            } else {
                code
            };
        }
    };
    name.to_owned()
}

/// The kind of the sound `stream` of an MP4 or QuickTime file by its first sample: DTS there is often described as AAC
/// (an `mp4a` entry whose object type says otherwise). And the four characters it is described by.
fn in_mp4(path: &Path, stream: usize) -> Option<(Option<&'static str>, [u8; 4])> {
    let source = craft_audio::ReadSeekSource::new(std::fs::File::open(path).ok()?).ok()?;
    let file = isobmff::open(&source).ok()?;
    let (track, found) = file
        .tracks
        .iter()
        .enumerate()
        .filter(|(_, track)| track.kind == isobmff::TrackKind::Audio)
        .nth(stream)?;
    let format = found.entries.first()?.format.0;
    let first = file.read_sample(&source, track, 0).ok();
    Some((first.and_then(|first| kind_of(&first)), format))
}

/// What sound the transport or (M6.1113) program stream at `path` has that is not even listed, so that its video plays
/// without it: Dolby TrueHD without Dolby Digital beside it, or DTS no disc carries; and (M6.1074) what the FLV file there
/// has that is neither AAC nor MP3. `None` for any other file.
#[must_use]
pub fn unlisted_sound(path: &Path) -> Option<&'static str> {
    if let Some(sound) = crate::flv::unread_sound(path) {
        return Some(sound);
    }
    let unlisted = private_sound(path)
        .into_iter()
        .find(|sound| !sound.is_listed());
    unlisted.map(|sound| sound.kind)
}

/// M6.1115: [`unlisted_sound`] of the file at `path` when that is all it has: no disc can be made of it. `None` for any
/// other file.
#[must_use]
pub fn undecoded_alone(path: &Path) -> Option<&'static str> {
    let kind = unlisted_sound(path)?;
    (crate::holds_sound_alone(path) && crate::audio_stream_count(path) == 0).then_some(kind)
}

/// What DiscCraft uses of a sound stream that the media reader does not list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Carried {
    /// The core frames of DTS ([`crate::dts`]).
    Dts(DtsSound),
    /// M6.1072: the Dolby Digital beside Dolby TrueHD ([`crate::true_hd_ac3`]).
    Ac3(Ac3Sound),
}

impl Carried {
    /// Its DTS.
    pub(crate) fn dts(self) -> Option<DtsSound> {
        match self {
            Self::Dts(sound) => Some(sound),
            Self::Ac3(_) => None,
        }
    }

    /// As a remembered fact.
    fn told(self) -> String {
        match self {
            Self::Dts(sound) => format!("dts {}", sound.told()),
            Self::Ac3(sound) => format!("ac3 {}", sound.told()),
        }
    }

    /// [`told`](Self::told) read back.
    fn heard(told: &str) -> Option<Self> {
        match told.split_once(' ')? {
            ("dts", sound) => DtsSound::heard(sound).map(Self::Dts),
            ("ac3", sound) => Ac3Sound::heard(sound).map(Self::Ac3),
            _ => None,
        }
    }
}

/// A sound stream of a transport stream that the media reader does not list ([`crate::ts_sound_pids`]), or (M6.1113) of a
/// program stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PrivateSound {
    /// Which packets it is in.
    id: StreamId,
    /// What it is: DTS, Dolby TrueHD or MLP.
    kind: &'static str,
    /// What can be used of it.
    carried: Option<Carried>,
}

impl PrivateSound {
    /// What can be used of it, when a disc takes that: it is listed then (M6.1040).
    fn listed(&self) -> Option<Carried> {
        self.carried.filter(|carried| match carried {
            Carried::Dts(sound) => sound.problem().is_none(),
            Carried::Ac3(_) => true,
        })
    }

    fn is_listed(&self) -> bool {
        self.listed().is_some()
    }

    /// As a remembered fact.
    fn told(&self) -> String {
        let carried = self.carried.map(Carried::told).unwrap_or_default();
        let id = match self.id {
            StreamId::Pid(pid) => pid.to_string(),
            StreamId::Ps { sub_id, .. } => format!("{SUB_STREAM}{}", sub_id.unwrap_or_default()),
        };
        format!("{id}:{}:{carried}", self.kind)
    }

    /// [`told`](Self::told) read back.
    fn heard(told: &str) -> Option<Self> {
        let mut parts = told.split(':');
        let id = parts.next()?;
        let id = match id.strip_prefix(SUB_STREAM) {
            Some(number) => sub_stream(number.parse().ok()?),
            None => StreamId::Pid(id.parse().ok()?),
        };
        let name = parts.next()?;
        let kind = [DTS, TRUE_HD, MLP].into_iter().find(|kind| *kind == name)?;
        let carried = parts.next().and_then(Carried::heard);
        Some(Self { id, kind, carried })
    }
}

/// What the packets of a program stream's private sound are called in a remembered fact, before their number.
const SUB_STREAM: char = 'p';

/// The sound `number` of a program stream's private stream 1.
const fn sub_stream(number: u8) -> StreamId {
    StreamId::Ps {
        stream_id: ps_streams::PRIVATE,
        sub_id: Some(number),
    }
}

/// The sound streams of the transport or program stream at `path` that the media reader does not list and DiscCraft does,
/// behind those it lists ([`crate::listed`]): which packets they are in, and what they are. None for any other file.
pub(crate) fn listed_sound(path: &Path) -> Vec<(StreamId, Carried)> {
    private_sound(path)
        .iter()
        .filter_map(|sound| Some((sound.id, sound.listed()?)))
        .collect()
}

/// M6.1113: the sound streams of the transport or program stream at `path` in the order DiscCraft numbers them, as their
/// numbers in its index `file` (`None`: it is not in there): those the media reader lists, then those of [`listed_sound`].
pub(crate) fn in_order(path: &Path, file: &File) -> Vec<Option<usize>> {
    let sounds = |is_one: fn(&Codec) -> bool| {
        let streams = file.streams.iter().enumerate();
        let sounds =
            streams.filter(move |(_, one)| one.kind() == Kind::Audio && is_one(&one.codec));
        sounds.map(|(number, _)| number)
    };
    let mut order: Vec<Option<usize>> =
        sounds(|codec| !matches!(codec, Codec::Dts | Codec::TrueHd))
            .map(Some)
            .collect();
    let own = listed_sound(path).into_iter();
    order.extend(own.map(|(id, _)| file.streams.iter().position(|one| one.id == id)));
    if order.is_empty() {
        // (DTS alone, which no disc carries: the media reader lists it.)
        order.extend(sounds(|_| true).map(Some));
    }
    order
}

/// Whether the transport stream at `path` has any of that sound, whatever it says it is (M6.1115).
pub(crate) fn has_private_sound(path: &Path) -> bool {
    !private_sound(path).is_empty()
}

/// The sound streams of the transport stream at `path` that the media reader does not list, in its programme's order, and
/// (M6.1113) the DTS of a program stream, which it does not list beside other sound. None for any other file. Only the file's
/// head is read (a Blu-ray's clips have many gigabytes); the answer is remembered.
fn private_sound(path: &Path) -> Vec<PrivateSound> {
    // ("private sound" was told before M6.1072, without the Dolby Digital beside Dolby TrueHD.)
    const FACT: &str = "private sound 2";
    const BETWEEN: char = '|';
    let read = |length: u64| crate::programmes::head_of(path, length);
    let is_one = |head: Vec<u8>| {
        ts_streams::packet_layout(&head).is_some() || ps_streams::is_program_stream(&head)
    };
    if !read(HEAD).is_some_and(is_one) {
        return Vec::new();
    }
    if let Some(told) = crate::media_cache::fact(FACT, path) {
        return told
            .split(BETWEEN)
            .filter_map(PrivateSound::heard)
            .collect();
    }
    let Some(head) = read(ts_streams::HEAD_BYTES) else {
        return Vec::new();
    };
    let found = private(&head);
    let told: Vec<String> = found.iter().map(PrivateSound::told).collect();
    crate::media_cache::remember(FACT, path, &told.join(&BETWEEN.to_string()));
    found
}

/// [`private_sound`] of the bytes of a file's head.
fn private(head: &[u8]) -> Vec<PrivateSound> {
    if ps_streams::is_program_stream(head) {
        return dts_of_a_dvd(head);
    }
    let Some((layout, streams)) = ts_streams::programme(head) else {
        return Vec::new();
    };
    // Private data as DVB has it, and a Blu-ray's DTS, Dolby TrueHD and DTS-HD (its secondary sound too): what a stream
    // of such a type is, its own first bytes say.
    let private = streams
        .into_iter()
        .filter(|(kind, _)| matches!(kind, 0x06 | 0x82 | 0x83 | 0x85 | 0x86 | 0x8A | 0xA2));
    let sound = |(stream_type, pid): (u8, u16)| {
        let found = ts_streams::packets(head, layout)
            .filter(|packet| packet.get(1).is_some_and(|flags| flags & 0x40 != 0))
            .filter_map(ts_streams::payload)
            .filter(|(of, _)| *of == pid)
            .take(TRIED_PES)
            .find_map(|(_, pes)| {
                let payload = ts_streams::pes_payload(pes)?;
                Some((kind_of(payload)?, DtsSound::of(payload).map(Carried::Dts)))
            });
        let may_be_true_hd = found.map_or(stream_type == 0x83, |(kind, _)| kind == TRUE_HD);
        let beside = may_be_true_hd
            .then(|| true_hd_ac3::in_head(head, layout, pid))
            .flatten()
            .map(|sound| (TRUE_HD, Some(Carried::Ac3(sound))));
        let (kind, carried) = beside.or(found)?;
        Some(PrivateSound {
            id: StreamId::Pid(pid),
            kind,
            carried,
        })
    };
    private.filter_map(sound).collect()
}

/// M6.1113: the DTS of the program stream that starts with `head`: a DVD has it in the sub-streams 0x88 to 0x8F of private
/// stream 1.
fn dts_of_a_dvd(head: &[u8]) -> Vec<PrivateSound> {
    let mut found = std::collections::BTreeMap::<u8, DtsSound>::new();
    let sounds = ps_streams::packets(head)
        .filter(|(id, _)| *id == ps_streams::PRIVATE)
        .filter_map(|(_, packet)| ps_streams::private_sound(packet))
        .filter(|(number, _)| matches!(number, 0x88..=0x8F));
    for (number, sound) in sounds {
        if !found.contains_key(&number)
            && let Some(sound) = DtsSound::of(sound)
        {
            let _ = found.insert(number, sound);
        }
    }
    let sounds = found.into_iter().map(|(number, sound)| PrivateSound {
        id: sub_stream(number),
        kind: DTS,
        carried: Some(Carried::Dts(sound)),
    });
    sounds.collect()
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::process::Command;

    #[test]
    fn sound_is_known_by_its_sync_word() {
        for (bytes, kind) in [
            (&[0x7F, 0xFE, 0x80, 0x01, 0xFC][..], Some(DTS)),
            (&[0xFF, 0x1F, 0x00, 0xE8, 0xF1], Some(DTS)),
            (b"DTSHDHDR\0\0", Some(DTS)),
            (&[0xC1, 0x08, 0, 0, 0xF8, 0x72, 0x6F, 0xBA], Some(TRUE_HD)),
            (&[0xC1, 0x08, 0, 0, 0xF8, 0x72, 0x6F, 0xBB], Some(MLP)),
            (&[0x0B, 0x77, 0, 0, 0x1E, 0x40], None),
            (b"RIFF\0\0\0\0WAVEfmt ", None),
            (&[], None),
        ] {
            assert_eq!(kind_of(bytes), kind, "{bytes:X?}");
        }
    }

    /// M6.962: what the streams of a file are that DiscCraft cannot decode, in the files ffmpeg makes of them; the ones
    /// beside them decode.
    #[test]
    fn undecoded_streams_are_named() {
        let Some(ffmpeg) = disccraft_test_support::ffmpeg() else {
            eprintln!("skipped: no ffmpeg");
            return;
        };
        let dir = disccraft_test_support::TempDir::new("undecoded").unwrap();
        // A file, the coding of its sounds, and what is said of each; what a transport stream does not even list.
        type Case<'a> = (
            &'a str,
            &'a [&'a str],
            &'a [Option<&'a str>],
            Option<&'a str>,
        );
        let cases: &[Case<'_>] = &[
            ("a.mkv", &["dca", "ac3"], &[Some(DTS), None], None),
            ("b.mkv", &["aac", "truehd"], &[None, Some(TRUE_HD)], None),
            ("c.mp4", &["dca"], &[Some(DTS)], None),
            ("d.vob", &["dca"], &[Some(DTS)], None),
            ("e.ts", &["dca"], &[Some(DTS)], None),
            ("f.ts", &["ac3"], &[None], None),
            ("g.mka", &["truehd"], &[Some(TRUE_HD)], None),
            ("h.dts", &["dca"], &[Some(DTS)], None),
            ("i.wav", &["dca"], &[Some(DTS)], None),
            ("j.thd", &["truehd"], &[Some(TRUE_HD)], None),
            ("k.mlp", &["mlp"], &[Some(MLP)], None),
            ("l.wav", &["pcm_s16le"], &[None], None),
            // M6.1111: an old telephone's, which was "unknown sound".
            ("m.3gp", &["libopencore_amrnb"], &[Some("AMR")], None),
        ];
        for &(name, codecs, expected, unlisted) in cases {
            let file = dir.join(name);
            let mut command = Command::new(&ffmpeg);
            command.args(["-v", "error", "-nostdin", "-y"]);
            let is_of_telephone = name.ends_with(".3gp");
            let has_video = matches!(
                name.rsplit('.').next(),
                Some("mkv" | "mp4" | "vob" | "ts" | "3gp")
            );
            command.args(["-f", "lavfi", "-i", "sine=440:r=48000:d=1"]);
            if has_video {
                command.args(["-f", "lavfi", "-i", "testsrc2=s=320x240:r=25:d=1"]);
                let codec = if is_of_telephone {
                    "libx264"
                } else {
                    "mpeg2video"
                };
                command.args(["-map", "1:v", "-c:v", codec]);
            }
            for (index, codec) in codecs.iter().enumerate() {
                command.args(["-map", "0:a", &format!("-c:a:{index}"), codec]);
            }
            if is_of_telephone {
                command.args(["-ar", "8000", "-ac", "1"]);
            } else {
                command.args(["-ac", "2"]);
            }
            let made = command.args(["-strict", "-2"]).arg(&file).status().unwrap();
            if is_of_telephone && !made.success() {
                eprintln!("skipped {name}: an ffmpeg without its encoder");
                continue;
            }
            assert!(made.success(), "{name}");
            let found: Vec<Option<String>> = (0..codecs.len())
                .map(|stream| undecoded_sound(&file, stream))
                .collect();
            let found: Vec<Option<&str>> = found.iter().map(Option::as_deref).collect();
            assert_eq!(found.get(..expected.len()), Some(expected), "{name}");
            assert_eq!(unlisted_sound(&file), unlisted, "{name}");
            // M6.1152: a video is silent when none of its sound can be had (the DTS of `c`, `d` and `e` goes as it is).
            let is_mute = name == "m.3gp";
            if has_video {
                assert_eq!(nothing_decodes(&file), is_mute, "{name}");
                let probe = crate::probe_video(&file).unwrap();
                assert_eq!(probe.has_audio, !is_mute, "{name}");
            }
        }
    }

    /// M6.1111: a sound the media reader has no name for is called by the characters the file describes it with.
    #[test]
    fn a_sound_without_a_name_is_called_by_its_code() {
        for (format, name) in [
            (b"samr", "AMR"),
            (b"sawb", "AMR-WB"),
            (b"apac", "Apple Positional Audio (APAC)"),
            (b"Opus", "Opus"),
            (b"ab |", "ab"),
            (&[0, 1, 0xFF, b'\n'], "unknown"),
        ] {
            assert_eq!(name_of_format(*format), name, "{format:?}");
        }
    }

    /// Transport packets of noise say nothing, and never panic.
    #[test]
    fn hostile_heads_say_nothing() {
        let mut noise = 5u32;
        for length in 0..600usize {
            let mut head: Vec<u8> = (0..length * 3)
                .map(|_| {
                    noise = noise.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                    (noise >> 24) as u8
                })
                .collect();
            for sync in head.iter_mut().step_by(188) {
                *sync = 0x47;
            }
            let _ = (private(&head), kind_of(&head));
        }
    }
}
