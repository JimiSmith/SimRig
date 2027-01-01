//! One VRS device attached to the plugin: its HID device (inputs, and the forces of a base, through
//! the kernel) and its own settings.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use simrig_plugin_kit::device::{Binding, HasHid, HidDevice};
use simrig_plugin_sdk::prelude::*;

use crate::control::DeviceState;
use crate::device_settings::DeviceSettings;
use crate::leds::RimLeds;
use crate::models::{Kind, Model, VENDOR};
use crate::settings::Place;

const UNBOUND: &str = "The device has no HID driver bound: plug it in again.";
/// The steering axis of the base, `ABS_X`.
const STEERING: u16 = 0;

pub struct VrsDevice {
    pub hid: HidDevice,
    pub model: Model,
    /// For a device whose settings SimRig can change.
    pub settings: Option<DeviceSettings>,
    /// For a rim.
    pub leds: Option<RimLeds>,
}

pub type Shared = Rc<RefCell<VrsDevice>>;

impl HasHid for VrsDevice {
    fn hid(&self) -> &HidDevice {
        &self.hid
    }
    fn hid_mut(&mut self) -> &mut HidDevice {
        &mut self.hid
    }
}

impl VrsDevice {
    pub fn new(id: &str, model: Model, usb: PathBuf, config: PathBuf) -> Self {
        let binding = Binding {
            vendor: VENDOR,
            // hid-generic gives the inputs, and from Linux 6.15 the forces too.
            drivers: &["hid-universal-pidff", "hid-generic"],
            rich: &["input"],
            unbound: UNBOUND,
        };
        let key = format!("{VENDOR:04x}-{:04x}", model.pid);
        let is_base = model.kind == Kind::Base;
        let settings = model
            .schema
            .map(|schema| DeviceSettings::new(usb.clone(), schema));
        let is_rim = matches!(model.kind, Kind::Rim { .. });
        let leds = is_rim.then(|| RimLeds::new(usb.clone(), &config));
        let steering = is_base.then_some(STEERING);
        let hid = HidDevice::new(id, usb, binding, config, &key, steering);
        let mut device = Self {
            hid,
            model,
            settings,
            leds,
        };
        device.send_saved_led_colors();
        device
    }

    /// Looks again for what was missing: the driver, the inputs, the settings.
    pub fn refresh(&mut self) {
        self.hid.refresh();
        if let Some(settings) = &mut self.settings {
            settings.retry();
        }
        self.send_saved_led_colors();
    }

    /// Only to a rim that SimRig can read: it then knows that the firmware is not too old.
    fn send_saved_led_colors(&mut self) {
        if let (Some(leds), Some(settings)) = (&mut self.leds, &self.settings)
            && settings.unreadable().is_none()
        {
            leds.send_saved_colors();
        }
    }

    /// The LEDs, and what the device said last, or why SimRig cannot reach it.
    pub fn get_leds_and_state(
        &mut self,
    ) -> Option<(&mut RimLeds, std::result::Result<&DeviceState, Unsupported>)> {
        let state = self.settings.as_mut()?.get_state();
        Some((self.leds.as_mut()?, state))
    }

    pub fn get_settings(&mut self) -> Result<&mut DeviceSettings> {
        self.settings.as_mut().ok_or_else(Error::unsupported)
    }

    /// A standard parameter, if it is one of the settings of the device.
    pub fn get_spec(&mut self, place: Place) -> Support<ParamSpec> {
        match &mut self.settings {
            Some(settings) => settings.get_spec(place),
            None => Support::not_in_driver(),
        }
    }

    /// Why force feedback does not work, if it does not.
    pub fn no_force(&self) -> Option<Unsupported> {
        if let Some(u) = self.hid.unreadable() {
            return Some(u);
        }
        (!self.hid.inputs.force_feedback()).then(|| {
            Unsupported::new(Reason::NeedsDriver).with_detail(
                "No force feedback: it needs hid-universal-pidff, or Linux 6.15 or newer.",
            )
        })
    }
}
