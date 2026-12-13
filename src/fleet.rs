//! The vessels heard: what each has said about itself and where it has been, kept across restarts.

use std::collections::HashMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::message::{self, Message};

/// Positions kept per vessel for its track.
const TRACK: usize = 40;
/// A new track point only after the vessel has moved this far, degrees (about 20 m).
const TRACK_STEP_DEG: f64 = 0.0002;

/// What's known of a vessel (or beacon, or base station), from everything it has sent.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Vessel {
    pub mmsi: u32,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub callsign: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ship_type: Option<u8>,
    /// The ship type in words, or what sends under this MMSI ("AIS-SART", "base station", …).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub kind: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub destination: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sog: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cog: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<u16>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u8>,
    /// A rescue beacon: what kind.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub beacon: Option<String>,
    /// Unix seconds first and last heard.
    pub first: f64,
    pub heard: f64,
    /// When its position was last reported, Unix s.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub positioned: Option<f64>,
    pub messages: u64,
    /// Where it has been: [lat, lon, Unix s], oldest first.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub track: Vec<[f64; 3]>,
}

#[derive(Debug, Default)]
pub struct Fleet {
    pub vessels: HashMap<u32, Vessel>,
}

impl Fleet {
    /// What message `m` says, heard at `now` (Unix s): its vessel, as it now stands.
    pub fn learn(&mut self, m: &Message, now: f64) -> &Vessel {
        let v = self.vessels.entry(m.mmsi).or_insert_with(|| Vessel { mmsi: m.mmsi, first: now, ..Default::default() });
        let set = |field: &mut String, s: &str| {
            if !s.is_empty() {
                *field = s.to_string();
            }
        };
        set(&mut v.name, &m.name);
        set(&mut v.callsign, &m.callsign);
        set(&mut v.destination, &m.destination);
        if let Some(t) = m.ship_type {
            v.ship_type = Some(t);
        }
        let heard = message::beacon_heard(m);
        // Only an active beacon is one; a test is listed as one.
        if let Some((kind, false)) = heard {
            v.beacon = Some(kind.to_string());
        }
        v.kind = match (&v.beacon, m.msg_type, v.ship_type) {
            (Some(b), _, _) => b.clone(),
            (None, _, _) if heard.is_some() => format!("{} (test)", heard.unwrap().0),
            (None, 4, _) => "base station".into(),
            (None, 21, _) => "aid to navigation".into(),
            (None, _, Some(t)) => message::ship_type_name(t).into(),
            _ => std::mem::take(&mut v.kind),
        };
        if let (Some(lat), Some(lon)) = (m.lat, m.lon) {
            (v.lat, v.lon, v.positioned) = (Some(lat), Some(lon), Some(now));
            let moved = v.track.last().is_none_or(|p| (p[0] - lat).abs().max((p[1] - lon).abs()) >= TRACK_STEP_DEG);
            if moved {
                v.track.push([lat, lon, now]);
                let over = v.track.len().saturating_sub(TRACK);
                v.track.drain(..over);
            }
        }
        if m.sog.is_some() || m.cog.is_some() {
            (v.sog, v.cog, v.heading) = (m.sog, m.cog, m.heading);
        }
        if m.status.is_some() && matches!(m.msg_type, 1..=3) {
            v.status = m.status;
        }
        v.heard = now;
        v.messages += 1;
        v
    }

    /// Vessels heard in the last `secs`.
    pub fn recent(&self, now: f64, secs: f64) -> usize {
        self.vessels.values().filter(|v| now - v.heard < secs).count()
    }

    /// The vessel heard within `secs` farthest from (`lat`, `lon`) with a position: km and its name
    /// (or MMSI).
    pub fn farthest(&self, now: f64, secs: f64, lat: f64, lon: f64) -> Option<(f64, String)> {
        self.vessels
            .values()
            .filter(|v| now - v.heard < secs)
            .filter_map(|v| Some((km_between(lat, lon, v.lat?, v.lon?), v)))
            .max_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(km, v)| (km, if v.name.is_empty() { v.mmsi.to_string() } else { v.name.clone() }))
    }

    /// Forget vessels not heard for `secs`.
    pub fn prune(&mut self, now: f64, secs: f64) {
        self.vessels.retain(|_, v| now - v.heard < secs);
    }

    /// Every vessel, most recently heard first.
    pub fn list(&self) -> Vec<&Vessel> {
        let mut v: Vec<&Vessel> = self.vessels.values().collect();
        v.sort_by(|a, b| b.heard.total_cmp(&a.heard).then(a.mmsi.cmp(&b.mmsi)));
        v
    }

    pub fn load(path: &Path) -> Fleet {
        let list: Vec<Vessel> = std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        Fleet { vessels: list.into_iter().map(|v| (v.mmsi, v)).collect() }
    }

    /// Written whole to a temporary file and moved over the old, so a crash never leaves half of one.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&self.list()).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

/// Great-circle distance in km.
pub fn km_between(lat1: f64, lon1: f64, lat2: f64, lon2: f64) -> f64 {
    let (p1, p2) = (lat1.to_radians(), lat2.to_radians());
    let dp = p2 - p1;
    let dl = (lon2 - lon1).to_radians();
    let a = (dp / 2.0).sin().powi(2) + p1.cos() * p2.cos() * (dl / 2.0).sin().powi(2);
    6371.0 * 2.0 * a.sqrt().asin()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmea::unarmor;

    fn msg(text: &str, pad: u8) -> Message {
        message::parse(&unarmor(text, pad).unwrap()).unwrap()
    }

    #[test]
    fn a_vessel_is_put_together_from_its_messages() {
        let mut f = Fleet::default();
        f.learn(&msg("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0), 100.0);
        let mut m5 = msg("55?MbV02;H;s<HtKR20EHE:0@T4@Dn2222222216L961O5Gf0NSQEp6ClRp888888888880", 2);
        m5.mmsi = 367_653_630;
        let v = f.learn(&m5, 130.0).clone();
        assert_eq!((v.name.as_str(), v.kind.as_str(), v.destination.as_str()), ("EVER DIADEM", "cargo", "NEW YORK"));
        assert_eq!((v.sog, v.lat.is_some(), v.first, v.heard, v.messages), (Some(8.2), true, 100.0, 130.0, 2));
        assert_eq!((f.recent(200.0, 600.0), f.recent(800.0, 600.0)), (1, 0));
    }

    #[test]
    fn a_track_grows_only_as_it_moves() {
        let mut f = Fleet::default();
        let mut m = msg("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0);
        f.learn(&m, 1.0);
        f.learn(&m, 2.0);
        m.lat = m.lat.map(|l| l + 0.001);
        f.learn(&m, 3.0);
        assert_eq!(f.vessels[&367_653_630].track.len(), 2);
        for k in 0..100 {
            m.lat = m.lat.map(|l| l + 0.001);
            f.learn(&m, 4.0 + k as f64);
        }
        assert_eq!(f.vessels[&367_653_630].track.len(), TRACK);
    }

    #[test]
    fn kept_across_a_restart_and_pruned() {
        let dir = std::env::temp_dir().join(format!("ais-fleet-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("vessels.json");
        let mut f = Fleet::default();
        f.learn(&msg("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0), 1000.0);
        f.save(&path).unwrap();
        let mut back = Fleet::load(&path);
        let (a, b) = (&back.vessels[&367_653_630], &f.vessels[&367_653_630]);
        assert_eq!((a.sog, a.heard, a.track.len()), (b.sog, b.heard, b.track.len()));
        assert!((a.lon.unwrap() - b.lon.unwrap()).abs() < 1e-9, "a float's last digit may round");
        back.prune(1000.0 + 8.0 * 86400.0, 7.0 * 86400.0);
        assert!(back.vessels.is_empty());
        assert!(Fleet::load(&dir.join("missing.json")).vessels.is_empty());
    }
}
