# Changelog

## [0.1.0]

The first version.

- Decodes AIS from the recorder's FM discriminator tap on 161.975 and 162.025 MHz: message types 1–5,
  11, 12, 14, 18, 19, 21, 24 and 27 read; every type with a good CRC passed on as NMEA.
- Vessel names, destinations, safety messages and rescue beacons kept with the call they came on
  (`ais` products); position reports too if asked.
- NMEA `!AIVDM` sentences over UDP to any number of `host:port`s.
- Rescue beacons (AIS-SART, man-overboard, EPIRB-AIS) shown as a warning on the plugin's card.
- Needs Trunk Recorder Pro 0.6.0 or later.
