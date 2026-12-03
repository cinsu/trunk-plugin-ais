//! For tests: an AIS transmitter, as an FM discriminator would hear it.

use crate::demod::{BAUD, crc16_x25};

/// The bits AIS sends for `payload`: training sequence, flag, the payload and its CRC (each byte
/// least significant bit first) with stuffing, flag, and a little after.
pub fn frame_bits(payload: &[u8]) -> Vec<u8> {
    let mut data = payload.to_vec();
    data.extend_from_slice(&crc16_x25(payload).to_le_bytes());
    let mut bits: Vec<u8> = (0..24).map(|i| (i % 2) as u8).collect();
    let flag = [0, 1, 1, 1, 1, 1, 1, 0];
    bits.extend(flag);
    let mut ones = 0;
    for b in data {
        for k in 0..8 {
            let bit = (b >> k) & 1;
            bits.push(bit);
            ones = if bit == 1 { ones + 1 } else { 0 };
            if ones == 5 {
                bits.push(0);
                ones = 0;
            }
        }
    }
    bits.extend(flag);
    bits.extend([0; 8]);
    bits
}

/// `payload` sent as GMSK (BT 0.4) and heard through a discriminator at `rate`: NRZI levels,
/// Gaussian-shaped, ±0.5 (the tap's ±2.4 kHz of a ±5 kHz scale), with 20 ms of quiet either side.
pub fn modulate(payload: &[u8], rate: f64) -> Vec<f32> {
    let bits = frame_bits(payload);
    // NRZI: a 0 changes the level, a 1 keeps it.
    let mut level = 1.0f64;
    let levels: Vec<f64> = bits
        .iter()
        .map(|&b| {
            if b == 0 {
                level = -level;
            }
            level
        })
        .collect();
    let t_bit = 1.0 / BAUD;
    let sigma = (2f64.ln()).sqrt() / (2.0 * std::f64::consts::PI * 0.4 / t_bit);
    let quiet = (0.02 * rate) as usize;
    let n = (levels.len() as f64 * t_bit * rate) as usize + 2 * quiet;
    (0..n)
        .map(|i| {
            let t = (i as f64 - quiet as f64) / rate;
            let k = (t / t_bit).floor() as i64;
            let mut v = 0.0;
            for j in (k - 3)..=(k + 3) {
                if j < 0 || j as usize >= levels.len() {
                    continue;
                }
                // A rectangle of one bit through a Gaussian: the difference of two error functions.
                let a = (t - j as f64 * t_bit) / (sigma * 2f64.sqrt());
                let b = (t - (j + 1) as f64 * t_bit) / (sigma * 2f64.sqrt());
                v += levels[j as usize] * 0.5 * (erf(a) - erf(b));
            }
            (0.5 * v) as f32
        })
        .collect()
}

/// The error function (Abramowitz and Stegun 7.1.26, |error| < 1.5e-7).
fn erf(x: f64) -> f64 {
    let s = x.signum();
    let x = x.abs();
    let t = 1.0 / (1.0 + 0.327_591_1 * x);
    let y = 1.0 - (((((1.061_405_429 * t - 1.453_152_027) * t) + 1.421_413_741) * t - 0.284_496_736) * t + 0.254_829_592) * t * (-x * x).exp();
    s * y
}

/// The 16-bit mono samples of a WAV file, read simply (the recorder's tap files).
pub fn read_wav(path: &std::path::Path) -> std::io::Result<(u32, Vec<i16>)> {
    let b = std::fs::read(path)?;
    let bad = || std::io::Error::new(std::io::ErrorKind::InvalidData, "not a 16-bit mono WAV");
    if b.len() < 12 || &b[0..4] != b"RIFF" || &b[8..12] != b"WAVE" {
        return Err(bad());
    }
    let (mut i, mut rate, mut data) = (12, 0, None);
    while i + 8 <= b.len() {
        let id = &b[i..i + 4];
        let len = u32::from_le_bytes([b[i + 4], b[i + 5], b[i + 6], b[i + 7]]) as usize;
        let body = &b[i + 8..(i + 8 + len).min(b.len())];
        if id == b"fmt " && body.len() >= 16 {
            let channels = u16::from_le_bytes([body[2], body[3]]);
            let bits = u16::from_le_bytes([body[14], body[15]]);
            if channels != 1 || bits != 16 {
                return Err(bad());
            }
            rate = u32::from_le_bytes([body[4], body[5], body[6], body[7]]);
        } else if id == b"data" {
            data = Some(body.as_chunks::<2>().0.iter().map(|c| i16::from_le_bytes(*c)).collect());
        }
        i += 8 + len + (len & 1);
    }
    match (rate, data) {
        (r, Some(d)) if r > 0 => Ok((r, d)),
        _ => Err(bad()),
    }
}
