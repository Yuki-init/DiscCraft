//! The packets of a program stream's first bytes (ISO/IEC 13818-1 2.5.3, ISO/IEC 11172-1 2.4.3), and what a DVD's private
//! ones carry: the first byte of a private stream 1 packet's payload says which sound (or subpicture) it is of, and the
//! next three where in it the first frame starts.

/// The id of the packets of private stream 1: a DVD's Dolby Digital, DTS, LPCM and subpictures.
pub(crate) const PRIVATE: u8 = 0xBD;

/// Whether `head` starts with a pack.
pub(crate) fn is_program_stream(head: &[u8]) -> bool {
    head.starts_with(&[0, 0, 1, 0xBA])
}

/// The packets with a length in `head`, from its start, each with its id and from its start code on (the last one as far as
/// `head` goes). It is walked pack by pack and packet by packet: a start code met inside a packet's payload is passed over
/// with it.
pub(crate) fn packets(head: &[u8]) -> impl Iterator<Item = (u8, &[u8])> {
    let mut at = 0_usize;
    std::iter::from_fn(move || {
        loop {
            let rest = head.get(at..)?;
            at = at.checked_add(rest.windows(3).position(|window| window == [0, 0, 1])?)?;
            let packet = head.get(at..)?;
            let byte = |index: usize| packet.get(index).copied();
            let step = match byte(3)? {
                // The pack header: MPEG-2's 14 bytes and its stuffing, or MPEG-1's 12.
                0xBA if byte(4)? & 0xC0 == 0x40 => 14 + usize::from(byte(13).unwrap_or(0) & 0x07),
                0xBA => 12,
                // The end of the program stream.
                0xB9 => return None,
                // A packet with a length: the system header, a PES packet, padding.
                code @ 0xBB..=0xFF => {
                    let length = 6 + usize::from(u16::from_be_bytes([byte(4)?, byte(5)?]));
                    at = at.checked_add(length)?;
                    return Some((code, packet.get(..length).unwrap_or(packet)));
                }
                // Not a system start code: look further.
                _ => 3,
            };
            at = at.checked_add(step)?;
        }
    })
}

/// The number of the sound that the private stream 1 packet `packet` is of, and its bytes from the first frame that starts
/// in it on; `None` for one in which none starts.
pub(crate) fn private_sound(packet: &[u8]) -> Option<(u8, &[u8])> {
    let payload = crate::ts_streams::pes_payload(packet)?;
    let (&[number, _, high, low], sound) = payload.split_first_chunk::<4>()?;
    // (Counted from 1, behind itself; 0: none.)
    let first = usize::from(u16::from_be_bytes([high, low])).checked_sub(1)?;
    Some((number, sound.get(first..)?))
}
