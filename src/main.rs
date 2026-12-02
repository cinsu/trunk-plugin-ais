//! trunk-plugin-ais — a Trunk Recorder Pro plugin that decodes AIS ship reports.
//!
//! It listens to the FM discriminator tap (`tap.fm.discriminator`) of the AIS channels
//! (161.975 and 162.025 MHz) on the systems it is on for. Each message updates what it knows of
//! the vessel, goes out as NMEA over UDP if asked, and what's worth keeping (a ship's name and
//! destination, safety messages, rescue beacons) is sent back as an `ais` product of the call.

fn main() {
    trunk_recorder_plugin::run::<trunk_plugin_ais::plugin::AisPlugin>();
}
