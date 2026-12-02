//! The plugin: discriminator tap chunks from the AIS channels in; vessels, products of the call,
//! NMEA over UDP and beacon alerts out.

use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, ToSocketAddrs, UdpSocket};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::json;
use trunk_recorder_plugin::{Endpoint, EndpointState, Host, Manifest, Metrics, NoConfig, Plugin, Product, ProductData, Setup, State, Tap, TapChunk, TapData};

use crate::message::{self, Message};
use crate::{demod, nmea};

/// The two AIS channels, Hz.
pub const AIS_HZ: [f64; 2] = [161_975_000.0, 162_025_000.0];
/// How far from one a channel may be and still be taken as it.
const AIS_TOLERANCE_HZ: f64 = 5_000.0;
/// A stream is decoded in pieces this long (a carrier that stays up is cut by the recorder at 10 minutes).
const PIECE_S: f64 = 2.0;
/// Each piece after the first starts this much before the last ended, so a message across the cut is whole in one.
const OVERLAP_S: f64 = 0.5;
/// A stream nothing came on for this long ended without its last chunk.
const STALE: Duration = Duration::from_secs(120);
/// Messages kept for a stream whose call hasn't been named yet.
const HELD_MOST: usize = 64;
/// A vessel counts as heard for this long.
const RECENT: Duration = Duration::from_secs(600);
/// A beacon's notice stays this long after it was last heard.
const BEACON_FOR: Duration = Duration::from_secs(1800);
/// Metrics are sent at most this often.
const METRICS_EVERY: Duration = Duration::from_secs(10);

/// The plugin's settings.
#[derive(Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Send NMEA to
    ///
    /// Each message as `!AIVDM` sentences over UDP, to every `host:port` here, one a line: OpenCPN,
    /// AIS-catcher, or a station feed for MarineTraffic, AISHub or VesselFinder. Empty: nowhere.
    #[schemars(extend("x-multiline" = true))]
    pub udp: String,
    /// Keep position reports with calls
    ///
    /// Off: only what a vessel says about itself (name, call sign, destination), safety messages and
    /// rescue beacons are kept with the call they came on. On: every position report too, which on a
    /// busy river is a lot.
    pub positions: bool,
}

/// What's known of a vessel (or beacon, or station), from everything it has sent.
#[derive(Clone, Debug, Default)]
struct Vessel {
    name: String,
    callsign: String,
    ship_type: Option<u8>,
    destination: String,
    lat: Option<f64>,
    lon: Option<f64>,
    sog: Option<f64>,
    heard: Option<Instant>,
    messages: u64,
}

/// One transmission on one channel, being decoded.
struct Stream {
    rate: f64,
    freq_hz: f64,
    short_name: String,
    /// Samples not yet decoded past (the last [`OVERLAP_S`] of the previous piece first).
    buf: Vec<f32>,
    /// Payloads found in the overlap the last piece left (the next piece finds them again).
    seen: HashSet<Vec<u8>>,
    call_id: Option<u32>,
    /// Decoded before the call was named: (when, product data).
    held: Vec<(f64, ProductData)>,
    touched: Instant,
}

struct Target {
    name: String,
    addr: SocketAddr,
    sent: u64,
    last_ok: Option<f64>,
    error: String,
}

pub struct AisPlugin {
    host: Host,
    positions: bool,
    streams: HashMap<u64, Stream>,
    vessels: HashMap<u32, Vessel>,
    socket: Option<UdpSocket>,
    targets: Vec<Target>,
    /// Ties the parts of a split message together (0–9).
    seq: u8,
    messages: u64,
    beacons: HashMap<u32, Instant>,
    last_metrics: Option<Instant>,
}

/// `host:port` lines, resolved.
fn targets(text: &str) -> Result<Vec<Target>, String> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let addr = line
            .to_socket_addrs()
            .map_err(|e| format!("Send NMEA to: {line:?} isn't a host:port it can send to ({e})"))?
            .next()
            .ok_or_else(|| format!("Send NMEA to: {line:?} has no address"))?;
        out.push(Target { name: line.to_string(), addr, sent: 0, last_ok: None, error: String::new() });
    }
    Ok(out)
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

impl Plugin for AisPlugin {
    type Config = Config;
    type SystemConfig = NoConfig;

    fn manifest() -> Manifest {
        Manifest { name: "AIS".into(), subscribe: vec![Tap::FmDiscriminator.topic()], ..trunk_recorder_plugin::manifest!() }
    }

    fn start(host: Host, setup: Setup<Config, NoConfig>) -> Result<Self, String> {
        let targets = targets(&setup.config.udp)?;
        let socket = if targets.is_empty() {
            None
        } else {
            let any: SocketAddr = if targets.iter().all(|t| t.addr.is_ipv4()) { ([0, 0, 0, 0], 0).into() } else { ([0u16; 8], 0).into() };
            let s = UdpSocket::bind(any).map_err(|e| format!("can't open a UDP socket ({e})"))?;
            s.set_nonblocking(true).map_err(|e| e.to_string())?;
            Some(s)
        };
        if !targets.is_empty() {
            host.info(format!("sending NMEA to {}", targets.iter().map(|t| t.name.as_str()).collect::<Vec<_>>().join(", ")));
        }
        Ok(AisPlugin {
            host,
            positions: setup.config.positions,
            streams: HashMap::new(),
            vessels: HashMap::new(),
            socket,
            targets,
            seq: 0,
            messages: 0,
            beacons: HashMap::new(),
            last_metrics: None,
        })
    }

    fn tap(&mut self, chunk: TapChunk) {
        if chunk.tap != Tap::FmDiscriminator || !AIS_HZ.iter().any(|f| (chunk.freq_hz - f).abs() <= AIS_TOLERANCE_HZ) {
            return;
        }
        if chunk.first {
            self.streams.retain(|_, s| s.touched.elapsed() < STALE);
            self.expire_beacons();
        }
        let TapData::Pcm { rate, samples } = &chunk.data else { return };
        let s = self.streams.entry(chunk.stream).or_insert_with(|| Stream {
            rate: *rate as f64,
            freq_hz: chunk.freq_hz,
            short_name: chunk.short_name.clone(),
            buf: Vec::new(),
            seen: HashSet::new(),
            call_id: None,
            held: Vec::new(),
            touched: Instant::now(),
        });
        s.touched = Instant::now();
        s.call_id = chunk.call_id.or(s.call_id);
        s.buf.extend(samples.iter().map(|&v| v as f32 / 16384.0));
        let full = s.buf.len() as f64 >= PIECE_S * s.rate;
        if !(chunk.last || full) {
            return;
        }
        let keep = (OVERLAP_S * s.rate) as usize;
        let cut = s.buf.len().saturating_sub(keep);
        let cut_s = cut as f64 / s.rate;
        let all = demod::decode(&s.buf, s.rate);
        // Those starting in the overlap are in the next piece too: found there again, not new.
        let again: HashSet<Vec<u8>> = all.iter().filter(|f| f.at_s >= cut_s).map(|f| f.payload.clone()).collect();
        let found: Vec<Vec<u8>> = all.into_iter().filter(|f| !(f.at_s < OVERLAP_S && s.seen.contains(&f.payload))).map(|f| f.payload).collect();
        s.seen = again;
        if !chunk.last {
            s.buf.drain(..cut);
        }
        let (freq_hz, short_name) = (s.freq_hz, s.short_name.clone());
        let any = !found.is_empty();
        for payload in found {
            if let Some(data) = self.heard(&payload, freq_hz) {
                let s = self.streams.get_mut(&chunk.stream).expect("the stream decoded");
                s.held.push((chunk.time, data));
            }
        }
        let s = self.streams.get_mut(&chunk.stream).expect("the stream decoded");
        if let Some(id) = s.call_id {
            for (time, data) in s.held.drain(..) {
                self.host.product(Product::live(id, time, data));
            }
        } else {
            let over = s.held.len().saturating_sub(HELD_MOST);
            s.held.drain(..over);
        }
        if chunk.last
            && let Some(s) = self.streams.remove(&chunk.stream).filter(|s| !s.held.is_empty())
        {
            self.host.debug(format!("{short_name} {:.3} MHz: {} messages with no call to go with", freq_hz / 1e6, s.held.len()));
        }
        self.send_metrics(any);
    }
}

impl AisPlugin {
    /// A message heard: the vessel learns of it, it goes out as NMEA, a beacon is told, and what's
    /// worth keeping with the call is returned.
    fn heard(&mut self, payload: &[u8], freq_hz: f64) -> Option<ProductData> {
        let m = message::parse(payload)?;
        self.messages += 1;
        let sentences = nmea::sentences(payload, nmea::channel(freq_hz), self.seq);
        if sentences.len() > 1 {
            self.seq = (self.seq + 1) % 10;
        }
        self.send_nmea(&sentences);
        let v = self.vessels.entry(m.mmsi).or_default();
        learn(v, &m);
        let v = v.clone();

        let beacon = message::beacon(m.mmsi).or((m.status == Some(14)).then_some("AIS-SART"));
        if let Some(kind) = beacon {
            let at = match (m.lat, m.lon) {
                (Some(lat), Some(lon)) => format!(" at {lat:.5}, {lon:.5}"),
                _ => String::new(),
            };
            let text = format!("{kind} active: MMSI {}{at}", m.mmsi);
            if self.beacons.insert(m.mmsi, Instant::now()).is_none() {
                self.host.warn(text.clone());
            }
            self.host.notice(format!("beacon-{}", m.mmsi), State::Warning, text);
        }
        let keep = beacon.is_some() || matches!(m.msg_type, 5 | 12 | 14 | 19 | 24) || (self.positions && m.lat.is_some());
        keep.then(|| product(&m, &v, beacon, &sentences))
    }

    fn send_nmea(&mut self, sentences: &[String]) {
        let Some(socket) = &self.socket else { return };
        let mut text = sentences.join("\r\n");
        text.push_str("\r\n");
        for t in &mut self.targets {
            match socket.send_to(text.as_bytes(), t.addr) {
                Ok(_) => {
                    t.sent += 1;
                    t.last_ok = Some(now_s());
                    t.error.clear();
                }
                Err(e) => t.error = e.to_string(),
            }
        }
    }

    fn expire_beacons(&mut self) {
        let gone: Vec<u32> = self.beacons.iter().filter(|(_, t)| t.elapsed() > BEACON_FOR).map(|(m, _)| *m).collect();
        for m in gone {
            self.beacons.remove(&m);
            self.host.clear_notice(format!("beacon-{m}"));
        }
    }

    fn send_metrics(&mut self, now: bool) {
        if !now && self.last_metrics.is_some_and(|t| t.elapsed() < METRICS_EVERY) {
            return;
        }
        self.last_metrics = Some(Instant::now());
        let recent = self.vessels.values().filter(|v| v.heard.is_some_and(|t| t.elapsed() < RECENT)).count();
        let mut m = Metrics {
            endpoints: self
                .targets
                .iter()
                .map(|t| Endpoint {
                    name: t.name.clone(),
                    state: if !t.error.is_empty() {
                        EndpointState::Down
                    } else if t.sent > 0 {
                        EndpointState::Up
                    } else {
                        EndpointState::Unknown
                    },
                    last_ok: t.last_ok,
                    last_error: t.error.clone(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        m.extra.insert("messages".into(), json!(self.messages));
        m.extra.insert("vessels heard, 10 min".into(), json!(recent));
        m.extra.insert("vessels known".into(), json!(self.vessels.len()));
        self.host.metrics(&m);
    }
}

/// Merge what a message says into its vessel.
fn learn(v: &mut Vessel, m: &Message) {
    let set = |field: &mut String, s: &str| {
        if !s.is_empty() {
            *field = s.to_string();
        }
    };
    set(&mut v.name, &m.name);
    set(&mut v.callsign, &m.callsign);
    set(&mut v.destination, &m.destination);
    v.ship_type = m.ship_type.or(v.ship_type);
    if m.lat.is_some() {
        (v.lat, v.lon) = (m.lat, m.lon);
    }
    v.sog = m.sog.or(v.sog);
    v.heard = Some(Instant::now());
    v.messages += 1;
}

/// The `ais` product: the message's fields, the vessel as known, its sentences, and a line of text.
fn product(m: &Message, v: &Vessel, beacon: Option<&str>, sentences: &[String]) -> ProductData {
    let who = if v.name.is_empty() { format!("MMSI {}", m.mmsi) } else { format!("{} (MMSI {})", v.name, m.mmsi) };
    let at = match (m.lat, m.lon) {
        (Some(lat), Some(lon)) => format!(" at {lat:.5}, {lon:.5}"),
        _ => String::new(),
    };
    let text = if let Some(kind) = beacon {
        format!("🆘 {kind} active: MMSI {}{at}", m.mmsi)
    } else if matches!(m.msg_type, 12 | 14) {
        format!("Safety message from {who}: {}", m.text)
    } else if matches!(m.msg_type, 5 | 19 | 24) {
        let mut parts = vec![if v.name.is_empty() { format!("MMSI {}", m.mmsi) } else { v.name.clone() }];
        if !v.callsign.is_empty() {
            parts[0] = format!("{} ({})", parts[0], v.callsign);
        }
        if let Some(t) = v.ship_type {
            parts.push(message::ship_type_name(t).to_string());
        }
        if !v.destination.is_empty() {
            parts.push(format!("to {}", v.destination));
        }
        format!("{}, MMSI {}", parts.join(", "), m.mmsi)
    } else {
        let speed = m.sog.map(|s| format!(" {s:.1} kn")).unwrap_or_default();
        let course = m.cog.map(|c| format!(", course {c:.0}°")).unwrap_or_default();
        format!("{who}{speed}{course}{at}")
    };
    let mut data = serde_json::to_value(m).unwrap_or_default();
    data["text"] = json!(text);
    data["nmea"] = json!(sentences);
    if !v.name.is_empty() {
        data["vessel"] = json!(v.name);
    }
    ProductData::Other { kind: "ais".into(), data }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmea::unarmor;
    use crate::testing::modulate;
    use trunk_recorder_plugin::{HostMessage, VoiceMode, testing};

    fn chunks(samples: &[f32], freq_hz: f64, stream: u64, call_id: Option<u32>) -> Vec<HostMessage> {
        let pcm: Vec<i16> = samples.iter().map(|v| (v * 16384.0) as i16).collect();
        let parts: Vec<&[i16]> = pcm.chunks(2205).collect();
        parts
            .iter()
            .enumerate()
            .map(|(i, p)| {
                HostMessage::Tap(TapChunk {
                    tap: Tap::FmDiscriminator,
                    stream,
                    seq: i as u32,
                    first: i == 0,
                    last: i == parts.len() - 1,
                    offset: (i * 2205) as u64,
                    system: 0,
                    system_id: 1,
                    short_name: "ais".into(),
                    freq_hz,
                    slot: 0,
                    call_id,
                    talkgroup: None,
                    unit: None,
                    voice_mode: Some(VoiceMode::Fm),
                    decrypted: false,
                    time: 500.0,
                    data: TapData::Pcm { rate: 22_050, samples: p.to_vec() },
                    notes: Vec::new(),
                })
            })
            .collect()
    }

    /// gpsd's type 5 (EVER DIADEM) and a Cathlamet type 1 (OSCAR B).
    fn type5() -> Vec<u8> {
        unarmor("55?MbV02;H;s<HtKR20EHE:0@T4@Dn2222222216L961O5Gf0NSQEp6ClRp888888888880", 2).unwrap()
    }
    fn type1() -> Vec<u8> {
        unarmor("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0).unwrap()
    }

    fn run(config: serde_json::Value, msgs: Vec<HostMessage>) -> testing::Output {
        let dir = testing::temp_dir("ais");
        let mut all = vec![HostMessage::Hello(testing::hello(&dir, config))];
        all.extend(msgs);
        testing::run::<AisPlugin>(all)
    }

    #[test]
    fn a_ships_name_is_a_product_of_the_call_and_a_position_is_not() {
        let mut audio = modulate(&type5(), 22_050.0);
        audio.extend(modulate(&type1(), 22_050.0));
        let out = run(json!({}), chunks(&audio, 161_975_000.0, 4, Some(21)));
        let made = out.products();
        assert_eq!(made.len(), 1, "{made:?}");
        assert_eq!((made[0].call_id, made[0].kind()), (Some(21), "ais"));
        assert_eq!(made[0].text(), "EVER DIADEM (3FOF8), cargo, to NEW YORK, MMSI 351759000");
        let ProductData::Other { data, .. } = &made[0].data else { panic!() };
        assert_eq!(data["nmea"].as_array().unwrap().len(), 2, "a type 5 is two sentences");
    }

    #[test]
    fn with_positions_on_a_position_is_kept_too() {
        let out = run(json!({ "positions": true }), chunks(&modulate(&type1(), 22_050.0), 162_025_000.0, 4, Some(21)));
        let made = out.products();
        assert_eq!(made.len(), 1, "{made:?}");
        assert_eq!(made[0].text(), "MMSI 367653630 8.2 kn, course 31° at 46.14904, -123.38148");
    }

    #[test]
    fn a_long_stream_is_decoded_in_pieces_each_message_once() {
        // Six reports over about 6 s: past three pieces, some across a cut.
        let mut audio = Vec::new();
        for k in 0..6 {
            audio.extend(modulate(&type1(), 22_050.0));
            audio.extend(std::iter::repeat_n(0.0, 22_050 * (k % 3 + 8) / 10));
        }
        assert!(audio.len() as f64 > 5.0 * 22_050.0);
        let out = run(json!({ "udp": "", "positions": true }), chunks(&audio, 161_975_000.0, 4, Some(21)));
        // Each report once, though a piece's overlap hears some twice.
        assert_eq!(out.products().len(), 6, "{:?}", out.products());
        assert_eq!(out.metrics().last().unwrap().extra["messages"], 6);
    }

    #[test]
    fn other_channels_are_left_alone() {
        let out = run(json!({ "positions": true }), chunks(&modulate(&type1(), 22_050.0), 154_430_000.0, 4, Some(21)));
        assert!(out.products().is_empty());
    }

    #[test]
    fn messages_wait_for_their_call() {
        let mut msgs = chunks(&modulate(&type5(), 22_050.0), 161_975_000.0, 9, None);
        // The call is named on the last chunk.
        if let Some(HostMessage::Tap(c)) = msgs.last_mut() {
            c.call_id = Some(77);
        }
        let made = run(json!({}), msgs).products();
        assert_eq!(made.iter().map(|p| p.call_id).collect::<Vec<_>>(), vec![Some(77)]);
    }

    #[test]
    fn a_rescue_beacon_is_a_notice_and_a_product() {
        // A type 1 from an AIS-SART: MMSI 970 123 456, status 14.
        let mut p = type1();
        let mut set = |start: usize, n: usize, value: u32| {
            for i in 0..n {
                let (at, bit) = (start + i, ((value >> (n - 1 - i)) & 1) as u8);
                p[at / 8] = (p[at / 8] & !(1 << (7 - at % 8))) | (bit << (7 - at % 8));
            }
        };
        set(8, 30, 970_123_456);
        set(38, 4, 14);
        let out = run(json!({}), chunks(&modulate(&p, 22_050.0), 161_975_000.0, 4, Some(5)));
        let notices = out.notices();
        let (state, text) = notices.get("beacon-970123456").expect("a notice");
        assert_eq!(*state, State::Warning);
        assert!(text.starts_with("AIS-SART active: MMSI 970123456 at 46.14904"), "{text}");
        assert!(out.products()[0].text().starts_with("🆘 AIS-SART active"), "{:?}", out.products());
    }

    #[test]
    fn nmea_goes_out_over_udp() {
        let rx = UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let cfg = json!({ "udp": format!("# OpenCPN\n{}\n", rx.local_addr().unwrap()) });
        let out = run(cfg, chunks(&modulate(&type1(), 22_050.0), 162_025_000.0, 4, Some(21)));
        let mut buf = [0u8; 512];
        let n = rx.recv(&mut buf).unwrap();
        assert_eq!(std::str::from_utf8(&buf[..n]).unwrap(), "!AIVDM,1,1,,B,15NWjwPP1Bo;=5DJJ1ki<ww82@E:,0*74\r\n");
        let m = out.metrics();
        let last = m.last().expect("metrics");
        assert_eq!(last.extra["messages"], 1);
        assert_eq!(last.endpoints[0].state, EndpointState::Up);
    }

    #[test]
    fn a_bad_target_is_a_settings_problem() {
        let out = run(json!({ "udp": "not an address" }), Vec::new());
        assert!(!out.ready());
    }
}
