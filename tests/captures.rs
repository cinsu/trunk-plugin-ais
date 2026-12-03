//! The decoder against five minutes of the AIS channels heard on the lower Columbia River (Dec 2, 2026):
//! 223 tap files from Trunk Recorder Pro 0.6.2's `fm.discriminator` tap.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use trunk_plugin_ais::{demod, message, testing::read_wav};

fn decoded() -> (usize, Vec<Vec<u8>>) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/captures");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    let mut all = HashSet::new();
    let mut ordered = Vec::new();
    for f in &files {
        let (rate, pcm) = read_wav(f).unwrap();
        assert_eq!(rate, 22_050);
        let x: Vec<f32> = pcm.iter().map(|&v| v as f32 / 16384.0).collect();
        for found in demod::decode(&x, rate as f64) {
            if all.insert(found.payload.clone()) {
                ordered.push(found.payload);
            }
        }
    }
    (files.len(), ordered)
}

#[test]
fn the_lower_columbia_captures() {
    let (files, msgs) = decoded();
    assert_eq!(files, 223);
    // The Python prototype found 105 different messages in these (99, and 6 more by fixing weak bits).
    assert!(msgs.len() >= 105, "{} messages", msgs.len());
    let parsed: Vec<_> = msgs.iter().map(|p| message::parse(p).unwrap()).collect();
    let names: HashMap<u32, String> = parsed.iter().filter(|m| !m.name.is_empty()).map(|m| (m.mmsi, m.name.clone())).collect();
    assert_eq!(names.get(&563_253_800).map(String::as_str), Some("ORIENT POINT"));
    assert_eq!(names.get(&367_573_820).map(String::as_str), Some("OCEAN EAGLE"));
    let orient = parsed.iter().find(|m| m.mmsi == 563_253_800 && m.msg_type == 5).unwrap();
    assert_eq!((orient.callsign.as_str(), orient.destination.as_str()), ("9V9691", "USKAM"));
    let vessels: HashSet<u32> = parsed.iter().map(|m| m.mmsi).collect();
    assert!(vessels.len() >= 14, "{} vessels", vessels.len());
    // Every position is on the lower Columbia.
    for m in parsed.iter().filter(|m| m.lat.is_some()) {
        let (lat, lon) = (m.lat.unwrap(), m.lon.unwrap());
        assert!((46.0..46.4).contains(&lat) && (-124.0..-123.2).contains(&lon), "{m:?}");
    }
}

/// The whole plugin, fed the captures as the recorder sends a tap: chunks of a tenth of a second,
/// each file a stream on a call.
#[test]
fn the_plugin_on_the_lower_columbia_captures() {
    use trunk_recorder_plugin::{HostMessage, Tap, TapChunk, TapData, VoiceMode, testing};
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/captures");
    let mut files: Vec<_> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).filter(|p| p.extension().is_some_and(|e| e == "wav")).collect();
    files.sort();
    let tmp = testing::temp_dir("ais-captures");
    let mut msgs = vec![HostMessage::Hello(testing::hello(&tmp, serde_json::json!({ "map": "" })))];
    for (n, f) in files.iter().enumerate() {
        let (_, pcm) = read_wav(f).unwrap();
        let freq: f64 = f.file_name().unwrap().to_str().unwrap().split('_').nth(1).unwrap().split('-').next().unwrap().parse().unwrap();
        let parts: Vec<&[i16]> = pcm.chunks(2205).collect();
        for (i, p) in parts.iter().enumerate() {
            msgs.push(HostMessage::Tap(TapChunk {
                tap: Tap::FmDiscriminator,
                stream: n as u64,
                seq: i as u32,
                first: i == 0,
                last: i == parts.len() - 1,
                offset: (i * 2205) as u64,
                system: 0,
                system_id: 1,
                short_name: "ais".into(),
                freq_hz: freq,
                slot: 0,
                call_id: Some(n as u32 + 1),
                talkgroup: None,
                unit: None,
                voice_mode: Some(VoiceMode::Fm),
                decrypted: false,
                time: 1_796_246_500.0 + n as f64,
                data: TapData::Pcm { rate: 22_050, samples: p.to_vec() },
                notes: Vec::new(),
            }));
        }
    }
    let out = testing::run::<trunk_plugin_ais::plugin::AisPlugin>(msgs);
    let texts: Vec<String> = out.products().iter().map(|p| p.text().to_string()).collect();
    assert!(texts.iter().any(|t| t == "ORIENT POINT (9V9691), cargo, to USKAM, MMSI 563253800"), "{texts:#?}");
    assert!(texts.iter().any(|t| t.starts_with("OCEAN EAGLE (WDG8082), tug")), "{texts:#?}");
    // Positions aren't kept by default: only names and destinations here (types 5).
    assert!(out.products().iter().all(|p| p.text().contains("MMSI")) && texts.len() < 30, "{texts:#?}");
    let m = out.metrics();
    assert!(m.last().unwrap().extra["vessels known"].as_u64().unwrap() >= 14);
}
