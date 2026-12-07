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
  search, newest first. Click one for its details. A rescue beacon shows as a red banner. The map
  tiles come from OpenStreetMap, so the map needs internet; the list works without it. What the
  plugin knows of each vessel is kept in its data folder (`vessels.json`) across restarts, for 7
  days after it was last heard.
- **Vessels**: every message updates what the plugin knows of its vessel (name, call sign, type,
  destination, last position). The plugin's card shows the messages decoded and the vessels heard in
  the last 10 minutes.
- **Kept with the call**: what a vessel says about itself (name, call sign, destination), safety
  messages and rescue beacons are sent back as `ais` products of the call they came on, so they
  show under the call and the Listen page's search finds them ("ORIENT POINT (9V9691), cargo, to
  USKAM, MMSI 563253800"). Position reports too, if **Keep position reports with calls** is on.
- **NMEA out**: each message as `!AIVDM` sentences over UDP to any `host:port` listed in **Send
  NMEA to**: OpenCPN, AIS-catcher, or a station feed for MarineTraffic, AISHub or VesselFinder.
- **Rescue beacons**: an AIS-SART (MMSI 970…), man-overboard beacon (972…), EPIRB-AIS (974…), or a
  report with status 14 (SART active) puts a warning on the plugin's card with its position, logs a
  warning, and is kept with its call. The warning goes 30 minutes after the beacon was last heard.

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

AIS networks take NMEA over UDP from a station they've registered:

1. Register a station with the network. MarineTraffic: **My Account → My stations → Add Receiving
   Station**; it gives a destination address (`listener.marinetraffic.com`) and a port of your own,
   shown under **My stations**.
2. Put `host:port` on a line of its own in **Send NMEA to**, with a `#` note above it if you like:

   ```
   # MarineTraffic
   listener.marinetraffic.com:12345
   ```
3. The plugin's card shows each destination as up once messages go to it. UDP can't confirm they
   arrived: the network's station page shows what it received, which can take a while for a new
   station.

AISHub, VesselFinder and others work the same way, each with the address and port it gives you. A
station that stops sending shows as offline, so share from a recorder that stays on.

## Settings

| Setting | Key | Default | |
|---|---|---|---|
| Map address | `map` | `127.0.0.1:8099` | Where the map is served. `0.0.0.0:8099` for other devices on the network; empty for no map |
| Station name | `station` | empty | Shown at the top of the map |
| Send NMEA to | `udp` | empty | `host:port`, one a line; `#` starts a comment |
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
