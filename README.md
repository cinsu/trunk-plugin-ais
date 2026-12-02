# AIS for Trunk Recorder Pro

A [Trunk Recorder Pro](https://github.com/TrunkRecorder/trunk-recorder-pro) plugin that decodes AIS,
the reports ships send on the two marine AIS channels (161.975 and 162.025 MHz): who they are,
where they are, where they're going, and rescue beacons.

It reads the FM discriminator tap (`tap.fm.discriminator`) of those two channels, so it needs no
extra radio or program: a conventional system with the two channels is enough.

## What it does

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

## Settings

| Setting | Key | Default | |
|---|---|---|---|
| Send NMEA to | `udp` | empty | `host:port`, one a line; `#` starts a comment |
| Keep position reports with calls | `positions` | off | |

## How it decodes

GMSK at 9600 bit/s from a 22,050 Hz tap is about 2.3 samples a bit. The samples are low-passed at
6 kHz and read at each bit's centre by interpolation, at eight timing phases. Each phase's bits go
through NRZI, HDLC (flags, bit stuffing) and the CRC-16; a frame from any phase that checks and is a
real AIS message type is kept. A frame between flags that fails is tried again with its one or two
least certain bits flipped, and kept only if it then checks and its text reads like a vessel's.

On five minutes heard at Cathlamet, WA (`tests/captures`, 223 tap files) it finds 105 different
messages from 14 vessels, out to about 35 km downriver.

## Building and installing

```sh
cargo build --release
```

In Trunk Recorder Pro (0.6.0 or later), **Plugins → Add from a file…** and choose
`target/release/trunk-plugin-ais`.

```sh
cargo test                                            # unit tests and the Cathlamet captures
cargo run --release --example decode -- <tap files>   # decode saved fm.discriminator taps
```

## License

MIT (see LICENSE).
