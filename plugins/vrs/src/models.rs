//! The VRS devices SimRig knows, each on its own USB.

use simrig_plugin_sdk::model::RimShape;

use crate::buttons;

/// The vendor id of STMicroelectronics, which many devices use: the product id tells them apart.
pub const VENDOR: u16 = 0x0483;

/// The product id of the base.
pub const BASE: u16 = 0xa355;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Base,
    /// A pedal set. Which axis is which pedal changes with how the pedals are plugged into their
    /// box, so the user maps them.
    Pedals,
    /// A steering wheel. Its axes are never pedals.
    Rim {
        shape: RimShape,
        /// Its buttons' names, by HID button number.
        buttons: &'static [(u16, &'static str)],
    },
}

impl Kind {
    /// The device's axes can be pedals: a base's pedal inputs, or a pedal set's.
    pub fn takes_pedals(self) -> bool {
        match self {
            Kind::Base | Kind::Pedals => true,
            Kind::Rim { .. } => false,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub pid: u16,
    pub name: &'static str,
    /// Catalog model id.
    pub model: &'static str,
    pub kind: Kind,
}

pub const MODELS: &[Model] = &[
    Model {
        pid: BASE,
        name: "VRS DirectForce Pro",
        model: "vrs/directforce-pro",
        kind: Kind::Base,
    },
    Model {
        pid: 0xa3be,
        name: "VRS DirectForce Pro Pedals",
        model: "vrs/directforce-pro-pedals",
        kind: Kind::Pedals,
    },
    Model {
        pid: 0xa44c,
        name: "VRS R295",
        model: "vrs/r295",
        kind: Kind::Rim {
            shape: RimShape::Gt,
            buttons: buttons::R295,
        },
    },
];

pub fn find_model(vid: u16, pid: u16) -> Option<Model> {
    let model = MODELS.iter().find(|m| vid == VENDOR && m.pid == pid);
    model.copied()
}
