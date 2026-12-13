//! Where NMEA goes: AIS networks picked by name (their address filled in), and any other
//! `host:port`. UDP is sent as it's heard; TCP goes through a connection of its own, kept on a
//! thread, which reconnects when it drops. A name that doesn't resolve yet (a recorder that starts
//! before its network) is tried again later, not refused.

use std::io::Write as _;
use std::net::{SocketAddr, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use trunk_recorder_plugin::{Endpoint, EndpointState};

/// A name that didn't resolve is tried again after this long.
const RESOLVE_AGAIN: Duration = Duration::from_secs(60);
/// A TCP connection that failed is tried again after this long.
const CONNECT_AGAIN: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Sentences waiting for a TCP connection; past this, new ones are dropped (and counted).
const TCP_QUEUE: usize = 2000;

/// An AIS network the plugin knows the address of.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum Service {
    #[default]
    /// MarineTraffic
    Marinetraffic,
    /// AISHub
    Aishub,
    /// VesselFinder
    Vesselfinder,
    /// MyShipTracking
    Myshiptracking,
    /// ShipXplorer
    Shipxplorer,
    /// Another (give its host)
    Other,
}

impl Service {
    /// The address it takes NMEA at (the port is the station's own), or "" for another.
    pub fn host(self) -> &'static str {
        match self {
            Service::Marinetraffic => "listener.marinetraffic.com",
            Service::Aishub => "data.aishub.net",
            Service::Vesselfinder => "ais.vesselfinder.com",
            Service::Myshiptracking => "178.162.215.175",
            Service::Shipxplorer => "hub.shipxplorer.com",
            Service::Other => "",
        }
    }
    pub fn title(self) -> &'static str {
        match self {
            Service::Marinetraffic => "MarineTraffic",
            Service::Aishub => "AISHub",
            Service::Vesselfinder => "VesselFinder",
            Service::Myshiptracking => "MyShipTracking",
            Service::Shipxplorer => "ShipXplorer",
            Service::Other => "",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema, Default)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    #[default]
    /// UDP
    Udp,
    /// TCP
    Tcp,
}

/// Network
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", default)]
#[schemars(extend("x-summary" = ["{service}", "port {port}", "{protocol}"]))]
pub struct Share {
    /// Network
    pub service: Service,
    /// Port
    ///
    /// The port the network gave your station (MarineTraffic shows it under My stations).
    pub port: u16,
    /// Protocol
    ///
    /// UDP unless the network said TCP.
    pub protocol: Protocol,
    /// Host
    ///
    /// Leave empty to use the network's own address. Needed for Another.
    pub host: String,
    /// On
    pub enabled: bool,
}

impl Default for Share {
    fn default() -> Self {
        Share { service: Service::Marinetraffic, port: 0, protocol: Protocol::Udp, host: String::new(), enabled: true }
    }
}

/// A destination as the settings give it.
#[derive(Clone, Debug, PartialEq)]
pub struct Dest {
    /// What the card calls it ("MarineTraffic", or the `host:port`).
    pub name: String,
    pub host: String,
    pub port: u16,
    pub protocol: Protocol,
}

/// The destinations the settings give: the networks first, then the other `host:port` lines.
pub fn destinations(shares: &[Share], other: &str) -> Result<Vec<Dest>, String> {
    let mut out = Vec::new();
    for s in shares.iter().filter(|s| s.enabled) {
        let host = if s.host.trim().is_empty() { s.service.host().to_string() } else { s.host.trim().to_string() };
        if host.is_empty() {
            return Err("Share with: Another needs its Host".into());
        }
        if s.port == 0 {
            let who = if s.service == Service::Other { host.clone() } else { s.service.title().to_string() };
            return Err(format!("Share with: {who} needs the Port it gave your station"));
        }
        let name = if s.service == Service::Other || !s.host.trim().is_empty() { format!("{host}:{}", s.port) } else { s.service.title().to_string() };
        out.push(Dest { name: with_protocol(name, s.protocol), host, port: s.port, protocol: s.protocol });
    }
    for line in other.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let (host, port) = line.rsplit_once(':').ok_or_else(|| format!("Other destinations: {line:?} isn't host:port"))?;
        let port: u16 = port.parse().ok().filter(|&p| p > 0).ok_or_else(|| format!("Other destinations: {line:?} has no port"))?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return Err(format!("Other destinations: {line:?} has no host"));
        }
        out.push(Dest { name: line.to_string(), host: host.to_string(), port, protocol: Protocol::Udp });
    }
    Ok(out)
}

fn with_protocol(name: String, p: Protocol) -> String {
    if p == Protocol::Tcp { format!("{name} (TCP)") } else { name }
}

/// How a destination is doing, for the card.
#[derive(Clone, Debug, Default)]
pub struct Status {
    pub sent: u64,
    pub bytes: u64,
    pub dropped: u64,
    pub last_ok: Option<f64>,
    pub last_error_at: Option<f64>,
    pub error: String,
}

fn now_s() -> f64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0.0, |d| d.as_secs_f64())
}

enum Way {
    Udp { addr: Option<SocketAddr>, tried: Option<Instant> },
    Tcp { tx: SyncSender<Vec<u8>> },
}

pub struct Out {
    pub dest: Dest,
    pub status: Arc<Mutex<Status>>,
    way: Way,
}

/// Sends to every destination.
pub struct Sharing {
    pub outs: Vec<Out>,
    udp4: Option<UdpSocket>,
    udp6: Option<UdpSocket>,
}

fn resolve(host: &str, port: u16) -> Result<SocketAddr, String> {
    (host, port).to_socket_addrs().map_err(|e| e.to_string())?.next().ok_or_else(|| "no address".into())
}

impl Sharing {
    pub fn new(dests: Vec<Dest>) -> Result<Sharing, String> {
        let udp = dests.iter().any(|d| d.protocol == Protocol::Udp);
        let bind = |a: SocketAddr| -> Option<UdpSocket> {
            let s = UdpSocket::bind(a).ok()?;
            s.set_nonblocking(true).ok()?;
            Some(s)
        };
        let udp4 = if udp { bind(([0, 0, 0, 0], 0).into()) } else { None };
        let udp6 = if udp { bind(([0u16; 8], 0).into()) } else { None };
        if udp && udp4.is_none() && udp6.is_none() {
            return Err("can't open a UDP socket to send NMEA from".into());
        }
        let outs = dests
            .into_iter()
            .map(|dest| {
                let status = Arc::new(Mutex::new(Status::default()));
                let way = match dest.protocol {
                    Protocol::Udp => Way::Udp { addr: None, tried: None },
                    Protocol::Tcp => {
                        let (tx, rx) = mpsc::sync_channel(TCP_QUEUE);
                        let (host, port, st) = (dest.host.clone(), dest.port, status.clone());
                        let _ = std::thread::Builder::new().name(format!("ais-tcp-{port}")).spawn(move || tcp_loop(&host, port, rx, &st));
                        Way::Tcp { tx }
                    }
                };
                Out { dest, status, way }
            })
            .collect();
        Ok(Sharing { outs, udp4, udp6 })
    }

    pub fn is_empty(&self) -> bool {
        self.outs.is_empty()
    }

    /// Sends one message's sentences everywhere. Ok(()) if every destination took it (as far as
    /// can be known: UDP can't say it arrived), else the first error.
    pub fn send(&mut self, text: &[u8]) -> Result<(), String> {
        let mut first_err = None;
        for o in &mut self.outs {
            let r = match &mut o.way {
                Way::Udp { addr, tried } => {
                    if addr.is_none() && tried.is_none_or(|t| t.elapsed() >= RESOLVE_AGAIN) {
                        *tried = Some(Instant::now());
                        match resolve(&o.dest.host, o.dest.port) {
                            Ok(a) => *addr = Some(a),
                            Err(e) => {
                                let mut s = o.status.lock().unwrap_or_else(|e| e.into_inner());
                                s.error = format!("can't find {} ({e}); trying again", o.dest.host);
                                s.last_error_at = Some(now_s());
                            }
                        }
                    }
                    match *addr {
                        None => Err(format!("{}: can't find {}", o.dest.name, o.dest.host)),
                        Some(a) => {
                            let sock = if a.is_ipv4() { self.udp4.as_ref() } else { self.udp6.as_ref() };
                            match sock.map(|s| s.send_to(text, a)) {
                                Some(Ok(_)) => {
                                    let mut s = o.status.lock().unwrap_or_else(|e| e.into_inner());
                                    s.sent += 1;
                                    s.bytes += text.len() as u64;
                                    s.last_ok = Some(now_s());
                                    s.error.clear();
                                    Ok(())
                                }
                                Some(Err(e)) => {
                                    let mut s = o.status.lock().unwrap_or_else(|e| e.into_inner());
                                    s.error = e.to_string();
                                    s.last_error_at = Some(now_s());
                                    Err(format!("{}: {e}", o.dest.name))
                                }
                                None => Err(format!("{}: no socket for its address", o.dest.name)),
                            }
                        }
                    }
                }
                Way::Tcp { tx } => match tx.try_send(text.to_vec()) {
                    // Handed to its thread; while it can't connect, that drops what it's given.
                    Ok(()) => {
                        let s = o.status.lock().unwrap_or_else(|e| e.into_inner());
                        if s.error.is_empty() { Ok(()) } else { Err(format!("{}: {}", o.dest.name, s.error)) }
                    }
                    Err(TrySendError::Full(_)) | Err(TrySendError::Disconnected(_)) => {
                        let mut s = o.status.lock().unwrap_or_else(|e| e.into_inner());
                        s.dropped += 1;
                        Err(format!("{}: not connected, its queue is full", o.dest.name))
                    }
                },
            };
            if let Err(e) = r {
                first_err.get_or_insert(e);
            }
        }
        first_err.map_or(Ok(()), Err)
    }

    /// The destinations as the card shows them.
    pub fn endpoints(&self) -> Vec<Endpoint> {
        self.outs
            .iter()
            .map(|o| {
                let s = o.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
                Endpoint {
                    name: o.dest.name.clone(),
                    state: if !s.error.is_empty() {
                        EndpointState::Down
                    } else if s.sent > 0 {
                        EndpointState::Up
                    } else {
                        EndpointState::Unknown
                    },
                    last_ok: s.last_ok,
                    last_error: s.error,
                    ..Default::default()
                }
            })
            .collect()
    }

    /// Totals over every destination: bytes sent, last success, last error and its text.
    pub fn totals(&self) -> (u64, Option<f64>, Option<f64>, String) {
        let mut bytes = 0;
        let (mut ok, mut err, mut text): (Option<f64>, Option<f64>, String) = (None, None, String::new());
        for o in &self.outs {
            let s = o.status.lock().unwrap_or_else(|e| e.into_inner());
            bytes += s.bytes;
            if s.last_ok > ok {
                ok = s.last_ok;
            }
            if s.last_error_at > err {
                err = s.last_error_at;
                text = format!("{}: {}", o.dest.name, s.error);
            }
        }
        (bytes, ok, err, text)
    }
}

/// One TCP destination: connect, send what comes, reconnect when it drops.
fn tcp_loop(host: &str, port: u16, rx: Receiver<Vec<u8>>, status: &Mutex<Status>) {
    let fail = |e: String| {
        let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
        s.error = e;
        s.last_error_at = Some(now_s());
    };
    let mut conn: Option<TcpStream> = None;
    let mut next_try = Instant::now();
    while let Ok(text) = rx.recv() {
        if conn.is_none() && Instant::now() >= next_try {
            match resolve(host, port).and_then(|a| TcpStream::connect_timeout(&a, CONNECT_TIMEOUT).map_err(|e| e.to_string())) {
                Ok(c) => {
                    let _ = c.set_write_timeout(Some(CONNECT_TIMEOUT));
                    conn = Some(c);
                }
                Err(e) => {
                    fail(format!("can't connect to {host}:{port} ({e}); trying again"));
                    next_try = Instant::now() + CONNECT_AGAIN;
                }
            }
        }
        let Some(c) = conn.as_mut() else {
            status.lock().unwrap_or_else(|e| e.into_inner()).dropped += 1;
            continue;
        };
        match c.write_all(&text) {
            Ok(()) => {
                let mut s = status.lock().unwrap_or_else(|e| e.into_inner());
                s.sent += 1;
                s.bytes += text.len() as u64;
                s.last_ok = Some(now_s());
                s.error.clear();
            }
            Err(e) => {
                fail(format!("{host}:{port} dropped the connection ({e}); reconnecting"));
                conn = None;
                next_try = Instant::now();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;
    use std::net::TcpListener;

    #[test]
    fn networks_fill_in_their_address() {
        let shares = vec![
            Share { port: 9698, ..Default::default() },
            Share { service: Service::Aishub, port: 2345, protocol: Protocol::Tcp, ..Default::default() },
            Share { service: Service::Vesselfinder, port: 5555, enabled: false, ..Default::default() },
            Share { service: Service::Other, host: "10.0.0.5".into(), port: 10110, ..Default::default() },
        ];
        let d = destinations(&shares, "# OpenCPN\n127.0.0.1:10110\n").unwrap();
        let got: Vec<(&str, &str, u16, Protocol)> = d.iter().map(|d| (d.name.as_str(), d.host.as_str(), d.port, d.protocol)).collect();
        assert_eq!(
            got,
            vec![
                ("MarineTraffic", "listener.marinetraffic.com", 9698, Protocol::Udp),
                ("AISHub (TCP)", "data.aishub.net", 2345, Protocol::Tcp),
                ("10.0.0.5:10110", "10.0.0.5", 10110, Protocol::Udp),
                ("127.0.0.1:10110", "127.0.0.1", 10110, Protocol::Udp),
            ]
        );
    }

    #[test]
    fn what_a_setting_is_missing_is_said() {
        assert_eq!(destinations(&[Share::default()], "").unwrap_err(), "Share with: MarineTraffic needs the Port it gave your station");
        let other = Share { service: Service::Other, port: 1, ..Default::default() };
        assert_eq!(destinations(&[other], "").unwrap_err(), "Share with: Another needs its Host");
        assert!(destinations(&[], "not an address").unwrap_err().starts_with("Other destinations:"));
        assert!(destinations(&[], "host:0").is_err());
    }

    #[test]
    fn a_name_that_doesnt_resolve_is_not_a_reason_not_to_start() {
        let d = destinations(&[], "no-such-host.invalid:10110").unwrap();
        let mut s = Sharing::new(d).unwrap();
        assert!(s.send(b"!AIVDM\r\n").is_err());
        let e = &s.endpoints()[0];
        assert_eq!(e.state, EndpointState::Down);
        assert!(e.last_error.starts_with("can't find no-such-host.invalid"), "{}", e.last_error);
    }

    #[test]
    fn tcp_connects_and_sends() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let share = Share { service: Service::Other, host: "127.0.0.1".into(), port, protocol: Protocol::Tcp, ..Default::default() };
        let mut s = Sharing::new(destinations(&[share], "").unwrap()).unwrap();
        s.send(b"!AIVDM,one\r\n").unwrap();
        s.send(b"!AIVDM,two\r\n").unwrap();
        let (mut c, _) = l.accept().unwrap();
        c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut got = vec![0u8; 24];
        c.read_exact(&mut got).unwrap();
        assert_eq!(got, b"!AIVDM,one\r\n!AIVDM,two\r\n");
        let deadline = Instant::now() + Duration::from_secs(5);
        while s.totals().0 < 24 && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(s.endpoints()[0].state, EndpointState::Up);
        assert_eq!(s.totals().0, 24);
    }
}
