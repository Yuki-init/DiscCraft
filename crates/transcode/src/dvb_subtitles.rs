//! M6.1125: DVB subtitles, the pictures that European broadcasts send beside a programme, as a Blu-ray's `.sup`.
//!
//! From ETSI EN 300 743 V1.6.1, which DVB gives out free as BlueBook A009 (November 2017): 5.1 (epochs, display sets,
//! pages that time out), 7.2 (the segments: display definition 7.2.1, page composition 7.2.2, region composition 7.2.3,
//! CLUT definition 7.2.4, object data 7.2.5 with the pixel codes of 7.2.5.2 and the bitmaps of 7.2.5.3) and 10 (the
//! colours a decoder has before any are sent). The filters of those bitmaps' lines are PNG's (W3C's recommendation).
//! No other implementation's source was read.
//!
//! What a display set does to the screen is done here as a decoder does it: regions keep their pixels until their epoch
//! ends, sets say what changes. After each set the screen is taken as one picture (the smallest rectangle that holds what
//! can be seen) with its own colours; it stays until the next set's time, or as long as its page says it may. Sets that
//! are sent again, so that a receiver switched on later has them, make nothing new.

use std::collections::BTreeMap;

use disccraft_pgs::{PaletteEntry, PgsError, Subtitle, TimedSegment};

use crate::embedded_subtitles::{MAX_CUES, MAX_TRACK, rgb_601};

/// What a PES packet of DVB subtitles starts with (7.1): the data identifier and the subtitle stream's number.
const PES_START: [u8; 2] = [0x20, 0x00];
/// What each segment starts with, and their types (Table 7).
const SEGMENT: u8 = 0x0F;
const PAGE: u8 = 0x10;
const REGION: u8 = 0x11;
const COLOURS: u8 = 0x12;
const OBJECT: u8 = 0x13;
const DISPLAY: u8 = 0x14;
/// The page state that starts an epoch: what was sent before is forgotten.
const MODE_CHANGE: u8 = 2;
/// The page state of a set that only says what changes; every other one has all that is shown.
const NORMAL_CASE: u8 = 0;
/// The frame of subtitles that do not say theirs (5.1.3), and the longest side one can have.
const SD_FRAME: (usize, usize) = (720, 576);
const LONGEST_SIDE: usize = 4096;
/// The most pixels the regions of an epoch have together.
const MAX_EPOCH_PIXELS: usize = LONGEST_SIDE * LONGEST_SIDE;
/// The most pixels that are filled, drawn and looked through for one track: some eight hours of HD subtitles that change
/// every second. What comes after is left out, so that no file can keep the program busy for long.
const MOST_WORK: u64 = 1 << 35;
/// A second, 90 kHz, and how long a last page without a time of its own is shown.
const SECOND: i64 = 90_000;
const LAST_SECONDS: i64 = 5;

/// A subtitle service in a stream: its own page, and the one with what it shares with others (the subtitling descriptor's
/// composition and ancillary page ids).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Service {
    pub(crate) composition: u16,
    pub(crate) ancillary: u16,
}

/// A page on the screen: from when on and at most how long (90 kHz), and which picture it is (`None`: an empty one).
struct Shown {
    from: i64,
    stays: Option<i64>,
    picture: Option<usize>,
}

/// The subtitles of `service` as a `.sup` file; `None` when it shows none. `packets`: the payloads of the stream's PES
/// packets, each with its time (90 kHz from the video's start).
///
/// # Errors
///
/// When the pictures cannot be written as PGS.
pub(crate) fn sup(
    service: Service,
    packets: impl Iterator<Item = (i64, Vec<u8>)>,
) -> Result<Option<Vec<u8>>, PgsError> {
    let (pictures, times) = pictures(service, packets);
    let mut segments: Vec<TimedSegment> = Vec::new();
    for (at, (start, end, picture)) in times.iter().enumerate() {
        // (A `.sup`'s times have 32 bits.)
        if *end > u64::from(u32::MAX) {
            break;
        }
        let Some(picture) = pictures.get(*picture) else {
            continue;
        };
        let (width, height) = picture.frame;
        let subtitle = picture.subtitle(*start, *end)?;
        let mut sets = disccraft_pgs::encode_subtitles(&[subtitle], width, height)?;
        // The next one takes its place: the screen is not cleared between them.
        if times.get(at + 1).is_some_and(|(next, ..)| next == end) {
            sets.retain(|segment| segment.pts < *end);
        }
        segments.extend(sets);
    }
    disccraft_pgs::number_compositions(segments.iter_mut().map(|segment| &mut segment.data));
    Ok((!segments.is_empty()).then(|| disccraft_pgs::to_sup(&segments)))
}

/// What `service` shows: its pictures, and from when to when each is on the screen ([`times`]).
fn pictures(
    service: Service,
    packets: impl Iterator<Item = (i64, Vec<u8>)>,
) -> (Vec<Picture>, Vec<(u64, u64, usize)>) {
    let mut decoder = Decoder::new(service);
    let mut pictures: Vec<Picture> = Vec::new();
    let mut pages: Vec<Shown> = Vec::new();
    let mut bytes = 0usize;
    let mut packets = packets.peekable();
    while let Some((from, first)) = packets.next() {
        // (Packets of one time are one display set: one holds at most 64 KiB.)
        let mut set = decoder.own_segments(&first);
        while let Some((_, more)) = packets.next_if(|(next, _)| *next == from) {
            set.extend(decoder.own_segments(&more));
        }
        let picture = match decoder.take(set) {
            None => continue,
            Some(Changed::Nothing) => pages.last().and_then(|page| page.picture),
            Some(Changed::Screen(None)) => None,
            Some(Changed::Screen(Some(picture))) => {
                if pictures.last() != Some(&picture) {
                    bytes = bytes.saturating_add(picture.runs.len());
                    pictures.push(picture);
                }
                pictures.len().checked_sub(1)
            }
        };
        pages.push(Shown {
            from,
            stays: decoder.stays(),
            picture,
        });
        if bytes > MAX_TRACK || pictures.len() >= MAX_CUES || decoder.work > MOST_WORK {
            break;
        }
    }
    // (A clock that is set back: they come in the order of their times.)
    pages.sort_by_key(|page| page.from);
    let times = times(&pages);
    (pictures, times)
}

/// From when to when each picture is shown (90 kHz), by the `pages` in the order of their times: up to the next page, or
/// as long as its own may stay; as one while it is sent again.
fn times(pages: &[Shown]) -> Vec<(u64, u64, usize)> {
    let mut times: Vec<(u64, u64, usize)> = Vec::new();
    for (at, page) in pages.iter().enumerate() {
        let next = pages.get(at + 1).map(|next| next.from);
        let longest = match (page.stays, next) {
            (Some(stays), _) => page.from.saturating_add(stays),
            (None, Some(_)) => i64::MAX,
            (None, None) => page.from.saturating_add(LAST_SECONDS * SECOND),
        };
        let until = longest.min(next.unwrap_or(i64::MAX));
        // (What is over before the video starts is not shown.)
        let from = u64::try_from(page.from).unwrap_or(0);
        let until = u64::try_from(until).unwrap_or(0);
        let Some(picture) = page.picture.filter(|_| until > from) else {
            continue;
        };
        match times.last_mut() {
            Some((_, end, same)) if *end == from && *same == picture => *end = until,
            _ => times.push((from, until, picture)),
        }
    }
    times
}

/// What can be seen on the screen: the smallest rectangle that holds it, where in which frame.
#[derive(Debug, PartialEq, Eq)]
struct Picture {
    frame: (u16, u16),
    at: (u16, u16),
    size: (u16, u16),
    palette: Vec<PaletteEntry>,
    /// Its pixels as a Blu-ray's run-length codes (a recording's pictures are all held at once).
    runs: Vec<u8>,
}

impl Picture {
    fn subtitle(&self, start: u64, end: u64) -> Result<Subtitle, PgsError> {
        let (width, height) = self.size;
        Ok(Subtitle {
            start,
            end,
            x: self.at.0,
            y: self.at.1,
            width,
            height,
            pixels: disccraft_pgs::rle_decode(width, height, &self.runs)?,
            palette: self.palette.clone(),
            forced: false,
        })
    }
}

/// What a display set did.
enum Changed {
    /// It was the one before it once more.
    Nothing,
    /// What is on the screen now.
    Screen(Option<Picture>),
}

/// A segment: its type, its page and its contents.
type Segment = (u8, u16, Vec<u8>);

/// What a page is drawn on: the frame's size, and where in it the window is that the regions' places are counted from.
#[derive(Clone, Copy)]
struct Display {
    size: (usize, usize),
    window: (usize, usize),
}

impl Default for Display {
    fn default() -> Self {
        Self {
            size: SD_FRAME,
            window: (0, 0),
        }
    }
}

/// How many bits a region's pixels have.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Depth {
    Two,
    Four,
    Eight,
}

/// A region and its pixels, line by line (the numbers of colours).
struct Region {
    width: usize,
    depth: Depth,
    colours: u8,
    pixels: Vec<u8>,
}

/// The colours of one number (red, green, blue, alpha): those for pixels of two, four and eight bits.
struct Clut {
    two: [[u8; 4]; 4],
    four: [[u8; 4]; 16],
    eight: [[u8; 4]; 256],
}

/// An object that a region has in a display set, and where in the region.
struct Placed {
    region: u8,
    object: u16,
    at: (usize, usize),
}

struct Decoder {
    service: Service,
    display: Display,
    /// How long a page stays when no other follows, seconds (0: the stream does not say).
    time_out: u8,
    /// The regions shown, and where.
    shown: Vec<(u8, usize, usize)>,
    regions: BTreeMap<u8, Region>,
    cluts: BTreeMap<u8, Clut>,
    /// Whether a set that has all that is shown has come: a recording can start anywhere.
    started: bool,
    /// The display set taken last.
    last: Vec<Segment>,
    /// The pixels gone through so far.
    work: u64,
}

impl Decoder {
    fn new(service: Service) -> Self {
        Self {
            service,
            display: Display::default(),
            time_out: 0,
            shown: Vec::new(),
            regions: BTreeMap::new(),
            cluts: BTreeMap::new(),
            started: false,
            last: Vec::new(),
            work: 0,
        }
    }

    /// How long the page on the screen stays at most, 90 kHz.
    fn stays(&self) -> Option<i64> {
        (self.time_out > 0).then(|| i64::from(self.time_out) * SECOND)
    }

    /// The whole segments of a PES packet's payload that are this service's.
    fn own_segments(&self, data: &[u8]) -> Vec<Segment> {
        let mut rest = data.strip_prefix(&PES_START).unwrap_or(data);
        let mut segments = Vec::new();
        while let Some((&[SEGMENT, kind, a, b, c, d], after)) = rest.split_first_chunk::<6>() {
            let length = usize::from(u16::from_be_bytes([c, d]));
            let Some((body, behind)) = after.split_at_checked(length) else {
                break;
            };
            let page = u16::from_be_bytes([a, b]);
            if page == self.service.composition || page == self.service.ancillary {
                segments.push((kind, page, body.to_vec()));
            }
            rest = behind;
        }
        segments
    }

    /// Does what the display set `set` says; `None` when there is nothing in it for this service.
    fn take(&mut self, set: Vec<Segment>) -> Option<Changed> {
        let says = |(kind, ..): &Segment| (PAGE..=DISPLAY).contains(kind);
        if !set.iter().any(says) {
            return None;
        }
        if set == self.last {
            return Some(Changed::Nothing);
        }
        let mut objects: BTreeMap<u16, &[u8]> = BTreeMap::new();
        let mut placed: Vec<Placed> = Vec::new();
        let mut display = None;
        for (kind, page, body) in &set {
            match *kind {
                DISPLAY => display = read_display(body),
                PAGE if *page == self.service.composition => {
                    let state = self.read_page(body);
                    self.started |= state.is_some_and(|state| state != NORMAL_CASE);
                    if state == Some(MODE_CHANGE) {
                        self.regions.clear();
                        self.cluts.clear();
                        // (Subtitles without a size of their own are of the standard's first editions.)
                        display = display.or_else(|| Some(Display::default()));
                    }
                }
                REGION => {
                    let _ = self.read_region(body, &mut placed);
                }
                COLOURS => {
                    let _ = self.read_colours(body);
                }
                OBJECT => {
                    if let Some((id, data)) = body.split_first_chunk::<2>() {
                        let _ = objects.insert(u16::from_be_bytes(*id), data);
                    }
                }
                _ => {}
            }
        }
        self.display = display.unwrap_or(self.display);
        for Placed { region, object, at } in placed {
            if self.work > MOST_WORK {
                break;
            }
            if let (Some(region), Some(data)) =
                (self.regions.get_mut(&region), objects.get(&object))
            {
                let work = region.draw(data, at).unwrap_or(0);
                self.work = self.work.saturating_add(work);
            }
        }
        self.last = set;
        // (Changes to what the recording does not have are not shown: half a line, in colours no one chose.)
        let whole = self.started
            || self.shown.iter().all(|(id, ..)| {
                let region = self.regions.get(id);
                region.is_some_and(|region| self.cluts.contains_key(&region.colours))
            });
        Some(Changed::Screen(whole.then(|| self.picture()).flatten()))
    }

    /// A page composition segment (7.2.2); its state.
    fn read_page(&mut self, body: &[u8]) -> Option<u8> {
        let (&[time_out, flags], mut regions) = body.split_first_chunk::<2>()?;
        self.time_out = time_out;
        self.shown.clear();
        while let Some((&[region, _, a, b, c, d], rest)) = regions.split_first_chunk::<6>() {
            let place = |high, low| usize::from(u16::from_be_bytes([high, low]));
            self.shown.push((region, place(a, b), place(c, d)));
            regions = rest;
        }
        Some(flags >> 2 & 3)
    }

    /// A region composition segment (7.2.3): the region's size and colours, filled when it is new or says so, and the
    /// objects to put into it.
    fn read_region(&mut self, body: &[u8], placed: &mut Vec<Placed>) -> Option<()> {
        let (&[id, flags, w1, w2, h1, h2, depth, colours, eight, others], mut objects) =
            body.split_first_chunk::<10>()?;
        let width = usize::from(u16::from_be_bytes([w1, w2]));
        let height = usize::from(u16::from_be_bytes([h1, h2]));
        let (depth, background) = match depth >> 2 & 7 {
            1 => (Depth::Two, others >> 2 & 3),
            2 => (Depth::Four, others >> 4),
            3 => (Depth::Eight, eight),
            _ => return None,
        };
        if !(1..=LONGEST_SIDE).contains(&width) || !(1..=LONGEST_SIDE).contains(&height) {
            return None;
        }
        let size = width * height;
        let known = self.regions.get(&id).is_some_and(|region| {
            region.width == width && region.pixels.len() == size && region.depth == depth
        });
        if !known || flags & 0x08 != 0 {
            let others = self.regions.iter().filter(|(other, _)| **other != id);
            let taken: usize = others.map(|(_, region)| region.pixels.len()).sum();
            if taken.saturating_add(size) > MAX_EPOCH_PIXELS || self.work > MOST_WORK {
                return None;
            }
            self.work = self.work.saturating_add(size as u64);
            let region = Region {
                width,
                depth,
                colours,
                pixels: vec![background; size],
            };
            let _ = self.regions.insert(id, region);
        } else if let Some(region) = self.regions.get_mut(&id) {
            region.colours = colours;
        }
        while let Some((&[a, b, c, d, e, f], mut rest)) = objects.split_first_chunk::<6>() {
            let place = |high: u8, low| usize::from(u16::from_be_bytes([high & 0x0F, low]));
            match (c >> 6, c >> 4 & 3) {
                // A picture that the stream itself brings.
                (0, 0) => placed.push(Placed {
                    region: id,
                    object: u16::from_be_bytes([a, b]),
                    at: (place(c, d), place(e, f)),
                }),
                // Characters, with their two colours: of a table that a broadcaster and its receivers' makers agree on.
                (1 | 2, _) => rest = rest.get(2..).unwrap_or_default(),
                _ => {}
            }
            objects = rest;
        }
        Some(())
    }

    /// A CLUT definition segment (7.2.4).
    fn read_colours(&mut self, body: &[u8]) -> Option<()> {
        let (&[id, _], mut entries) = body.split_first_chunk::<2>()?;
        let clut = self.cluts.entry(id).or_insert_with(Clut::before_any);
        while let Some((&[entry, flags], rest)) = entries.split_first_chunk::<2>() {
            let ([y, cr, cb, t], rest) = if flags & 1 == 1 {
                let (values, rest) = rest.split_first_chunk::<4>()?;
                (*values, rest)
            } else {
                // The upper bits alone: six of Y, four of each colour difference, two of the transparency.
                let (&[a, b], rest) = rest.split_first_chunk::<2>()?;
                (
                    [a & 0xFC, a << 6 | b >> 2 & 0x30, b << 2 & 0xF0, b << 6],
                    rest,
                )
            };
            entries = rest;
            let colour = if y == 0 {
                [0; 4]
            } else {
                let [r, g, b] = rgb_601([y, cr, cb]);
                // T counts from opaque up to one before nothing at all.
                [r, g, b, 255 - t]
            };
            let entry = usize::from(entry);
            let own = [
                (0x80, clut.two.get_mut(entry)),
                (0x40, clut.four.get_mut(entry)),
                (0x20, clut.eight.get_mut(entry)),
            ];
            for (_, own) in own.into_iter().filter(|(flag, _)| flags & flag != 0) {
                if let Some(own) = own {
                    *own = colour;
                }
            }
        }
        Some(())
    }

    /// What can be seen on the screen.
    fn picture(&mut self) -> Option<Picture> {
        let (frame_width, frame_height) = self.display.size;
        let default = Clut::before_any();
        // Each region shown with its colours, and where it starts in the frame.
        let shown: Vec<(&Region, &[[u8; 4]], usize, usize)> = self
            .shown
            .iter()
            .filter_map(|(id, x, y)| {
                let region = self.regions.get(id)?;
                let clut = self.cluts.get(&region.colours).unwrap_or(&default);
                let colours: &[[u8; 4]] = match region.depth {
                    Depth::Two => &clut.two,
                    Depth::Four => &clut.four,
                    Depth::Eight => &clut.eight,
                };
                let (left, top) = self.display.window;
                Some((region, colours, x + left, y + top))
            })
            .collect();
        let pixels: usize = shown.iter().map(|(region, ..)| region.pixels.len()).sum();
        self.work = self.work.saturating_add(pixels as u64);
        if self.work > MOST_WORK {
            return None;
        }
        // Where something can be seen, and how many pixels have which colour.
        let (mut left, mut right) = (frame_width, 0);
        let (mut top, mut bottom) = (frame_height, 0);
        let mut counts: BTreeMap<[u8; 4], u64> = BTreeMap::new();
        for (region, colours, x, y) in &shown {
            let mut seen = [false; 256];
            for (seen, colour) in seen.iter_mut().zip(*colours) {
                *seen = colour[3] > 0;
            }
            let is_seen = |pixel: &u8| seen.get(usize::from(*pixel)) == Some(&true);
            let mut found = [0u64; 256];
            for (line, y) in region
                .lines(frame_width.saturating_sub(*x))
                .zip(*y..frame_height)
            {
                let Some(first) = line.iter().position(is_seen) else {
                    continue;
                };
                let last = line.iter().rposition(is_seen).unwrap_or(first);
                (left, right) = (left.min(x + first), right.max(x + last + 1));
                (top, bottom) = (top.min(y), bottom.max(y + 1));
                for pixel in line {
                    if let Some(count) = found.get_mut(usize::from(*pixel)) {
                        *count += 1;
                    }
                }
            }
            for ((colour, count), seen) in colours.iter().zip(found).zip(seen) {
                if count > 0 && seen {
                    *counts.entry(*colour).or_default() += count;
                }
            }
        }
        if left >= right || top >= bottom {
            return None;
        }
        // A Blu-ray's palette has 255 colours beside the one that cannot be seen.
        let colours: Vec<([u8; 4], u64)> = counts.into_iter().collect();
        let (kept, becomes) = disccraft_project::reduce_colors(&colours, 255);
        let numbers: BTreeMap<[u8; 4], u8> = colours
            .iter()
            .zip(becomes)
            .filter_map(|((colour, _), at)| Some((*colour, u8::try_from(at + 1).ok()?)))
            .collect();
        let (width, height) = (right - left, bottom - top);
        let mut pixels = vec![0u8; width * height];
        for (region, colours, x, y) in &shown {
            let own: Vec<u8> = colours
                .iter()
                .map(|colour| numbers.get(colour).copied().unwrap_or(0))
                .collect();
            // (What is left of the rectangle or above it cannot be seen.)
            let (skipped, start) = (left.saturating_sub(*x), x.saturating_sub(left));
            for (line, y) in region.lines(frame_width.saturating_sub(*x)).zip(*y..bottom) {
                let Some(row) = y.checked_sub(top).map(|row| row * width) else {
                    continue;
                };
                let line = line.iter().skip(skipped);
                let row = pixels.get_mut(row..row + width).unwrap_or_default();
                for (to, pixel) in row.iter_mut().skip(start).zip(line) {
                    let number = own.get(usize::from(*pixel)).copied().unwrap_or(0);
                    if number > 0 {
                        *to = number;
                    }
                }
            }
        }
        let pair = |(a, b): (usize, usize)| Some((u16::try_from(a).ok()?, u16::try_from(b).ok()?));
        let frame = pair(self.display.size)?;
        let size = pair((width, height))?;
        let palette = std::iter::once(&[0; 4]).chain(&kept);
        Some(Picture {
            frame,
            at: pair((left, top))?,
            size,
            palette: (0u8..=255)
                .zip(palette)
                .map(|(id, colour)| disccraft_pgs::rgba_to_entry(id, *colour, frame.1))
                .collect(),
            runs: disccraft_pgs::rle_encode(size.0, size.1, &pixels).ok()?,
        })
    }
}

/// A display definition segment (7.2.1).
fn read_display(body: &[u8]) -> Option<Display> {
    let (&[flags, w1, w2, h1, h2], window) = body.split_first_chunk::<5>()?;
    let place = |high, low| usize::from(u16::from_be_bytes([high, low]));
    let size = (place(w1, w2) + 1, place(h1, h2) + 1);
    if size.0 > LONGEST_SIDE || size.1 > LONGEST_SIDE {
        return None;
    }
    let window = match window.first_chunk::<8>() {
        Some(&[a, b, _, _, c, d, ..]) if flags & 0x08 != 0 => (place(a, b), place(c, d)),
        _ => (0, 0),
    };
    Some(Display { size, window })
}

impl Region {
    /// The region's lines, each as far as `most` pixels.
    fn lines(&self, most: usize) -> impl Iterator<Item = &[u8]> {
        let width = self.width.min(most);
        self.pixels
            .chunks_exact(self.width.max(1))
            .map(move |line| line.get(..width).unwrap_or_default())
    }

    /// Puts the object `data` (an object data segment after its id, 7.2.5) into the region at `at`; how many pixels and
    /// codes were gone through.
    fn draw(&mut self, data: &[u8], (x, y): (usize, usize)) -> Option<u64> {
        let (&flags, data) = data.split_first()?;
        // Colour 1 may stand for what is there already.
        let hole = flags & 0x02 != 0;
        match flags >> 2 & 3 {
            // The first, third, ... lines and the others.
            0 => {
                let (&[a, b, c, d], data) = data.split_first_chunk::<4>()?;
                let upper = usize::from(u16::from_be_bytes([a, b]));
                let (upper, rest) = data.split_at_checked(upper)?;
                let lower = match usize::from(u16::from_be_bytes([c, d])) {
                    0 => upper,
                    length => rest.get(..length)?,
                };
                let work = self.draw_field(upper, (x, y), hole);
                Some(work + self.draw_field(lower, (x, y + 1), hole))
            }
            2 => self.draw_bitmap(data, (x, y), hole),
            _ => None,
        }
    }

    /// Every other line of an object, from line `y` on (7.2.5.1).
    fn draw_field(&mut self, mut data: &[u8], (x, mut y): (usize, usize), hole: bool) -> u64 {
        let mut two_to_four = [0x0, 0x7, 0x8, 0xF];
        let mut two_to_eight = [0x00, 0x77, 0x88, 0xFF];
        let mut four_to_eight: [u8; 16] = std::array::from_fn(|code| (code * 0x11) as u8);
        let mut column = x;
        let mut work = 0u64;
        while let Some((&kind, rest)) = data.split_first() {
            work += 1;
            data = rest;
            match kind {
                0x10..=0x12 => {
                    let table: Option<&[u8]> = match (kind, self.depth) {
                        (0x10, Depth::Four) => Some(&two_to_four),
                        (0x10, Depth::Eight) => Some(&two_to_eight),
                        (0x11, Depth::Eight) => Some(&four_to_eight),
                        _ => None,
                    };
                    let mut codes = Codes { data: rest, at: 0 };
                    while let Some((count, code)) = codes.run(kind) {
                        let colour =
                            table.map_or(Some(code), |table| table.get(usize::from(code)).copied());
                        let colour = colour.filter(|colour| !hole || *colour != 1);
                        work += 1 + colour.map_or(0, |colour| self.put((column, y), count, colour));
                        column = column.saturating_add(count);
                    }
                    data = rest.get(codes.at.div_ceil(8)..).unwrap_or_default();
                }
                0x20 => {
                    if let Some((&[a, b], rest)) = rest.split_first_chunk::<2>() {
                        two_to_four = [a >> 4, a & 15, b >> 4, b & 15];
                        data = rest;
                    }
                }
                0x21 => {
                    if let Some((table, rest)) = rest.split_first_chunk::<4>() {
                        two_to_eight = *table;
                        data = rest;
                    }
                }
                0x22 => {
                    if let Some((table, rest)) = rest.split_first_chunk::<16>() {
                        four_to_eight = *table;
                        data = rest;
                    }
                }
                // The line is over.
                0xF0 => (column, y) = (x, y.saturating_add(2)),
                _ => {}
            }
        }
        work
    }

    /// Gives `count` pixels from `x`, `y` on a colour, those that are in the region; how many they are.
    fn put(&mut self, (x, y): (usize, usize), count: usize, colour: u8) -> u64 {
        let line = y.saturating_mul(self.width);
        let end = x.saturating_add(count).min(self.width);
        let pixels = line.saturating_add(x)..line.saturating_add(end);
        // (None when it starts right of the region, or below it.)
        let pixels = self.pixels.get_mut(pixels).unwrap_or_default();
        pixels.fill(colour);
        pixels.len() as u64
    }

    /// A whole bitmap (7.2.5.3): the colours' numbers of a PNG file's picture, its lines filtered and compressed.
    fn draw_bitmap(&mut self, data: &[u8], (x, y): (usize, usize), hole: bool) -> Option<u64> {
        let (&[w1, w2, h1, h2, l1, l2], data) = data.split_first_chunk::<6>()?;
        let width = usize::from(u16::from_be_bytes([w1, w2]));
        let height = usize::from(u16::from_be_bytes([h1, h2]));
        let data = data.get(..usize::from(u16::from_be_bytes([l1, l2])))?;
        if !(1..=LONGEST_SIDE).contains(&width) || height > LONGEST_SIDE {
            return None;
        }
        let size = (width + 1) * height;
        let lines = miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(data, size).ok()?;
        let mut above = vec![0u8; width];
        for (line, y) in lines.chunks_exact(width + 1).zip(y..) {
            let (&filter, line) = line.split_first()?;
            let (mut left, mut above_left) = (0u8, 0u8);
            for ((value, above), x) in line.iter().zip(&mut above).zip(x..) {
                let guess = match filter {
                    0 => 0,
                    1 => left,
                    2 => *above,
                    3 => left.midpoint(*above),
                    4 => paeth(left, *above, above_left),
                    _ => return None,
                };
                above_left = *above;
                left = value.wrapping_add(guess);
                *above = left;
                if !hole || left != 1 {
                    let _ = self.put((x, y), 1, left);
                }
            }
        }
        Some(lines.len() as u64)
    }
}

/// PNG's fourth filter: of the pixels left, above and above left the one nearest to left + above - above left.
fn paeth(left: u8, above: u8, above_left: u8) -> u8 {
    let [a, b, c] = [left, above, above_left].map(i32::from);
    let guess = a + b - c;
    let [a, b, c] = [a, b, c].map(|value| guess.abs_diff(value));
    if a <= b && a <= c {
        left
    } else if b <= c {
        above
    } else {
        above_left
    }
}

/// The codes of pixels, bit by bit.
struct Codes<'a> {
    data: &'a [u8],
    /// The bits read.
    at: usize,
}

impl Codes<'_> {
    fn take(&mut self, count: usize) -> Option<u8> {
        let mut value = 0;
        for _ in 0..count {
            let byte = self.data.get(self.at / 8)?;
            value = value << 1 | byte >> (7 - self.at % 8) & 1;
            self.at += 1;
        }
        Some(value)
    }

    /// `least` pixels and as many more as the next `bits` say, then their code of `depth` bits.
    fn long(&mut self, least: usize, bits: usize, depth: usize) -> Option<(usize, u8)> {
        let more = usize::from(self.take(bits)?);
        Some((least + more, self.take(depth)?))
    }

    /// The next pixels of a string of codes of the type `kind` (7.2.5.2): how many, and their code. `None` at its end.
    fn run(&mut self, kind: u8) -> Option<(usize, u8)> {
        let depth = match kind {
            0x10 => 2,
            0x11 => 4,
            _ => 8,
        };
        let code = self.take(depth)?;
        if code != 0 {
            return Some((1, code));
        }
        let long = self.take(1)? == 1;
        match (depth, long) {
            (2, true) => self.long(3, 3, 2),
            (2, false) => {
                if self.take(1)? == 1 {
                    return Some((1, 0));
                }
                match self.take(2)? {
                    0 => None,
                    1 => Some((2, 0)),
                    2 => self.long(12, 4, 2),
                    _ => self.long(29, 8, 2),
                }
            }
            (4, false) => match self.take(3)? {
                0 => None,
                more => Some((2 + usize::from(more), 0)),
            },
            (4, true) => {
                if self.take(1)? == 0 {
                    return self.long(4, 2, 4);
                }
                match self.take(2)? {
                    0 => Some((1, 0)),
                    1 => Some((2, 0)),
                    2 => self.long(9, 4, 4),
                    _ => self.long(25, 8, 4),
                }
            }
            (_, false) => match self.take(7)? {
                0 => None,
                count => Some((usize::from(count), 0)),
            },
            (_, true) => self.long(0, 7, 8),
        }
    }
}

impl Clut {
    /// The colours that are there before any are sent (10.1 to 10.3).
    fn before_any() -> Self {
        // Red, green and blue of the bits of `entry` from `first` on (the lowest is red's), each worth `value`.
        let parts = |entry: usize, first: usize, value: u16| {
            [0, 1, 2].map(|colour| {
                let on = entry >> (first + colour) & 1 == 1;
                if on { value } else { 0 }
            })
        };
        let colour = |parts: [[u16; 3]; 2], more: u16, alpha: u8| {
            let [low, high] = parts;
            let [r, g, b] = [0, 1, 2].map(|at: usize| {
                let of = |part: &[u16; 3]| part.get(at).copied().unwrap_or(0);
                u8::try_from(of(&low) + of(&high) + more).unwrap_or(255)
            });
            [r, g, b, alpha]
        };
        let none = [0; 3];
        Self {
            two: [
                [0; 4],
                [255, 255, 255, 255],
                [0, 0, 0, 255],
                [127, 127, 127, 255],
            ],
            four: std::array::from_fn(|entry| match entry {
                0 => [0; 4],
                1..=7 => colour([parts(entry, 0, 255), none], 0, 255),
                _ => colour([parts(entry, 0, 127), none], 0, 255),
            }),
            eight: std::array::from_fn(|entry| {
                let (full, half) = (
                    [parts(entry, 0, 85), parts(entry, 4, 170)],
                    [parts(entry, 0, 43), parts(entry, 4, 85)],
                );
                // (The top bit and the fifth one say which of the four kinds it is.)
                match (entry >> 7 & 1, entry >> 3 & 1) {
                    _ if entry == 0 => [0; 4],
                    (0, 0) if entry < 8 => colour([parts(entry, 0, 255), none], 0, 63),
                    (0, 0) => colour(full, 0, 255),
                    (0, _) => colour(full, 0, 127),
                    (_, 0) => colour(half, 127, 255),
                    _ => colour(half, 0, 255),
                }
            }),
        }
    }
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

    const OWN: u16 = 3;
    const SHARED: u16 = 7;
    const SERVICE: Service = Service {
        composition: OWN,
        ancillary: SHARED,
    };
    const WHITE: [u8; 4] = [255; 4];

    fn segment(kind: u8, page: u16, body: &[u8]) -> Vec<u8> {
        let length = u16::try_from(body.len()).unwrap();
        let mut segment = vec![SEGMENT, kind];
        segment.extend_from_slice(&page.to_be_bytes());
        segment.extend_from_slice(&length.to_be_bytes());
        segment.extend_from_slice(body);
        segment
    }

    /// A page that shows `regions` (each with its place) for `time_out` seconds at most.
    fn page(time_out: u8, state: u8, regions: &[(u8, u16, u16)]) -> Vec<u8> {
        let mut body = vec![time_out, state << 2];
        for (region, x, y) in regions {
            body.extend_from_slice(&[*region, 0]);
            body.extend_from_slice(&x.to_be_bytes());
            body.extend_from_slice(&y.to_be_bytes());
        }
        segment(PAGE, OWN, &body)
    }

    /// Region `id` with pixels of `bits` bits, filled with `background` when there is one, with `objects` at their places.
    fn region(
        id: u8,
        (width, height): (u16, u16),
        (bits, background): (u8, Option<u8>),
        objects: &[(u16, u16, u16)],
    ) -> Vec<u8> {
        let mut body = vec![id, if background.is_some() { 8 } else { 0 }];
        body.extend_from_slice(&width.to_be_bytes());
        body.extend_from_slice(&height.to_be_bytes());
        let depth = match bits {
            2 => 1,
            4 => 2,
            _ => 3,
        };
        let colour = background.unwrap_or(0);
        body.extend_from_slice(&[
            depth << 5 | depth << 2,
            id,
            colour,
            colour << 4 | (colour & 3) << 2,
        ]);
        for (object, x, y) in objects {
            body.extend_from_slice(&object.to_be_bytes());
            body.extend_from_slice(&x.to_be_bytes());
            body.extend_from_slice(&y.to_be_bytes());
        }
        segment(REGION, OWN, &body)
    }

    /// Runs of pixels as a string of codes with `bits` bits a pixel, in the shortest form there is for each (7.2.5.2), with
    /// the type before it and its end behind it.
    fn string(bits: usize, runs: &[(usize, u8)]) -> Vec<u8> {
        let mut out = String::new();
        for (count, code) in runs {
            let mut left = *count;
            while left > 0 {
                let (taken, text) = code_of(bits, left, *code);
                out.push_str(&text);
                left -= taken;
            }
        }
        out.push_str(match bits {
            2 => "000000",
            4 => "00000000",
            _ => "0000000000000000",
        });
        let kind = match bits {
            2 => 0x10,
            4 => 0x11,
            _ => 0x12,
        };
        let bytes = out.as_bytes().chunks(8).map(|bits| {
            let bits = format!("{:0<8}", std::str::from_utf8(bits).unwrap());
            u8::from_str_radix(&bits, 2).unwrap()
        });
        std::iter::once(kind).chain(bytes).collect()
    }

    fn code_of(bits: usize, left: usize, code: u8) -> (usize, String) {
        match (bits, left, code) {
            (2, 1, 0) => (1, "0001".to_owned()),
            (2, 2 | 11 | 28, 0) => (2, "000001".to_owned()),
            (2, 3..=10, _) => (left, format!("001{:03b}{code:02b}", left - 3)),
            (2, 12..=27, _) => (left, format!("000010{:04b}{code:02b}", left - 12)),
            (2, 29.., _) => {
                let count = left.min(284);
                (count, format!("000011{:08b}{code:02b}", count - 29))
            }
            (4, 1, 0) => (1, "00001100".to_owned()),
            (4, 2, 0) => (2, "00001101".to_owned()),
            (4, 3..=9, 0) => (left, format!("00000{:03b}", left - 2)),
            (4, 4..=7, _) => (left, format!("000010{:02b}{code:04b}", left - 4)),
            (4, 9, 1..) | (4, 10..=24, _) => (left, format!("00001110{:04b}{code:04b}", left - 9)),
            (4, 25.., _) => {
                let count = left.min(280);
                (count, format!("00001111{:08b}{code:04b}", count - 25))
            }
            (8, _, 0) => (left.min(127), format!("000000000{:07b}", left.min(127))),
            (8, 3.., _) => (
                left.min(127),
                format!("000000001{:07b}{code:08b}", left.min(127)),
            ),
            _ => (1, format!("{code:0bits$b}")),
        }
    }

    /// Object `id` of two fields (an empty second one: both have the first).
    fn object(id: u16, upper: &[u8], lower: &[u8]) -> Vec<u8> {
        let mut body = id.to_be_bytes().to_vec();
        body.push(0);
        for field in [upper, lower] {
            let length = u16::try_from(field.len()).unwrap();
            body.extend_from_slice(&length.to_be_bytes());
        }
        body.extend_from_slice(upper);
        body.extend_from_slice(lower);
        segment(OBJECT, OWN, &body)
    }

    fn packet(segments: &[Vec<u8>]) -> Vec<u8> {
        [&PES_START[..], &segments.concat(), &[0xFF]].concat()
    }

    /// The colour of a pixel of `picture` at `x`, `y` in the frame.
    fn at(picture: &Picture, (x, y): (u16, u16)) -> [u8; 4] {
        let subtitle = picture.subtitle(0, 1).unwrap();
        let (Some(x), Some(y)) = (x.checked_sub(subtitle.x), y.checked_sub(subtitle.y)) else {
            return [0; 4];
        };
        if x >= subtitle.width || y >= subtitle.height {
            return [0; 4];
        }
        let pixel = usize::from(y) * usize::from(subtitle.width) + usize::from(x);
        let entry = &subtitle.palette[usize::from(subtitle.pixels[pixel])];
        disccraft_pgs::entry_to_rgba(entry, picture.frame.1)
    }

    fn near(a: [u8; 4], b: [u8; 4]) -> bool {
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4)
    }

    /// Every length of run in each depth comes back as it was written.
    #[test]
    fn every_form_of_a_run_is_read() {
        for (kind, bits, codes) in [(0x10, 2, 4u8), (0x11, 4, 16), (0x12, 8, 255)] {
            for code in [0, 1, codes - 1] {
                for count in 1..=300 {
                    let string = string(bits, &[(count, code), (1, 2)]);
                    let mut codes = Codes {
                        data: &string[1..],
                        at: 0,
                    };
                    let mut pixels: Vec<u8> = Vec::new();
                    while let Some((count, code)) = codes.run(kind) {
                        pixels.resize(pixels.len() + count, code);
                    }
                    let mut expected = vec![code; count];
                    expected.push(2);
                    assert_eq!(pixels, expected, "{bits} {code} {count}");
                    assert_eq!(codes.at.div_ceil(8), string.len() - 1);
                }
            }
        }
    }

    /// M6.1125: two regions, one with pixels of four bits and one of two, drawn at their places with the colours the stream
    /// gives them (in full, and in their upper bits alone), and what is not drawn cannot be seen.
    #[test]
    fn regions_are_drawn_at_their_places() {
        let eight_bits = [1, 0x41, 235, 128, 128, 0, 2, 0x41, 81, 240, 90, 128];
        // (White again: Y 58 of 63, Cr and Cb 8 of 15, no transparency; and entry 1 with Y 0.)
        let upper_bits = [2, 0x80, 58 << 2 | 2, 8 << 2, 1, 0x80, 0, 0];
        let line = string(4, &[(10, 1), (5, 0), (5, 2)]);
        let other = string(4, &[(20, 2)]);
        let end = [0xF0];
        let set = packet(&[
            page(10, MODE_CHANGE, &[(0, 100, 400), (1, 200, 500)]),
            region(0, (40, 4), (4, Some(0)), &[(9, 4, 0)]),
            region(1, (12, 2), (2, Some(2)), &[]),
            segment(COLOURS, OWN, &[&[0, 0][..], &eight_bits].concat()),
            segment(COLOURS, SHARED, &[&[1, 0][..], &upper_bits].concat()),
            object(
                9,
                &[&line[..], &end, &line, &end].concat(),
                &[&other[..], &end, &other, &end].concat(),
            ),
            segment(0x80, OWN, &[]),
        ]);
        let (pictures, times) = pictures(SERVICE, [(90_000, set)].into_iter());
        assert_eq!(times, [(90_000, 990_000, 0)]);
        let picture = &pictures[0];
        assert_eq!(
            (picture.frame, picture.at, picture.size),
            ((720, 576), (104, 400), (108, 102))
        );
        let red = [254, 0, 0, 127];
        for (place, colour) in [
            ((104, 400), WHITE),
            ((113, 400), WHITE),
            ((114, 400), [0; 4]),
            ((119, 400), red),
            ((104, 401), red),
            ((123, 403), red),
            ((104, 402), WHITE),
            ((200, 500), [251, 251, 251, 255]),
            ((211, 501), [251, 251, 251, 255]),
            ((199, 500), [0; 4]),
        ] {
            assert!(
                near(at(picture, place), colour),
                "{place:?} {:?}",
                at(picture, place)
            );
        }
    }

    /// M6.1125: pixels of two and four bits in a region of eight go through the tables the object brings, or those that are
    /// there before; a hole leaves what is under it; and the colours no one sent are the standard's.
    #[test]
    fn pixels_of_fewer_bits_go_through_their_tables() {
        let mut strings = string(2, &[(1, 1), (1, 2)]);
        strings.extend([0x21, 0, 5, 1, 7]);
        strings.extend(string(2, &[(1, 1), (1, 2), (1, 3)]));
        strings.extend(string(4, &[(1, 8)]));
        strings.push(0x22);
        strings.extend((0..16).map(|code| code + 1));
        strings.extend(string(4, &[(1, 2)]));
        strings.extend(string(8, &[(1, 0x3F)]));
        strings.push(0xF0);
        let mut object = object(1, &strings, &[]);
        object[8] = 0x02;
        let set = packet(&[
            page(0, MODE_CHANGE, &[(2, 0, 0)]),
            region(2, (10, 2), (8, Some(0x10)), &[(1, 1, 0)]),
            object,
        ]);
        let mut decoder = Decoder::new(SERVICE);
        let set = decoder.own_segments(&set);
        assert!(decoder.take(set).is_some());
        let line = [0x10, 0x77, 0x88, 5, 0x10, 7, 0x88, 3, 0x3F, 0x10];
        assert_eq!(decoder.regions[&2].pixels, [line, line].concat());
        let clut = Clut::before_any();
        assert_eq!(clut.four[2], [0, 255, 0, 255]);
        assert_eq!(clut.four[9], [127, 0, 0, 255]);
        assert_eq!(clut.eight[0x04], [0, 0, 255, 63]);
        assert_eq!(clut.eight[0x77], WHITE);
        assert_eq!(clut.eight[0x79], [255, 170, 170, 127]);
        assert_eq!(clut.eight[0xF0], [212, 212, 212, 255]);
        assert_eq!(clut.eight[0x98], [85, 0, 0, 255]);
        assert_eq!(decoder.stays(), None);
    }

    /// M6.1125: a page stays until the next one, or as long as it may; one that is sent again goes on; one that changes a
    /// region alone keeps the rest; an epoch's start forgets it all.
    #[test]
    fn pages_follow_one_another() {
        let first = [
            page(5, MODE_CHANGE, &[(0, 0, 0)]),
            region(0, (8, 2), (4, Some(1)), &[]),
            region(1, (8, 2), (4, Some(2)), &[]),
        ];
        let white = [first.concat(), segment(0x80, OWN, &[])];
        let both = [page(5, 0, &[(0, 0, 0), (1, 0, 10)])];
        let moved = [page(5, 0, &[(1, 20, 10)])];
        let none = [page(5, 0, &[])];
        let gone = [page(5, MODE_CHANGE, &[(0, 0, 0)])];
        let sets: [(i64, &[Vec<u8>]); 10] = [
            (-1, &white),
            (1, &white),
            (3, &white),
            (4, &both),
            (5, &moved),
            (20, &both),
            (22, &none),
            (24, &both),
            (25, &gone),
            (26, &white),
        ];
        let packets = sets
            .into_iter()
            .map(|(second, set)| (second * SECOND, packet(set)));
        // (Another service's page between them does nothing.)
        let other = packet(&[segment(PAGE, 99, &[5, 8])]);
        let packets = packets.flat_map(|(time, set)| [(time, set), (time + 9, other.clone())]);
        let (pictures, times) = pictures(SERVICE, packets);
        let places: Vec<_> = pictures
            .iter()
            .map(|picture| (picture.at, picture.size))
            .collect();
        assert_eq!(
            places,
            [
                ((0, 0), (8, 2)),
                ((0, 0), (8, 12)),
                ((20, 10), (8, 2)),
                ((0, 0), (8, 12)),
                ((0, 0), (8, 2)),
            ]
        );
        let second = 90_000;
        let expected = [
            (0, 4, 0),
            (4, 5, 1),
            (5, 10, 2),
            (20, 22, 3),
            (24, 25, 3),
            (26, 31, 4),
        ];
        assert_eq!(
            times,
            expected.map(|(from, to, at)| (from * second, to * second, at))
        );
    }

    /// M6.1125: a recording that starts in the middle of an epoch shows nothing until a set has all of it: the change of
    /// a region whose rest was sent before has neither that nor its colours.
    #[test]
    fn half_a_page_at_the_start_is_not_shown() {
        let changes = |second: i64, state: u8, regions: &[Vec<u8>]| {
            let page = page(9, state, &[(0, 0, 0), (1, 0, 10)]);
            (
                second * SECOND,
                packet(&[vec![page], regions.to_vec()].concat()),
            )
        };
        let of = |id| region(id, (8, 2), (4, Some(1)), &[]);
        let colours = |id| segment(COLOURS, OWN, &[id, 0, 1, 0x41, 235, 128, 128, 0]);
        let start = [changes(1, 0, &[of(1)]), changes(2, 0, &[of(1), colours(1)])];
        let shown = |more| {
            let sets = start.iter().cloned().chain([more]);
            pictures(SERVICE, sets)
                .1
                .first()
                .map(|(from, ..)| *from / 90_000)
        };
        // All is sent again; or it has all come bit by bit.
        assert_eq!(shown(changes(3, 1, &[of(0), of(1)])), Some(3));
        assert_eq!(shown(changes(3, 0, &[of(0), colours(0)])), Some(3));
        assert_eq!(shown(changes(3, 0, &[of(0)])), None);
    }

    /// M6.1125: HD subtitles are placed in the frame that the stream names, and in its window; a display set in two packets
    /// is one; a bitmap of the standard's sixth version is drawn like the others.
    #[test]
    fn hd_subtitles_have_their_own_frame() {
        let display = |window: &[u16]| {
            let mut body = vec![if window.is_empty() { 0 } else { 8 }];
            for side in [1919u16, 1079].iter().chain(window) {
                body.extend_from_slice(&side.to_be_bytes());
            }
            segment(DISPLAY, OWN, &body)
        };
        // Four pixels and four lines, each with another filter: all lines are 1, 1, 2, 2.
        let lines = [
            [0, 1, 1, 2, 2],
            [1, 1, 0, 1, 0],
            [2, 0, 0, 0, 0],
            [4, 0, 0, 0, 0],
        ];
        let compressed = miniz_oxide::deflate::compress_to_vec_zlib(&lines.concat(), 6);
        let mut bitmap = vec![0, 5, 2 << 2, 0, 4, 0, 4, 0];
        bitmap.push(u8::try_from(compressed.len()).unwrap());
        bitmap.extend(compressed);
        let set = |window: &[u16], background| {
            [
                packet(&[
                    display(window),
                    page(0, MODE_CHANGE, &[(0, 960, 1000)]),
                    region(0, (20, 10), (8, Some(background)), &[(5, 2, 3)]),
                ]),
                packet(&[
                    segment(COLOURS, OWN, &[0, 0, 1, 0x21, 235, 128, 128, 0]),
                    segment(OBJECT, OWN, &bitmap),
                ]),
            ]
        };
        let [one, two] = set(&[], 0);
        let [three, four] = set(&[100, 819, 20, 595], 0x77);
        let sets = [(0, one), (0, two), (SECOND, three), (SECOND, four)];
        let (pictures, times) = pictures(SERVICE, sets.into_iter());
        // (The last one has no time out: five seconds.)
        assert_eq!(times, [(0, 90_000, 0), (90_000, 540_000, 1)]);
        let one = &pictures[0];
        assert_eq!(
            (one.frame, one.at, one.size),
            ((1920, 1080), (962, 1003), (4, 4))
        );
        for y in 1003..1007 {
            assert!(near(at(one, (963, y)), WHITE));
            assert!(near(at(one, (964, y)), [0, 255, 0, 63]));
        }
        let two = &pictures[1];
        assert_eq!((two.at, two.size), ((1060, 1020), (20, 10)));
    }

    /// M6.1125: what is shown is written as the segments of a `.sup`: the second picture takes the first one's place, then the
    /// screen is cleared.
    #[test]
    fn a_sup_has_each_picture_at_its_time() {
        let set = |colour, state| {
            packet(&[
                page(2, state, &[(0, 10, 10)]),
                region(0, (4, 4), (4, Some(colour)), &[]),
            ])
        };
        let sets = [
            (0, set(1, MODE_CHANGE)),
            (SECOND, set(2, 0)),
            (9 * SECOND, set(0, 0)),
        ];
        let sup = sup(SERVICE, sets.into_iter()).unwrap().unwrap();
        // Each segment's time and type.
        let mut rest = &sup[..];
        let mut found = Vec::new();
        while let Some((header, after)) = rest.split_first_chunk::<13>() {
            let time = u32::from_be_bytes([header[2], header[3], header[4], header[5]]);
            found.push((time, header[10]));
            let length = usize::from(u16::from_be_bytes([header[11], header[12]]));
            rest = &after[length..];
        }
        let shows = |time| [0x16, 0x17, 0x14, 0x15, 0x80].map(|kind| (time, kind));
        let clears = [0x16, 0x17, 0x80].map(|kind| (270_000, kind));
        assert_eq!(found, [&shows(0)[..], &shows(90_000), &clears].concat());
        assert_eq!(super::sup(SERVICE, std::iter::empty()).unwrap(), None);
    }

    /// M6.1125: broken packets (AGENTS.md rule 1): no panic, no hang, no more memory than an epoch may have.
    #[test]
    fn broken_packets_do_no_harm() {
        let line = [&string(4, &[(300, 1), (5, 0)])[..], &[0xF0]].concat();
        let set = packet(&[
            segment(DISPLAY, OWN, &[8, 7, 127, 4, 55, 0, 1, 7, 127, 0, 1, 4, 55]),
            page(5, MODE_CHANGE, &[(0, 0, 0), (1, 10, 500)]),
            region(0, (400, 4), (4, Some(0)), &[(9, 4, 0)]),
            region(1, (12, 2), (8, Some(2)), &[(9, 0, 0)]),
            segment(
                COLOURS,
                OWN,
                &[0, 0, 1, 0x41, 235, 128, 128, 0, 2, 0x40, 200, 12],
            ),
            object(9, &line.repeat(2), &[]),
        ]);
        disccraft_test_support::hostile::for_each_variant(&set, 3000, |_, variant| {
            let sets = [(0, set.clone()), (SECOND, variant.to_vec())];
            let found = sup(SERVICE, sets.into_iter());
            assert!(found.is_ok(), "{found:?}");
        });
        // Regions of 4096 x 4096 pixels, over and over, with the same object many times in each.
        let objects: Vec<(u16, u16, u16)> = (0..4000).map(|_| (9, 0, 0)).collect();
        let many: Vec<Vec<u8>> = (0..=255)
            .flat_map(|id| (0..4).map(move |_| id))
            .map(|id| region(id, (4096, 4096), (4, Some(1)), &[]))
            .collect();
        let mut decoder = Decoder::new(SERVICE);
        decoder.work = MOST_WORK - (1 << 26);
        let many = packet(&[
            page(5, MODE_CHANGE, &[(0, 0, 0)]),
            many.concat(),
            region(0, (4096, 4096), (4, Some(1)), &objects),
            object(9, &line.repeat(200), &[]),
        ]);
        let many = decoder.own_segments(&many);
        assert!(decoder.take(many).is_some());
        assert_eq!(decoder.regions.len(), 1);
        assert!(decoder.work < MOST_WORK + (1 << 26));
    }
}
