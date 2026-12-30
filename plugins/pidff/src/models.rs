//! The devices SimRig knows: the wheels in hid-universal-pidff's table (`hid-ids.h`) that no brand
//! plugin of SimRig handles, the OpenFFBoard, which the kernel's generic driver drives, and the
//! pedals these brands sell on their own USB. Any other device given to the plugin by the user
//! gets a generic base.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Base {
        /// The rotation the steering angle is shown over: the base's own setting cannot be read,
        /// so this is its usual one.
        range: u32,
    },
    /// A pedal set on its own USB, without force feedback. Which axis is which pedal can change with
    /// how the VRS pedals are plugged in, so the user maps them.
    Pedals,
}

#[derive(Clone, Copy, Debug)]
pub struct Model {
    pub vid: u16,
    pub pid: u16,
    pub name: &'static str,
    /// Catalog model id.
    pub model: Option<&'static str>,
    pub kind: Kind,
}

const fn base(vid: u16, pid: u16, name: &'static str, model: &'static str, range: u32) -> Model {
    Model {
        vid,
        pid,
        name,
        model: Some(model),
        kind: Kind::Base { range },
    }
}

const fn pedals(vid: u16, pid: u16, name: &'static str, model: &'static str) -> Model {
    Model {
        vid,
        pid,
        name,
        model: Some(model),
        kind: Kind::Pedals,
    }
}

pub const MODELS: &[Model] = &[
    base(0x3416, 0x0301, "Cammus C5", "cammus/c5", 1080),
    base(0x3416, 0x0302, "Cammus C12", "cammus/c12", 1080),
    base(0x2433, 0xf300, "Asetek Invicta", "asetek/invicta", 900),
    base(0x2433, 0xf301, "Asetek Forte", "asetek/forte", 900),
    base(0x2433, 0xf303, "Asetek La Prima", "asetek/la-prima", 900),
    base(
        0x2433,
        0xf306,
        "Asetek Tony Kanaan",
        "asetek/tony-kanaan",
        900,
    ),
    base(
        0x0483,
        0xa355,
        "VRS DirectForce Pro",
        "vrs/directforce-pro",
        900,
    ),
    pedals(
        0x0483,
        0xa3be,
        "VRS DirectForce Pro Pedals",
        "vrs/directforce-pro-pedals",
    ),
    base(0x045b, 0x59d7, "FFBeast Wheel", "ffbeast/wheel", 900),
    base(
        0x10f5,
        0x7077,
        "Turtle Beach VelocityOne Race",
        "turtle-beach/velocityone-race",
        1080,
    ),
    base(
        0x1209,
        0xffb0,
        "OpenFFBoard",
        "openffboard/openffboard",
        900,
    ),
];

/// The model of a device, or a generic base, outside hid-universal-pidff, for any other device.
pub fn model(vid: u16, pid: u16) -> Model {
    MODELS
        .iter()
        .find(|m| m.vid == vid && m.pid == pid)
        .copied()
        .unwrap_or(Model {
            vid,
            pid,
            name: "Force feedback wheel base",
            model: None,
            kind: Kind::Base { range: 900 },
        })
}
