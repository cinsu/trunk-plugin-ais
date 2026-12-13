# AIS for Trunk Recorder Pro

A [Trunk Recorder Pro](https://github.com/TrunkRecorder/trunk-recorder-pro) plugin that decodes AIS,
the reports ships send on the two marine AIS channels (161.975 and 162.025 MHz): who they are,
where they are, where they're going, and rescue beacons.

It reads the FM discriminator tap (`tap.fm.discriminator`) of those two channels, so it needs no
extra radio or program: a conventional system with the two channels is enough.

## Status

Tested on the lower Columbia River with Trunk Recorder Pro 0.6.2 on macOS. Reports from other
waters and radios are welcome as issues, with a few minutes of saved taps if you can (see
[Building](#building)).

## What it does

- **Vessel map**: a page the plugin serves itself (by default at `http://127.0.0.1:8099/`, on the
  computer the recorder runs on): every vessel on a map with its course and track, and a list you can
  search, newest first. Click one for its details. With
  **Station latitude** and **longitude** set, the station is marked too. The map
  tiles come from OpenStreetMap, so the map needs internet; the list works without it. What the
  plugin knows of each vessel is kept in its data folder (`vessels.json`) across restarts, for 7
  days after it was last heard.
- **Vessels**: every message updates what the plugin knows of its vessel (name, call sign, type,
  destination, last position). The plugin's card shows the messages decoded, the vessels heard in
  the last 10 minutes and, with the station's position set, how far off the farthest of them is.
- **Kept with the call**: what a vessel says about itself (name, call sign, destination), safety
  messages and rescue beacons are sent back as `ais` products of the call they came on, so they
  show under the call and the Listen page's search finds them ("ORIENT POINT (9V9691), cargo, to
  USKAM, MMSI 563253800"). Position reports too, if **Keep position reports with calls** is on.
- **Sharing**: each message as `!AIVDM` sentences to the AIS networks in **Share with**
  (MarineTraffic, AISHub, VesselFinder, MyShipTracking, ShipXplorer: pick one and give its port), and
  over UDP to any `host:port` in **Other destinations** (OpenCPN, AIS-catcher). The card shows each
  destination, the bytes sent, and the last success and error.
- **A result for every call**: the recorder holds a call's files until each plugin taking recorded
  calls has reported on it. AIS calls whose messages went everywhere are **ok**; ones with nothing
  decoded, and calls on other channels, are **skipped**; ones whose messages didn't all go are
  **failed** (so **Keep when a plugin fails** keeps them).
- **Rescue beacons**: an AIS-SART (MMSI 970…), man-overboard beacon (972…) or EPIRB-AIS (974…) is
  listed on the map and kept with its call, marked **active** or **test**. A beacon being tested
  (status 15, "SART TEST") is common: crews and dealers test them. A ship reporting status 14 (SART
  active) counts as an active AIS-SART.

  **Rescue beacon alerts** is off by default. Turned on, an *active* beacon also puts a warning on
  the plugin's card, logs a warning, and shows a red banner on the map, until 30 minutes after it
  was last heard; tests never do. A beacon can be heard from a long way off, or be set off by
  mistake, and the plugin can't tell. **This is not a distress alerting system: don't rely on it
  for search and rescue.** Distress goes to the Coast Guard through its own systems.

## Setting up the channels

AIS bursts are short (about 27 ms), so the channels need settings an ordinary voice channel doesn't:

1. Add a **conventional system** (short name `ais`, say) with two **Analog FM** channels, **161.975**
   and **162.025** MHz, **16 kHz** wide.
2. Its **Demodulation**: **Squelch open delay 0 ms** (the default 30 ms is longer than a burst, and
   nothing would pass), **Squelch hang 20 ms**, **FM de-emphasis off**.
3. **Auto squelch off**, squelch about 8 dB. Lower it if the channels never open; raise it if
   they're always open.
4. **Setup → Archive → Data only** for the system: a call is kept only if something was kept with
   it, and without its audio. Without it, every burst is a call.
5. Turn this plugin **off for every other system** (its card in Setup → Plugins, **Systems**): it
   asks for the discriminator tap, which every FM channel of a system it's on then makes. It only
   decodes channels within 5 kHz of the AIS frequencies.

One RTL-SDR centred near 162.25 MHz covers both AIS channels and NOAA Weather Radio (162.400–162.550).

## Sharing with MarineTraffic and other AIS networks

AIS networks take NMEA from a station they've registered:

1. Register a station with the network. MarineTraffic: **My Account → My stations → Add Receiving
   Station**; it gives a port of your own, shown under **My stations**.
2. In **Share with**, add a network, pick it, and give that port. The plugin knows each network's
   address (MarineTraffic's is `listener.marinetraffic.com`). Choose TCP only if the network said
   TCP. For a network not in the list, pick **Another** and give its host too.
3. The plugin's card shows each destination as up once messages go to it. UDP can't confirm they
   arrived: the network's station page shows what it received, which can take a while for a new
   station.

| Network | Address the plugin uses |
|---|---|
| MarineTraffic | `listener.marinetraffic.com` |
| AISHub | `data.aishub.net` |
| VesselFinder | `ais.vesselfinder.com` |
| MyShipTracking | `178.162.215.175` |
| ShipXplorer | `hub.shipxplorer.com` |

If a network's name can't be found when the recorder starts (no internet yet), the plugin starts
anyway and tries again each minute. A station that stops sending shows as offline, so share from a
recorder that stays on.

Upgrading from 0.1: lines in **Send NMEA to** carry over to **Other destinations** and keep working.
Move a network's line to **Share with** if you like; don't list it in both, or it gets everything
twice.

## Settings

| Setting | Key | Default | |
|---|---|---|---|
| Map address | `map` | `127.0.0.1:8099` | Where the map is served. `0.0.0.0:8099` for other devices on the network; empty for no map |
| Station name | `station` | empty | Shown at the top of the map |
| Station latitude, longitude | `latitude`, `longitude` | empty | Decimal degrees; both or neither. Marks the map, and the card shows the farthest vessel |
| Share with | `share` | none | Each: `service`, `port`, `protocol` (`udp`/`tcp`), `host` (for `other`), `enabled` |
| Other destinations | `udp` | empty | `host:port`, one a line; `#` starts a comment. UDP |
| Rescue beacon alerts | `beaconAlerts` | off | Card warning and map banner for an active beacon. Not for search and rescue |
| Keep position reports with calls | `positions` | off | |

## How it decodes

GMSK at 9600 bit/s from a 22,050 Hz tap is about 2.3 samples a bit. The samples are low-passed at
6 kHz and read at each bit's centre by interpolation, at eight timing phases. Each phase's bits go
through NRZI, HDLC (flags, bit stuffing) and the CRC-16; a frame from any phase that checks and is a
real AIS message type is kept. A frame between flags that fails is tried again with its one or two
least certain bits flipped, and kept only if it then checks and its text reads like a vessel's.

On five minutes heard on the lower Columbia River (`tests/captures`, 223 tap files) it finds 105 different
messages from 14 vessels, out to about 35 km downriver.

## Installing

In Trunk Recorder Pro (0.6.0 or later), open **Plugins** and install **AIS** from the store. Before
it's listed there, **Install from GitHub…** with `https://github.com/cinsu/trunk-plugin-ais` installs
the latest release (checked against its `SHA256SUMS`, and marked **Not reviewed**). Then set up the
channels (above) and turn it on for the AIS system only.

## Building

```sh
cargo build --release
```

Then **Plugins → Add from a file…** and choose `target/release/trunk-plugin-ais`; after a rebuild,
**Reinstall** on its card runs the new build.

```sh
cargo test                                            # unit tests and the lower Columbia captures
cargo run --release --example decode -- <tap files>   # decode saved fm.discriminator taps
cargo run --release --example map -- 127.0.0.1:8099 <tap files>   # the map, from saved taps
```

## License

MIT (see LICENSE). The map page includes [Leaflet](https://leafletjs.com) 1.9.4, BSD-2-Clause
(`src/assets/LEAFLET-LICENSE`).
