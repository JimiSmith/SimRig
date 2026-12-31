//! The adapter: VRS devices as components. The base gives a wheel base, and the pedals plugged into
//! it (once mapped); the pedals on their own USB give pedals; the R295 gives a steering wheel.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::rc::Rc;

use simrig_plugin_kit::pedals;
use simrig_plugin_sdk::model::Bus;
use simrig_plugin_sdk::prelude::*;

use crate::base_settings::BaseSettings;
use crate::components::{Base, Wheel};
use crate::device::{Shared, VrsDevice};
use crate::models::{self, Kind};

/// What a device showed last, to notice changes (the driver bound, pedals mapped).
#[derive(Clone, Debug, PartialEq)]
struct Shape {
    driver: Option<String>,
    /// The driver takes force feedback (from Linux 6.15, or once the module is built).
    force: bool,
    /// Why a base's settings cannot be read, while they cannot.
    no_settings: Option<Unsupported>,
    pedals: Vec<PedalRole>,
    /// The inputs can be read (the event node is given to the user a moment after binding).
    inputs: bool,
}

pub struct VrsAdapter {
    config: PathBuf,
    devices: BTreeMap<String, (Shared, Shape)>,
}

impl VrsAdapter {
    pub fn new(config: PathBuf) -> Self {
        Self {
            config,
            devices: BTreeMap::new(),
        }
    }

    pub fn from_args() -> Self {
        Self::new(simrig_plugin_kit::config_path("vrs"))
    }

    fn shape(device: &Shared) -> Shape {
        let d = device.borrow();
        Shape {
            driver: d.hid.driver(),
            force: d.no_force().is_none(),
            no_settings: d.settings.as_ref().and_then(BaseSettings::unavailable),
            pedals: d.hid.pedal_map.roles(),
            inputs: d.hid.inputs_ready(),
        }
    }

    fn components(device: &Shared) -> Vec<AnyComponent> {
        let kind = device.borrow().model.kind;
        let mut list = match kind {
            Kind::Base => vec![AnyComponent::WheelBase(Box::new(Base {
                device: device.clone(),
            }))],
            Kind::Pedals => Vec::new(),
            Kind::Rim { shape, buttons } => vec![AnyComponent::SteeringWheel(Box::new(Wheel {
                device: device.clone(),
                shape,
                buttons,
            }))],
        };
        if kind.takes_pedals() && !device.borrow().hid.pedal_map.pedals.is_empty() {
            list.push(AnyComponent::Pedals(Box::new(crate::components::pedals(
                device,
            ))));
        }
        list
    }
}

impl Adapter for VrsAdapter {
    fn info(&self) -> PluginInfo {
        PluginInfo {
            id: "vrs".into(),
            name: "VRS".into(),
            version: env!("CARGO_PKG_VERSION").into(),
        }
    }

    fn attach(&mut self, device: &DeviceInfo) -> Result<Vec<AnyComponent>> {
        let Bus::Usb {
            vid, pid, sysfs, ..
        } = &device.bus
        else {
            return Err(Error::NotFound(format!(
                "'{}' is not a USB device",
                device.id
            )));
        };
        let model = models::find_model(*vid, *pid).ok_or_else(|| {
            Error::NotFound(format!(
                "{vid:04x}:{pid:04x} is not a VRS device SimRig knows"
            ))
        })?;
        let shared: Shared = Rc::new(RefCell::new(VrsDevice::new(
            &device.id,
            model,
            PathBuf::from(sysfs),
            self.config.clone(),
        )));
        let shape = Self::shape(&shared);
        self.devices
            .insert(device.id.clone(), (shared.clone(), shape));
        Ok(Self::components(&shared))
    }

    fn detach(&mut self, device_id: &str) {
        self.devices.remove(device_id);
    }

    fn device_procedures(&mut self, device_id: &str) -> Vec<ProcedureDescriptor> {
        self.devices
            .get(device_id)
            .filter(|(device, _)| device.borrow().model.kind.takes_pedals())
            .map(|(device, _)| vec![pedals::descriptor(device)])
            .unwrap_or_default()
    }

    fn start_device_procedure(&mut self, device_id: &str, id: &str) -> Result<Box<dyn Procedure>> {
        let (device, _) = self
            .devices
            .get(device_id)
            .ok_or_else(|| Error::NotFound(format!("unknown device '{device_id}'")))?;
        if !device.borrow().model.kind.takes_pedals() {
            return Err(Error::NotFound(format!("no procedure '{id}'")));
        }
        pedals::start(device, id)
    }

    fn take_changes(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();
        for (id, (device, shape)) in &mut self.devices {
            device.borrow_mut().refresh();
            let now = Self::shape(device);
            if now == *shape {
                continue;
            }
            for kind in ["base", "wheel", "pedals"] {
                changes.push(Change::ComponentRemoved {
                    component: format!("{id}/{kind}"),
                });
            }
            changes.extend(Self::components(device).into_iter().map(|component| {
                Change::ComponentAdded {
                    device: id.clone(),
                    component,
                }
            }));
            *shape = now;
        }
        changes
    }
}
