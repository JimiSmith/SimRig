//! One VRS device attached to the plugin: its HID device (inputs, and the forces of a base, through
//! the kernel) and its own settings.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use simrig_plugin_kit::device::{Binding, HasHid, HidDevice};
use simrig_plugin_sdk::prelude::*;

use crate::device_settings::DeviceSettings;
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
        let steering = is_base.then_some(STEERING);
        let hid = HidDevice::new(id, usb, binding, config, &key, steering);
        Self {
            hid,
            model,
            settings,
        }
    }

    /// Looks again for what was missing: the driver, the inputs, the settings.
    pub fn refresh(&mut self) {
        self.hid.refresh();
        if let Some(settings) = &mut self.settings {
            settings.retry();
        }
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
