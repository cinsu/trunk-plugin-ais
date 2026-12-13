//! trunk-plugin-ais: AIS ship reports from Trunk Recorder Pro's FM discriminator tap.
//!
//! [`demod`] finds the messages in a channel's discriminator samples, [`message`] reads them,
//! [`nmea`] writes them as `!AIVDM` sentences, and [`plugin`] ties it to the recorder.

pub mod demod;
pub mod fleet;
pub mod message;
pub mod nmea;
pub mod plugin;
pub mod share;
#[doc(hidden)]
pub mod testing;
pub mod web;
