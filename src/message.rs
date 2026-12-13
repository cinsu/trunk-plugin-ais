//! What an AIS message says: the fields of the common types (ITU-R M.1371), enough to know a
//! vessel, where it is, where it's going, and a beacon in distress.

use serde::Serialize;

/// A message, read. Fields a type doesn't carry, or reports as "not available", are None.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Message {
    #[serde(rename = "type")]
    pub msg_type: u8,
    pub mmsi: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lat: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lon: Option<f64>,
    /// Speed over ground, knots.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sog: Option<f64>,
    /// Course over ground, degrees.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cog: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heading: Option<u16>,
    /// Navigational status (types 1–3): 0 under way, 1 at anchor, 5 moored, 14 AIS-SART active, …
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<u8>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub callsign: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ship_type: Option<u8>,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub destination: String,
    /// Safety-related text (types 12 and 14).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub text: String,
}

/// Six-bit text.
const SIXBIT: &[u8; 64] = b"@ABCDEFGHIJKLMNOPQRSTUVWXYZ[\\]^_ !\"#$%&'()*+,-./0123456789:;<=>?";

struct Bits<'a>(&'a [u8]);

impl Bits<'_> {
    fn len(&self) -> usize {
        self.0.len() * 8
    }
    fn u(&self, start: usize, n: usize) -> u32 {
        (start..start + n).fold(0u32, |acc, i| (acc << 1) | self.0.get(i / 8).map_or(0, |b| ((b >> (7 - i % 8)) & 1) as u32))
    }
    fn i(&self, start: usize, n: usize) -> i32 {
        let v = self.u(start, n) as i64;
        (if v >= 1 << (n - 1) { v - (1 << n) } else { v }) as i32
    }
    fn text(&self, start: usize, n: usize) -> String {
        let end = (start + n).min(self.len());
        let s: String = (start..end).step_by(6).filter(|&p| p + 6 <= end).map(|p| SIXBIT[self.u(p, 6) as usize] as char).collect();
        s.trim_end_matches(['@', ' ']).trim().to_string()
    }
    /// A position, 1/10,000 minute (None: 181° / 91°, not available, or out of range).
    fn lon_lat(&self, lon_at: usize, lat_at: usize) -> (Option<f64>, Option<f64>) {
        let lon = self.i(lon_at, 28) as f64 / 600_000.0;
        let lat = self.i(lat_at, 27) as f64 / 600_000.0;
        if lon.abs() > 180.0 || lat.abs() > 90.0 { (None, None) } else { (Some(lon), Some(lat)) }
    }
    fn sog(&self, at: usize) -> Option<f64> {
        let v = self.u(at, 10);
        (v != 1023).then(|| v as f64 / 10.0)
    }
    fn cog(&self, at: usize) -> Option<f64> {
        let v = self.u(at, 12);
        (v < 3600).then(|| v as f64 / 10.0)
    }
    fn heading(&self, at: usize) -> Option<u16> {
        let v = self.u(at, 9);
        (v < 360).then_some(v as u16)
    }
}

/// A payload read as a message; None if it's too short to name its sender.
pub fn parse(payload: &[u8]) -> Option<Message> {
    let b = Bits(payload);
    if b.len() < 38 {
        return None;
    }
    let mut m = Message { msg_type: b.u(0, 6) as u8, mmsi: b.u(8, 30), ..Default::default() };
    let n = b.len();
    match m.msg_type {
        1..=3 if n >= 168 => {
            m.status = Some(b.u(38, 4) as u8);
            m.sog = b.sog(50);
            (m.lon, m.lat) = b.lon_lat(61, 89);
            m.cog = b.cog(116);
            m.heading = b.heading(128);
        }
        4 | 11 if n >= 168 => (m.lon, m.lat) = b.lon_lat(79, 107),
        5 if n >= 420 => {
            m.callsign = b.text(70, 42);
            m.name = b.text(112, 120);
            m.ship_type = Some(b.u(232, 8) as u8);
            m.destination = b.text(302, 120);
        }
        12 if n >= 72 => m.text = b.text(72, n - 72),
        14 if n >= 40 => m.text = b.text(40, n - 40),
        18 if n >= 168 => {
            m.sog = b.sog(46);
            (m.lon, m.lat) = b.lon_lat(57, 85);
            m.cog = b.cog(112);
            m.heading = b.heading(124);
        }
        19 if n >= 312 => {
            m.sog = b.sog(46);
            (m.lon, m.lat) = b.lon_lat(57, 85);
            m.cog = b.cog(112);
            m.heading = b.heading(124);
            m.name = b.text(143, 120);
            m.ship_type = Some(b.u(263, 8) as u8);
        }
        21 if n >= 272 => {
            m.name = b.text(43, 120);
            (m.lon, m.lat) = b.lon_lat(164, 192);
        }
        24 if n >= 160 => match b.u(38, 2) {
            0 => m.name = b.text(40, 120),
            1 => {
                m.ship_type = Some(b.u(40, 8) as u8);
                m.callsign = b.text(90, 42);
            }
            _ => {}
        },
        27 if n >= 96 => {
            m.status = Some(b.u(40, 4) as u8);
            let lon = b.i(44, 18) as f64 / 600.0;
            let lat = b.i(62, 17) as f64 / 600.0;
            if lon.abs() <= 180.0 && lat.abs() <= 90.0 {
                (m.lon, m.lat) = (Some(lon), Some(lat));
            }
            let sog = b.u(79, 6);
            m.sog = (sog != 63).then_some(sog as f64);
        }
        _ => {}
    }
    Some(m)
}

/// What sends under this MMSI, when it isn't a ship: a rescue beacon (970 AIS-SART, 972
/// man-overboard, 974 EPIRB-AIS), or None.
pub fn beacon(mmsi: u32) -> Option<&'static str> {
    match mmsi / 1_000_000 {
        970 => Some("AIS-SART"),
        972 => Some("man-overboard beacon"),
        974 => Some("EPIRB-AIS"),
        _ => None,
    }
}

/// A rescue beacon heard: what kind, and whether it's a test. An AIS-SART, man-overboard beacon or
/// EPIRB-AIS being tested sends status 15 and "SART TEST" (ITU-R M.1371, Annex 9); active, status
/// 14 and "SART ACTIVE". A ship reporting status 14 counts as an active AIS-SART.
pub fn beacon_heard(m: &Message) -> Option<(&'static str, bool)> {
    let kind = beacon(m.mmsi).or((m.status == Some(14)).then_some("AIS-SART"))?;
    let test = m.status != Some(14) && (m.status == Some(15) || (m.msg_type == 14 && m.text.to_uppercase().contains("TEST")));
    Some((kind, test))
}

/// A ship type code in words (ITU-R M.1371 table 53), broad classes only.
pub fn ship_type_name(t: u8) -> &'static str {
    match t {
        30 => "fishing",
        31 | 32 => "towing",
        33 => "dredging",
        34 => "diving",
        35 => "military",
        36 => "sailing",
        37 => "pleasure craft",
        40..=49 => "high-speed craft",
        50 => "pilot",
        51 => "search and rescue",
        52 => "tug",
        53 => "port tender",
        55 => "law enforcement",
        58 => "medical",
        60..=69 => "passenger",
        70..=79 => "cargo",
        80..=89 => "tanker",
        _ => "other",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::nmea::unarmor;

    #[test]
    fn a_position_report() {
        // Heard on the lower Columbia: OSCAR B under way at 8.2 knots.
        let m = parse(&unarmor("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0).unwrap()).unwrap();
        assert_eq!((m.msg_type, m.mmsi, m.status, m.sog), (1, 367_653_630, Some(0), Some(8.2)));
        assert!((m.lat.unwrap() - 46.149_038).abs() < 1e-5 && (m.lon.unwrap() + 123.381_477).abs() < 1e-5, "{m:?}");
        assert_eq!((m.cog, m.heading), (Some(30.7), None));
    }

    #[test]
    fn gpsd_static_and_voyage() {
        // gpsd's type 5 example (two sentences joined): MMSI 351759000, "EVER DIADEM", bound for NEW YORK.
        let text = "55?MbV02;H;s<HtKR20EHE:0@T4@Dn2222222216L961O5Gf0NSQEp6ClRp888888888880";
        let m = parse(&unarmor(text, 2).unwrap()).unwrap();
        assert_eq!((m.msg_type, m.mmsi), (5, 351_759_000));
        assert_eq!((m.name.as_str(), m.callsign.as_str(), m.destination.as_str()), ("EVER DIADEM", "3FOF8", "NEW YORK"));
        assert_eq!(m.ship_type.map(ship_type_name), Some("cargo"));
    }

    #[test]
    fn beacons_by_mmsi() {
        assert_eq!(beacon(970_123_456), Some("AIS-SART"));
        assert_eq!(beacon(972_000_001), Some("man-overboard beacon"));
        assert_eq!(beacon(974_000_001), Some("EPIRB-AIS"));
        assert_eq!(beacon(367_653_630), None);
    }

    #[test]
    fn too_short_is_nothing() {
        assert_eq!(parse(&[4, 0, 0]), None);
    }
}
