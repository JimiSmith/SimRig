//! The devices as standard components: inputs and force feedback through the kernel, their own
//! settings over the settings report.

use simrig_plugin_kit::input::FfControl;
use simrig_plugin_kit::pedals::{self, PedalNotes, PedalSet};
use simrig_plugin_sdk::model::{Appearance, RimShape};
use simrig_plugin_sdk::prelude::*;

use crate::base::{ROTATION_DEGREES, torque_limit_param};
use crate::buttons::labels;
use crate::device::{Shared, VrsDevice};
use crate::device_settings::DeviceSettings;
use crate::models::Kind;
use crate::profile_setup;
use crate::rim::{self, ANALOG_INPUT_MODE};
use crate::settings::Place;

/// The clutch paddles of a rim on `ABS_X`, and on `ABS_Y` the right one when they are independent.
/// It rests when they are not.
const DUAL_CLUTCH: &[(u16, &str)] = &[(0, "Clutch")];
const INDEPENDENT_CLUTCHES: &[(u16, &str)] = &[(0, "Left clutch"), (1, "Right clutch")];

/// The rotation shown while the base does not tell its own, in degrees.
const USUAL_ROTATION: u32 = 900;

/// What a base or a set of pedals offers, on the device and on its component.
pub fn list_procedures(device: &Shared) -> Vec<ProcedureDescriptor> {
    let d = device.borrow();
    let profile_setup = d.settings.as_ref().map(profile_setup::descriptor);
    let takes_pedals = d.model.kind.takes_pedals();
    let pedals = takes_pedals.then(|| pedals::descriptor(device));
    profile_setup.into_iter().chain(pedals).collect()
}

pub fn start_procedure(device: &Shared, id: &str) -> Result<Box<dyn Procedure>> {
    let kind = device.borrow().model.kind;
    let has_settings = device.borrow().settings.is_some();
    match id {
        profile_setup::ID if has_settings => Ok(profile_setup::start(device)),
        id if kind.takes_pedals() => pedals::start(device, id),
        id => Err(Error::NotFound(format!("no procedure '{id}'"))),
    }
}

pub struct Base {
    pub device: Shared,
}

impl Base {
    /// The force feedback strength through the input interface, for a firmware without settings.
    /// Not while the settings are away for a moment: this strength would stay, unseen, on top of
    /// theirs.
    fn ff_gain(&self, param: WheelBaseParam) -> Option<ParamSpec> {
        let device = self.device.borrow();
        let is_too_old = device.settings.as_ref()?.is_firmware_too_old();
        if param != WheelBaseParam::FfbStrength || !is_too_old {
            return None;
        }
        device.hid.ff_spec(FfControl::Gain)
    }
}

impl Component for Base {
    fn id(&self) -> String {
        format!("{}/base", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        self.device.borrow().model.name.into()
    }

    fn model(&self) -> Option<String> {
        Some(self.device.borrow().model.model.into())
    }

    fn custom_params(&mut self) -> Vec<CustomParam> {
        let mut device = self.device.borrow_mut();
        let Some(settings) = &mut device.settings else {
            return Vec::new();
        };
        let mut params = settings.list_custom_params();
        let order = params.len() as i32;
        let state = settings.get_state().ok();
        params.extend(state.and_then(|state| torque_limit_param(state, order)));
        params
    }

    fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        self.device
            .borrow_mut()
            .get_settings()?
            .set_custom(id, value)
    }

    fn save(&mut self, _item: &str, _value: &Value, _host: &mut HostLink<'_>) -> Result<()> {
        self.device.borrow_mut().get_settings()?.save()
    }

    fn procedures(&mut self) -> Vec<ProcedureDescriptor> {
        list_procedures(&self.device)
    }

    fn start_procedure(&mut self, id: &str) -> Result<Box<dyn Procedure>> {
        start_procedure(&self.device, id)
    }
}

impl WheelBase for Base {
    fn angle(&mut self) -> Support<Degrees> {
        let device = self.device.borrow();
        let settings = device.settings.as_ref();
        let rotation = settings.and_then(|s| s.get_last_value(ROTATION_DEGREES));
        device
            .hid
            .angle(f64::from(rotation.unwrap_or(USUAL_ROTATION)))
    }

    fn angular_velocity(&mut self) -> Support<f64> {
        Support::not_in_driver()
    }

    fn status(&mut self) -> Support<String> {
        let mut device = self.device.borrow_mut();
        let driver = device.hid.driver();
        let state = device.settings.as_mut().and_then(|s| s.get_state().ok());
        let profile = state.map(|state| state.profile.name());
        Support::Supported(match (driver, profile) {
            (None, _) => "no driver bound".into(),
            (Some(driver), None) => format!("ok ({driver})"),
            (Some(_), Some(profile)) => format!("ok, profile \"{profile}\""),
        })
    }

    fn firmware(&mut self) -> Support<String> {
        let mut device = self.device.borrow_mut();
        let Some(settings) = &mut device.settings else {
            return Support::not_in_driver();
        };
        match settings.get_state().map(|state| state.versions) {
            Ok(v) => Support::Supported(format!("{} (hardware {})", v.firmware, v.hardware)),
            Err(u) => Support::Unsupported(u),
        }
    }

    fn param(&mut self, param: WheelBaseParam) -> Support<ParamSpec> {
        if let Some(spec) = self.ff_gain(param) {
            return Support::Supported(spec);
        }
        self.device.borrow_mut().get_spec(Place::Base(param))
    }

    fn set_param(&mut self, param: WheelBaseParam, value: &Value) -> Result<()> {
        if self.ff_gain(param).is_some() {
            return self.device.borrow_mut().hid.set_ff(FfControl::Gain, value);
        }
        let mut device = self.device.borrow_mut();
        device
            .get_settings()?
            .set_standard(Place::Base(param), value)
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
            WheelBaseAction::SetCenter | WheelBaseAction::Reset => {
                Support::Unsupported(Unsupported::not_in_driver().with_detail("It is in VRS One."))
            }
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

/// A rim on its own USB.
pub struct Wheel {
    pub device: Shared,
    pub shape: RimShape,
    /// The buttons' names, by HID button number.
    pub buttons: &'static [(u16, &'static str)],
}

impl Wheel {
    fn list_paddles(&self) -> &'static [(u16, &'static str)] {
        let device = self.device.borrow();
        let settings = device.settings.as_ref();
        match settings.and_then(|s| s.get_last_value(ANALOG_INPUT_MODE)) {
            Some(mode) if mode == rim::INDEPENDENT_CLUTCHES.0 => INDEPENDENT_CLUTCHES,
            _ => DUAL_CLUTCH,
        }
    }
}

impl Component for Wheel {
    fn controls(&mut self) -> Vec<Control> {
        let paddles = self.list_paddles();
        let d = self.device.borrow();
        d.hid.controls(paddles, &labels(self.buttons))
    }

    fn custom_params(&mut self) -> Vec<CustomParam> {
        let mut device = self.device.borrow_mut();
        let settings = device.settings.as_mut();
        let mut params = settings
            .map(DeviceSettings::list_custom_params)
            .unwrap_or_default();
        if let Some((leds, state)) = device.get_leds_and_state() {
            params.extend(leds.list_custom_params(state, params.len() as i32));
        }
        params
    }

    fn set_custom(&mut self, id: &str, value: &Value) -> Result<()> {
        let mut device = self.device.borrow_mut();
        match &mut device.leds {
            Some(leds) if leds.has_custom_param(id) => leds.set_custom(id, value),
            _ => device.get_settings()?.set_custom(id, value),
        }
    }

    fn save(&mut self, item: &str, _value: &Value, _host: &mut HostLink<'_>) -> Result<()> {
        let mut device = self.device.borrow_mut();
        match &device.leds {
            Some(leds) if leds.has_item(item) => leds.save(),
            _ => device.get_settings()?.save(),
        }
    }

    fn procedures(&mut self) -> Vec<ProcedureDescriptor> {
        list_procedures(&self.device)
    }

    fn start_procedure(&mut self, id: &str) -> Result<Box<dyn Procedure>> {
        start_procedure(&self.device, id)
    }

    fn id(&self) -> String {
        format!("{}/wheel", self.device.borrow().hid.id)
    }

    fn name(&self) -> String {
        self.device.borrow().model.name.into()
    }

    fn model(&self) -> Option<String> {
        Some(self.device.borrow().model.model.into())
    }

    fn appearance(&self) -> Appearance {
        Appearance::rim(self.shape)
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
        let paddles = self.list_paddles();
        let d = self.device.borrow();
        match d.hid.unreadable() {
            Some(u) => Support::Unsupported(u),
            None => {
                let codes: Vec<u16> = paddles.iter().map(|(code, _)| *code).collect();
                d.hid.analog_paddles(&codes)
            }
        }
    }

    fn param(&mut self, param: SteeringWheelParam) -> Support<ParamSpec> {
        let mut device = self.device.borrow_mut();
        if param == SteeringWheelParam::LedBrightness
            && let Some((leds, state)) = device.get_leds_and_state()
        {
            return leds.create_brightness_spec(state);
        }
        device.get_spec(Place::Rim(param))
    }

    fn set_param(&mut self, param: SteeringWheelParam, value: &Value) -> Result<()> {
        let mut device = self.device.borrow_mut();
        if param == SteeringWheelParam::LedBrightness
            && let Some(leds) = &mut device.leds
        {
            return leds.set_brightness(value);
        }
        device
            .get_settings()?
            .set_standard(Place::Rim(param), value)
    }

    fn rim_id(&mut self) -> Support<String> {
        Support::Supported(self.name())
    }
}

/// Pedals, once mapped: plugged into the base, or on their own USB.
pub fn pedals(device: &Shared) -> PedalSet<VrsDevice> {
    let model = device.borrow().model;
    let (name, id) = match model.kind {
        Kind::Base => (format!("Pedals on the {}", model.name), None),
        Kind::Pedals | Kind::Rim { .. } => (model.name.into(), Some(model.model.into())),
    };
    PedalSet {
        device: device.clone(),
        name,
        model: id,
        notes: PedalNotes::default(),
    }
}
