//! M6.1126: the captions of Japanese television (ARIB captions) as text.
//!
//! From ARIB STD-B24 V6.4-E1, volume 1: part 2, 7.1 (the 8-unit character code: 7.1.1 the code sets and how they are
//! designated and invoked, Tables 7-1 to 7-3, 7-5 to 7-7 and 7-9 the sets, 7-14 to 7-17 the control codes, 7-18 the macros
//! there are before any is defined), 8 (what is set anew when) and part 3, 9 (the caption management data and statements
//! and their data units); how they are used comes from ARIB TR-B14 V6.7-E1, volume 3, 4 (planes of 960 x 540 and 720 x 480,
//! Tables 4-13 and 4-15; sizes; what is kept from the management data; three minutes without it). Both are free on ARIB's
//! site, in English. The characters of JIS X 0208 are `encoding_rs`' (EUC-JP has the same rows and cells); the others are
//! in [`crate::arib_symbols`]. No other implementation's source was read.
//!
//! A statement is played as a receiver does it: characters are put at places of a plane, and what is there stays until
//! the screen is cleared, so a caption can come in several statements, or one can wait and go on. What is on the screen is
//! then read as text: each line of characters a line, from top to bottom. Kana of small size right over Kanji are their
//! reading (ruby) and left out. A character that the broadcaster sent as a drawing (DRCS) has no text: a mark takes its
//! place, unless its statement says what to write instead.
//!
//! South America broadcasts with the same captions, in letters: the standard there (ABNT NBR 15606-1) is not free, but a
//! recording shows that a statement in Spanish starts with the alphanumerics for the lower codes and the letters with
//! accents of ISO/IEC 8859-1 for the upper ones. The rest is as in Japan.

use std::collections::BTreeMap;

use crate::arib_symbols::{UNKNOWN, symbol};
use crate::captions::{Screen, placed};
use crate::embedded_subtitles::MAX_CUES;

/// The most steps (codes read, characters looked at) for one track, so that no file can keep the program busy for long: a
/// day of captions takes less than a tenth of them.
const MOST_WORK: u64 = 1 << 28;
/// The most characters on the screen at once: it has room for some nine hundred small ones.
const MOST_CHARACTERS: usize = 1_000;
/// How many macros one inside the other.
const MOST_MACROS: u8 = 4;
/// A tenth of a second, 90 kHz.
const TENTH: i64 = 9_000;
/// The languages that South America broadcasts in.
const IN_LATIN: [&[u8; 3]; 2] = [b"por", b"spa"];

/// The language of number `language` (from 0) in a caption management data group, as the programme names it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Language {
    pub(crate) number: u8,
    pub(crate) code: [u8; 3],
    /// How its statements are written (Table 9-6: 7 to 10 here are the numbers of the control code for it).
    format: u16,
    /// Whether they are in the 8-unit code, not in Unicode.
    pub(crate) is_8_bit: bool,
}

impl Language {
    /// Language `number` of a stream that does not say what it is.
    pub(crate) const fn unnamed(number: u8) -> Self {
        Self {
            number,
            code: [0; 3],
            format: 7,
            is_8_bit: true,
        }
    }
}

/// A data group of captions (9.2).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Group<'a> {
    /// What the languages are, and how they are shown.
    Management {
        languages: Vec<Language>,
        units: &'a [u8],
    },
    /// What a language (counted from 0) shows.
    Statement { language: u8, units: &'a [u8] },
}

/// The data group in `data`, the payload of a caption PES packet (STD-B24 volume 3, 5.1: 0x80, 0xFF, and how much more its
/// header has); `None` for anything else, or one that did not arrive whole.
pub(crate) fn group(data: &[u8]) -> Option<Group<'_>> {
    let (&[0x80, 0xFF, length], rest) = data.split_first_chunk::<3>()? else {
        return None;
    };
    let group = rest.get(usize::from(length & 0x0F)..)?;
    let (&[id, _, _, high, low], body) = group.split_first_chunk::<5>()?;
    let size = usize::from(u16::from_be_bytes([high, low]));
    let (body, behind) = body.split_at_checked(size)?;
    let sum = behind.first_chunk::<2>()?;
    if crc(group.get(..size + 5)?) != u16::from_be_bytes(*sum) {
        return None;
    }
    // (The upper half of the numbers is sent in turn with the lower one, when the management data changes.)
    match id >> 2 & 0x1F {
        0 => management(body),
        language @ 1..=8 => {
            let (&mode, rest) = body.split_first()?;
            let rest = match mode >> 6 {
                1 | 2 => rest.get(5..)?,
                _ => rest,
            };
            Some(Group::Statement {
                language: language - 1,
                units: sized(rest)?,
            })
        }
        _ => None,
    }
}

/// CRC-16 of the polynomial x^16 + x^12 + x^5 + 1.
fn crc(data: &[u8]) -> u16 {
    data.iter().fold(0, |sum, byte| {
        (0..8).fold(sum ^ u16::from(*byte) << 8, |sum, _| {
            sum << 1 ^ if sum >> 15 == 1 { 0x1021 } else { 0 }
        })
    })
}

/// The bytes behind their number (24 bits), as many as there are.
fn sized(data: &[u8]) -> Option<&[u8]> {
    let (&[a, b, c], rest) = data.split_first_chunk::<3>()?;
    let length = usize::try_from(u32::from_be_bytes([0, a, b, c])).ok()?;
    Some(rest.get(..length).unwrap_or(rest))
}

/// Caption management data (9.3.1).
fn management(body: &[u8]) -> Option<Group<'_>> {
    let (&mode, mut rest) = body.split_first()?;
    if mode >> 6 == 2 {
        rest = rest.get(5..)?;
    }
    let (&count, mut rest) = rest.split_first()?;
    let mut languages = Vec::new();
    for _ in 0..count.min(8) {
        let (&flags, after) = rest.split_first()?;
        // (Some ways to show them have a condition with them.)
        let after = match flags & 0x0F {
            12..=14 => after.get(1..)?,
            _ => after,
        };
        let (&[a, b, c, how], after) = after.split_first_chunk::<4>()?;
        rest = after;
        languages.push(Language {
            number: flags >> 5,
            code: [a, b, c],
            // (Counted from one in this table: 8 is 960 x 540 in lines, whose control code has 7.)
            format: u16::from(how >> 4).saturating_sub(1),
            is_8_bit: how >> 2 & 3 == 0,
        });
    }
    Some(Group::Management {
        languages,
        units: sized(rest)?,
    })
}

/// What a data unit of characters is (Table 9-12).
const TEXT: u8 = 0x20;

/// The characters and control codes of the data units `units` (9.4); drawings and the like are left out.
fn texts(mut units: &[u8]) -> impl Iterator<Item = &[u8]> {
    std::iter::from_fn(move || {
        let (&[0x1F, kind], rest) = units.split_first_chunk::<2>()? else {
            return None;
        };
        let body = sized(rest)?;
        units = rest.get(3 + body.len()..).unwrap_or_default();
        Some((kind, body))
    })
    .filter(|(kind, _)| *kind == TEXT)
    .map(|(_, body)| body)
}

/// What the language `language` (from 0) shows, by the packets of a stream, each with its time (90 kHz).
pub(crate) fn screens(language: u8, packets: impl Iterator<Item = (i64, Vec<u8>)>) -> Vec<Screen> {
    let mut player = Player::default();
    let mut shown: Vec<Screen> = Vec::new();
    // Where the last statement's own ones begin.
    let mut own = 0usize;
    for (time, data) in packets {
        match group(&data) {
            Some(Group::Management { languages, units }) => {
                if let Some(found) = languages.iter().find(|found| found.number == language) {
                    player.manage(found, units);
                }
            }
            Some(Group::Statement {
                language: number,
                units,
            }) if number == language && player.is_8_bit => {
                // What the statement before was still waiting to show is not shown any more.
                let own_shown = shown.iter().skip(own);
                let before = own_shown.take_while(|screen| screen.from < time).count();
                shown.truncate(own + before);
                own = shown.len();
                player.play(units, time, &mut shown);
            }
            _ => {}
        }
        if shown.len() >= MAX_CUES || player.work > MOST_WORK {
            break;
        }
    }
    shown
}

/// A statement being played: the time reached, and what is shown so far.
struct Playing<'a> {
    time: i64,
    shown: &'a mut Vec<Screen>,
}

/// A set of characters (Table 7-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Set {
    Kanji,
    /// JIS X 0213's planes and the additional symbols, of two bytes each.
    Plane1,
    Plane2,
    Symbols,
    Alphanumeric,
    /// The upper half of ISO/IEC 8859-1.
    Accented,
    Hiragana,
    Katakana,
    /// JIS X 0201's katakana.
    HalfKatakana,
    Macros,
    /// Drawings, of one or two bytes.
    Drawings(bool),
    /// Mosaics and others that are no text.
    Other,
}

impl Set {
    /// The set of one byte (`false`) or two with the final byte `code`.
    const fn of(code: u8, is_wide: bool) -> Self {
        match (code, is_wide) {
            (0x42, true) => Self::Kanji,
            (0x39, true) => Self::Plane1,
            (0x3A, true) => Self::Plane2,
            (0x3B, true) => Self::Symbols,
            (0x36 | 0x4A, false) => Self::Alphanumeric,
            (0x30 | 0x37, false) => Self::Hiragana,
            (0x31 | 0x38, false) => Self::Katakana,
            (0x49, false) => Self::HalfKatakana,
            (_, true) => Self::Drawings(true),
            _ => Self::Other,
        }
    }

    const fn is_wide(self) -> bool {
        matches!(
            self,
            Self::Kanji | Self::Plane1 | Self::Plane2 | Self::Symbols | Self::Drawings(true)
        )
    }
}

/// How big a character is against the normal one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    Normal,
    /// Half as wide.
    Middle,
    /// Half as wide and half as high.
    Small,
    /// Twice as wide, as high, or both.
    Large {
        wide: bool,
        high: bool,
    },
}

/// How characters are laid out on the plane (dots).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Layout {
    /// The number of the control code that sets it.
    format: u16,
    plane: (i32, i32),
    /// Where lines go: the area's place and its size.
    at: (i32, i32),
    area: (i32, i32),
    glyph: (i32, i32),
    /// What is between two characters, and between two lines.
    between: (i32, i32),
    /// Whether the characters are Latin letters ([`IN_LATIN`]).
    is_latin: bool,
}

impl Layout {
    /// The one that the format `format` starts with (Tables 4-13 and 4-15 of TR-B14).
    const fn of(format: u16) -> Self {
        let (plane, between) = match format {
            5 => ((1920, 1080), (4, 24)),
            6 => ((1920, 1080), (12, 24)),
            8 => ((960, 540), (12, 24)),
            9 => ((720, 480), (4, 16)),
            10 => ((720, 480), (8, 24)),
            11 => ((1280, 720), (4, 24)),
            12 => ((1280, 720), (12, 24)),
            _ => ((960, 540), (4, 24)),
        };
        Self {
            format,
            plane,
            at: (0, 0),
            area: plane,
            glyph: (36, 36),
            between,
            is_latin: false,
        }
    }

    /// Whether lines go from top to bottom, the first one on the right.
    const fn is_vertical(&self) -> bool {
        matches!(self.format, 1 | 3 | 6 | 8 | 10 | 12)
    }

    /// How far a character of `size` takes the next one along the line, and the line the next line.
    fn step(&self, size: Size) -> (i32, i32) {
        let (width, height) = self.glyph;
        let (along, across) = if self.is_vertical() {
            (height, width)
        } else {
            (width, height)
        };
        let (along, across) = (along + self.between.0, across + self.between.1);
        let (along, across) = match size {
            Size::Normal => (along, across),
            Size::Middle => (along / 2, across),
            Size::Small => (along / 2, across / 2),
            Size::Large { wide, high } => {
                let times = |twice| if twice { 2 } else { 1 };
                (along * times(wide), across * times(high))
            }
        };
        (along.max(1), across.max(1))
    }

    /// The area's size along a line, and across the lines.
    fn room(&self) -> (i32, i32) {
        let (width, height) = self.area;
        if self.is_vertical() {
            (height, width)
        } else {
            (width, height)
        }
    }
}

/// A character on the plane: where it starts along its line and where its line is (both from the area's first corner; a
/// line's place is its foot), and how much of each it takes.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Put {
    along: i32,
    line: i32,
    step: (i32, i32),
    is_small: bool,
    /// Whether `text` is the mark for one that is not known.
    is_unknown: bool,
    text: String,
}

/// Characters that are not shown: those that say what to write for one before them, and those that are only read aloud or
/// hidden.
enum Aside {
    Instead(String),
    Hidden,
}

/// How the codes are read and where the next character goes: what a statement starts with anew.
struct State {
    /// The four sets designated, and which are invoked for the lower and the upper codes.
    sets: [Set; 4],
    lower: usize,
    upper: usize,
    /// The one for the next character alone.
    single: Option<usize>,
    size: Size,
    layout: Layout,
    /// Along the line, and the line's foot.
    at: (i32, i32),
    /// How often the next character is repeated (0: to the line's end).
    repeat: Option<u8>,
    aside: Option<Aside>,
    macros: BTreeMap<u8, Vec<u8>>,
}

impl State {
    fn new(layout: Layout) -> Self {
        Self {
            sets: if layout.is_latin {
                [
                    Set::Alphanumeric,
                    Set::Alphanumeric,
                    Set::Accented,
                    Set::Macros,
                ]
            } else {
                [Set::Kanji, Set::Alphanumeric, Set::Hiragana, Set::Macros]
            },
            lower: 0,
            upper: 2,
            single: None,
            size: Size::Normal,
            layout,
            at: (0, layout.step(Size::Normal).1),
            repeat: None,
            aside: None,
            macros: BTreeMap::new(),
        }
    }

    /// Whether letters and digits are as wide as Kanji.
    const fn is_wide(&self) -> bool {
        !self.layout.is_latin && !matches!(self.size, Size::Middle | Size::Small)
    }
}

struct Player {
    /// What the management data sets.
    layout: Layout,
    is_8_bit: bool,
    state: State,
    screen: Vec<Put>,
    work: u64,
}

impl Default for Player {
    fn default() -> Self {
        let layout = Layout::of(7);
        Self {
            layout,
            is_8_bit: true,
            state: State::new(layout),
            screen: Vec::new(),
            work: 0,
        }
    }
}

/// The bytes of a statement, one after the other.
struct Codes<'a>(&'a [u8]);

impl<'a> Codes<'a> {
    fn next(&mut self) -> Option<u8> {
        let (&byte, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(byte)
    }

    /// The numbers of a control sequence and its final byte.
    fn sequence(&mut self) -> Option<(Vec<i32>, u8)> {
        let mut numbers = vec![0i32];
        loop {
            match self.next()? {
                digit @ 0x30..=0x39 => {
                    if let Some(number) = numbers.last_mut() {
                        *number = (*number * 10 + i32::from(digit - 0x30)).min(9_999);
                    }
                }
                0x3B if numbers.len() < 8 => numbers.push(0),
                last @ 0x40..=0x7E => return Some((numbers, last)),
                0x20..=0x3F => {}
                _ => return None,
            }
        }
    }

    /// Up to the end of a macro (its body), which is passed over.
    fn body(&mut self) -> &'a [u8] {
        let all = self.0;
        let end = all.iter().position(|byte| *byte == 0x95);
        let (body, rest) = all.split_at(end.unwrap_or(all.len()));
        // (A new definition ends the one before it as well.)
        self.0 = if rest.get(1) == Some(&0x4F) {
            rest.get(2..).unwrap_or_default()
        } else {
            rest
        };
        body
    }
}

impl Player {
    /// Takes over what the management data says for the language `language`.
    fn manage(&mut self, language: &Language, units: &[u8]) {
        self.is_8_bit = language.is_8_bit;
        self.layout = Layout {
            is_latin: IN_LATIN.contains(&&language.code),
            ..Layout::of(language.format)
        };
        self.state = State::new(self.layout);
        if self.is_8_bit {
            // (It has no characters, only the layout's control codes.)
            let screen = std::mem::take(&mut self.screen);
            let mut shown = Vec::new();
            for text in texts(units) {
                let mut playing = Playing {
                    time: 0,
                    shown: &mut shown,
                };
                self.read(text, 0, &mut playing);
            }
            self.layout = self.state.layout;
            self.screen = screen;
        }
    }

    /// Plays the statement `units` from `time` on: what is on the screen from when on goes into `shown`.
    fn play(&mut self, units: &[u8], time: i64, shown: &mut Vec<Screen>) {
        let mut playing = Playing { time, shown };
        for text in texts(units) {
            self.state = State::new(self.layout);
            self.read(text, 0, &mut playing);
            self.show(&mut playing);
        }
    }

    /// What is on the screen from the time reached on, when it is not what was there.
    fn show(&mut self, playing: &mut Playing<'_>) {
        self.work = self.work.saturating_add(8 * self.screen.len() as u64 + 1);
        let (text, unknown) = read_screen(&self.screen, &self.state.layout);
        let from = playing.time;
        // (What it has shown at this very time is not seen.)
        if playing.shown.last().is_some_and(|last| last.from == from) {
            let _ = playing.shown.pop();
        }
        if playing.shown.last().map_or("", |last| &last.text) != text {
            playing.shown.push(Screen {
                from,
                text,
                unknown,
            });
        }
    }

    /// Reads characters and control codes (7.1.2 and 7.1.3), `depth` macros deep.
    fn read(&mut self, data: &[u8], depth: u8, playing: &mut Playing<'_>) {
        let mut codes = Codes(data);
        while let Some(byte) = codes.next() {
            self.work = self.work.saturating_add(1);
            if self.work > MOST_WORK {
                return;
            }
            let read = match byte {
                0x00..=0x1F => self.control(byte, &mut codes),
                0x20 => {
                    self.put(
                        if self.state.is_wide() {
                            "\u{3000}"
                        } else {
                            " "
                        }
                        .to_owned(),
                        false,
                    );
                    Some(())
                }
                0x80..=0x9F => self.attribute(byte, &mut codes, depth, playing),
                0x21..=0x7E | 0xA1..=0xFE => self.character(byte, &mut codes, depth, playing),
                _ => Some(()),
            };
            if read.is_none() {
                return;
            }
        }
    }

    /// A code of a character; `None` at the end of the data.
    fn character(
        &mut self,
        byte: u8,
        codes: &mut Codes<'_>,
        depth: u8,
        playing: &mut Playing<'_>,
    ) -> Option<()> {
        let invoked = if byte < 0x80 {
            self.state.lower
        } else {
            self.state.upper
        };
        let number = self.state.single.take().unwrap_or(invoked);
        let set = self.state.sets.get(number).copied()?;
        let first = byte & 0x7F;
        let second = if set.is_wide() {
            match codes.0.first().map(|byte| byte & 0x7F) {
                Some(second @ 0x21..=0x7E) => {
                    let _ = codes.next();
                    second
                }
                // Half of one: a control code is not its other half.
                _ => return Some(()),
            }
        } else {
            0
        };
        if set == Set::Macros {
            if depth < MOST_MACROS {
                match self.state.macros.get(&first).cloned() {
                    Some(own) => self.read(&own, depth + 1, playing),
                    None => self.default_macro(first),
                }
            }
            return Some(());
        }
        match text_of(set, first, second, self.state.is_wide()) {
            Some(text) => self.put(text, false),
            None => self.put(UNKNOWN.to_string(), true),
        }
        Some(())
    }

    /// The macros that are there before any is defined (Table 7-18): the sets designated, the first one invoked for the
    /// lower codes and the third for the upper ones.
    fn default_macro(&mut self, code: u8) {
        const DRAWN: Set = Set::Drawings(false);
        let first = match code {
            0x60 => [Set::Kanji, Set::Alphanumeric, Set::Hiragana],
            0x61 => [Set::Kanji, Set::Katakana, Set::Hiragana],
            0x62 | 0x6B..=0x6D => [Set::Kanji, DRAWN, Set::Hiragana],
            0x63 | 0x64 => [Set::Other; 3],
            0x65 => [Set::Other, DRAWN, Set::Other],
            0x66..=0x6A => [DRAWN; 3],
            0x6E => [Set::Katakana, Set::Hiragana, Set::Alphanumeric],
            0x6F => [Set::Alphanumeric, Set::Other, DRAWN],
            _ => return,
        };
        let [a, b, c] = first;
        self.state.sets = [a, b, c, Set::Macros];
        (self.state.lower, self.state.upper) = (0, 2);
    }

    /// A code of the control set C0 (Table 7-15); `None` at the end of the data.
    fn control(&mut self, byte: u8, codes: &mut Codes<'_>) -> Option<()> {
        let (along, across) = self.state.layout.step(self.state.size);
        match byte {
            // One character back, or on.
            0x08 => self.go((-along, 0)),
            0x09 => self.go((along, 0)),
            // One line down, or up.
            0x0A => self.go((0, across)),
            0x0B => self.go((0, -across)),
            // The screen is cleared, and everything is as at first.
            0x0C => {
                self.screen.clear();
                self.state = State::new(self.layout);
            }
            0x0D => {
                self.state.at.0 = 0;
                self.go((0, across));
            }
            0x0E => self.state.lower = 1,
            0x0F => self.state.lower = 0,
            0x16 => {
                let times = i32::from(codes.next()? & 0x3F);
                self.go((along * times, 0));
            }
            0x19 => self.state.single = Some(2),
            0x1D => self.state.single = Some(3),
            0x1B => self.escape(codes)?,
            0x1C => {
                let line = i32::from(codes.next()? & 0x3F);
                let character = i32::from(codes.next()? & 0x3F);
                self.state.at = (along * character, across * (line + 1));
            }
            _ => {}
        }
        Some(())
    }

    /// What follows an escape (7.1.1.2): a set is designated (Table 7-2) or invoked (Table 7-1).
    fn escape(&mut self, codes: &mut Codes<'_>) -> Option<()> {
        let is_place = |byte: u8| (0x28..=0x2B).contains(&byte);
        let first = codes.next()?;
        match first {
            0x6E => self.state.lower = 2,
            0x6F => self.state.lower = 3,
            0x7E => self.state.upper = 1,
            0x7D => self.state.upper = 2,
            0x7C => self.state.upper = 3,
            _ => {
                let is_wide = first == 0x24;
                let mut code = if is_wide { codes.next()? } else { first };
                let mut place = 0;
                if is_place(code) {
                    place = code - 0x28;
                    code = codes.next()?;
                } else if !is_wide {
                    return Some(());
                }
                let set = if code == 0x20 {
                    // Drawings, and the macros among them.
                    match codes.next()? {
                        0x70 if !is_wide => Set::Macros,
                        _ => Set::Drawings(is_wide),
                    }
                } else {
                    Set::of(code, is_wide)
                };
                if let Some(designated) = self.state.sets.get_mut(usize::from(place)) {
                    *designated = set;
                }
            }
        }
        Some(())
    }

    /// A code of the control set C1 (Table 7-16: sizes, colours, waiting, ...); `None` at the end of the data.
    fn attribute(
        &mut self,
        byte: u8,
        codes: &mut Codes<'_>,
        depth: u8,
        playing: &mut Playing<'_>,
    ) -> Option<()> {
        match byte {
            0x88 => self.state.size = Size::Small,
            0x89 => self.state.size = Size::Middle,
            0x8A => self.state.size = Size::Normal,
            0x8B => {
                self.state.size = match codes.next()? {
                    0x41 => Size::Large {
                        wide: false,
                        high: true,
                    },
                    0x44 => Size::Large {
                        wide: true,
                        high: false,
                    },
                    0x45 => Size::Large {
                        wide: true,
                        high: true,
                    },
                    0x60 => Size::Small,
                    _ => self.state.size,
                };
            }
            // The colour of a palette, and concealment, with one more byte when the first is this.
            0x90 | 0x92 => {
                if codes.next()? == 0x20 {
                    let _ = codes.next()?;
                }
            }
            // Flashing, polarity, writing mode, enclosure.
            0x91 | 0x93 | 0x94 | 0x97 => {
                let _ = codes.next()?;
            }
            0x95 => {
                let what = codes.next()?;
                if matches!(what, 0x40 | 0x41) {
                    let number = codes.next()? & 0x7F;
                    let body = codes.body();
                    let _ = self.state.macros.insert(number, body.to_vec());
                    if what == 0x41 && depth < MOST_MACROS {
                        self.read(body, depth + 1, playing);
                    }
                }
            }
            0x98 => self.state.repeat = Some(codes.next()? & 0x3F),
            0x9B => {
                let (numbers, last) = codes.sequence()?;
                self.sequence(&numbers, last);
            }
            0x9D => match codes.next()? {
                // It waits, with what is there on the screen.
                0x20 => {
                    let tenths = i64::from(codes.next()? & 0x3F);
                    if tenths > 0 {
                        self.show(playing);
                        playing.time = playing.time.saturating_add(tenths * TENTH);
                    }
                }
                0x28 => {
                    let _ = codes.next()?;
                }
                0x29 => while !matches!(codes.next()?, 0x40..=0x43) {},
                _ => {}
            },
            _ => {}
        }
        Some(())
    }

    /// A control sequence (Table 7-17).
    fn sequence(&mut self, numbers: &[i32], last: u8) {
        let first = numbers.first().copied().unwrap_or(0);
        let pair = (first, numbers.get(1).copied().unwrap_or(0));
        let home = (0, self.state.layout.step(Size::Normal).1);
        let is_home = self.state.at == home;
        let layout = &mut self.state.layout;
        match last {
            // How lines are written.
            0x53 => {
                let format = u16::try_from(first).unwrap_or(7);
                let layout = if numbers.len() > 1 || format == self.layout.format {
                    self.layout
                } else {
                    Layout {
                        is_latin: self.layout.is_latin,
                        ..Layout::of(format)
                    }
                };
                self.state = State::new(layout);
            }
            // The area's size and place, a character's size, and what is between them.
            0x56 => layout.area = pair,
            0x5F => layout.at = pair,
            0x57 => layout.glyph = pair,
            0x58 => layout.between.0 = first,
            0x59 => layout.between.1 = first,
            // Where the next character goes, on the plane.
            0x61 => {
                let (x, y) = (pair.0 - layout.at.0, pair.1 - layout.at.1);
                self.state.at = if layout.is_vertical() {
                    (y, layout.area.0 - x)
                } else {
                    (x, y)
                };
                return;
            }
            // Half a line down, or up.
            0x5B | 0x5C => {
                let half = layout.glyph.1 / 2;
                let line = self.state.at.1 + if last == 0x5B { half } else { -half };
                if (1..=layout.room().1).contains(&line) {
                    self.state.at.1 = line;
                }
                return;
            }
            // What to write for the character before, where it cannot be shown.
            0x66 => {
                match (first, self.state.aside.take()) {
                    (0, _) => self.state.aside = Some(Aside::Instead(String::new())),
                    (_, Some(Aside::Instead(text))) => self.replace_last(text),
                    _ => {}
                }
                return;
            }
            // Other ways to write or to speak something (2 and 4 start one), and data that is not shown (0 starts it).
            0x69 => {
                self.state.aside = matches!(first, 2 | 4).then_some(Aside::Hidden);
                return;
            }
            0x6A => {
                self.state.aside = (first == 0).then_some(Aside::Hidden);
                return;
            }
            _ => return,
        }
        // (It is set before there is anything: the first character goes to the first place.)
        if is_home && last != 0x53 {
            self.state.at = (0, self.state.layout.step(Size::Normal).1);
        }
    }

    /// Moves along the line and across the lines; from the end of a line to the next one's start.
    fn go(&mut self, (along, across): (i32, i32)) {
        let room = self.state.layout.room();
        let step = self.state.layout.step(self.state.size);
        let (mut x, mut line) = self.state.at;
        x = x.saturating_add(along);
        line = line.saturating_add(across);
        if x >= room.0 {
            (x, line) = (0, line.saturating_add(step.1));
        } else if x < 0 {
            (x, line) = ((room.0 - step.0).max(0), line.saturating_sub(step.1));
        }
        if line > room.1 {
            line = step.1;
        } else if line < 1 {
            line = room.1;
        }
        self.state.at = (x, line);
    }

    /// Puts a character where the next one goes, as often as is said.
    fn put(&mut self, text: String, is_unknown: bool) {
        match &mut self.state.aside {
            Some(Aside::Instead(instead)) => {
                if !is_unknown && instead.len() < 1_000 {
                    instead.push_str(&text);
                }
                return;
            }
            Some(Aside::Hidden) => return,
            None => {}
        }
        let step = self.state.layout.step(self.state.size);
        let times = match self.state.repeat.take() {
            None => 1,
            Some(0) => (self.state.layout.room().0 - self.state.at.0) / step.0,
            Some(times) => i32::from(times),
        };
        for _ in 0..times.clamp(1, 1_000) {
            // One that the line has no more room for starts the next.
            let room = self.state.layout.room().0;
            if self.state.at.0 > 0 && self.state.at.0 + step.0 > room {
                self.go((room, 0));
            }
            let (along, line) = self.state.at;
            self.work = self.work.saturating_add(self.screen.len() as u64);
            // What is there already goes.
            self.screen.retain(|other| {
                (other.line - line).abs() > step.1.min(other.step.1) / 3
                    || other.along >= along + step.0
                    || other.along + other.step.0 <= along
            });
            if self.screen.len() < MOST_CHARACTERS {
                self.screen.push(Put {
                    along,
                    line,
                    step,
                    is_small: self.state.size == Size::Small,
                    is_unknown,
                    text: text.clone(),
                });
            }
            self.go((step.0, 0));
        }
    }

    /// Writes `text` for the character put last, when that one is not known.
    fn replace_last(&mut self, text: String) {
        if let Some(last) = self.screen.last_mut()
            && last.is_unknown
            && !text.trim().is_empty()
        {
            (last.text, last.is_unknown) = (text, false);
        }
    }
}

/// The character of `set` with the codes `first` and `second` (7 bits each), letters and digits as wide as they are on the
/// screen; `None` for a drawing, and for a character that is in none of the tables here.
fn text_of(set: Set, first: u8, second: u8, is_wide: bool) -> Option<String> {
    let as_wide = |found: char| match (found, is_wide) {
        // (In a subtitle file these begin or end a sign of its own when they are narrow. A `>` alone does not: `>>` is how
        // captions in Latin letters say that someone else speaks.)
        ('<' | '{' | '}' | '\\', _) | ('!'..='~', true) => {
            char::from_u32(u32::from(found) + 0xFEE0).unwrap_or(found)
        }
        ('＜' | '｛' | '｝' | '＼', _) => found,
        ('！'..='｝', false) => char::from_u32(u32::from(found) - 0xFEE0).unwrap_or(found),
        ('\u{3000}', false) => ' ',
        _ => found,
    };
    // The sets of one byte have the kana of JIS X 0208's rows, and these seven behind them (Tables 7-6 and 7-7).
    let kana = |row: u8, marks: [char; 2]| match first {
        0x21..=0x76 => jis(row, first),
        0x77 | 0x78 => marks.get(usize::from(first - 0x77)).copied(),
        _ => "ー。「」、・"
            .chars()
            .nth(usize::from(first.checked_sub(0x79)?)),
    };
    let found = match set {
        // (Mosaics.)
        Set::Other => '\u{3000}',
        Set::Alphanumeric => match first {
            0x5C => '¥',
            0x7E => '‾',
            0x21..=0x7D => char::from(first),
            _ => return None,
        },
        Set::Accented => char::from(first | 0x80),
        Set::Hiragana => kana(0x24, ['ゝ', 'ゞ'])?,
        Set::Katakana => kana(0x25, ['ヽ', 'ヾ'])?,
        Set::HalfKatakana => {
            let wide = "。「」、・ヲァィゥェォャュョッーアイウエオカキクケコサシスセソタチツテトナニヌネノハヒフヘホマミムメモヤユヨラリルレロワン゛゜";
            wide.chars().nth(usize::from(first.checked_sub(0x21)?))?
        }
        Set::Kanji | Set::Symbols | Set::Plane1 if first < 0x75 => jis(first, second)?,
        Set::Kanji | Set::Symbols => return symbol(first - 0x20, second - 0x20),
        _ => return None,
    };
    Some(as_wide(found).to_string())
}

/// The character of JIS X 0208 with these two codes (7 bits each).
fn jis(first: u8, second: u8) -> Option<char> {
    let bytes = [first | 0x80, second | 0x80];
    let (text, failed) = encoding_rs::EUC_JP.decode_without_bom_handling(&bytes);
    let mut characters = text.chars();
    let found = characters.next()?;
    (!failed && characters.next().is_none()).then_some(found)
}

/// What is on the screen as lines of text, with its place in front when that is not the bottom; and how many of its
/// characters are not known.
fn read_screen(screen: &[Put], layout: &Layout) -> (String, usize) {
    let mut sorted: Vec<&Put> = screen.iter().collect();
    sorted.sort_by_key(|put| (put.line, put.along));
    // The lines, from top to bottom: their characters' feet need not be quite at one height.
    let mut lines: Vec<Vec<&Put>> = Vec::new();
    for put in sorted {
        match lines.last_mut() {
            Some(line)
                if line.first().is_some_and(|first| {
                    put.line - first.line <= put.step.1.max(first.step.1) / 3
                }) =>
            {
                line.push(put);
            }
            _ => lines.push(vec![put]),
        }
    }
    // Less than this between two characters is nothing.
    let gap = layout.step(Size::Normal).0 / 2;
    let mut text: Vec<String> = Vec::new();
    let mut unknown = 0usize;
    let mut foot = 0;
    for at in 0..lines.len() {
        let Some(line) = lines.get(at) else { break };
        let mut line = line.clone();
        line.sort_by_key(|put| put.along);
        let below = lines.get(at + 1).map_or(&[][..], Vec::as_slice);
        let mut written = String::new();
        let mut end: Option<i32> = None;
        for run in line.chunk_by(|one, next| next.along < one.along + one.step.0 + gap) {
            if is_reading(run, below) {
                continue;
            }
            for put in run {
                if end.is_some_and(|end| put.along >= end + gap) {
                    written.push(if layout.is_latin { ' ' } else { '\u{3000}' });
                }
                end = Some(put.along + put.step.0);
                written.push_str(&put.text);
                unknown += usize::from(put.is_unknown);
            }
        }
        let written = written.trim();
        if !written.is_empty() {
            text.push(written.to_owned());
            foot = foot.max(line.iter().map(|put| put.line).max().unwrap_or(0));
        }
    }
    if text.is_empty() {
        return (String::new(), 0);
    }
    let foot = if layout.is_vertical() {
        100
    } else {
        (foot + layout.at.1) * 100 / layout.plane.1.max(1)
    };
    (placed(&text.join("\n"), foot), unknown)
}

/// Whether the characters `run` are the reading of those under them (ruby): small kana right over Kanji of the line
/// `below`.
fn is_reading(run: &[&Put], below: &[&Put]) -> bool {
    let is_kana = |text: &str| {
        text.chars().all(
            |c| matches!(c, '\u{3041}'..='\u{309F}' | '\u{30A1}'..='\u{30FF}' | ' ' | '\u{3000}'),
        )
    };
    let is_kanji = |text: &str| {
        text.chars().any(|c| {
            matches!(c, '々' | '\u{3400}'..='\u{9FFF}' | '\u{F900}'..='\u{FAFF}' | '\u{20000}'..)
        })
    };
    let (Some(first), Some(last)) = (run.first(), run.last()) else {
        return false;
    };
    run.iter().all(|put| put.is_small && is_kana(&put.text))
        && below.iter().any(|under| {
            !under.is_small
                && (is_kanji(&under.text) || under.is_unknown)
                && under.line - first.line <= under.step.1 * 5 / 4
                && under.along < last.along + last.step.0
                && first.along < under.along + under.step.0
        })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::captions::Caption;
    use disccraft_test_support::broadcast::arib::{management, statement};

    const SECOND: i64 = 90_000;
    /// Clear the screen; the next line; sizes: small, middle, normal.
    const CS: u8 = 0x0C;
    const APR: u8 = 0x0D;
    const SSZ: u8 = 0x88;
    const MSZ: u8 = 0x89;
    const NSZ: u8 = 0x8A;

    /// `text` in the Kanji set (JIS X 0208) as the lower codes have it.
    fn kanji(text: &str) -> Vec<u8> {
        let (bytes, _, failed) = encoding_rs::EUC_JP.encode(text);
        assert!(!failed, "{text}");
        bytes.iter().map(|byte| byte & 0x7F).collect()
    }

    /// Hiragana in their own set as the upper codes have it.
    fn kana(text: &str) -> Vec<u8> {
        let codes = kanji(text);
        codes.chunks(2).map(|pair| pair[1] | 0x80).collect()
    }

    /// Where the next character goes: line and character, from 0.
    fn at(line: u8, character: u8) -> Vec<u8> {
        vec![0x1C, 0x40 | line, 0x40 | character]
    }

    /// A control sequence with `numbers`, and its final byte.
    fn csi(numbers: &str, last: u8) -> Vec<u8> {
        [&[0x9B][..], numbers.as_bytes(), &[0x20, last]].concat()
    }

    fn captions(
        language: u8,
        packets: impl Iterator<Item = (i64, Vec<u8>)>,
    ) -> (Vec<Caption>, usize) {
        crate::captions::captions(screens(language, packets), i64::MAX)
    }

    /// The text of one statement, and how many characters of it are not known.
    fn read(codes: &[&[u8]]) -> (String, usize) {
        let packets = [(0, statement(0, &codes.concat()))];
        let (captions, unknown) = captions(0, packets.into_iter());
        let text = captions.first().map_or("", |caption| &caption.text);
        (text.to_owned(), unknown)
    }

    /// At the bottom of the screen, where no place is written.
    fn bottom() -> Vec<u8> {
        at(7, 0)
    }

    /// M6.1126: the sets that a statement starts with, those it designates and invokes itself (for good or for one
    /// character), and the macros that are there before any is defined.
    #[test]
    fn the_code_sets_are_read() {
        let one = |byte: u8| vec![byte];
        for (codes, text) in [
            // Kanji below, hiragana above.
            (vec![kanji("漢字"), kana("かな")], "漢字かな"),
            // Alphanumerics: for good, and Kanji again; wide, as they are on the screen, or narrow.
            (
                vec![one(0x0E), b"Ab1".to_vec(), one(0x0F), kanji("字")],
                "Ａｂ１字",
            ),
            (vec![one(MSZ), one(0x0E), b"Ab 1".to_vec()], "Ab 1"),
            (vec![one(MSZ), kanji("ＮＨ（Ｋ）～")], "NH(K)～"),
            (vec![one(MSZ), one(0x0E), b"<{\\}>".to_vec()], "＜｛¥｝>"),
            // Hiragana for one character, katakana designated as the second set.
            (vec![one(0x19), vec![0x22], kanji("字")], "あ字"),
            (
                vec![vec![0x1B, 0x29, 0x31, 0x0E, 0x22, 0x77, 0x79, 0x7E]],
                "アヽー・",
            ),
            // Katakana as the third set, for the upper codes; hiragana's own marks.
            (
                vec![vec![0xF7, 0xF8, 0xFA, 0x1B, 0x2A, 0x31, 0xF5, 0xF6]],
                "ゝゞ。ヵヶ",
            ),
            (
                vec![vec![0x1B, 0x2B, 0x49, 0x1B, 0x7C, 0xB1, 0xDD, 0xA1, 0xDF]],
                "アン。゜",
            ),
            // The fourth set has the macros: 0x61 is katakana and hiragana, 0x6E without Kanji.
            (vec![vec![0x1D, 0x61, 0x0E, 0x22, 0xA2]], "アあ"),
            (vec![vec![0x1B, 0x6F, 0x6E, 0x22, 0xC1]], "アＡ"),
            // Kanji in two bytes designated again, and the set of the signs.
            (vec![vec![0x1B, 0x24, 0x2A, 0x42], vec![0xB0, 0xA1]], "亜"),
            (
                vec![vec![0x1B, 0x24, 0x3B, 0x7A, 0x56, 0x7D, 0x7A]],
                "[字]\u{266C}",
            ),
            (vec![vec![0x7C, 0x21]], "\u{27A1}"),
            // A macro of its own, and a character three times.
            (
                vec![
                    vec![0x95, 0x40, 0x21],
                    kana("お"),
                    vec![0x95, 0x4F, 0x1D, 0x21, 0x1D, 0x21],
                ],
                "おお",
            ),
            (vec![vec![0x98, 0x43], kana("お"), kana("わ")], "おおおわ"),
            // Colours, flashing, underlines and the like are no text.
            (
                vec![
                    vec![
                        0x82, 0x90, 0x20, 0x44, 0x90, 0x48, 0x91, 0x40, 0x99, 0x97, 0x4F,
                    ],
                    csi("1;0004", 0x63),
                    kana("お"),
                    vec![0x9A, 0x93, 0x41, 0x94, 0x44, 0x9D, 0x29, 0x31, 0x20, 0x40],
                    kana("わ"),
                ],
                "おわ",
            ),
        ] {
            let codes = [&[CS][..], &bottom(), &codes.concat()].concat();
            assert_eq!(read(&[&codes]), (text.to_owned(), 0), "{text}");
        }
    }

    /// M6.1126: the captions of South America are in letters, the accented ones among the upper codes.
    #[test]
    fn latin_letters_are_read() {
        let text = [
            &csi("7", 0x53)[..],
            &[SSZ, 0x87],
            &at(14, 1),
            b"ESTAR\xE1 A\xD1O  ",
            &at(14, 12),
            b"2",
        ]
        .concat();
        for (language, text_there) in [(b"spa", "ESTARá AÑO 2"), (b"por", "ESTARá AÑO 2")] {
            let packets = [
                (0, management(&[(language, 0x80)], &[])),
                (9, statement(0, &text)),
            ];
            let (found, unknown) = captions(0, packets.into_iter());
            assert_eq!((found[0].text.as_str(), unknown), (text_there, 0));
        }
    }

    /// M6.1126: lines are lines, what stands apart in one stays apart, what is at the top says so, and what is written over
    /// is gone.
    #[test]
    fn characters_are_where_they_were_put() {
        let two = [bottom(), kanji("上"), vec![APR], kanji("下")].concat();
        assert_eq!(read(&[&two]).0, "上\n下");
        // (Sent the other way round, and with a gap.)
        let mixed = [
            at(8, 2),
            kanji("下"),
            at(7, 2),
            kanji("上"),
            at(7, 6),
            kanji("右"),
        ]
        .concat();
        assert_eq!(read(&[&mixed]).0, "上\u{3000}右\n下");
        assert_eq!(
            read(&[&at(0, 3), &kanji("上"), &at(1, 3), &kanji("上")]).0,
            "{\\an8}上\n上"
        );
        assert_eq!(read(&[&at(4, 3), &kanji("中")]).0, "{\\an5}中");
        let over = [bottom(), kanji("一二三"), at(7, 1), kanji("四")].concat();
        assert_eq!(read(&[&over]).0, "一四三");
        // An area of its own with smaller characters: the second line from its foot up; dots that are said themselves.
        let layout = [
            vec![CS],
            csi("7", 0x53),
            csi("620;480", 0x56),
            csi("170;30", 0x5F),
            csi("30;30", 0x57),
            csi("4", 0x58),
            csi("30", 0x59),
        ];
        let layout = layout.concat();
        let room = [&layout[..], &kanji(&"字".repeat(19))].concat();
        assert_eq!(
            read(&[&room]).0,
            format!("{{\\an8}}{}\n字", "字".repeat(18))
        );
        let dots = [&layout[..], &csi("340;509", 0x61), &kanji("字")].concat();
        assert_eq!(read(&[&dots]).0, "字");
        // From top to bottom, from the right on.
        let vertical = [
            &[CS][..],
            &csi("8", 0x53),
            &kanji("一二"),
            &[APR],
            &kanji("三"),
        ]
        .concat();
        assert_eq!(read(&[&vertical]).0, "一二\n三");
    }

    /// M6.1126: kana over Kanji are their reading; small characters that are something else stay.
    #[test]
    fn readings_are_left_out() {
        let small = |text: &str, x: u16, y: u16| {
            [
                vec![SSZ],
                csi(&format!("{x};{y}"), 0x61),
                kanji(text),
                vec![NSZ],
            ]
            .concat()
        };
        let line = [csi("200;509", 0x61), kanji("今日は晴れ")].concat();
        // Over the first Kanji, over the last, and a word that is not over any.
        let reading = [
            line.clone(),
            small("きょう", 205, 455),
            small("は", 320, 449),
        ]
        .concat();
        assert_eq!(read(&[&reading]).0, "今日は晴れ");
        let words = [line.clone(), small("拍手", 200, 449)].concat();
        assert_eq!(read(&[&words]).0, "拍手\n今日は晴れ");
        let apart = [line, small("ナレ", 600, 449)].concat();
        assert_eq!(read(&[&apart]).0, "ナレ\n今日は晴れ");
        assert_eq!(read(&[&small("まる", 200, 509)]).0, "まる");
    }

    /// M6.1126: a drawing has no text: a mark, counted; what its statement says to write instead is written.
    #[test]
    fn drawings_leave_a_mark() {
        // One of one byte (the first set of drawings), one of two bytes.
        let one = [0x1B, 0x29, 0x20, 0x41, 0x0E, 0x21, 0x0F];
        let two = [0x1B, 0x24, 0x2A, 0x20, 0x40, 0xA1, 0xA2];
        let known = [&one[..], &csi("0", 0x66), &kanji("高"), &csi("1", 0x66)].concat();
        let text = [
            &bottom(),
            &one[..],
            &kanji("橋"),
            &two,
            &known,
            &kanji("村"),
        ]
        .concat();
        assert_eq!(read(&[&text]), ("〓橋〓高村".to_owned(), 2));
        // What is written instead of a character that is known is passed over, and so is what is only read aloud.
        let spoken = [
            &bottom()[..],
            &kanji("高"),
            &csi("0", 0x66),
            &kanji("低"),
            &csi("1", 0x66),
            &csi("2", 0x69),
            &kanji("音"),
            &csi("3", 0x69),
            &kanji("村"),
        ]
        .concat();
        assert_eq!(read(&[&spoken]), ("高村".to_owned(), 0));
    }

    /// M6.1126: a caption stays until the screen is cleared, can come in pieces or wait, and is gone after three minutes; the
    /// languages are told apart, and the management data's layout is theirs.
    #[test]
    fn captions_come_and_go_at_their_times() {
        let say = |text: &str| [&[CS][..], &bottom(), &kanji(text)].concat();
        let wait = |tenths: u8| vec![0x9D, 0x20, 0x40 | tenths];
        let more = [at(8, 0), kanji("二")].concat();
        let paged = [say("三"), wait(20), say("四"), wait(30), vec![CS]].concat();
        let mut broken = statement(0, &say("壊"));
        let last = broken.len() - 1;
        broken[last] ^= 1;
        let packets = [
            (-SECOND, statement(0, &say("一"))),
            (2 * SECOND, statement(0, &more)),
            (3 * SECOND, broken),
            (4 * SECOND, statement(1, &say("他"))),
            (5 * SECOND, statement(0, &[CS])),
            (10 * SECOND, statement(0, &paged)),
            // (It comes before the last one has waited to its end.)
            (14 * SECOND, statement(0, &say("五"))),
            (15 * SECOND, statement(0, &say("五"))),
        ];
        let (found, unknown) = captions(0, packets.clone().into_iter());
        let found: Vec<_> = found
            .iter()
            .map(|caption| {
                (
                    caption.from / SECOND,
                    caption.to / SECOND,
                    caption.text.as_str(),
                )
            })
            .collect();
        let expected = [
            (0, 2, "一"),
            (2, 5, "一\n二"),
            (10, 12, "三"),
            (12, 14, "四"),
            (14, 194, "五"),
        ];
        assert_eq!((&found[..], unknown), (&expected[..], 0));
        let (other, _) = captions(1, packets.into_iter());
        assert_eq!((other.len(), other[0].text.as_str()), (1, "他"));

        // Two languages; the second one's captions stand in the upper half.
        let area = [csi("960;240", 0x56), csi("0;0", 0x5F)].concat();
        let data = management(&[(b"jpn", 0x80), (b"eng", 0xA0)], &area);
        let Some(Group::Management { languages, .. }) = group(&data) else {
            panic!("no management data");
        };
        let named: Vec<_> = languages
            .iter()
            .map(|language| {
                (
                    language.number,
                    language.code,
                    language.format,
                    language.is_8_bit,
                )
            })
            .collect();
        assert_eq!(named, [(0, *b"jpn", 7, true), (1, *b"eng", 9, true)]);
        let last = [
            kanji("末"),
            vec![APR],
            kanji("末"),
            vec![APR],
            kanji("末"),
            vec![APR],
            kanji("末"),
        ];
        let packets = [(0, data), (SECOND, statement(0, &last.concat()))];
        let (found, _) = captions(0, packets.into_iter());
        assert_eq!(found[0].text, "{\\an8}末\n末\n末\n末");
    }

    /// M6.1126: broken packets (AGENTS.md rule 1): no panic, and no more work than is allowed.
    #[test]
    fn broken_packets_do_no_harm() {
        let text = [
            vec![CS],
            csi("7", 0x53),
            csi("960;540", 0x56),
            csi("36;36", 0x57),
            at(6, 2),
            kanji("漢字"),
            vec![0x95, 0x40, 0x21],
            kana("お"),
            vec![0x95, 0x4F, 0x1D, 0x21, 0x98, 0x42, 0x1D, 0x21],
            vec![0x1B, 0x24, 0x2A, 0x20, 0x40, 0xA1, 0xA2],
            csi("0", 0x66),
            kanji("高"),
            csi("1", 0x66),
            vec![0x9D, 0x20, 0x44, 0x08, 0x08, 0x0B, 0x16, 0x45, SSZ],
            kanji("字"),
        ]
        .concat();
        let whole = statement(0, &text);
        disccraft_test_support::hostile::for_each_variant(&whole, 2000, |_, variant| {
            let _ = captions(0, [(0, variant.to_vec())].into_iter());
        });
        // (With the sum made right again: the text itself.)
        disccraft_test_support::hostile::for_each_variant(&text, 3000, |_, variant| {
            let packets = [
                (0, management(&[(b"jpn", 0x80)], variant)),
                (0, statement(0, variant)),
            ];
            let _ = captions(0, packets.into_iter());
        });
        let data = management(&[(b"jpn", 0x80), (b"eng", 0x90)], &csi("20;20", 0x57));
        disccraft_test_support::hostile::for_each_variant(&data, 1000, |_, variant| {
            let _ = captions(1, [(0, variant.to_vec())].into_iter());
        });
        // A macro that calls itself over and over, and one that fills the screen each time.
        let calls = [0x1D, 0x21].repeat(10_000);
        let own = [
            &[0x95, 0x40, 0x21][..],
            &calls,
            &[0x98, 0x7F, 0xA2, 0x95, 0x4F],
            &calls,
        ]
        .concat();
        let (found, _) = captions(
            0,
            [(0, statement(0, &own)), (9, statement(0, &own))].into_iter(),
        );
        assert!(found.len() <= 2);
    }
}
