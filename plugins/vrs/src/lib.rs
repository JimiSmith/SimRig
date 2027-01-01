//! The VRS plugin: the DirectForce Pro base, its pedals and the R295 steering wheel. The base is on
//! hid-universal-pidff (in Linux from 6.15; the driver builds it for older kernels), and its
//! settings go over a HID feature report (`docs/protocols/vrs.md`).

pub mod adapter;
pub mod base;
pub mod buttons;
pub mod components;
pub mod control;
pub mod device;
pub mod device_settings;
pub mod leds;
pub mod models;
pub mod profile;
pub mod profile_setup;
pub mod protocol;
pub mod rim;
pub mod settings;
