//! M6.1127: the teletext subtitles of a television recording (ETSI EN 300 706 V1.2.1, "Enhanced Teletext specification";
//! in a transport stream as ETSI EN 300 472 V1.4.1 says), read as text.
//!
//! A subtitle is a teletext page that is sent anew each time it changes: 24 rows of 40 characters, of which only what
//! stands in boxes is shown over the picture. A character is one byte of one of the sets of clause 15.6; which set that
//! is, and the dozen characters that differ from language to language, the page's header, its packets X/28 and the language
//! the programme names for it tell. Accented letters that no set has come in packets X/26, each with its place.
//!
//! What is not kept: colours, and places but for the height. Arabic and Hebrew are written from left to right as they
//! stand on the screen, in forms of letters instead of letters: they are not read
//! ([`Language::of`]).

use std::collections::BTreeMap;

use crate::arib_symbols::UNKNOWN;
use crate::captions::{Screen, placed};
use crate::embedded_subtitles::MAX_CUES;

const COLUMNS: usize = 40;
/// The header's row and those under it.
const ROWS: i32 = 25;

/// A subtitle page: its magazine (0 to 7, where 0 is called 8) and its number in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Page {
    pub(crate) magazine: u8,
    pub(crate) number: u8,
}

/// Which group of character sets a language's pages use when they do not say it themselves (Table 32, triplet bits 14 to
/// 11; "a local Code of Practice" in clause 15.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Language(u8);

impl Language {
    /// The language of the three letters `code`; `None` for one whose letters are not read.
    pub(crate) fn of(code: &[u8; 3]) -> Option<Self> {
        Some(Self(
            match &code.map(|letter| letter.to_ascii_lowercase()) {
                b"ara" | b"fas" | b"per" | b"urd" | b"heb" | b"yid" => return None,
                b"pol" => 1,
                b"tur" => 2,
                b"hrv" | b"scr" | b"slv" | b"bos" | b"ron" | b"rum" => 3,
                b"srp" | b"scc" | b"mkd" | b"mac" | b"rus" | b"bul" | b"ukr" | b"bel" | b"est"
                | b"lav" | b"lit" => 4,
                b"ell" | b"gre" => 6,
                _ => 0,
            },
        ))
    }

    /// The language of a page whose header says `national` (C12 to C14), of a programme that names `code` for its teletext: a
    /// programme in two languages has pages of both. Those that say nothing certain are of the programme's.
    pub(crate) fn of_page(code: [u8; 3], national: u8) -> [u8; 3] {
        let said: &[&[u8; 3]] = match (Self::of(&code), national) {
            (Some(Self(0)), 1) => &[b"deu", b"ger"],
            (Some(Self(0)), 3) => &[b"ita"],
            (Some(Self(0)), 4) => &[b"fra", b"fre"],
            _ => &[],
        };
        let is_it = said.iter().any(|said| said.eq_ignore_ascii_case(&code));
        match said.first() {
            Some(said) if !is_it => **said,
            _ => code,
        }
    }
}

/// What the subtitle page `page` shows from each time on. `packets` are the PES packets' contents with their times (90
/// kHz).
pub(crate) fn screens(
    page: Page,
    language: Language,
    packets: impl Iterator<Item = (i64, Vec<u8>)>,
) -> Vec<Screen> {
    let mut reader = Reader {
        page,
        language,
        is_open: false,
        sent: Sent::default(),
        magazine_sets: None,
        shown: Vec::new(),
    };
    for (time, data) in packets {
        for line in lines(&data) {
            reader.line(time, &line);
        }
        if reader.shown.len() >= MAX_CUES {
            break;
        }
    }
    reader.close();
    reader.shown
}

/// The pages of subtitles whose headers are in the PES packet `data`, each with the language its header says (C12 to C14):
/// the control bit C6 tells them (clause 9.3.1.3). (Numbers with a digit past 9 are no pages: a page FF only ends the one
/// before it, and broadcasters send it with the bits of that one.)
pub(crate) fn subtitle_headers(data: &[u8]) -> impl Iterator<Item = (Page, u8)> {
    lines(data).filter_map(|packet| {
        let mut values = [0u8; 10];
        for (value, byte) in values.iter_mut().zip(&packet) {
            *value = nibble(*byte)?;
        }
        let [first, second, units, tens, _, _, _, boxes, _, last] = values;
        let is_header = (first >> 3) | (second << 1) == 0;
        let is_subtitle = boxes & 8 != 0;
        let page = Page {
            magazine: first & 7,
            number: units | (tens << 4),
        };
        (is_header && is_subtitle && units <= 9 && tens <= 9).then(|| (page, national(last)))
    })
}

/// The language of a page (C12 to C14, of which C12 is the highest) in the last four bits of its header's numbers.
const fn national(bits: u8) -> u8 {
    ((bits >> 1) & 1) << 2 | ((bits >> 2) & 1) << 1 | (bits >> 3) & 1
}

/// The teletext packets in the PES packet `data` (EN 300 472, 4.3), from their address on: each byte's first bit is the
/// first one sent.
fn lines(data: &[u8]) -> impl Iterator<Item = [u8; 42]> {
    /// The data unit's numbers for teletext that is and that is not subtitles: either can have them.
    const TELETEXT: [u8; 2] = [0x02, 0x03];
    let mut units = match data.split_first() {
        Some((0x10..=0x1F, units)) => units,
        _ => &[],
    };
    std::iter::from_fn(move || {
        loop {
            let (&[kind, length], rest) = units.split_first_chunk::<2>()?;
            let (unit, behind) = rest.split_at_checked(usize::from(length))?;
            units = behind;
            // The line it was on, the framing code, the packet.
            if TELETEXT.contains(&kind)
                && let Some((_, packet)) = unit.split_first_chunk::<2>()
                && let Some(packet) = packet.first_chunk::<42>()
            {
                return Some(packet.map(u8::reverse_bits));
            }
        }
    })
}

/// The four bits of a byte that protects them (clause 8.2); `None` when two of its bits are wrong.
fn nibble(byte: u8) -> Option<u8> {
    (0..16).find(|value| {
        let bit = |at: u8| (value >> at) & 1;
        let (d1, d2, d3, d4) = (bit(0), bit(1), bit(2), bit(3));
        let p1 = 1 ^ d1 ^ d3 ^ d4;
        let p2 = 1 ^ d1 ^ d2 ^ d4;
        let p3 = 1 ^ d1 ^ d2 ^ d3;
        let p4 = 1 ^ p1 ^ d1 ^ p2 ^ d2 ^ p3 ^ d3 ^ d4;
        let sent =
            p1 | (d1 << 1) | (p2 << 2) | (d2 << 3) | (p3 << 4) | (d3 << 5) | (p4 << 6) | (d4 << 7);
        (sent ^ byte).count_ones() <= 1
    })
}

/// The 18 bits of three bytes that protect them (clause 8.3); `None` when they are wrong.
fn triplet(bytes: [u8; 3]) -> Option<u32> {
    let [a, b, c] = bytes;
    let mut bits = u32::from_le_bytes([a, b, c, 0]);
    let is_set = |bits: u32, position: u32| (bits >> (position - 1)) & 1;
    // The tests A to E: which of them fail is the number of the wrong bit.
    let wrong = (0..5).fold(0, |wrong, test| {
        let group = (1..24).filter(|position| (position >> test) & 1 == 1);
        let sum = group.fold(1, |sum, position| sum ^ is_set(bits, position));
        wrong | (sum << test)
    });
    let is_all_right = bits.count_ones() % 2 == 1;
    match (wrong, is_all_right) {
        (0, _) => {}
        (1..24, false) => bits ^= 1 << (wrong - 1),
        _ => return None,
    }
    let data = [
        3, 5, 6, 7, 9, 10, 11, 12, 13, 14, 15, 17, 18, 19, 20, 21, 22, 23,
    ];
    let places = data.iter().enumerate();
    Some(places.fold(0, |value, (at, position)| {
        value | (is_set(bits, *position) << at)
    }))
}

/// What has come of a page.
#[derive(Debug, Clone, Default)]
struct Sent {
    /// When its last header came, and that header's control bits: C5 or C6 (only what is in boxes is shown), C10
    /// (nothing is), C12 to C14 (the language).
    time: i64,
    is_boxed: bool,
    is_hidden: bool,
    national: u8,
    rows: BTreeMap<u8, [u8; COLUMNS]>,
    /// The packets X/26 by their numbers.
    additions: BTreeMap<u8, [Option<u32>; 13]>,
    /// The character sets its packet X/28 asks for ([`sets_of`]).
    sets: Option<Asked>,
}

/// The sets that a packet X/28 or M/29 asks for: the first group and the second set (Tables 32 and 33).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Asked {
    group: u8,
    second: u8,
}

struct Reader {
    page: Page,
    language: Language,
    /// Whether the packets that come belong to the page.
    is_open: bool,
    sent: Sent,
    /// What the packets M/29 of its magazine ask for.
    magazine_sets: Option<Asked>,
    shown: Vec<Screen>,
}

impl Reader {
    fn line(&mut self, time: i64, packet: &[u8; 42]) {
        let [first, second, data @ ..] = packet;
        let (Some(first), Some(second)) = (nibble(*first), nibble(*second)) else {
            return;
        };
        let (magazine, row) = (first & 7, (first >> 3) | (second << 1));
        let is_ours = magazine == self.page.magazine;
        match row {
            0 => self.header(time, is_ours, data),
            29 if is_ours => self.magazine_sets = asked(data).or(self.magazine_sets),
            _ if !is_ours || !self.is_open => {}
            1..=24 => {
                self.sent.rows.insert(row, *data);
            }
            26 => {
                if let Some(number) = data.first().and_then(|byte| nibble(*byte)) {
                    self.sent.additions.insert(number, triplets(data));
                }
            }
            28 => self.sent.sets = asked(data).or(self.sent.sets),
            _ => {}
        }
    }

    /// A page's header (clause 9.3.1): the page before it is complete.
    fn header(&mut self, time: i64, is_ours: bool, data: &[u8; COLUMNS]) {
        let mut values = [0u8; 8];
        for (value, byte) in values.iter_mut().zip(data) {
            let Some(read) = nibble(*byte) else { return };
            *value = read;
        }
        let [units, tens, _, erase, _, box_bits, hide, last] = values;
        // With C11 the magazines come one after another: any header ends the page.
        let is_serial = last & 1 != 0;
        if is_ours || is_serial {
            self.close();
        }
        if !is_ours || units | (tens << 4) != self.page.number {
            return;
        }
        if erase & 8 != 0 {
            self.sent = Sent::default();
        }
        self.sent.time = time;
        self.sent.is_boxed = box_bits & 0b1100 != 0;
        self.sent.is_hidden = hide & 8 != 0;
        self.sent.national = national(last);
        self.is_open = true;
    }

    /// The page is complete: what it shows.
    fn close(&mut self) {
        if !std::mem::take(&mut self.is_open) {
            return;
        }
        let asked = self.sent.sets.or(self.magazine_sets);
        let group = asked.map_or(self.language.0, |asked| asked.group);
        let first = sets_of((group << 3) | self.sent.national);
        let second = asked.map_or(first, |asked| sets_of(asked.second));
        let (text, unknown) = self.sent.read(first, second);
        self.shown.push(Screen {
            from: self.sent.time,
            text,
            unknown,
        });
    }
}

/// The 13 protected groups of a packet behind its number.
fn triplets(data: &[u8; COLUMNS]) -> [Option<u32>; 13] {
    let (groups, _) = data.get(1..).unwrap_or(&[]).as_chunks::<3>();
    let mut read = [None; 13];
    for (value, group) in read.iter_mut().zip(groups) {
        *value = triplet(*group);
    }
    read
}

/// The sets that a packet X/28/0, X/28/4, M/29/0 or M/29/4 for a page of text asks for (clause 9.4.2).
fn asked(data: &[u8; COLUMNS]) -> Option<Asked> {
    let number = nibble(*data.first()?)?;
    let [first, second, ..] = triplets(data);
    let (first, second) = (first?, second?);
    // The page's kind: text of seven bits.
    if !matches!(number, 0 | 4) || first & 0x7F != 0 {
        return None;
    }
    // `as`: of a few bits.
    Some(Asked {
        group: ((first >> 10) & 0xF) as u8,
        second: ((first >> 14) & 0xF) as u8 | ((second & 7) << 4) as u8,
    })
}

/// The character sets of a page: the main one, with the characters of a language, and the one for what it lacks.
#[derive(Debug, Clone, Copy)]
struct Sets {
    main: &'static str,
    national: Option<&'static str>,
    more: &'static str,
}

/// The sets that the seven bits `code` stand for (Table 32; the second set's, Table 33, are the same).
fn sets_of(code: u8) -> Sets {
    let latin = |national| Sets {
        main: LATIN,
        national: Some(national),
        more: LATIN_MORE,
    };
    let other = |main, more| Sets {
        main,
        national: None,
        more,
    };
    match (code >> 3, code & 7) {
        (4, 0) => other(CYRILLIC_SERBIAN, CYRILLIC_MORE),
        (4, 4) => other(CYRILLIC_RUSSIAN, CYRILLIC_MORE),
        (4, 5) => other(CYRILLIC_UKRAINIAN, CYRILLIC_MORE),
        (6, 7) => other(GREEK, GREEK_MORE),
        // Arabic and Hebrew.
        (8, 7) | (10, 5 | 7) => other(NOT_READ, NOT_READ),
        (1, 0) => latin(POLISH),
        (2 | 6, 6) => latin(TURKISH),
        (3, 5) => latin(SERBIAN),
        (3, 7) => latin(ROMANIAN),
        (4, 2) => latin(ESTONIAN),
        (4, 3) => latin(LETTISH),
        (_, 1) => latin(GERMAN),
        (_, 2) => latin(SWEDISH),
        (_, 3) => latin(ITALIAN),
        (_, 4) => latin(FRENCH),
        (_, 5) => latin(PORTUGUESE),
        (_, 6) => latin(CZECH),
        _ => latin(ENGLISH),
    }
}

/// Character `code` (from 0x20 on) of a set.
fn of_set(set: &str, code: u8) -> char {
    let at = usize::from(code.wrapping_sub(0x20));
    set.chars().nth(at).unwrap_or(UNKNOWN)
}

impl Sets {
    /// The character `code` (from 0x20 on) of the page itself.
    fn character(&self, code: u8) -> char {
        let national = || {
            let at = NATIONAL.iter().position(|place| *place == code)?;
            self.national?.chars().nth(at)
        };
        national().unwrap_or_else(|| of_set(self.main, code))
    }
}

/// A character of a row that is shown.
#[derive(Debug, Clone, Copy, Default)]
struct Cell {
    is_shown: bool,
    character: Option<char>,
    /// A mark to put on it.
    mark: Option<char>,
    /// The second half of a wide one.
    is_rest: bool,
}

impl Sent {
    /// What the page shows as lines of text, and how many characters of it are not known.
    fn read(&self, first: Sets, second: Sets) -> (String, usize) {
        if self.is_hidden {
            return (String::new(), 0);
        }
        let mut rows: BTreeMap<u8, ([Cell; COLUMNS], bool)> = BTreeMap::new();
        let mut covered = None;
        for (number, data) in &self.rows {
            // Under a row with tall characters is their lower half (clause 12.2, code 0/D).
            if covered == Some(*number) {
                continue;
            }
            let (cells, is_tall) = self.row(data, first, second);
            covered = is_tall.then_some(number + 1);
            rows.insert(*number, (cells, is_tall));
        }
        self.add(&mut rows, first);
        let mut text: Vec<String> = Vec::new();
        let mut unknown = 0usize;
        let mut foot = 0;
        for (number, (cells, is_tall)) in &rows {
            let mut line = String::new();
            for cell in cells.iter().filter(|cell| !cell.is_rest) {
                let character = cell.character.filter(|_| cell.is_shown).unwrap_or(' ');
                if character == ' ' && line.ends_with(' ') {
                    continue;
                }
                unknown += usize::from(character == UNKNOWN);
                match cell.mark.map(|mark| (mark, with_mark(character, mark))) {
                    Some((_, Some(one))) => line.push(one),
                    Some((mark, None)) => line.extend([character, mark]),
                    // `<` and `{` would begin a command of the file it is written to.
                    None => line.push(match character {
                        '<' => '\u{2039}',
                        '{' => '(',
                        '}' => ')',
                        other => other,
                    }),
                }
            }
            let line = line.trim();
            if !line.is_empty() {
                text.push(
                    GREEK_CAPITALS
                        .iter()
                        .fold(line.to_owned(), |line, (two, one)| {
                            if line.contains(two) {
                                line.replace(two, one)
                            } else {
                                line
                            }
                        }),
                );
                foot = number + u8::from(*is_tall);
            }
        }
        let height = (i32::from(foot) + 1) * 100 / ROWS;
        (placed(&text.join("\n"), height), unknown)
    }

    /// The characters of a row (clause 12.2), and whether there are tall ones among them.
    fn row(&self, data: &[u8; COLUMNS], first: Sets, second: Sets) -> ([Cell; COLUMNS], bool) {
        let mut cells = [Cell::default(); COLUMNS];
        let mut is_in_box = !self.is_boxed;
        let (mut is_mosaic, mut is_concealed, mut is_wide) = (false, false, false);
        let (mut is_second, mut is_tall) = (false, false);
        let mut is_covered = false;
        for (cell, byte) in cells.iter_mut().zip(data) {
            let code = byte & 0x7F;
            cell.is_shown = is_in_box && !is_concealed;
            if code >= 0x20 {
                // The second half of a wide character has none of its own.
                if std::mem::take(&mut is_covered) {
                    cell.is_rest = true;
                    continue;
                }
                is_covered = is_wide;
                let sets = if is_second { second } else { first };
                // Pictures of blocks (the set G1) have capital letters between them.
                let is_block = is_mosaic && !(0x40..0x60).contains(&code);
                let is_wrong = byte.count_ones() % 2 == 0;
                cell.character = (!is_block && !is_wrong).then(|| sets.character(code));
                continue;
            }
            is_covered = false;
            match code {
                0x00..=0x07 | 0x10..=0x17 => {
                    is_mosaic = code >= 0x10;
                    is_concealed = false;
                }
                0x0A => is_in_box = !self.is_boxed,
                0x0B => is_in_box = true,
                0x0C..=0x0F => {
                    is_tall |= matches!(code, 0x0D | 0x0F);
                    is_wide = matches!(code, 0x0E | 0x0F);
                }
                0x18 => {
                    is_concealed = true;
                    cell.is_shown = false;
                }
                0x1B => is_second = !is_second,
                _ => {}
            }
        }
        (cells, is_tall)
    }

    /// Puts the characters of the packets X/26 at their places (clause 12.3).
    fn add(&self, rows: &mut BTreeMap<u8, ([Cell; COLUMNS], bool)>, sets: Sets) {
        let mut row = 0u8;
        for value in self.additions.values().flatten() {
            let Some(value) = value else { continue };
            // `as`: of a few bits each.
            let address = (value & 0x3F) as u8;
            let (mode, data) = (((value >> 6) & 0x1F) as u8, ((value >> 11) & 0x7F) as u8);
            if address >= 40 {
                match mode {
                    // The place: its row (40 is row 24).
                    0x01 | 0x04 => row = if address == 40 { 24 } else { address - 40 },
                    0x07 => row = 0,
                    // The end.
                    0x1F => return,
                    _ => {}
                }
                continue;
            }
            if data < 0x20 {
                continue;
            }
            let (character, mark) = match mode {
                0x09 => (of_set(sets.main, data), None),
                0x0F => (of_set(sets.more, data), None),
                0x10 if data == 0x2A => ('@', None),
                0x10 => (of_set(sets.main, data), None),
                0x11..=0x1F => {
                    let mark = MARKS.get(usize::from(mode - 0x11));
                    (of_set(sets.main, data), mark.map(|(mark, _)| *mark))
                }
                _ => continue,
            };
            let cells = rows.get_mut(&row).map(|(cells, _)| cells);
            if let Some(cell) = cells.and_then(|cells| cells.get_mut(usize::from(address))) {
                cell.character = Some(character);
                cell.mark = mark;
            }
        }
    }
}

/// A letter with a mark as one character.
fn with_mark(letter: char, mark: char) -> Option<char> {
    let (_, letters) = MARKS.iter().find(|(known, _)| *known == mark)?;
    let mut pairs = letters.chars();
    while let (Some(plain), Some(marked)) = (pairs.next(), pairs.next()) {
        if plain == letter {
            return Some(marked);
        }
    }
    None
}

/// Table 35, from 2/0 on: the main Latin set. (The places of the languages have what packets X/26 find there.)
const LATIN: &str = " !\"#¤%&'()*+,-./0123456789:;<=>?@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_`abcdefghijklmnopqrstuvwxyz{¦}~■";

/// The places that differ from language to language (Table 36).
const NATIONAL: [u8; 13] = [
    0x23, 0x24, 0x40, 0x5B, 0x5C, 0x5D, 0x5E, 0x5F, 0x60, 0x7B, 0x7C, 0x7D, 0x7E,
];
const CZECH: &str = "#ůčťžýířéáěúš";
const ENGLISH: &str = "£$@←½→↑#―¼‖¾÷";
const ESTONIAN: &str = "#õŠÄÖŽÜÕšäöžü";
const FRENCH: &str = "éïàëêùî#èâôûç";
const GERMAN: &str = "#$§ÄÖÜ^_°äöüß";
const ITALIAN: &str = "£$é°ç→↑#ùàòèì";
const LETTISH: &str = "#$ŠėęŽčūšąųžį";
const POLISH: &str = "#ńąŻŚŁćóężśłź";
const PORTUGUESE: &str = "ç$¡áéíóú¿üñèà";
const ROMANIAN: &str = "#¤ŢÂŞĂÎıţâşăî";
const SERBIAN: &str = "#ËČĆŽĐŠëčćžđš";
const SWEDISH: &str = "#¤ÉÄÖÅÜ_éäöåü";
const TURKISH: &str = "₺ğİŞÖÇÜĞışöçü";

/// Table 37: the Latin characters besides. (Column 4 has the marks; 5/9 to 5/B and 6/5 are not sent.)
const LATIN_MORE: &str = concat!(
    " ¡¢£$¥#§¤‘“«←↑→↓°±²³×µ¶·÷’”»¼½¾¿",
    " `´^~¯˘˙¨.˚¸_˝˛ˇ―¹®©™♪€‰α   ⅛⅜⅝⅞",
    "ΩÆĐªĦ ĲĿŁØŒºÞŦŊŉĸæđðħıĳŀłøœßþŧŋ■"
);

/// Tables 38 to 40: Cyrillic for Serbian, for Russian and Bulgarian, for Ukrainian.
const CYRILLIC_SERBIAN: &str = concat!(
    " !\"#$%&'()*+,-./0123456789:;<=>?",
    "ЧАБЦДЕФГХИЈКЛМНОПЌРСТУВЃЉЊЗЋЖЂШЏ",
    "чабцдефгхијклмнопќрстувѓљњзћжђш■"
);
const CYRILLIC_RUSSIAN: &str = concat!(
    " !\"#$%ы'()*+,-./0123456789:;<=>?",
    "ЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬЪЗШЭЩЧЫ",
    "юабцдефгхийклмнопярстужвьъзшэщч■"
);
const CYRILLIC_UKRAINIAN: &str = concat!(
    " !\"#$%ї'()*+,-./0123456789:;<=>?",
    "ЮАБЦДЕФГХИЙКЛМНОПЯРСТУЖВЬІЗШЄЩЧЇ",
    "юабцдефгхийклмнопярстужвьізшєщч■"
);
/// Table 41.
const CYRILLIC_MORE: &str = concat!(
    " ¡¢£$¥ § ‘“«←↑→↓°±²³×µ¶·÷’”»¼½¾¿",
    " `´^~¯˘˙¨.˚¸_˝˛ˇ―¹®©™♪€‰αŁłß⅛⅜⅝⅞",
    "DEFGIJKLNQRSUVWZdefgijklnqrsuvwz"
);
/// Tables 42 and 43.
const GREEK: &str = concat!(
    " !\"#$%&'()*+,-./0123456789:;«=»?",
    "ΐΑΒΓΔΕΖΗΘΙΚΛΜΝΞΟΠΡ\u{384}ΣΤΥΦΧΨΩΪΫάέήί",
    "ΰαβγδεζηθικλμνξοπρςστυφχψωϊϋόύώ■"
);
const GREEK_MORE: &str = concat!(
    " ab£ehi§:‘“k←↑→↓°±²³×mnp÷’”t¼½¾x",
    " `´^~¯˘˙¨.˚¸_˝˛ˇ?¹®©™♪€‰αΊΎΏ⅛⅜⅝⅞",
    "CDFGJLQRSUVWYZΆΉcdfgjlqrsuvwyzΈ■"
);
/// In the Greek set the accent of a capital letter stands in a place of its own in front of it.
const GREEK_CAPITALS: [(&str, &str); 7] = [
    ("\u{384}Α", "Ά"),
    ("\u{384}Ε", "Έ"),
    ("\u{384}Η", "Ή"),
    ("\u{384}Ι", "Ί"),
    ("\u{384}Ο", "Ό"),
    ("\u{384}Υ", "Ύ"),
    ("\u{384}Ω", "Ώ"),
];
/// A set whose characters are not read: all but the signs and figures are unknown.
const NOT_READ: &str = " !\"#$%&'()*+,-./0123456789:;<=>?";

/// The marks of column 4 of the sets besides, from 4/1 on (clause 12.3.4), each with the letters that are one character with
/// it: the plain letter, then the marked one.
const MARKS: [(char, &str); 15] = [
    ('\u{300}', "aàeèiìnǹoòuùwẁyỳAÀEÈIÌNǸOÒUÙWẀYỲ"),
    (
        '\u{301}',
        "aácćeégǵiíkḱlĺmḿnńoópṕrŕsśuúwẃyýzźAÁCĆEÉGǴIÍKḰLĹMḾNŃOÓPṔRŔSŚUÚWẂYÝZŹ",
    ),
    (
        '\u{302}',
        "aâcĉeêgĝhĥiîjĵoôsŝuûwŵyŷzẑAÂCĈEÊGĜHĤIÎJĴOÔSŜUÛWŴYŶZẐ",
    ),
    ('\u{303}', "aãeẽiĩnñoõuũvṽyỹAÃEẼIĨNÑOÕUŨVṼYỸ"),
    ('\u{304}', "aāeēgḡiīoōuūyȳAĀEĒGḠIĪOŌUŪYȲ"),
    ('\u{306}', "aăeĕgğiĭoŏuŭAĂEĔGĞIĬOŎUŬ"),
    (
        '\u{307}',
        "aȧbḃcċdḋeėfḟgġhḣmṁnṅoȯpṗrṙsṡtṫwẇxẋyẏzżAȦBḂCĊDḊEĖFḞGĠHḢIİMṀNṄOȮPṖRṘSṠTṪWẆXẊYẎZŻ",
    ),
    ('\u{308}', "aäeëhḧiïoötẗuüwẅxẍyÿAÄEËHḦIÏOÖUÜWẄXẌYŸ"),
    (
        '\u{323}',
        "aạbḅdḍeẹhḥiịkḳlḷmṃnṇoọrṛsṣtṭuụvṿwẉyỵzẓAẠBḄDḌEẸHḤIỊKḲLḶMṂNṆOỌRṚSṢTṬUỤVṾWẈYỴZẒ",
    ),
    ('\u{30A}', "aåuůwẘyẙAÅUŮ"),
    ('\u{327}', "cçdḑeȩgģhḩkķlļnņrŗsştţCÇDḐEȨGĢHḨKĶLĻNŅRŖSŞTŢ"),
    ('\u{332}', ""),
    ('\u{30B}', "oőuűOŐUŰ"),
    ('\u{328}', "aąeęiįoǫuųAĄEĘIĮOǪUŲ"),
    (
        '\u{30C}',
        "aǎcčdďeěgǧhȟiǐjǰkǩlľnňoǒrřsštťuǔzžAǍCČDĎEĚGǦHȞIǏKǨLĽNŇOǑRŘSŠTŤUǓZŽ",
    ),
];

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use disccraft_test_support::broadcast::teletext::{self, packet, subtitle};

    const PAGE: Page = Page {
        magazine: 0,
        number: 0x88,
    };
    /// Two codes that start a box, two that end it; tall characters.
    const BOX: &str = "\u{b}\u{b}";
    const END: &str = "\u{a}\u{a}";
    const TALL: &str = "\u{d}";

    fn english() -> Language {
        Language::of(b"eng").unwrap()
    }

    /// Page 888 with `rows` and `additions`.
    fn sent(national: u8, rows: &[(u8, &str)], additions: &[(u8, u8, Vec<u32>)]) -> Vec<u8> {
        let rows: Vec<(u8, &[u8])> = rows
            .iter()
            .map(|(row, text)| (*row, text.as_bytes()))
            .collect();
        packet(&[teletext::Page {
            magazine: 8,
            number: 0x88,
            control: subtitle(national),
            rows: &rows,
            additions,
        }])
    }

    /// What page 888 shows when it is the one `packet`.
    fn read(language: Language, packet: Vec<u8>) -> (String, usize) {
        let found = screens(PAGE, language, [(0, packet)].into_iter());
        assert_eq!(found.len(), 1);
        (found[0].text.clone(), found[0].unknown)
    }

    /// M6.1127: each set has 96 characters, and a letter with a mark is found.
    #[test]
    fn the_sets_are_whole() {
        for set in [
            LATIN,
            LATIN_MORE,
            CYRILLIC_SERBIAN,
            CYRILLIC_RUSSIAN,
            CYRILLIC_UKRAINIAN,
            CYRILLIC_MORE,
            GREEK,
            GREEK_MORE,
        ] {
            assert_eq!(set.chars().count(), 96, "{set}");
        }
        for set in [
            CZECH, ENGLISH, ESTONIAN, FRENCH, GERMAN, ITALIAN, LETTISH, POLISH, PORTUGUESE,
            ROMANIAN, SERBIAN, SWEDISH, TURKISH,
        ] {
            assert_eq!(set.chars().count(), 13, "{set}");
        }
        assert!(
            MARKS
                .iter()
                .all(|(_, letters)| letters.chars().count() % 2 == 0)
        );
        assert_eq!(with_mark('e', '\u{301}'), Some('é'));
        assert_eq!(with_mark('S', '\u{30C}'), Some('Š'));
        assert_eq!(with_mark('q', '\u{301}'), None);
    }

    /// M6.1127: the protected bytes: one wrong bit is put right, two are found out.
    #[test]
    fn wrong_bits_are_put_right() {
        let all = |value: u8| (0..=255u8).filter(move |byte| nibble(*byte) == Some(value));
        for value in 0..16 {
            // The byte itself and its eight neighbours.
            assert_eq!(all(value).count(), 9, "{value}");
        }
        // (A packet X/26 as it is sent, behind its address.)
        let values = vec![0x2_A5C3, 0x3_FFFF, 0, 0x1_5A3C];
        let packet = sent(0, &[], &[(26, 0, values.clone())]);
        let line = lines(&packet).nth(1).unwrap();
        let read: Vec<u32> = line[3..15]
            .as_chunks()
            .0
            .iter()
            .filter_map(|group| triplet(*group))
            .collect();
        assert_eq!(read, values);
        let mut group = [line[3], line[4], line[5]];
        for bit in 0..24 {
            group[bit / 8] ^= 1 << (bit % 8);
            assert_eq!(triplet(group), Some(values[0]), "{bit}");
            group[(bit + 5) % 24 / 8] ^= 1 << ((bit + 5) % 24 % 8);
            assert_eq!(triplet(group), None, "{bit}");
            group = [line[3], line[4], line[5]];
        }
    }

    /// M6.1127: what stands in boxes is the subtitle: its rows, without the row that tall characters cover; pictures of
    /// blocks and hidden characters are not.
    #[test]
    fn boxes_are_read() {
        let rows = [
            (2, "no box".to_owned()),
            (18, format!("  {TALL}{BOX}Good   evening,{END}x")),
            (19, format!("{BOX}covered{END}")),
            (
                20,
                format!(" \u{3}{BOX}ladies \u{6}and all{END}  {BOX}there{END}"),
            ),
            (21, format!("{BOX}\u{11}abc@DE\u{1}f{END}")),
            (22, format!("{BOX}seen\u{18}hidden\u{2}again <b{END}")),
            (23, format!("{BOX}\u{e}W I D E {END}")),
        ];
        let rows: Vec<(u8, &str)> = rows
            .iter()
            .map(|(row, text)| (*row, text.as_str()))
            .collect();
        let lines = "Good evening,\nladies and all there\n@DE f\nseen again \u{2039}b\nWIDE";
        assert_eq!(read(english(), sent(0, &rows, &[])), (lines.to_owned(), 0));
        // Higher up, its place is written.
        for (row, place) in [(3, "{\\an8}"), (14, "{\\an5}"), (17, "")] {
            let text = format!("{BOX}Up{END}");
            let (found, _) = read(english(), sent(0, &[(row, &text)], &[]));
            assert_eq!(found, format!("{place}Up"), "{row}");
        }
        let nothing = read(english(), sent(0, &[(20, "no box")], &[]));
        assert_eq!(nothing, (String::new(), 0));
    }

    /// M6.1127: the characters of each language: by the header's three bits and the language the programme names, or as a
    /// packet X/28 or M/29 says.
    #[test]
    fn languages_have_their_characters() {
        let of = |code: &[u8; 3]| Language::of(code).unwrap();
        let boxed = |text: &str| format!("{BOX}{text}{END}");
        for (language, national, text, expected) in [
            (b"eng", 0, "#5 {", "£5 ¼"),
            (b"deu", 1, "Gr}~e [\\]", "Grüße ÄÖÜ"),
            (b"swe", 2, "{}|", "äåö"),
            (b"ita", 3, "citt{", "città"),
            (b"fra", 4, "#t# ~a", "été ça"),
            (b"spa", 5, "ma|ana `", "mañana ¿"),
            (b"ces", 6, "@e~t", "češt"),
            (b"pol", 0, "ja} _", "jał ó"),
            (b"tur", 6, "]a{", "Çaş"),
            (b"hrv", 5, "^ }", "Š đ"),
            (b"ron", 7, "}", "ă"),
            (b"est", 2, "]", "Ž"),
            (b"lit", 3, "^", "č"),
            (b"rus", 4, "DOBR_J DENX &", "ДОБРЫЙ ДЕНЬ ы"),
            (b"ukr", 5, "/Yi &", "/Іи ї"),
            (b"srp", 0, "Q[", "ЌЋ"),
            (b"ell", 7, "Jaj\u{5c}; RA Rm<", "Κακά; Ά \u{384}ν«"),
        ] {
            let found = read(of(language), sent(national, &[(20, &boxed(text))], &[]));
            assert_eq!(found, (expected.to_owned(), 0), "{language:?}");
        }
        // A packet X/28/0 that asks for the Russian set, with Latin as the second one (code 1/B changes between them).
        let text = boxed("DA \u{1b}Yes #\u{1b}NET");
        let sets = (4 << 3 | 4) << 7 | (0b0_000_001 & 0xF) << 14;
        let sets = vec![sets, 0];
        let found = read(english(), sent(4, &[(20, &text)], &[(28, 0, sets.clone())]));
        assert_eq!(found, ("ДА Yes # НЕТ".to_owned(), 0));
        // The same for the whole magazine, before the page.
        let magazine = sent(4, &[], &[(29, 0, sets)]);
        let packets = [(0, magazine), (9, sent(4, &[(20, &boxed("DA"))], &[]))];
        let found = screens(PAGE, english(), packets.into_iter());
        assert_eq!(found[1].text, "ДА");
        // Hebrew is not read.
        assert_eq!(Language::of(b"heb"), None);
        let hebrew = vec![(10 << 3 | 5) << 7, 0];
        let found = read(
            english(),
            sent(5, &[(20, &boxed("1 aB"))], &[(28, 0, hebrew)]),
        );
        assert_eq!(found, ("1 〓〓".to_owned(), 2));
    }

    /// M6.1127: the characters that packets X/26 put in the place of those of the page.
    #[test]
    fn characters_are_added() {
        let at = |address: u32, mode: u32, data: u32| address | mode << 6 | data << 11;
        let text = format!("{BOX}e n o a l x{END}z");
        let additions = vec![
            at(40 + 20, 0x04, 0),
            at(2, 0x12, u32::from(b'e')),
            at(4, 0x14, u32::from(b'n')),
            at(6, 0x10, 0x2A),
            at(8, 0x0F, 0x71),
            at(10, 0x0F, 0x78),
            at(12, 0x1C, u32::from(b'x')),
            // Outside the box, and behind the end.
            at(15, 0x0F, 0x55),
            at(63, 0x1F, 0x7F),
            at(2, 0x0F, 0x55),
        ];
        let found = read(english(), sent(0, &[(20, &text)], &[(26, 0, additions)]));
        assert_eq!(found, ("é ñ @ æ ł x\u{332}".to_owned(), 0));
    }

    /// M6.1127: a page stays until it is sent again; another page of the magazine does not change it.
    #[test]
    fn pages_come_and_go() {
        let text = |text: &str| format!("{BOX}{text}{END}");
        let (one, two) = (text("One"), text("Two"));
        let other = packet(&[teletext::Page {
            magazine: 8,
            number: 0x89,
            control: subtitle(0),
            rows: &[(20, two.as_bytes())],
            additions: &[],
        }]);
        // Without C4 the rows that were sent before stay.
        let more = packet(&[teletext::Page {
            magazine: 8,
            number: 0x88,
            control: {
                let mut control = subtitle(0);
                control[0] = false;
                control
            },
            rows: &[(22, two.as_bytes())],
            additions: &[],
        }]);
        let packets = [
            (10, sent(0, &[(20, &one)], &[])),
            (20, other),
            (30, more),
            (40, sent(0, &[], &[])),
            (50, vec![0x99, 0x03, 0x2C]),
            (60, sent(0, &[(20, &two)], &[])),
        ];
        let found = screens(PAGE, english(), packets.into_iter());
        let found: Vec<_> = found
            .iter()
            .map(|screen| (screen.from, screen.text.as_str()))
            .collect();
        let expected = [(10, "One"), (30, "One\nTwo"), (40, ""), (60, "Two")];
        assert_eq!(found, expected);
    }

    /// M6.1127: broken packets (AGENTS.md rule 1): no panic.
    #[test]
    fn broken_packets_do_no_harm() {
        let text = format!("{BOX}{TALL}\u{1b}\u{18}abc{END}");
        let values = vec![0x3_FFFF, 60 | 4 << 6, 39 | 0x1F << 6 | 0x41 << 11];
        let additions = [
            (26, 0, values.clone()),
            (28, 4, vec![0, 0]),
            (29, 0, values),
        ];
        let whole = sent(7, &[(1, &text), (24, &text)], &additions);
        disccraft_test_support::hostile::for_each_variant(&whole, 3000, |_, variant| {
            let packets = [
                (0, whole.clone()),
                (i64::MAX, variant.to_vec()),
                (i64::MIN, variant.to_vec()),
            ];
            let found = screens(PAGE, english(), packets.into_iter());
            let _ = crate::captions::captions(found, i64::MAX);
        });
    }

    /// M6.1127: the pages that say they are subtitles, each with its language; and what language that is.
    #[test]
    fn subtitle_pages_say_what_they_are() {
        let mut news = subtitle(1);
        news[2] = false;
        let page = |magazine, number, control| teletext::Page {
            magazine,
            number,
            control,
            rows: &[],
            additions: &[],
        };
        let data = packet(&[
            page(1, 0x00, news),
            page(1, 0x50, subtitle(4)),
            page(8, 0x88, subtitle(1)),
            page(8, 0xFF, subtitle(1)),
        ]);
        let french = Page {
            magazine: 1,
            number: 0x50,
        };
        let found: Vec<_> = subtitle_headers(&data).collect();
        assert_eq!(found, [(french, 4), (PAGE, 1)]);
        for (programme, national, page) in [
            (b"deu", 1, b"deu"),
            (b"ger", 1, b"ger"),
            (b"deu", 4, b"fra"),
            (b"fra", 1, b"deu"),
            (b"eng", 3, b"ita"),
            (b"dut", 0, b"dut"),
            // (Numbers of another group of sets.)
            (b"pol", 1, b"pol"),
            (b"ara", 4, b"ara"),
        ] {
            assert_eq!(Language::of_page(*programme, national), *page);
        }
    }
}
