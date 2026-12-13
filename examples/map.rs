//! The vessel map from saved `fm.discriminator` tap files, to try the page without a recorder:
//!
//!     cargo run --release --example map -- 127.0.0.1:8099 ~/TrunkRecorderPro/ais/2026/12/2/*fm.discriminator.wav
//!
//! The files are taken as heard over the last few minutes, in order.

use std::sync::{Arc, Mutex};

use trunk_plugin_ais::fleet::Fleet;
use trunk_plugin_ais::web::{Station, serve};
use trunk_plugin_ais::{demod, message, testing::read_wav};

fn main() {
    let mut args = std::env::args().skip(1);
    let addr = args.next().unwrap_or_else(|| "127.0.0.1:8099".into());
    let files: Vec<String> = args.collect();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs_f64();
    let mut fleet = Fleet::default();
    let mut n = 0;
    for (i, path) in files.iter().enumerate() {
        let Ok((rate, pcm)) = read_wav(std::path::Path::new(path)) else { continue };
        let x: Vec<f32> = pcm.iter().map(|&v| v as f32 / 16384.0).collect();
        for f in demod::decode(&x, rate as f64) {
            if let Some(m) = message::parse(&f.payload) {
                fleet.learn(&m, now - 300.0 + 300.0 * i as f64 / files.len().max(1) as f64);
                n += 1;
            }
        }
    }
    let at = serve(
        &addr,
        Arc::new(Mutex::new(fleet)),
        Arc::new(Mutex::new(Station { name: "Lower Columbia".into(), messages: n, at: Some((46.2012, -123.3856)), alerts: true })),
    )
    .unwrap();
    eprintln!("{n} messages; the map is at http://{at}/");
    loop {
        std::thread::park();
    }
}
