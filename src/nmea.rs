//! AIS payloads as NMEA 0183 `!AIVDM` sentences: the six-bit armoring, splitting a long message
//! over several sentences, and the checksum.

/// Armored characters a sentence carries at most (keeps a sentence within NMEA's 82 characters).
const PER_SENTENCE: usize = 60;

/// A payload as six-bit armored text, and the fill bits added to make it whole characters.
pub fn armor(payload: &[u8]) -> (String, u8) {
    let bits = payload.len() * 8;
    let pad = ((6 - bits % 6) % 6) as u8;
    let mut out = String::with_capacity(bits.div_ceil(6));
    let bit = |i: usize| -> u8 { payload.get(i / 8).map_or(0, |b| (b >> (7 - i % 8)) & 1) };
    for c in 0..bits.div_ceil(6) {
        let v = (0..6).fold(0u8, |acc, k| (acc << 1) | bit(c * 6 + k));
        out.push((if v < 40 { v + 48 } else { v + 56 }) as char);
    }
    (out, pad)
}

/// Armored text back to a payload (its last `pad` bits dropped); None if a character isn't armor.
pub fn unarmor(text: &str, pad: u8) -> Option<Vec<u8>> {
    let mut bits = Vec::with_capacity(text.len() * 6);
    for ch in text.bytes() {
        let v = match ch {
            48..=87 => ch - 48,
            96..=119 => ch - 56,
            _ => return None,
        };
        (0..6).rev().for_each(|k| bits.push((v >> k) & 1));
    }
    bits.truncate(bits.len().saturating_sub(pad as usize));
    Some(bits.chunks(8).map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b) << (8 - c.len())).collect())
}

/// NMEA's checksum: the XOR of the characters between `!` and `*`.
pub fn checksum(body: &str) -> u8 {
    body.bytes().fold(0, |a, b| a ^ b)
}

/// `payload` as `!AIVDM` sentences heard on `channel` ('A' 161.975 MHz, 'B' 162.025 MHz). A message
/// longer than one sentence holds is split, with `seq` (0–9) tying its parts together.
pub fn sentences(payload: &[u8], channel: char, seq: u8) -> Vec<String> {
    let (text, pad) = armor(payload);
    let parts: Vec<&str> = text.as_bytes().chunks(PER_SENTENCE).map(|c| std::str::from_utf8(c).unwrap_or_default()).collect();
    let n = parts.len();
    parts
        .iter()
        .enumerate()
        .map(|(i, part)| {
            let id = if n > 1 { (seq % 10).to_string() } else { String::new() };
            let fill = if i + 1 == n { pad } else { 0 };
            let body = format!("AIVDM,{n},{},{id},{channel},{part},{fill}", i + 1);
            format!("!{body}*{:02X}", checksum(&body))
        })
        .collect()
}

/// The channel letter for a frequency.
pub fn channel(freq_hz: f64) -> char {
    if (freq_hz - 162_025_000.0).abs() < 5_000.0 { 'B' } else { 'A' }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// gpsd's sample sentence: a type 1 from MMSI 477553000.
    const GPSD: &str = "!AIVDM,1,1,,B,177KQJ5000G?tO`K>RA1wUbN0TKH,0*5C";

    #[test]
    fn a_known_sentence_round_trips() {
        let payload = unarmor("177KQJ5000G?tO`K>RA1wUbN0TKH", 0).unwrap();
        assert_eq!(sentences(&payload, 'B', 0), vec![GPSD.to_string()]);
        let m = crate::message::parse(&payload).unwrap();
        assert_eq!((m.msg_type, m.mmsi), (1, 477_553_000));
    }

    #[test]
    fn a_type_5_is_two_sentences() {
        // 424 bits: 71 characters, 2 fill bits.
        let payload = vec![5 << 2; 53];
        let s = sentences(&payload, 'A', 3);
        assert_eq!(s.len(), 2, "{s:?}");
        assert!(s[0].starts_with("!AIVDM,2,1,3,A,") && s[0].ends_with(&format!(",0*{:02X}", checksum(&s[0][1..s[0].len() - 3]))), "{}", s[0]);
        assert!(s[1].starts_with("!AIVDM,2,2,3,A,") && s[1].contains(",2*"), "{}", s[1]);
        assert!(s.iter().all(|x| x.len() <= 82));
        let joined: String = s.iter().map(|x| x.split(',').nth(5).unwrap()).collect();
        assert_eq!(unarmor(&joined, 2).unwrap(), payload);
    }

    #[test]
    fn channels_by_frequency() {
        assert_eq!((channel(161_975_000.0), channel(162_025_000.0)), ('A', 'B'));
    }
}
