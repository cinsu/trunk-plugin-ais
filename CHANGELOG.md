# Changelog

## [0.1.3]

The first version for Trunk Recorder Pro's plugin store. Needs Trunk Recorder Pro 0.6.0 or later.

- The settings' help reads as plain text in the recorder (no backticks), and **Send NMEA to** says
  what MarineTraffic gives you to put there.
- README: installing from the store, and sharing with MarineTraffic and other AIS networks.
- With 0.1.2's changes, which weren't released on their own.

## [0.1.2]

- Builds with Rust 1.100's lints (the test helper reads WAV samples with `as_chunks`). No change
  to what the plugin does.
- The README, tests and examples say "lower Columbia River" for where the captures were heard.

## [0.1.1]

The first public release. Not in the plugin store yet: install it with **Install from GitHub…**
(`https://github.com/cinsu/trunk-plugin-ais`). Needs Trunk Recorder Pro 0.6.0 or later.

Everything in 0.1.0 (decoding AIS from the recorder's FM discriminator tap, vessel names and
destinations kept with their calls, NMEA over UDP, rescue-beacon warnings), and:

- **Vessel map**: a page the plugin serves (setting **Map address**, `127.0.0.1:8099` by default)
  with every vessel on a map, its course and track, a searchable list, details on a click, and a
  banner for rescue beacons. Leaflet is built in, so the page loads nothing from outside but the map
  tiles; without them the list still works.
- Vessels are kept across restarts (`vessels.json` in the plugin's data folder), for 7 days after
  they were last heard.
- **Station name** setting, shown on the map.

## [0.1.0]

The first version.

- Decodes AIS from the recorder's FM discriminator tap on 161.975 and 162.025 MHz: message types 1–5,
  11, 12, 14, 18, 19, 21, 24 and 27 read; every type with a good CRC passed on as NMEA.
- Vessel names, destinations, safety messages and rescue beacons kept with the call they came on
  (`ais` products); position reports too if asked.
- NMEA `!AIVDM` sentences over UDP to any number of `host:port`s.
- Rescue beacons (AIS-SART, man-overboard, EPIRB-AIS) shown as a warning on the plugin's card.
- Needs Trunk Recorder Pro 0.6.0 or later.
