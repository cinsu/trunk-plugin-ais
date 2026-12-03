//! Decode AIS from saved `fm.discriminator` tap files and print each message as NMEA and as read.
//!
//!     cargo run --release --example decode -- ~/TrunkRecorderPro/ais/2026/12/2/*fm.discriminator.wav

use trunk_plugin_ais::{demod, message, nmea, testing::read_wav};

fn main() {
    let mut n = 0;
    for path in std::env::args().skip(1) {
        let p = std::path::Path::new(&path);
        let Ok((rate, pcm)) = read_wav(p) else {
            eprintln!("{path}: not a 16-bit mono WAV");
            continue;
        };
        let freq: f64 = p
            .file_name()
            .and_then(|f| f.to_str())
            .and_then(|f| f.split('_').nth(1))
            .and_then(|f| f.split('-').next())
            .and_then(|f| f.parse().ok())
            .unwrap_or(0.0);
        let x: Vec<f32> = pcm.iter().map(|&v| v as f32 / 16384.0).collect();
        for f in demod::decode(&x, rate as f64) {
            n += 1;
            for s in nmea::sentences(&f.payload, nmea::channel(freq), 0) {
                println!("{s}");
            }
            if let Some(m) = message::parse(&f.payload) {
                println!("    {}", serde_json::to_string(&m).unwrap_or_default());
            }
        }
    }
    eprintln!("{n} messages");
}
