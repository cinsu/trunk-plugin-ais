//! AIS from an FM discriminator: GMSK at 9600 bit/s, NRZI, HDLC frames with bit stuffing, and a
//! CRC-16 (X.25) on each.
//!
//! The recorder's `fm.discriminator` tap is 22,050 Hz, about 2.3 samples a bit, so the bits are read
//! by interpolating the filtered signal at each bit's centre, at eight timing phases; a frame from
//! any phase whose CRC checks is kept. A frame between two flags whose CRC fails is tried again with
//! its least certain bits flipped (one, then two of them), and kept only if it then checks and reads
//! as a real AIS message.

/// AIS's bit rate.
pub const BAUD: f64 = 9600.0;
/// Timing phases tried, a bit apart.
const PHASES: usize = 8;
/// The low-pass ahead of the slicer, Hz (6 kHz decoded the most on the lower Columbia captures).
const CUTOFF_HZ: f64 = 6000.0;
/// Its length, taps.
const TAPS: usize = 41;
/// Lanczos interpolation's half width, samples.
const LANCZOS_A: i64 = 3;
/// Frames of one payload this close together are one transmission heard at several timing phases, s.
const SAME_S: f64 = 0.01;
/// HDLC's flag, 0x7E.
const FLAG: [u8; 8] = [0, 1, 1, 1, 1, 1, 1, 0];
/// The shortest frame looked at between two flags, bits (a header and a CRC).
const SHORTEST: usize = 72;
/// A frame that fails its CRC is fixed only if it's at least this long, bits.
const FIX_LONGEST_START: usize = 150;
/// Weakest bits tried one at a time, and of those, the ones tried two at a time.
const FIX_SINGLE: usize = 12;
const FIX_PAIRS: usize = 8;

/// The shortest length of each message type that has a fixed one, bits.
fn shortest(msg_type: u8) -> Option<usize> {
    Some(match msg_type {
        1..=4 | 9 | 11 | 18 => 168,
        5 => 424,
        19 => 312,
        21 => 272,
        24 => 160,
        27 => 96,
        _ => return None,
    })
}

/// A frame's payload reads as a real AIS message: a type from 1 to 27, and at least that type's length.
pub fn plausible(payload: &[u8]) -> bool {
    let Some(&first) = payload.first() else { return false };
    let t = first >> 2;
    (1..=27).contains(&t) && shortest(t).is_none_or(|n| payload.len() * 8 >= n)
}

/// CRC-16/X.25 of `data` (HDLC's FCS).
pub fn crc16_x25(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= b as u16;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0x8408 } else { crc >> 1 };
        }
    }
    crc ^ 0xFFFF
}

/// A message found in a stream: where it began (seconds from the stream's start) and its payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub at_s: f64,
    pub payload: Vec<u8>,
}

/// The low-pass taps for `rate`: a Hamming-windowed sinc at [`CUTOFF_HZ`], unity gain.
fn lowpass(rate: f64) -> Vec<f32> {
    let fc = (CUTOFF_HZ / rate).min(0.49);
    let m = (TAPS - 1) as f64;
    let mut h: Vec<f64> = (0..TAPS)
        .map(|n| {
            let x = n as f64 - m / 2.0;
            let sinc = if x == 0.0 { 2.0 * fc } else { (2.0 * std::f64::consts::PI * fc * x).sin() / (std::f64::consts::PI * x) };
            sinc * (0.54 - 0.46 * (2.0 * std::f64::consts::PI * n as f64 / m).cos())
        })
        .collect();
    let sum: f64 = h.iter().sum();
    h.iter_mut().for_each(|v| *v /= sum);
    h.into_iter().map(|v| v as f32).collect()
}

fn lanczos(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let a = LANCZOS_A as f64;
    if x.abs() >= a {
        return 0.0;
    }
    let px = std::f64::consts::PI * x;
    a * px.sin() * (px / a).sin() / (px * px)
}

/// `y` at fractional sample `t`.
fn at(y: &[f32], t: f64) -> f32 {
    let i = t.floor() as i64;
    let mut v = 0.0;
    for k in (i - LANCZOS_A + 1)..=(i + LANCZOS_A) {
        if k >= 0 && (k as usize) < y.len() {
            v += y[k as usize] as f64 * lanczos(t - k as f64);
        }
    }
    v as f32
}

/// Every AIS message in one stream of discriminator samples (any scale) at `rate`, each once,
/// in the order they were sent.
pub fn decode(samples: &[f32], rate: f64) -> Vec<Found> {
    let spb = rate / BAUD;
    if (samples.len() as f64) < spb * (SHORTEST + 16) as f64 {
        return Vec::new();
    }
    // Filter (its delay is the same for every bit, so it changes no timing that matters).
    let h = lowpass(rate);
    let mut y = vec![0f32; samples.len()];
    for (n, out) in y.iter_mut().enumerate() {
        let mut acc = 0.0;
        for (k, &c) in h.iter().enumerate() {
            if let Some(&s) = n.checked_sub(k).and_then(|i| samples.get(i)) {
                acc += c * s;
            }
        }
        *out = acc;
    }
    // Centre it: the median, so a long quiet or a carrier offset doesn't tilt the slicer.
    let mut sorted = y.clone();
    sorted.sort_by(|a, b| a.total_cmp(b));
    let mid = sorted[sorted.len() / 2];
    y.iter_mut().for_each(|v| *v -= mid);

    // Every phase's frames; one transmission is heard at several phases, a bit apart.
    let mut all: Vec<Found> = Vec::new();
    for phase in 0..PHASES {
        let t0 = phase as f64 * spb / PHASES as f64;
        let n = ((y.len() as f64 - t0) / spb).floor() as usize;
        let sym: Vec<f32> = (0..n).map(|k| at(&y, t0 + k as f64 * spb)).collect();
        all.extend(frames(&sym, true).into_iter().map(|(bit, payload)| Found { at_s: (t0 + bit as f64 * spb) / rate, payload }));
    }
    all.sort_by(|a, b| a.at_s.total_cmp(&b.at_s).then_with(|| a.payload.cmp(&b.payload)));
    // The same payload within [`SAME_S`] of one kept is that one again (a vessel repeating itself
    // is seconds apart).
    let mut out: Vec<Found> = Vec::new();
    for f in all {
        if !out.iter().rev().take_while(|o| f.at_s - o.at_s < SAME_S).any(|o| o.payload == f.payload) {
            out.push(f);
        }
    }
    out
}

/// NRZI: a bit is 1 where the level stays, 0 where it changes. `bits[k]` comes from symbols k and k+1.
fn nrzi(sym: &[f32]) -> Vec<u8> {
    sym.windows(2).map(|w| ((w[0] > 0.0) == (w[1] > 0.0)) as u8).collect()
}

fn flags(bits: &[u8]) -> Vec<usize> {
    bits.windows(8).enumerate().filter(|(_, w)| *w == FLAG).map(|(i, _)| i).collect()
}

/// The frames between flags in `sym` whose CRC checks (and, with `fix`, those fixed): (bit, payload).
fn frames(sym: &[f32], fix: bool) -> Vec<(usize, Vec<u8>)> {
    let bits = nrzi(sym);
    let fl = flags(&bits);
    let mut out = Vec::new();
    for w in fl.windows(2) {
        let (i, j) = (w[0], w[1]);
        if j < i + 8 {
            continue; // flags sharing bits (noise)
        }
        let body = &bits[i + 8..j];
        if body.len() < SHORTEST {
            continue;
        }
        if let Some(p) = frame(body).filter(|p| plausible(p)) {
            out.push((i, p));
        } else if fix && j - i >= FIX_LONGEST_START + 8 {
            // Symbols i..=j+8 make the bits from flag to flag.
            let seg = &sym[i..(j + 9).min(sym.len())];
            if let Some(p) = fixed(seg) {
                out.push((i, p));
            }
        }
    }
    out
}

/// A frame's bits (flags off): stuffing removed, bytes least significant bit first, the CRC checked
/// and taken off.
fn frame(body: &[u8]) -> Option<Vec<u8>> {
    let mut un = Vec::with_capacity(body.len());
    let mut ones = 0;
    for &b in body {
        if ones == 5 {
            if b == 0 {
                ones = 0;
                continue;
            }
            return None;
        }
        un.push(b);
        ones = if b == 1 { ones + 1 } else { 0 };
    }
    if un.len() % 8 != 0 || un.len() < 32 {
        return None;
    }
    let bytes: Vec<u8> = un.chunks(8).map(|c| c.iter().rev().fold(0u8, |acc, &b| (acc << 1) | b)).collect();
    let (data, fcs) = bytes.split_at(bytes.len() - 2);
    (crc16_x25(data) == u16::from_le_bytes([fcs[0], fcs[1]])).then(|| data.to_vec())
}

/// A fixed frame reads like a real message too: with up to two bits flipped in up to 40 tries, a
/// 16-bit CRC passes by chance now and then, so its text must be text a vessel would send (a
/// chance pass on the lower Columbia captures was a type 24 named "7R*CEM @ @H@@H@BX").
fn sane(payload: &[u8]) -> bool {
    let Some(m) = crate::message::parse(payload) else { return false };
    let ok = |t: &str| t.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || " .,-/&'()#+:".contains(c));
    ok(&m.name) && ok(&m.callsign) && ok(&m.destination) && (m.msg_type != 24 || payload.len() * 8 <= 168)
}

/// A failed frame (its symbols, flag to flag) with its weakest symbols flipped: one at a time, then
/// two, until one checks and reads as a message.
fn fixed(seg: &[f32]) -> Option<Vec<u8>> {
    if seg.len() < 20 {
        return None;
    }
    let inner = 9..seg.len() - 9;
    let mut order: Vec<usize> = inner.collect();
    order.sort_by(|&a, &b| seg[a].abs().total_cmp(&seg[b].abs()));
    order.truncate(FIX_SINGLE);
    let mut tries: Vec<Vec<usize>> = order.iter().map(|&k| vec![k]).collect();
    for (n, &a) in order.iter().take(FIX_PAIRS).enumerate() {
        for &b in order.iter().take(FIX_PAIRS).skip(n + 1) {
            tries.push(vec![a, b]);
        }
    }
    let mut s = seg.to_vec();
    for ks in tries {
        ks.iter().for_each(|&k| s[k] = -s[k]);
        if let Some((_, p)) = frames(&s, false).into_iter().next().filter(|(_, p)| sane(p)) {
            return Some(p);
        }
        ks.iter().for_each(|&k| s[k] = -s[k]);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_the_check_string() {
        // CRC-16/X-25's check value.
        assert_eq!(crc16_x25(b"123456789"), 0x906E);
    }

    #[test]
    fn a_made_up_frame_is_read_back() {
        // A type 1 payload, framed as AIS sends it: CRC, stuffing, flags, NRZI, at 22,050 Hz.
        let payload = crate::nmea::unarmor("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0).unwrap();
        let samples = crate::testing::modulate(&payload, 22_050.0);
        let got = decode(&samples, 22_050.0);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].payload, payload);
    }

    #[test]
    fn noise_is_nothing() {
        let mut x = 12345u32;
        let noise: Vec<f32> = (0..22_050)
            .map(|_| {
                x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
                (x >> 16) as f32 / 32768.0 - 1.0
            })
            .collect();
        assert!(decode(&noise, 22_050.0).is_empty());
    }

    #[test]
    fn a_fix_must_read_like_a_message() {
        // A chance CRC pass in the lower Columbia captures, and a real type 24 heard there.
        assert!(!sane(&crate::nmea::unarmor("HEO@qK3M:`<Dn0200P00P09P000", 2).unwrap()));
        assert!(sane(&crate::nmea::unarmor("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0).unwrap()));
    }

    #[test]
    fn only_real_message_types_pass() {
        assert!(plausible(&[1 << 2; 21]));
        assert!(!plausible(&[34 << 2; 21]), "type 34 doesn't exist");
        assert!(!plausible(&[5 << 2; 21]), "a type 5 is 424 bits");
    }
}
