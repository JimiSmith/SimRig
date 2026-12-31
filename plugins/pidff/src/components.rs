//! The devices as standard components: inputs and force feedback through the kernel; the strength
//! and centering spring through its input interface (the devices' own settings stay in their
//! software).

use simrig_plugin_kit::input::FfControl;
use simrig_plugin_kit::pedals::{self, PedalNotes, PedalSet};
use simrig_plugin_kit::settings::{Place, Setting};
use simrig_plugin_sdk::model::{Appearance, RimShape};
use simrig_plugin_sdk::prelude::*;

use crate::buttons::labels;
use crate::device::{PidffDevice, Shared};
use crate::models::Kind;

/// A USB rim's clutch paddles (`ABS_X` and `ABS_Y`). In the R295's dual clutch mode both move the
/// first axis and the second rests; which side has which in the independent mode is not confirmed.
const PADDLES: [(u16, &str); 2] = [(0, "Clutch"), (1, "Second clutch")];

const OWN_SOFTWARE: &str = "Set it with the base's own software or on the base: SimRig cannot \
                            change it.";

/// Through the input interface only: these bases have no driver attributes.
const SETTINGS: &[Setting] = &[
    Setting {
        ff: Some(FfControl::Gain),
        missing: "The driver does not take it.",
        ..Setting::percent(
            "gain",
            "Force feedback strength",
            Place::Standard(WheelBaseParam::FfbStrength),
        )
    },
    Setting {
        ff: Some(FfControl::Autocenter),
        missing: "The driver does not take it.",
        help: "Pulls the wheel back to the center; games usually set it themselves.",
        ..Setting::percent(
            "autocenter",
            "Centering spring",
            Place::Custom {
                group: "Force feedback",
                advanced: false,
            },
        )
    },
];

pub struct Base {
    pub device: Shared,
    /// The rotation the steering angle is shown over, in degrees.
    pub range: f64,
}

impl Component for Base {
    fn id(&self) -> String {
        format!("{}/base", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        self.device.borrow().model.name.into()
    }

    fn model(&self) -> Option<String> {
        self.device.borrow().model.model.map(Into::into)
    }

    fn custom_params(&mut self) -> Vec<CustomParam> {
        let d = self.device.borrow();
        SETTINGS
            .iter()
            .enumerate()
            .filter_map(|(order, s)| s.custom_param(&d.hid, self.range, order as i32))
            .collect()
    }

    fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        let setting = SETTINGS
            .iter()
            .find(|s| s.custom_id() == id && matches!(s.place, Place::Custom { .. }))
            .ok_or_else(|| Error::NotFound(format!("no setting '{id}'")))?;
        setting.write(&mut self.device.borrow_mut().hid, value)
    }

    fn procedures(&mut self) -> Vec<ProcedureDescriptor> {
        vec![pedals::descriptor(&self.device)]
    }

    fn start_procedure(&mut self, id: &str) -> Result<Box<dyn Procedure>> {
        pedals::start(&self.device, id)
    }
}

impl WheelBase for Base {
    fn angle(&mut self) -> Support<Degrees> {
        self.device.borrow().hid.angle(self.range)
    }

    fn angular_velocity(&mut self) -> Support<f64> {
        Support::not_in_driver()
    }

    fn status(&mut self) -> Support<String> {
        let d = self.device.borrow();
        Support::Supported(match d.hid.driver() {
            Some(driver) => format!("ok ({driver})"),
            None => "no driver bound".into(),
        })
    }

    fn firmware(&mut self) -> Support<String> {
        Support::not_in_driver()
    }

    fn param(&mut self, param: WheelBaseParam) -> Support<ParamSpec> {
        let d = self.device.borrow();
        match SETTINGS.iter().find(|s| s.place == Place::Standard(param)) {
            Some(setting) => setting.spec(&d.hid, self.range),
            None => Support::Unsupported(Unsupported::not_in_driver().with_detail(OWN_SOFTWARE)),
        }
    }

    fn set_param(&mut self, param: WheelBaseParam, value: &Value) -> Result<()> {
        let setting = SETTINGS
            .iter()
            .find(|s| s.place == Place::Standard(param))
            .ok_or_else(Error::unsupported)?;
        setting.write(&mut self.device.borrow_mut().hid, value)
    }

    fn action(&mut self, action: WheelBaseAction) -> Support<ActionSpec> {
        let d = self.device.borrow();
        match action {
            WheelBaseAction::TestEffect | WheelBaseAction::StopForce => match d.no_force() {
                Some(u) => Support::Unsupported(u),
                None => d
                    .hid
                    .force_action(action)
                    .unwrap_or_else(Support::not_in_driver),
            },
            WheelBaseAction::SetCenter => {
                Support::Unsupported(Unsupported::not_in_driver().with_detail(OWN_SOFTWARE))
            }
            WheelBaseAction::Reset => Support::not_in_driver(),
        }
    }

    fn run_action(&mut self, action: WheelBaseAction, _args: &Value) -> Result<ActionOutcome> {
        self.device
            .borrow_mut()
            .hid
            .run_force_action(action)
            .unwrap_or_else(|| Err(Error::unsupported()))
    }
}

/// A rim: on its own USB, or with its buttons coming through the base.
pub struct Wheel {
    pub device: Shared,
}

impl Component for Wheel {
    fn controls(&mut self) -> Vec<Control> {
        let d = self.device.borrow();
        match d.model.kind {
            Kind::Rim { buttons, .. } => d.hid.controls(&PADDLES, &labels(buttons)),
            Kind::Base { .. } | Kind::Pedals => d.hid.controls(&[], &[]),
        }
    }

    fn id(&self) -> String {
        format!("{}/wheel", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        let model = self.device.borrow().model;
        match model.kind {
            Kind::Rim { .. } => model.name.into(),
            Kind::Base { .. } | Kind::Pedals => format!("{} rim", model.name),
        }
    }

    fn model(&self) -> Option<String> {
        let model = self.device.borrow().model;
        match model.kind {
            Kind::Rim { .. } => model.model.map(Into::into),
            Kind::Base { .. } | Kind::Pedals => None,
        }
    }

    fn appearance(&self) -> Appearance {
        Appearance::rim(match self.device.borrow().model.kind {
            Kind::Rim { shape, .. } => shape,
            Kind::Base { .. } | Kind::Pedals => RimShape::Round,
        })
    }
}

impl SteeringWheel for Wheel {
    fn hats(&mut self) -> Support<Vec<i64>> {
        self.device.borrow().hid.hats()
    }

    fn buttons(&mut self) -> Support<Vec<bool>> {
        let d = self.device.borrow();
        if let Some(u) = d.hid.unbound() {
            return Support::Unsupported(u);
        }
        d.hid.buttons()
    }

    fn analog_paddles(&mut self) -> Support<Vec<f64>> {
        let d = self.device.borrow();
        match d.model.kind {
            Kind::Rim { .. } => match d.hid.unreadable() {
                Some(u) => Support::Unsupported(u),
                None => d.hid.analog_paddles(&PADDLES.map(|(code, _)| code)),
            },
            Kind::Base { .. } | Kind::Pedals => Support::not_in_driver(),
        }
    }

    fn rim_id(&mut self) -> Support<String> {
        let model = self.device.borrow().model;
        match model.kind {
            Kind::Rim { .. } => Support::Supported(model.name.into()),
            Kind::Base { .. } | Kind::Pedals => Support::Unsupported(
                Unsupported::not_in_driver()
                    .with_detail("The driver does not say which rim is mounted."),
            ),
        }
    }
}

/// Pedals, once mapped: plugged into a base, or a pedal set on its own USB.
pub fn pedals(device: &Shared) -> PedalSet<PidffDevice> {
    let model = device.borrow().model;
    let (name, id) = match model.kind {
        Kind::Base { .. } => (format!("Pedals on the {}", model.name), None),
        Kind::Pedals | Kind::Rim { .. } => (model.name.into(), model.model.map(Into::into)),
    };
    PedalSet {
        device: device.clone(),
        name,
        model: id,
        notes: PedalNotes::default(),
    }
}
