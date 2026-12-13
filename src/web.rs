//! The vessel map: a small web server the plugin runs, with a page (`/`) and the vessels as JSON
//! (`/vessels.json`). Read-only: what it shows is what ships broadcast to anyone listening.

use std::io::{BufRead, BufReader, Read as _, Write};
use std::net::{SocketAddr, TcpListener, TcpStream, ToSocketAddrs};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::json;

use crate::fleet::Fleet;

const PAGE: &str = include_str!("map.html");
/// Leaflet 1.9.4 (BSD-2-Clause, `assets/LEAFLET-LICENSE`), served from here so the page needs no
/// outside scripts. Its files match Leaflet's published SHA-256 integrity hashes.
const LEAFLET_JS: &str = include_str!("assets/leaflet.js");
const LEAFLET_CSS: &str = include_str!("assets/leaflet.css");
/// The longest request line and headers read, bytes.
const MOST: usize = 8192;

/// What the page shows above the map.
#[derive(Clone, Debug, Default)]
pub struct Station {
    pub name: String,
    pub messages: u64,
    /// Where the antenna is, if given: (lat, lon).
    pub at: Option<(f64, f64)>,
    /// Rescue beacon alerts on: the map shows a banner for an active one.
    pub alerts: bool,
}

/// Start serving on `addr` (`host:port`); the address it's on.
pub fn serve(addr: &str, fleet: Arc<Mutex<Fleet>>, station: Arc<Mutex<Station>>) -> Result<SocketAddr, String> {
    let a = addr.to_socket_addrs().ok().and_then(|mut a| a.next()).ok_or_else(|| format!("Map address: {addr:?} isn't a host:port"))?;
    let listener = TcpListener::bind(a).map_err(|e| format!("Map address: can't listen on {addr} ({e})"))?;
    let local = listener.local_addr().map_err(|e| e.to_string())?;
    std::thread::Builder::new()
        .name("ais-map".into())
        .spawn(move || {
            for conn in listener.incoming().flatten() {
                let (fleet, station) = (fleet.clone(), station.clone());
                let _ = std::thread::Builder::new().name("ais-map-conn".into()).spawn(move || {
                    let _ = answer(conn, &fleet, &station);
                });
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(local)
}

fn answer(mut conn: TcpStream, fleet: &Mutex<Fleet>, station: &Mutex<Station>) -> std::io::Result<()> {
    conn.set_read_timeout(Some(Duration::from_secs(5)))?;
    let mut reader = BufReader::new(conn.try_clone()?.take(MOST as u64));
    let mut first = String::new();
    reader.read_line(&mut first)?;
    // The rest of the headers, read and ignored.
    let mut line = String::new();
    while reader.read_line(&mut line)? > 2 {
        line.clear();
    }
    let mut parts = first.split_whitespace();
    let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let path = target.split('?').next().unwrap_or("");
    let (status, kind, body) = match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => ("200 OK", "text/html; charset=utf-8", PAGE.as_bytes().to_vec()),
        ("GET", "/leaflet.js") => ("200 OK", "text/javascript; charset=utf-8", LEAFLET_JS.as_bytes().to_vec()),
        ("GET", "/leaflet.css") => ("200 OK", "text/css; charset=utf-8", LEAFLET_CSS.as_bytes().to_vec()),
        ("GET", "/vessels.json") => {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64());
            let f = fleet.lock().unwrap_or_else(|e| e.into_inner());
            let s = station.lock().unwrap_or_else(|e| e.into_inner()).clone();
            let body = json!({
                "now": now,
                "station": s.name,
                "at": s.at.map(|(lat, lon)| json!({ "lat": lat, "lon": lon })),
                "messages": s.messages,
                "alerts": s.alerts,
                "vessels": f.list(),
            });
            ("200 OK", "application/json", body.to_string().into_bytes())
        }
        ("GET", _) => ("404 Not Found", "text/plain", b"Not found".to_vec()),
        _ => ("405 Method Not Allowed", "text/plain", b"GET only".to_vec()),
    };
    let head = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nX-Content-Type-Options: nosniff\r\nConnection: close\r\n\r\n",
        body.len()
    );
    conn.write_all(head.as_bytes())?;
    conn.write_all(&body)?;
    conn.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    fn get(addr: SocketAddr, path: &str) -> (String, String) {
        let mut c = TcpStream::connect(addr).unwrap();
        write!(c, "GET {path} HTTP/1.1\r\nHost: x\r\n\r\n").unwrap();
        let mut s = String::new();
        c.read_to_string(&mut s).unwrap();
        let (head, body) = s.split_once("\r\n\r\n").unwrap();
        (head.lines().next().unwrap().to_string(), body.to_string())
    }

    #[test]
    fn serves_the_page_and_the_vessels() {
        let fleet = Arc::new(Mutex::new(Fleet::default()));
        let m = crate::message::parse(&crate::nmea::unarmor("15NWjwPP1Bo;=5DJJ1ki<ww82@E:", 0).unwrap()).unwrap();
        fleet.lock().unwrap().learn(&m, 100.0);
        let station = Arc::new(Mutex::new(Station { name: "Lower Columbia".into(), messages: 7, at: Some((46.2, -123.38)), alerts: false }));
        let addr = serve("127.0.0.1:0", fleet, station).unwrap();
        let (status, page) = get(addr, "/");
        assert_eq!(status, "HTTP/1.1 200 OK");
        assert!(page.contains("<title>AIS</title>"));
        let (status, js) = get(addr, "/leaflet.js");
        assert_eq!((status.as_str(), js.contains("Leaflet 1.9.4")), ("HTTP/1.1 200 OK", true));
        let (status, body) = get(addr, "/vessels.json?t=1");
        assert_eq!(status, "HTTP/1.1 200 OK");
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!((v["station"].as_str(), v["messages"].as_u64()), (Some("Lower Columbia"), Some(7)));
        assert_eq!(v["at"]["lon"].as_f64(), Some(-123.38));
        assert_eq!(v["vessels"][0]["mmsi"], 367_653_630);
        assert_eq!(get(addr, "/nope").0, "HTTP/1.1 404 Not Found");
    }

    #[test]
    fn a_bad_address_is_said() {
        let e = serve("nowhere", Default::default(), Default::default()).unwrap_err();
        assert!(e.starts_with("Map address:"), "{e}");
    }
}
