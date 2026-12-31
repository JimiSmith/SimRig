//! One VRS device attached to the plugin: its HID device (inputs, and the forces of a base, through
//! the kernel) and the settings of a base.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use simrig_plugin_kit::device::{Binding, HasHid, HidDevice};
use simrig_plugin_sdk::prelude::*;

use crate::base_settings::BaseSettings;
use crate::models::{Kind, Model, VENDOR};

const UNBOUND: &str = "The device has no HID driver bound: plug it in again.";
/// The steering axis of the base, `ABS_X`.
const STEERING: u16 = 0;

pub struct VrsDevice {
    pub hid: HidDevice,
    pub model: Model,
    /// A base's.
    pub settings: Option<BaseSettings>,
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
        let settings = is_base.then(|| BaseSettings::new(usb.clone()));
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
